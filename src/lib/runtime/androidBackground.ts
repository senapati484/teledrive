import { getPlatform } from "@/lib/platform";
import type { DownloadItem } from "@/stores/transferStore";
import type { UploadItem } from "@/lib/types";
import type { BackupProgressState } from "@/stores/backupProgressStore";

export type AndroidBatteryRequestOutcome =
  | "granted"
  | "settings_opened"
  | "unsupported";

export type AndroidNotificationRequestOutcome =
  | "granted"
  | "prompted"
  | "settings_opened"
  | "unsupported";

export type AndroidTransferKind = "upload" | "download" | "backup" | "sync";

export interface AndroidTransferBridge {
  updateTransferState?: (
    active: boolean,
    title: string,
    body: string,
    progress: number,
    indeterminate: boolean,
    kind: string,
    summaryTitle: string,
    summaryBody: string,
  ) => void;
  sendAlertNotification?: (title: string, body: string) => boolean;
  isIgnoringBatteryOptimizations?: () => boolean;
  requestIgnoreBatteryOptimizations?: () => string;
  hasNotificationPermission?: () => boolean;
  requestNotificationPermissionPrompt?: () => string;
  isAppInForeground?: () => boolean;
  isOnUnmeteredNetwork?: () => boolean;
  isCharging?: () => boolean;
}

declare global {
  interface Window {
    TeleDriveAndroidTransfers?: AndroidTransferBridge;
  }
}

export const ANDROID_BATTERY_OPTIMIZATION_EVENT =
  "teledrive:android-battery-optimization";
export const ANDROID_NOTIFICATION_PERMISSION_EVENT =
  "teledrive:android-notification-permission";

export interface AndroidTransferNotificationPayload {
  active: boolean;
  title: string;
  body: string;
  progress: number;
  indeterminate: boolean;
  kind: AndroidTransferKind;
  summaryTitle: string;
  summaryBody: string;
}

export interface AndroidTransferSnapshot {
  uploads: Pick<UploadItem, "name" | "status" | "progress">[];
  downloads: Pick<DownloadItem, "name" | "status" | "progress" | "speed" | "eta">[];
  backup: Pick<
    BackupProgressState,
    "active" | "status" | "phase" | "uploaded" | "total" | "currentFile" | "transfer" | "lastResult" | "error"
  >;
}

function getTransferBridge(): AndroidTransferBridge | null {
  if (typeof window === "undefined") return null;
  if (getPlatform() !== "android") return null;
  return window.TeleDriveAndroidTransfers ?? null;
}

export function isAndroidBackgroundSupported(): boolean {
  return typeof window !== "undefined" && getPlatform() === "android";
}

export function isAndroidIgnoringBatteryOptimizations(): boolean {
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.isIgnoringBatteryOptimizations !== "function") {
    return true;
  }
  try {
    return Boolean(bridge.isIgnoringBatteryOptimizations());
  } catch {
    return true;
  }
}

export function requestAndroidIgnoreBatteryOptimizations(): AndroidBatteryRequestOutcome {
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.requestIgnoreBatteryOptimizations !== "function") {
    return "unsupported";
  }
  try {
    const res = bridge.requestIgnoreBatteryOptimizations();
    if (res === "granted" || res === "settings_opened") {
      return res;
    }
    return "unsupported";
  } catch {
    return "unsupported";
  }
}

export function hasAndroidNotificationPermission(): boolean {
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.hasNotificationPermission !== "function") {
    return true;
  }
  try {
    return Boolean(bridge.hasNotificationPermission());
  } catch {
    return true;
  }
}

export function hasAndroidTransferBridge(): boolean {
  return getTransferBridge() !== null;
}

/**
 * Returns true when the device is on an unmetered network (typically Wi-Fi)
 * or when platform inspection is unavailable (desktop/web fallback).
 */
