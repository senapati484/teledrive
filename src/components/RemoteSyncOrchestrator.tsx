/**
 * Headless orchestrator that runs the multi-device sync loop AND the
 * scheduled-backup tick listener.
 *
 * Mounted once at the App root (post-auth). Manages the lifecycle of:
 *   - `startRemoteSync` / `stopRemoteSync` based on auth and bootstrap
 *   - `ensureTickListenerStarted` (so the Rust timer's tick events reach
 *     the snapshot sender) on app start
 *
 * Renders nothing. All state lives in module-scoped vars inside
 * remoteSync.ts / scheduler.ts.
 *
 * NOTE: Multi-device sync is now available to all authenticated users.
 * Plan checks have been removed — TeleDrive is a free application.
 */
import { useEffect } from "react";
import { useLocation } from "react-router-dom";
import { logger } from "@/lib/logger";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import { useLicenseStore } from "@/stores/licenseStore";
import { useUIStore } from "@/stores/uiStore";
import {
  runSyncTickOnce,
  setRemoteSyncInterval,
  startRemoteSync,
  stopRemoteSync,
} from "@/lib/sync/remoteSync";
import {
  startRealtimeChannelSync,
  stopRealtimeChannelSync,
} from "@/lib/sync/realtimeListener";
import { bootstrapTeleDrive } from "@/lib/telegram/bootstrap";
import { restoreSession } from "@/lib/telegram/restoreSession";
import {
  applyIntervalChange,
  BACKUP_ON_CHANGE,
  checkDueBackup,
  ensureTickListenerStarted,
  stopBackupSchedule,
} from "@/lib/backup/scheduler";
import { watchBackupFolders } from "@/lib/backup/watch";
import { getStorageChannelId } from "@/lib/telegram/channelManager";
import { initMemoryGuard } from "@/lib/runtime/memoryGuard";

