import { useEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { logger } from "@/lib/logger";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import {
  isSyncFolderSupported,
  loadSyncFolderConfig,
  startSyncFolderWatch,
  stopSyncFolderWatch,
  SYNC_FOLDER_CHANGE_EVENT,
  type SyncFolderConfig,
} from "@/lib/sync/syncFolder";
import {
  requestSyncFolderPass,
  useSyncFolderStore,
} from "@/lib/sync/syncFolderEngine";

const WATCH_DEBOUNCE_MS = 1200;
const REMOTE_DEBOUNCE_MS = 2000;

/**
 * Headless desktop sync orchestrator for the zero-driver `~/TeleDrive` folder.
 * Keeps the OS watcher running while authenticated + bootstrapped, and triggers
 * safe, non-destructive sync passes on local changes and remote catalog updates.
 */
export default function SyncFolderOrchestrator(): null {
  const supported = isSyncFolderSupported();
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated);
  const bootstrapComplete = useFileStore((s) => s.bootstrapComplete);
  const indexLoadState = useFileStore((s) => s.indexLoadState);
  const filesRef = useFileStore((s) => s.files);

  const localTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const remoteTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const ready = supported && isAuthenticated && bootstrapComplete && indexLoadState === "ready";

  useEffect(() => {
    if (!supported) return;

    let disposed = false;
    let unlistenFs: (() => void) | null = null;

    const scheduleSync = (delayMs: number) => {
      if (localTimerRef.current) clearTimeout(localTimerRef.current);
      localTimerRef.current = setTimeout(() => {
        localTimerRef.current = null;
        void requestSyncFolderPass();
      }, delayMs);
    };

    const reconcileWatcher = async (cfg: SyncFolderConfig) => {
      if (!ready || !cfg.enabled || !cfg.folderPath) {
        await stopSyncFolderWatch().catch(() => {});
        if (!disposed) {
          useSyncFolderStore.getState().setState({ watching: false });
        }
        return;
      }
      try {
        const status = await startSyncFolderWatch(cfg.folderPath);
        if (!disposed) {
          useSyncFolderStore.getState().setState({ watching: status.watching });
        }
        scheduleSync(400);
      } catch (err) {
        logger.warn("[SyncFolderOrchestrator] Failed to start watcher:", err);
        if (!disposed) {
          useSyncFolderStore.getState().setState({
            watching: false,
            lastError: err instanceof Error ? err.message : String(err),
          });
        }
      }
    };

    void reconcileWatcher(loadSyncFolderConfig());

    void listen<string[]>(SYNC_FOLDER_CHANGE_EVENT, () => {
      if (!disposed) scheduleSync(WATCH_DEBOUNCE_MS);
    })
      .then((dispose) => {
        if (disposed) {
          dispose();
        } else {
          unlistenFs = dispose;
        }
      })
      .catch((err) => {
        logger.warn("[SyncFolderOrchestrator] Failed to subscribe to watch events:", err);
      });

    const handleConfigUpdate = (ev: Event) => {
      const detail = (ev as CustomEvent<SyncFolderConfig>).detail;
      void reconcileWatcher(detail ?? loadSyncFolderConfig());
    };
    window.addEventListener("teledrive:sync-folder-config", handleConfigUpdate);

    return () => {
      disposed = true;
      if (localTimerRef.current) clearTimeout(localTimerRef.current);
      if (remoteTimerRef.current) clearTimeout(remoteTimerRef.current);
      unlistenFs?.();
      window.removeEventListener("teledrive:sync-folder-config", handleConfigUpdate);
      if (ready) {
        void stopSyncFolderWatch().catch(() => {});
      }
    };
  }, [ready, supported]);

    // Trigger remote → local downloads when remote additions or edits arrive.
    // Do not bail early if `syncing`: requestSyncFolderPass coalesces cleanly.
  useEffect(() => {
    if (!ready) return;
    const cfg = loadSyncFolderConfig();
    if (!cfg.enabled || !cfg.folderPath || cfg.direction !== "two-way") return;
    if (remoteTimerRef.current) clearTimeout(remoteTimerRef.current);
    remoteTimerRef.current = setTimeout(() => {
      remoteTimerRef.current = null;
      void requestSyncFolderPass();
    }, REMOTE_DEBOUNCE_MS);
    return () => {
      if (remoteTimerRef.current) clearTimeout(remoteTimerRef.current);
    };
  }, [filesRef, ready]);

  return null;
}