export function isDeviceOnUnmeteredNetwork(): boolean {
  const bridge = getTransferBridge();
  if (bridge && typeof bridge.isOnUnmeteredNetwork === "function") {
    try {
      return Boolean(bridge.isOnUnmeteredNetwork());
    } catch {
      return true;
    }
  }
  return true;
}

/**
 * Returns true when the device is plugged in / charging, or when battery
 * status cannot be queried on the current runtime.
 */
export async function isDeviceCharging(): Promise<boolean> {
  const bridge = getTransferBridge();
  if (bridge && typeof bridge.isCharging === "function") {
    try {
      return Boolean(bridge.isCharging());
    } catch {
      return true;
    }
  }
  if (typeof navigator !== "undefined" && "getBattery" in navigator) {
    try {
      const battery = await (
        navigator as Navigator & { getBattery: () => Promise<{ charging?: boolean }> }
      ).getBattery();
      return typeof battery?.charging === "boolean" ? battery.charging : true;
    } catch {
      return true;
    }
  }
  return true;
}

export function isAndroidAppInForeground(): boolean {
  const bridge = getTransferBridge();
  if (bridge && typeof bridge.isAppInForeground === "function") {
    try {
      return Boolean(bridge.isAppInForeground());
    } catch {
      // fall through to document visibility fallback
    }
  }
  if (typeof document !== "undefined") {
    return document.visibilityState === "visible";
  }
  return true;
}

export function requestAndroidNotificationPermission(): AndroidNotificationRequestOutcome {
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.requestNotificationPermissionPrompt !== "function") {
    return "unsupported";
  }
  try {
    const res = bridge.requestNotificationPermissionPrompt();
    if (res === "granted" || res === "prompted" || res === "settings_opened") {
      return res;
    }
    return "unsupported";
  } catch {
    return "unsupported";
  }
}

export function subscribeAndroidBatteryOptimization(
  onChange: (ignoring: boolean) => void,
): () => void {
  if (typeof window === "undefined" || getPlatform() !== "android") {
    return () => {};
  }

  const refresh = () => {
    onChange(isAndroidIgnoringBatteryOptimizations());
  };

  const onBridgeEvent = (event: Event) => {
    const detail = (event as CustomEvent<{ ignoring?: boolean }>).detail;
    if (typeof detail?.ignoring === "boolean") {
      onChange(detail.ignoring);
    } else {
      refresh();
    }
  };

  const onVisibility = () => {
    if (document.visibilityState === "visible") {
      refresh();
    }
  };

  window.addEventListener(ANDROID_BATTERY_OPTIMIZATION_EVENT, onBridgeEvent);
  window.addEventListener("focus", refresh);
  document.addEventListener("visibilitychange", onVisibility);

  return () => {
    window.removeEventListener(ANDROID_BATTERY_OPTIMIZATION_EVENT, onBridgeEvent);
    window.removeEventListener("focus", refresh);
    document.removeEventListener("visibilitychange", onVisibility);
  };
}

function formatTransferSpeed(bytesPerSec?: number): string | null {
  if (!bytesPerSec || !Number.isFinite(bytesPerSec) || bytesPerSec <= 0) {
    return null;
  }
  if (bytesPerSec < 1024) return `${Math.round(bytesPerSec)} B/s`;
  if (bytesPerSec < 1024 * 1024) return `${(bytesPerSec / 1024).toFixed(0)} KB/s`;
  return `${(bytesPerSec / (1024 * 1024)).toFixed(1)} MB/s`;
}

function baseName(filePath: string): string {
  if (!filePath) return "";
  const parts = filePath.split(/[\\/]/);
  return parts[parts.length - 1] || filePath;
}

function clampProgress(value: number): number {
  if (!Number.isFinite(value)) return 0;
  return Math.max(0, Math.min(100, Math.round(value)));
}

function computeBatchProgress(
  items: Pick<UploadItem | DownloadItem, "status" | "progress">[],
): number {
  if (items.length === 0) return 0;
  const sum = items.reduce(
    (acc, item) => acc + (item.status === "done" ? 100 : item.progress),
    0,
  );
  return clampProgress(sum / items.length);
}

