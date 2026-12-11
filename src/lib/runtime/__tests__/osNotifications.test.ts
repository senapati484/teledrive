import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  getNotificationPreferences,
  getOsNotificationPermission,
  isAppInBackground,
  requestOsNotificationPermission,
  sendOsNotification,
  setNotificationPreferences,
  shouldDeliverOsNotification,
} from "../osNotifications";

const h = vi.hoisted(() => ({
  platform: "desktop" as "desktop" | "android" | "ios",
  isTauri: true,
  isPermissionGranted: vi.fn(async () => true),
  requestPermission: vi.fn(async () => "granted" as const),
  sendNotification: vi.fn(),
  resolveResource: vi.fn(async (p: string) => `/app/resources/${p}`),
}));

vi.mock("@tauri-apps/api/path", () => ({
  resolveResource: h.resolveResource,
}));

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPlatform: () => h.platform,
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isTauriRuntime: () => h.isTauri,
}));

vi.mock("@tauri-apps/plugin-notification", () => ({
  isPermissionGranted: h.isPermissionGranted,
  requestPermission: h.requestPermission,
  sendNotification: h.sendNotification,
}));

function stubBrowserEnv({
  visibilityState = "hidden",
  hasFocus = false,
  userAgent = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
  androidBridge,
  webNotification,
}: {
  visibilityState?: string;
  hasFocus?: boolean;
  userAgent?: string;
  androidBridge?: Window["TeleDriveAndroidTransfers"];
  webNotification?: unknown;
} = {}) {
  vi.stubGlobal("navigator", { userAgent });
  const storage = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => storage.get(k) ?? null,
    setItem: (k: string, v: string) => {
      storage.set(k, v);
    },
    removeItem: (k: string) => {
      storage.delete(k);
    },
  });

  const winTarget = new EventTarget();
  const fakeWindow = Object.assign(winTarget, {
    TeleDriveAndroidTransfers: androidBridge,
  });
  const docTarget = new EventTarget();
  const fakeDoc = Object.assign(docTarget, {
    visibilityState,
    hasFocus: () => hasFocus,
  });
  vi.stubGlobal("window", fakeWindow);
  vi.stubGlobal("document", fakeDoc);
  if (webNotification !== undefined) {
    vi.stubGlobal("Notification", webNotification);
  }
}

