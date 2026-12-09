import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ANDROID_BATTERY_OPTIMIZATION_EVENT,
  buildAndroidTransferNotification,
  hasAndroidNotificationPermission,
  isAndroidBackgroundSupported,
  isAndroidIgnoringBatteryOptimizations,
  pushAndroidTransferState,
  requestAndroidIgnoreBatteryOptimizations,
  requestAndroidNotificationPermission,
  subscribeAndroidBatteryOptimization,
} from "../androidBackground";

const h = vi.hoisted(() => ({ platform: "android" as "android" | "ios" | "desktop" }));

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPlatform: () => h.platform,
}));

function stubBrowserGlobals(bridge?: Window["TeleDriveAndroidTransfers"]) {
  const winTarget = new EventTarget();
  const docTarget = new EventTarget();
  const fakeWindow = Object.assign(winTarget, {
    TeleDriveAndroidTransfers: bridge,
  });
  const fakeDocument = Object.assign(docTarget, {
    visibilityState: "visible",
  });
  vi.stubGlobal("window", fakeWindow);
  vi.stubGlobal("document", fakeDocument);
  return fakeWindow;
}

const idleBackup = {
  active: false,
  status: "idle" as const,
  phase: null,
  uploaded: 0,
  total: 0,
  currentFile: "",
  transfer: null,
  lastResult: null,
  error: null,
};

describe("androidBackground", () => {
  beforeEach(() => {
    h.platform = "android";
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("reports safe defaults when running on non-Android platforms", () => {
    h.platform = "desktop";
    stubBrowserGlobals();
    expect(isAndroidBackgroundSupported()).toBe(false);
    expect(isAndroidIgnoringBatteryOptimizations()).toBe(true);
    expect(hasAndroidNotificationPermission()).toBe(true);
    expect(requestAndroidIgnoreBatteryOptimizations()).toBe("unsupported");
    expect(requestAndroidNotificationPermission()).toBe("unsupported");
    expect(
      pushAndroidTransferState({
        active: true,
        title: "Test",
        body: "Body",
        progress: 50,
        indeterminate: false,
        kind: "upload",
        summaryTitle: "",
        summaryBody: "",
      }),
    ).toBe(false);
  });

  it("reads battery optimization & notification permissions from TeleDriveAndroidTransfers bridge", () => {
    const updateTransferState = vi.fn();
    const win = stubBrowserGlobals({
      isIgnoringBatteryOptimizations: () => false,
      requestIgnoreBatteryOptimizations: () => "settings_opened",
      hasNotificationPermission: () => false,
      requestNotificationPermissionPrompt: () => "prompted",
      updateTransferState,
    });

    expect(isAndroidBackgroundSupported()).toBe(true);
    expect(isAndroidIgnoringBatteryOptimizations()).toBe(false);
    expect(requestAndroidIgnoreBatteryOptimizations()).toBe("settings_opened");
    expect(hasAndroidNotificationPermission()).toBe(false);
    expect(requestAndroidNotificationPermission()).toBe("prompted");

    const ok = pushAndroidTransferState({
      active: true,
      title: "Uploading 2 files",
      body: "photo.jpg · 42%",
      progress: 42,
      indeterminate: false,
      kind: "upload",
      summaryTitle: "",
      summaryBody: "",
    });
    expect(ok).toBe(true);
    expect(updateTransferState).toHaveBeenCalledWith(
      true,
      "Uploading 2 files",
      "photo.jpg · 42%",
      42,
      false,
      "upload",
      "",
      "",
    );

    const listener = vi.fn();
    const unsubscribe = subscribeAndroidBatteryOptimization(listener);
    win.dispatchEvent(
      new CustomEvent(ANDROID_BATTERY_OPTIMIZATION_EVENT, { detail: { ignoring: true } }),
    );
    expect(listener).toHaveBeenLastCalledWith(true);
    unsubscribe();
  });

  it("builds upload, download, combined, backup, and completion notification payloads", () => {
    const uploadPayload = buildAndroidTransferNotification({
      uploads: [
        { name: "video.mp4", status: "uploading", progress: 64 },
        { name: "doc.pdf", status: "pending", progress: 0 },
      ],
      downloads: [],
      backup: idleBackup,
    });
    expect(uploadPayload).toMatchObject({
      active: true,
      kind: "upload",
      title: "Uploading 2 files",
      progress: 32,
      indeterminate: false,
    });

    const downloadPayload = buildAndroidTransferNotification({
      uploads: [],
      downloads: [
        {
          name: "archive.zip",
          status: "downloading",
          progress: 50,
          speed: 3 * 1024 * 1024,
        },
      ],
      backup: idleBackup,
    });
    expect(downloadPayload).toMatchObject({
      active: true,
      kind: "download",
      title: "Downloading archive.zip",
      progress: 50,
      indeterminate: false,
    });
    expect(downloadPayload.body).toContain("3.0 MB/s");

    const combinedPayload = buildAndroidTransferNotification({
      uploads: [{ name: "a.jpg", status: "uploading", progress: 40 }],
      downloads: [{ name: "b.zip", status: "downloading", progress: 60 }],
      backup: idleBackup,
    });
    expect(combinedPayload).toMatchObject({
      active: true,
      kind: "sync",
      title: "TeleDrive transfers active",
      progress: 50,
    });

    const backupPayload = buildAndroidTransferNotification({
      uploads: [],
      downloads: [],
      backup: {
        ...idleBackup,
        active: true,
        status: "uploading",
        uploaded: 4,
        total: 10,
        currentFile: "/storage/emulated/0/DCIM/Camera/IMG_001.jpg",
        transfer: { sent: 50, total: 100 },
      },
    });
    expect(backupPayload).toMatchObject({
      active: true,
      kind: "backup",
      title: "Backing up device (4/10)",
      progress: 50,
      indeterminate: false,
    });
    expect(backupPayload.body).toContain("IMG_001.jpg");

    const finishedPayload = buildAndroidTransferNotification({
      uploads: [{ name: "video.mp4", status: "done", progress: 100 }],
      downloads: [],
      backup: idleBackup,
    });
    expect(finishedPayload).toMatchObject({
      active: false,
      summaryTitle: "Upload complete",
      summaryBody: "video.mp4",
    });
  });
});
