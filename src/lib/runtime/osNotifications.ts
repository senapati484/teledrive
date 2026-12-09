import { logger } from "@/lib/logger";
import { getPlatform } from "@/lib/platform";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import {
  ANDROID_NOTIFICATION_PERMISSION_EVENT,
  hasAndroidNotificationPermission,
  requestAndroidNotificationPermission,
  sendAndroidAlertNotification,
} from "@/lib/runtime/androidBackground";

export type OsNotificationPermission =
  | "granted"
  | "denied"
  | "prompt"
  | "unsupported";

export interface NotificationPreferences {
  enabled: boolean;
  backgroundOnly: boolean;
}

const STORAGE_KEY = "teledrive_os_notifications_v1";
export const NOTIFICATION_PREFERENCES_EVENT = "teledrive:notification-preferences";

const DEFAULT_PREFERENCES: NotificationPreferences = {
  enabled: true,
  backgroundOnly: true,
};

export function getNotificationPreferences(): NotificationPreferences {
  if (typeof window === "undefined" || typeof localStorage === "undefined") {
    return { ...DEFAULT_PREFERENCES };
  }
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return { ...DEFAULT_PREFERENCES };
    const parsed = JSON.parse(raw) as Partial<NotificationPreferences>;
    return {
      enabled:
        typeof parsed.enabled === "boolean"
          ? parsed.enabled
          : DEFAULT_PREFERENCES.enabled,
      backgroundOnly:
        typeof parsed.backgroundOnly === "boolean"
          ? parsed.backgroundOnly
          : DEFAULT_PREFERENCES.backgroundOnly,
    };
  } catch {
    return { ...DEFAULT_PREFERENCES };
  }
}

export function setNotificationPreferences(
  patch: Partial<NotificationPreferences>,
): NotificationPreferences {
  const next = {
    ...getNotificationPreferences(),
    ...patch,
  };
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(next));
    }
  } catch {
    // ignore storage quota errors
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(
      new CustomEvent(NOTIFICATION_PREFERENCES_EVENT, { detail: next }),
    );
  }
  return next;
}

export function subscribeNotificationPreferences(
  onChange: (prefs: NotificationPreferences) => void,
): () => void {
  if (typeof window === "undefined") {
    return () => {};
  }
  const onUpdate = () => {
    onChange(getNotificationPreferences());
  };
  window.addEventListener(NOTIFICATION_PREFERENCES_EVENT, onUpdate);
  window.addEventListener("storage", onUpdate);
  return () => {
    window.removeEventListener(NOTIFICATION_PREFERENCES_EVENT, onUpdate);
    window.removeEventListener("storage", onUpdate);
  };
}

export function isAppInBackground(): boolean {
  if (typeof document === "undefined") return false;
  if (document.visibilityState !== "visible") return true;
  if (
    getPlatform() !== "android" &&
    getPlatform() !== "ios" &&
    typeof document.hasFocus === "function"
  ) {
    return !document.hasFocus();
  }
  return false;
}

export function shouldDeliverOsNotification(
  prefs: NotificationPreferences,
  options?: { force?: boolean; isBackgrounded?: boolean },
): boolean {
  if (options?.force) return true;
  if (!prefs.enabled) return false;
  if (!prefs.backgroundOnly) return true;
  return options?.isBackgrounded ?? isAppInBackground();
}

export async function getOsNotificationPermission(): Promise<OsNotificationPermission> {
  if (typeof window === "undefined") return "unsupported";

  if (getPlatform() === "android") {
    if (hasAndroidNotificationPermission()) {
      return "granted";
    }
    return "prompt";
  }

  if (isTauriRuntime()) {
    try {
      const mod = await import("@tauri-apps/plugin-notification");
      const granted = await mod.isPermissionGranted();
      return granted ? "granted" : "prompt";
    } catch (err) {
      logger.debug("[osNotifications] Failed to query Tauri permission:", err);
      return "unsupported";
    }
  }

  if (typeof Notification === "undefined") {
    return "unsupported";
  }
  if (Notification.permission === "granted") return "granted";
  if (Notification.permission === "denied") return "denied";
  return "prompt";
}

