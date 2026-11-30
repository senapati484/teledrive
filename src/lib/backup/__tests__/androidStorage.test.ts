import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ANDROID_STORAGE_PERMISSION_EVENT,
  hasAndroidBackupStoragePermission,
  requestAndroidBackupStoragePermission,
  subscribeAndroidStoragePermission,
} from "../androidStorage";

const h = vi.hoisted(() => ({ platform: "android" as "android" | "ios" | "desktop" }));

vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  getPlatform: () => h.platform,
}));

function stubBrowserGlobals(bridge?: Window["TeleDriveAndroidStorage"]) {
  const winTarget = new EventTarget();
  const docTarget = new EventTarget();
  const fakeWindow = Object.assign(winTarget, {
    TeleDriveAndroidStorage: bridge,
  });
  const fakeDocument = Object.assign(docTarget, {
    visibilityState: "visible",
  });
  vi.stubGlobal("window", fakeWindow);
  vi.stubGlobal("document", fakeDocument);
  return fakeWindow;
}

describe("androidStorage", () => {
  beforeEach(() => {
    h.platform = "android";
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("reports true on non-Android platforms even without a bridge", () => {
    h.platform = "desktop";
    stubBrowserGlobals();
    expect(hasAndroidBackupStoragePermission()).toBe(true);
    expect(requestAndroidBackupStoragePermission()).toBe("unsupported");
  });

  it("reads permission state from TeleDriveAndroidStorage bridge on Android", () => {
    const win = stubBrowserGlobals({
      hasBackupStoragePermission: () => false,
      requestBackupStoragePermission: () => "settings_opened",
    });

    expect(hasAndroidBackupStoragePermission()).toBe(false);
    expect(requestAndroidBackupStoragePermission()).toBe("settings_opened");

    win.TeleDriveAndroidStorage = {
      hasBackupStoragePermission: () => true,
      requestBackupStoragePermission: () => "granted",
    };

    expect(hasAndroidBackupStoragePermission()).toBe(true);
    expect(requestAndroidBackupStoragePermission()).toBe("granted");
  });

  it("notifies subscribers on native permission event and window focus", () => {
    let granted = false;
    const win = stubBrowserGlobals({
      hasBackupStoragePermission: () => granted,
    });

    const listener = vi.fn();
    const unsubscribe = subscribeAndroidStoragePermission(listener);

    win.dispatchEvent(
      new CustomEvent(ANDROID_STORAGE_PERMISSION_EVENT, { detail: { granted: true } }),
    );
    expect(listener).toHaveBeenLastCalledWith(true);

    granted = false;
    win.dispatchEvent(new Event("focus"));
    expect(listener).toHaveBeenLastCalledWith(false);

    unsubscribe();
  });
});