export default function RemoteSyncOrchestrator(): null {
  const { pathname } = useLocation();
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated);
  const phoneNumber = useAuthStore((s) => s.phoneNumber);
  const backupPaths = useLicenseStore((s) => s.backupFolders.paths);
  const indexLoadState = useFileStore((s) => s.indexLoadState);
  const bootstrapComplete = useFileStore((s) => s.bootstrapComplete);
  const syncIntervalMs = useUIStore((s) => s.syncIntervalMs);
  const intervalMinutes =
    useLicenseStore((s) => s.license?.scheduledBackupIntervalMinutes) ?? null;

  // Keep the remote sync loop's polling cadence synchronized with user settings.
  useEffect(() => {
    setRemoteSyncInterval(syncIntervalMs);
  }, [syncIntervalMs]);

  // Effect 0 — listen for Android low-memory callbacks so thumbnail caches
  // drop immediately when the OS requests memory pressure relief.
  useEffect(() => {
    return initMemoryGuard();
  }, []);

  // Effect 1 — bootstrap listener for backup ticks. Runs once on mount,
  // tears down on unmount.
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        await ensureTickListenerStarted();
      } catch (err) {
        if (!cancelled) logger.warn("[RemoteSyncOrchestrator] tick listener failed:", err);
      }
    })();
    return () => {
      cancelled = true;
      void stopBackupSchedule();
    };
  }, []);

  // Effect 2 — react to interval changes. When the user picks a new
  // interval, push it to the Rust timer. On logout or disabled interval,
  // stop the timer so the daemon doesn't fire ticks unauthenticated.
  useEffect(() => {
    if (!isAuthenticated || intervalMinutes === null) {
      void applyIntervalChange(null);
      return;
    }
    void applyIntervalChange(intervalMinutes);
  }, [isAuthenticated, intervalMinutes]);

  useEffect(() => {
    if (!isAuthenticated || !phoneNumber || !backupPaths.length ||
        intervalMinutes !== BACKUP_ON_CHANGE) return;
    return watchBackupFolders(backupPaths);
  }, [isAuthenticated, phoneNumber, backupPaths, intervalMinutes]);

  // Effect 3 — react to auth + discovery changes. Start the remote sync loop
  // only when the index is complete/writable; stop while it is loading or
  // incomplete (independent reads would otherwise race an unknown base).
  // Multi-device sync is now available to ALL authenticated users.
  useEffect(() => {
    if (
      !isAuthenticated ||
      pathname === "/auth" ||
      indexLoadState !== "ready" ||
      !bootstrapComplete
    ) {
      stopRealtimeChannelSync();
      stopRemoteSync();
      return;
    }

    let cancelled = false;
    let retryHandle: ReturnType<typeof setTimeout> | null = null;
    let lastWakeSyncAt = 0;

    async function runWakeSync(): Promise<void> {
      if (cancelled) return;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      const now = Date.now();
      if (now - lastWakeSyncAt < 3_000) return;
      lastWakeSyncAt = now;
      try {
        const phone = useAuthStore.getState().phoneNumber;
        const channelId = await getStorageChannelId(phone);
        if (cancelled || !channelId) return;
        await runSyncTickOnce(channelId);
      } catch (err) {
        logger.debug("[RemoteSyncOrchestrator] wake sync skipped:", err);
      }
    }

    async function tryStart(): Promise<void> {
      if (cancelled) return;
      try {
        const phone = useAuthStore.getState().phoneNumber;
        const channelId = await getStorageChannelId(phone);
        if (cancelled) return;
        if (channelId) {
          startRemoteSync(channelId, useUIStore.getState().syncIntervalMs);
          startRealtimeChannelSync(channelId);
        } else {
          retryHandle = setTimeout(tryStart, 5000);
        }
      } catch (err) {
        logger.warn(
          "[RemoteSyncOrchestrator] channel id not ready, retrying in 2s:",
          err,
        );
        retryHandle = setTimeout(tryStart, 2000);
      }
    }

    void tryStart();

    // Immediately pull changes from other devices when resuming the mobile app,
    // regaining window focus, or coming back online (WebView throttles timers).
    const onWake = () => {
      if (useUIStore.getState().syncIntervalMs <= 0) return;
      void runWakeSync();
    };
    window.addEventListener("focus", onWake);
    window.addEventListener("online", onWake);
    document.addEventListener("visibilitychange", onWake);

    return () => {
      cancelled = true;
      if (retryHandle) clearTimeout(retryHandle);
      window.removeEventListener("focus", onWake);
      window.removeEventListener("online", onWake);
      document.removeEventListener("visibilitychange", onWake);
      stopRealtimeChannelSync();
      stopRemoteSync();
    };
  }, [isAuthenticated, pathname, indexLoadState, bootstrapComplete]);

  // Effect 3c — recover from an offline launch (restoreSession kept the session
  // but returned false because of a transient network failure, leaving
  // indexLoadState stuck in "loading"). Retry on reconnect or app foreground.
  useEffect(() => {
    if (!isAuthenticated || pathname === "/auth" || indexLoadState !== "loading") {
      return;
    }
    let cancelled = false;
    let inFlight = false;
    let lastAttemptAt = 0;

    const retryOfflineBootstrap = () => {
      if (cancelled || inFlight) return;
      if (useFileStore.getState().isSyncing) return;
      if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
      if (typeof navigator !== "undefined" && !navigator.onLine) return;
      const now = Date.now();
      if (now - lastAttemptAt < 5_000) return;
      lastAttemptAt = now;
      inFlight = true;
      void (async () => {
        try {
          const phone = useAuthStore.getState().phoneNumber ?? "";
          const restored = await restoreSession();
          if (!cancelled && restored) {
            await bootstrapTeleDrive(undefined, phone);
          }
        } catch (err) {
          logger.debug("[RemoteSyncOrchestrator] offline bootstrap retry failed:", err);
        } finally {
          inFlight = false;
        }
      })();
    };

    window.addEventListener("online", retryOfflineBootstrap);
    window.addEventListener("focus", retryOfflineBootstrap);
    document.addEventListener("visibilitychange", retryOfflineBootstrap);
    return () => {
      cancelled = true;
      window.removeEventListener("online", retryOfflineBootstrap);
      window.removeEventListener("focus", retryOfflineBootstrap);
      document.removeEventListener("visibilitychange", retryOfflineBootstrap);
    };
  }, [isAuthenticated, pathname, indexLoadState]);

  // Effect 3b — resume uploads that were queued while discovery was still
  // loading or incomplete. processQueue leaves them pending by design.
  useEffect(() => {
    if (!isAuthenticated || indexLoadState !== "ready" || !bootstrapComplete) return;
    void import("@/lib/upload/uploadManager")
      .then((mod) => mod.processQueue())
      .catch((err) => logger.warn("[RemoteSyncOrchestrator] upload resume failed:", err));
  }, [isAuthenticated, indexLoadState, bootstrapComplete]);

  // Effect 4 — due checks on launch, focus, and a 5-minute heartbeat.
  // The Rust tick is only a hint; every path re-checks the manifest anchor.
  useEffect(() => {
    if (!isAuthenticated || indexLoadState !== "ready") return;

    const check = () => {
      void checkDueBackup();
    };
    check();

    const onVisibility = () => {
      if (document.visibilityState === "visible") check();
    };
    const timer = setInterval(check, 5 * 60 * 1000);
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("focus", check);
    return () => {
      clearInterval(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("focus", check);
    };
  }, [isAuthenticated, indexLoadState, intervalMinutes]);

  return null;
}