export async function requestOsNotificationPermission(): Promise<OsNotificationPermission> {
  if (typeof window === "undefined") return "unsupported";

  if (getPlatform() === "android") {
    const outcome = requestAndroidNotificationPermission();
    if (outcome === "granted") return "granted";
    if (outcome === "prompted") {
      return hasAndroidNotificationPermission() ? "granted" : "prompt";
    }
    // Fall through to Tauri plugin if custom bridge isn't attached
  }

  if (isTauriRuntime()) {
    try {
      const mod = await import("@tauri-apps/plugin-notification");
      if (await mod.isPermissionGranted()) {
        return "granted";
      }
      const permission = await mod.requestPermission();
      return permission === "granted"
        ? "granted"
        : permission === "denied"
          ? "denied"
          : "prompt";
    } catch (err) {
      logger.debug("[osNotifications] Tauri requestPermission failed:", err);
      return "unsupported";
    }
  }

  if (typeof Notification === "undefined") {
    return "unsupported";
  }
  if (Notification.permission === "granted") return "granted";
  try {
    const res = await Notification.requestPermission();
    return res === "granted" ? "granted" : res === "denied" ? "denied" : "prompt";
  } catch {
    return "unsupported";
  }
}

export interface SendOsNotificationInput {
  title: string;
  body?: string;
  force?: boolean;
  isBackgrounded?: boolean;
}

/**
 * Dispatches an OS-level notification across Windows, macOS, Linux, Android, iOS, and Web.
 */
export async function sendOsNotification(
  input: SendOsNotificationInput,
): Promise<boolean> {
  const title = input.title.trim();
  const body = (input.body ?? "").trim();
  if (!title) return false;

  const prefs = getNotificationPreferences();
  if (
    !shouldDeliverOsNotification(prefs, {
      force: input.force,
      isBackgrounded: input.isBackgrounded,
    })
  ) {
    return false;
  }

  if (getPlatform() === "android") {
    if (sendAndroidAlertNotification(title, body)) {
      return true;
    }
  }

  if (isTauriRuntime()) {
    try {
      const mod = await import("@tauri-apps/plugin-notification");
      let granted = await mod.isPermissionGranted();
      if (!granted) {
        const res = await mod.requestPermission();
        granted = res === "granted";
      }
      if (!granted) return false;
      mod.sendNotification({
        title,
        ...(body ? { body } : {}),
        ...(getPlatform() === "android"
          ? { channelId: "teledrive_alerts" }
          : {}),
      });
      return true;
    } catch (err) {
      logger.debug("[osNotifications] Failed to send Tauri notification:", err);
      return false;
    }
  }

  if (typeof Notification === "undefined") {
    return false;
  }
  try {
    let permission = Notification.permission;
    if (permission === "default") {
      permission = await Notification.requestPermission();
    }
    if (permission !== "granted") return false;
    new Notification(title, {
      ...(body ? { body } : {}),
      icon: "/teledrive.png",
    });
    return true;
  } catch (err) {
    logger.debug("[osNotifications] Web Notification failed:", err);
    return false;
  }
}

export function subscribeOsNotificationPermissionChanges(
  onChange: () => void,
): () => void {
  if (typeof window === "undefined") return () => {};
  const onFocus = () => onChange();
  const onVisibility = () => {
    if (document.visibilityState === "visible") onChange();
  };
  window.addEventListener(ANDROID_NOTIFICATION_PERMISSION_EVENT, onChange);
  window.addEventListener("focus", onFocus);
  document.addEventListener("visibilitychange", onVisibility);
  return () => {
    window.removeEventListener(ANDROID_NOTIFICATION_PERMISSION_EVENT, onChange);
    window.removeEventListener("focus", onFocus);
    document.removeEventListener("visibilitychange", onVisibility);
  };
}