function buildCompletionSummary(snapshot: AndroidTransferSnapshot): {
  summaryTitle: string;
  summaryBody: string;
} {
  const uploadDone = snapshot.uploads.filter((u) => u.status === "done").length;
  const uploadError = snapshot.uploads.filter((u) => u.status === "error").length;
  const downloadDone = snapshot.downloads.filter((d) => d.status === "done").length;
  const downloadError = snapshot.downloads.filter((d) => d.status === "error").length;

  const doneTotal = uploadDone + downloadDone;
  const errorTotal = uploadError + downloadError;

  if (doneTotal > 0 || errorTotal > 0) {
    if (errorTotal === 0) {
      if (uploadDone > 0 && downloadDone === 0) {
        const lastUpload = snapshot.uploads.find((u) => u.status === "done");
        return {
          summaryTitle: uploadDone === 1 ? "Upload complete" : "Uploads complete",
          summaryBody:
            uploadDone === 1 && lastUpload
              ? lastUpload.name
              : `${uploadDone} files uploaded to TeleDrive`,
        };
      }
      if (downloadDone > 0 && uploadDone === 0) {
        const lastDownload = snapshot.downloads.find((d) => d.status === "done");
        return {
          summaryTitle:
            downloadDone === 1 ? "Download complete" : "Downloads complete",
          summaryBody:
            downloadDone === 1 && lastDownload
              ? lastDownload.name
              : `${downloadDone} files saved`,
        };
      }
      return {
        summaryTitle: "Transfers complete",
        summaryBody: `${doneTotal} transfers finished`,
      };
    }

    return {
      summaryTitle: "Transfers finished with errors",
      summaryBody: `${doneTotal} completed, ${errorTotal} failed`,
    };
  }

  if (snapshot.backup.status === "done" && snapshot.backup.lastResult) {
    const { filesUploaded, filesFailed } = snapshot.backup.lastResult;
    return {
      summaryTitle: "Device backup complete",
      summaryBody:
        filesFailed > 0
          ? `${filesUploaded} uploaded, ${filesFailed} failed`
          : `${filesUploaded} files backed up`,
    };
  }

  if (snapshot.backup.status === "failed") {
    return {
      summaryTitle: "Device backup interrupted",
      summaryBody: snapshot.backup.error || "Tap to view details",
    };
  }

  return { summaryTitle: "", summaryBody: "" };
}

/**
 * Pure notification state builder mapping TeleDrive's upload, download, and device
 * backup stores into an Android Foreground Service notification payload.
 */
