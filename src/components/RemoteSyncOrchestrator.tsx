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
  setRemoteSyncInterval,
  startRemoteSync,
  stopRemoteSync,
} from "@/lib/sync/remoteSync";
import {
  applyIntervalChange,
  BACKUP_ON_CHANGE,
  checkDueBackup,
  ensureTickListenerStarted,
  stopBackupSchedule,
} from "@/lib/backup/scheduler";
import { watchBackupFolders } from "@/lib/backup/watch";
import { getStorageChannelId } from "@/lib/telegram/channelManager";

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
      stopRemoteSync();
      return;
    }

    let cancelled = false;
    let retryHandle: ReturnType<typeof setTimeout> | null = null;

    async function tryStart(): Promise<void> {
      if (cancelled) return;
      try {
        const phone = useAuthStore.getState().phoneNumber;
        const channelId = await getStorageChannelId(phone);
        if (cancelled) return;
        if (channelId) {
          startRemoteSync(channelId, useUIStore.getState().syncIntervalMs);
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

    return () => {
      cancelled = true;
      if (retryHandle) clearTimeout(retryHandle);
      stopRemoteSync();
    };
  }, [isAuthenticated, pathname, indexLoadState, bootstrapComplete]);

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
