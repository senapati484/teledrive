import { getPlatform } from "@/lib/platform";

export type AndroidStorageRequestOutcome =
  | "granted"
  | "settings_opened"
  | "prompted"
  | "unsupported";

interface AndroidStorageBridge {
  hasBackupStoragePermission?: () => boolean;
  requestBackupStoragePermission?: () => string;
}

declare global {
  interface Window {
    TeleDriveAndroidStorage?: AndroidStorageBridge;
  }
}

export const ANDROID_STORAGE_PERMISSION_EVENT = "teledrive:android-storage-permission";

function getBridge(): AndroidStorageBridge | null {
  if (typeof window === "undefined") return null;
  if (getPlatform() !== "android") return null;
  return window.TeleDriveAndroidStorage ?? null;
}

/**
 * Checks whether Android has granted shared storage / All-Files access for device backup.
 * Returns `true` on non-Android platforms or when running outside the native Android bridge.
 */
export function hasAndroidBackupStoragePermission(): boolean {
  const bridge = getBridge();
  if (!bridge || typeof bridge.hasBackupStoragePermission !== "function") {
    return true;
  }
  try {
    return Boolean(bridge.hasBackupStoragePermission());
  } catch {
    return true;
  }
}

/**
 * Prompts the user to grant Android backup storage access (OS All-Files settings on
 * Android 11+, or runtime READ_EXTERNAL_STORAGE prompt on Android 10 and below).
 */
export function requestAndroidBackupStoragePermission(): AndroidStorageRequestOutcome {
  const bridge = getBridge();
  if (!bridge || typeof bridge.requestBackupStoragePermission !== "function") {
    return "unsupported";
  }
  try {
    const res = bridge.requestBackupStoragePermission();
    if (res === "granted" || res === "settings_opened" || res === "prompted") {
      return res;
    }
    return "unsupported";
  } catch {
    return "unsupported";
  }
}

/**
 * Subscribes to native Android storage permission changes (fired on resume or prompt completion).
 */
export function subscribeAndroidStoragePermission(
  onChange: (granted: boolean) => void,
): () => void {
  if (typeof window === "undefined" || getPlatform() !== "android") {
    return () => {};
  }

  const refresh = () => {
    onChange(hasAndroidBackupStoragePermission());
  };

  const onBridgeEvent = (event: Event) => {
    const detail = (event as CustomEvent<{ granted?: boolean }>).detail;
    if (typeof detail?.granted === "boolean") {
      onChange(detail.granted);
    } else {
      refresh();
    }
  };

  const onVisibility = () => {
    if (document.visibilityState === "visible") {
      refresh();
    }
  };

  window.addEventListener(ANDROID_STORAGE_PERMISSION_EVENT, onBridgeEvent);
  window.addEventListener("focus", refresh);
  document.addEventListener("visibilitychange", onVisibility);

  return () => {
    window.removeEventListener(ANDROID_STORAGE_PERMISSION_EVENT, onBridgeEvent);
    window.removeEventListener("focus", refresh);
    document.removeEventListener("visibilitychange", onVisibility);
  };
}
