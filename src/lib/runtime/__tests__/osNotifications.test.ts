import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  getNotificationPreferences,
  getOsNotificationPermission,
  requestOsNotificationPermission,
  sendOsNotification,
  setNotificationPreferences,
  shouldDeliverOsNotification,
} from "../osNotifications";

const h = vi.hoisted(() => ({
  platform: "macos" as "macos" | "windows" | "linux" | "android" | "ios" | "web",
  isTauri: true,
  isPermissionGranted: vi.fn(async () => true),
  requestPermission: vi.fn(async () => "granted" as const),
  sendNotification: vi.fn(),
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
  androidBridge,
  webNotification,
}: {
  visibilityState?: string;
  hasFocus?: boolean;
  androidBridge?: Window["TeleDriveAndroidTransfers"];
  webNotification?: unknown;
} = {}) {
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
    h.platform = "macos";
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
    for (const os of ["windows", "macos", "linux", "ios"] as const) {
      h.platform = os;
      h.sendNotification.mockClear();

      expect(await getOsNotificationPermission()).toBe("granted");
      const sent = await sendOsNotification({
        title: "Upload complete",
        body: "report.pdf",
      });
      expect(sent).toBe(true);
      expect(h.sendNotification).toHaveBeenCalledWith({
        title: "Upload complete",
        body: "report.pdf",
      });
    }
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

  it("falls back to Web Notification API when running outside Tauri", async () => {
    h.platform = "web";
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