export function buildAndroidTransferNotification(
  snapshot: AndroidTransferSnapshot,
): AndroidTransferNotificationPayload {
  const activeUploads = snapshot.uploads.filter(
    (u) => u.status === "pending" || u.status === "uploading",
  );
  const activeDownloads = snapshot.downloads.filter(
    (d) => d.status === "downloading" || d.status === "saving",
  );
  const backupActive = snapshot.backup.active;

  const active =
    activeUploads.length > 0 || activeDownloads.length > 0 || backupActive;

  if (!active) {
    const { summaryTitle, summaryBody } = buildCompletionSummary(snapshot);
    return {
      active: false,
      title: "",
      body: "",
      progress: 0,
      indeterminate: false,
      kind: "sync",
      summaryTitle,
      summaryBody,
    };
  }

  const activeCategories =
    Number(activeUploads.length > 0) +
    Number(activeDownloads.length > 0) +
    Number(backupActive);

  if (activeCategories > 1) {
    const combinedItems = [...snapshot.uploads, ...snapshot.downloads];
    const progress =
      combinedItems.length > 0 ? computeBatchProgress(combinedItems) : 0;
    const parts: string[] = [];
    if (activeUploads.length > 0) {
      parts.push(
        `${activeUploads.length} ${activeUploads.length === 1 ? "upload" : "uploads"}`,
      );
    }
    if (activeDownloads.length > 0) {
      parts.push(
        `${activeDownloads.length} ${activeDownloads.length === 1 ? "download" : "downloads"}`,
      );
    }
    if (backupActive) {
      parts.push("device backup");
    }
    return {
      active: true,
      title: "TeleDrive transfers active",
      body: `${parts.join(" · ")}${progress > 0 ? ` (${progress}%)` : ""}`,
      progress,
      indeterminate: progress === 0,
      kind: "sync",
      summaryTitle: "",
      summaryBody: "",
    };
  }

  if (activeUploads.length > 0) {
    const current =
      activeUploads.find((u) => u.status === "uploading") ?? activeUploads[0];
    const progress = computeBatchProgress(snapshot.uploads);
    const indeterminate =
      progress === 0 && activeUploads.every((u) => u.status === "pending");
    return {
      active: true,
      title:
        activeUploads.length === 1
          ? `Uploading ${current.name}`
          : `Uploading ${activeUploads.length} files`,
      body:
        activeUploads.length === 1
          ? indeterminate
            ? "Preparing upload…"
            : `${progress}% uploaded`
          : `${current.name} · ${progress}%`,
      progress,
      indeterminate,
      kind: "upload",
      summaryTitle: "",
      summaryBody: "",
    };
  }

  if (activeDownloads.length > 0) {
    const current = activeDownloads[0];
    const progress = computeBatchProgress(snapshot.downloads);
    const speedLabel = formatTransferSpeed(current.speed);
    const isSaving = activeDownloads.every((d) => d.status === "saving");
    const indeterminate = isSaving || progress === 0;
    const statusText = isSaving
      ? "Saving to device…"
      : `${progress}%${speedLabel ? ` · ${speedLabel}` : ""}`;
    return {
      active: true,
      title:
        activeDownloads.length === 1
          ? `Downloading ${current.name}`
          : `Downloading ${activeDownloads.length} files`,
      body:
        activeDownloads.length === 1
          ? statusText
          : `${current.name} · ${statusText}`,
      progress,
      indeterminate,
      kind: "download",
      summaryTitle: "",
      summaryBody: "",
    };
  }

  const backup = snapshot.backup;
  const transfer = backup.transfer;
  const progress =
    transfer && transfer.total > 0
      ? clampProgress((transfer.sent / transfer.total) * 100)
      : backup.total > 0
        ? clampProgress((backup.uploaded / backup.total) * 100)
        : 0;
  const fileName = baseName(backup.currentFile);
  const indeterminate = progress === 0 && backup.total === 0;
  const phaseBody = fileName
    ? `${fileName}${progress > 0 ? ` (${progress}%)` : ""}`
    : backup.phase === "scanning"
      ? "Scanning backup folders…"
      : backup.phase === "comparing"
        ? "Comparing changes…"
        : backup.phase === "saving"
          ? "Finalizing backup index…"
          : "Connecting to Telegram…";

  return {
    active: true,
    title:
      backup.total > 0
        ? `Backing up device (${backup.uploaded}/${backup.total})`
        : "Device backup running",
    body: phaseBody,
    progress,
    indeterminate,
    kind: "backup",
    summaryTitle: "",
    summaryBody: "",
  };
}

export function pushAndroidTransferState(
  payload: AndroidTransferNotificationPayload,
): boolean {
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.updateTransferState !== "function") {
    return false;
  }
  try {
    bridge.updateTransferState(
      payload.active,
      payload.title,
      payload.body,
      clampProgress(payload.progress),
      payload.indeterminate,
      payload.kind,
      payload.summaryTitle,
      payload.summaryBody,
    );
    return true;
  } catch {
    return false;
  }
}

export function sendAndroidAlertNotification(
  title: string,
  body: string,
): boolean {
  if (!title.trim()) return false;
  const bridge = getTransferBridge();
  if (!bridge || typeof bridge.sendAlertNotification !== "function") {
    return false;
  }
  try {
    return Boolean(bridge.sendAlertNotification(title, body));
  } catch {
    return false;
  }
}