describe("osNotifications", () => {
  beforeEach(() => {
    h.platform = "desktop";
    h.isTauri = true;
    h.isPermissionGranted.mockReset().mockResolvedValue(true);
    h.requestPermission.mockReset().mockResolvedValue("granted");
    h.sendNotification.mockReset();
    stubBrowserEnv();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("evaluates delivery preferences across foreground, background, and forced test alerts", () => {
    expect(
      shouldDeliverOsNotification(
        { enabled: false, backgroundOnly: false },
        { isBackgrounded: true },
      ),
    ).toBe(false);
    expect(
      shouldDeliverOsNotification(
        { enabled: false, backgroundOnly: true },
        { force: true },
      ),
    ).toBe(true);
    expect(
      shouldDeliverOsNotification(
        { enabled: true, backgroundOnly: true },
        { isBackgrounded: false },
      ),
    ).toBe(false);
    expect(
      shouldDeliverOsNotification(
        { enabled: true, backgroundOnly: true },
        { isBackgrounded: true },
      ),
    ).toBe(true);
    expect(
      shouldDeliverOsNotification(
        { enabled: true, backgroundOnly: false },
        { isBackgrounded: false },
      ),
    ).toBe(true);
  });

  it("persists notification preferences in localStorage", () => {
    expect(getNotificationPreferences()).toEqual({
      enabled: true,
      backgroundOnly: true,
    });
    const updated = setNotificationPreferences({ backgroundOnly: false });
    expect(updated).toEqual({ enabled: true, backgroundOnly: false });
    expect(getNotificationPreferences()).toEqual({
      enabled: true,
      backgroundOnly: false,
    });
  });

  it("uses @tauri-apps/plugin-notification on Windows, macOS, Linux, and iOS", async () => {
    const targets = [
      {
        platform: "desktop" as const,
        userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
        expectedIcon: undefined,
      },
      {
        platform: "desktop" as const,
        userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
        expectedIcon: undefined,
      },
      {
        platform: "desktop" as const,
        userAgent: "Mozilla/5.0 (X11; Linux x86_64)",
        expectedIcon: "/app/resources/icons/notification-logo.png",
      },
      {
        platform: "ios" as const,
        userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
        expectedIcon: undefined,
      },
    ];

    for (const target of targets) {
      h.platform = target.platform;
      h.sendNotification.mockClear();
      stubBrowserEnv({ userAgent: target.userAgent });

      expect(await getOsNotificationPermission()).toBe("granted");
      const sent = await sendOsNotification({
        title: "Upload complete",
        body: "report.pdf",
      });
      expect(sent).toBe(true);
      expect(h.sendNotification).toHaveBeenCalledWith(
        target.expectedIcon
          ? {
              title: "Upload complete",
              body: "report.pdf",
              icon: target.expectedIcon,
            }
          : {
              title: "Upload complete",
              body: "report.pdf",
            },
      );
    }
  });

  it("uses Android custom notification icons on @tauri-apps/plugin-notification fallback", async () => {
    h.platform = "android";
    stubBrowserEnv({ androidBridge: undefined });

    const sent = await sendOsNotification({
      title: "Backup complete",
      body: "4 files backed up",
    });
    expect(sent).toBe(true);
    expect(h.sendNotification).toHaveBeenCalledWith({
      title: "Backup complete",
      body: "4 files backed up",
      channelId: "teledrive_alerts",
      icon: "ic_stat_teledrive",
      largeIcon: "ic_notification_logo",
    });
  });

  it("uses TeleDriveAndroidTransfers native alert channel on Android", async () => {
    h.platform = "android";
    const sendAlertNotification = vi.fn(() => true);
    stubBrowserEnv({
      androidBridge: {
        hasNotificationPermission: () => true,
        requestNotificationPermissionPrompt: () => "granted",
        sendAlertNotification,
      },
    });

    expect(await getOsNotificationPermission()).toBe("granted");
    expect(await requestOsNotificationPermission()).toBe("granted");
    const sent = await sendOsNotification({
      title: "Download complete",
      body: "archive.zip",
    });
    expect(sent).toBe(true);
    expect(sendAlertNotification).toHaveBeenCalledWith(
      "Download complete",
      "archive.zip",
    );
    expect(h.sendNotification).not.toHaveBeenCalled();
  });

  it("detects Android background state from native Activity lifecycle even when WebView visibility stays visible", async () => {
    h.platform = "android";
    stubBrowserEnv({
      visibilityState: "visible",
      hasFocus: true,
      androidBridge: {
        isAppInForeground: () => false,
        hasNotificationPermission: () => false,
        requestNotificationPermissionPrompt: () => "settings_opened",
        sendAlertNotification: () => false,
      },
    });

    expect(isAppInBackground()).toBe(true);
    expect(await requestOsNotificationPermission()).toBe("prompt");
    expect(
      await sendOsNotification({ title: "Upload complete", body: "video.mp4", force: true }),
    ).toBe(false);
    expect(h.sendNotification).not.toHaveBeenCalled();
  });

  it("falls back to Web Notification API when running outside Tauri", async () => {
    h.platform = "desktop";
    h.isTauri = false;
    const MockNotification = vi.fn() as unknown as {
      new (title: string, opts?: NotificationOptions): Notification;
      permission: NotificationPermission;
      requestPermission: () => Promise<NotificationPermission>;
    };
    MockNotification.permission = "granted";
    MockNotification.requestPermission = vi.fn(
      async () => "granted" as NotificationPermission,
    );
    stubBrowserEnv({ webNotification: MockNotification });

    const sent = await sendOsNotification({
      title: "Backup complete",
      body: "12 files backed up",
    });
    expect(sent).toBe(true);
    expect(MockNotification).toHaveBeenCalledWith("Backup complete", {
      body: "12 files backed up",
      icon: "/teledrive.png",
    });
  });
});
