import { useEffect, useRef } from "react";
import { useFileStore } from "@/stores/fileStore";
import { useTransferStore } from "@/stores/transferStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import {
  buildAndroidTransferNotification,
  isAndroidBackgroundSupported,
  pushAndroidTransferState,
} from "@/lib/runtime/androidBackground";
import {
  getNotificationPreferences,
  isAppInBackground,
  sendOsNotification,
  shouldDeliverOsNotification,
} from "@/lib/runtime/osNotifications";

const PROGRESS_THROTTLE_MS = 350;

/**
 * Headless cross-OS coordinator for transfer & backup notifications:
 * - On Android: keeps the native ForegroundService (WakeLock + WifiLock + live notification shade bar)
 *   synced with uploads, downloads, and device backups, and delivers completion alerts cleanly.
 * - On macOS, Windows, Linux, iOS, and Web: delivers native OS notifications when active
 *   uploads, downloads, or device backups finish or fail (respecting user preferences).
 */
export default function TransferNotificationOrchestrator() {
  const uploadQueue = useFileStore((s) => s.uploadQueue);
  const downloads = useTransferStore((s) => s.downloads);
  const backupActive = useBackupProgressStore((s) => s.active);
  const backupStatus = useBackupProgressStore((s) => s.status);
  const backupPhase = useBackupProgressStore((s) => s.phase);
  const backupUploaded = useBackupProgressStore((s) => s.uploaded);
  const backupTotal = useBackupProgressStore((s) => s.total);
  const backupCurrentFile = useBackupProgressStore((s) => s.currentFile);
  const backupTransfer = useBackupProgressStore((s) => s.transfer);
  const backupLastResult = useBackupProgressStore((s) => s.lastResult);
  const backupError = useBackupProgressStore((s) => s.error);

  const wasActiveRef = useRef(false);
  const activeUploadIdsRef = useRef<Set<string>>(new Set());
  const activeDownloadIdsRef = useRef<Set<string>>(new Set());
  const wasBackupActiveRef = useRef(false);
  const lastSentAtRef = useRef(0);
  const lastKindRef = useRef<string>("");
  const lastTitleRef = useRef<string>("");
  const pendingTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    const isAndroid = isAndroidBackgroundSupported();
    const backupSnapshot = {
      active: backupActive,
      status: backupStatus,
      phase: backupPhase,
      uploaded: backupUploaded,
      total: backupTotal,
      currentFile: backupCurrentFile,
      transfer: backupTransfer,
      lastResult: backupLastResult,
      error: backupError,
    };

    for (const u of uploadQueue) {
      if (u.status === "pending" || u.status === "uploading") {
        activeUploadIdsRef.current.add(u.id);
      }
    }
    for (const d of downloads) {
      if (d.status === "downloading" || d.status === "saving") {
        activeDownloadIdsRef.current.add(d.id);
      }
    }
    if (backupActive) {
      wasBackupActiveRef.current = true;
    }

    const payload = buildAndroidTransferNotification({
      uploads: uploadQueue,
      downloads,
      backup: backupSnapshot,
    });

    const isStateEdge =
      payload.active !== wasActiveRef.current ||
      payload.kind !== lastKindRef.current ||
      payload.title !== lastTitleRef.current;

    if (!payload.active && !wasActiveRef.current) {
      return;
    }

    const handleCompletionTransition = () => {
      if (!payload.active && wasActiveRef.current) {
        // Compute summary ONLY from items that were active in this transfer batch
        const batchSummary = buildAndroidTransferNotification({
          uploads: uploadQueue.filter((u) => activeUploadIdsRef.current.has(u.id)),
          downloads: downloads.filter((d) =>
            activeDownloadIdsRef.current.has(d.id),
          ),
          backup: wasBackupActiveRef.current
            ? backupSnapshot
            : {
                ...backupSnapshot,
                status: "idle",
                lastResult: null,
                error: null,
              },
        });

        activeUploadIdsRef.current.clear();
        activeDownloadIdsRef.current.clear();
        wasBackupActiveRef.current = false;

        if (!batchSummary.summaryTitle) {
          return { shouldShow: false, summaryTitle: "", summaryBody: "" };
        }

        const prefs = getNotificationPreferences();
        const allowNotify = shouldDeliverOsNotification(prefs, {
          isBackgrounded: isAppInBackground(),
        });
        if (!isAndroid && allowNotify) {
          void sendOsNotification({
            title: batchSummary.summaryTitle,
            body: batchSummary.summaryBody,
            isBackgrounded: true,
          });
        }
        return {
          shouldShow: allowNotify,
          summaryTitle: batchSummary.summaryTitle,
          summaryBody: batchSummary.summaryBody,
        };
      }
      return { shouldShow: false, summaryTitle: "", summaryBody: "" };
    };

    const flush = () => {
      pendingTimerRef.current = null;
      const summary = handleCompletionTransition();
      wasActiveRef.current = payload.active;
      lastSentAtRef.current = Date.now();
      lastKindRef.current = payload.kind;
      lastTitleRef.current = payload.title;

      if (isAndroid) {
        pushAndroidTransferState(
          payload.active
            ? payload
            : {
                ...payload,
                summaryTitle: summary.shouldShow ? summary.summaryTitle : "",
                summaryBody: summary.shouldShow ? summary.summaryBody : "",
              },
        );
      }
    };

    if (pendingTimerRef.current) {
      clearTimeout(pendingTimerRef.current);
      pendingTimerRef.current = null;
    }

    const elapsed = Date.now() - lastSentAtRef.current;
    if (isStateEdge || elapsed >= PROGRESS_THROTTLE_MS) {
      flush();
    } else {
      pendingTimerRef.current = setTimeout(
        flush,
        Math.max(16, PROGRESS_THROTTLE_MS - elapsed),
      );
    }

    return () => {
      if (pendingTimerRef.current) {
        clearTimeout(pendingTimerRef.current);
        pendingTimerRef.current = null;
      }
    };
  }, [
    uploadQueue,
    downloads,
    backupActive,
    backupStatus,
    backupPhase,
    backupUploaded,
    backupTotal,
    backupCurrentFile,
    backupTransfer,
    backupLastResult,
    backupError,
  ]);

  useEffect(() => {
    return () => {
      if (!isAndroidBackgroundSupported() || !wasActiveRef.current) return;
      wasActiveRef.current = false;
      pushAndroidTransferState({
        active: false,
        title: "",
        body: "",
        progress: 0,
        indeterminate: false,
        kind: "sync",
        summaryTitle: "",
        summaryBody: "",
      });
    };
  }, []);

  return null;
}
