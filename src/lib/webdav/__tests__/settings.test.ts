import { describe, expect, it, vi, beforeEach } from "vitest";
import {
  getMountStatus,
  getWebdavSettings,
  isWebdavSupported,
  setWebdavSettings,
  startWebdavMount,
  stopWebdavMount,
} from "../settings";
import { invoke } from "@tauri-apps/api/core";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../../runtime/bridge", () => ({
  isTauriRuntime: () => true,
}));

vi.mock("../../platform", () => ({
  isMobilePlatform: () => false,
}));

describe("webdav settings and automount", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("checks webdav platform support", () => {
    expect(isWebdavSupported()).toBe(true);
  });

  it("gets webdav settings including mount options", async () => {
    const mockStatus = {
      enabled: true,
      running: true,
      port: 8747,
      username: "teledrive",
      password: "secretpassword",
      url: "http://127.0.0.1:8747/",
      error: null,
      mountPoint: "Z:",
      autoMount: true,
    };
    vi.mocked(invoke).mockResolvedValueOnce(mockStatus);

    const result = await getWebdavSettings();
    expect(invoke).toHaveBeenCalledWith("get_webdav_settings");
    expect(result).toEqual(mockStatus);
  });

  it("sets webdav settings with mountPoint and autoMount", async () => {
    const updatedStatus = {
      enabled: true,
      running: true,
      port: 8747,
      username: "teledrive",
      password: "secretpassword",
      url: "http://127.0.0.1:8747/",
      error: null,
      mountPoint: "Y:",
      autoMount: true,
    };
    vi.mocked(invoke).mockResolvedValueOnce(updatedStatus);

    const result = await setWebdavSettings({
      enabled: true,
      port: 8747,
      username: "teledrive",
      password: "secretpassword",
      mountPoint: "Y:",
      autoMount: true,
    });

    expect(invoke).toHaveBeenCalledWith("set_webdav_settings", {
      enabled: true,
      port: 8747,
      username: "teledrive",
      password: "secretpassword",
      mountPoint: "Y:",
      autoMount: true,
    });
    expect(result).toEqual(updatedStatus);
  });

  it("invokes startWebdavMount with target mount point", async () => {
    const mockMountStatus = {
      mounted: true,
      mountPoint: "Z:",
      error: null,
      winfspInstalled: true,
    };
    vi.mocked(invoke).mockResolvedValueOnce(mockMountStatus);

    const result = await startWebdavMount("Z:");
    expect(invoke).toHaveBeenCalledWith("start_webdav_mount", { mountPoint: "Z:" });
    expect(result).toEqual(mockMountStatus);
  });

  it("invokes stopWebdavMount", async () => {
    const mockMountStatus = {
      mounted: false,
      mountPoint: null,
      error: null,
      winfspInstalled: true,
    };
    vi.mocked(invoke).mockResolvedValueOnce(mockMountStatus);

    const result = await stopWebdavMount();
    expect(invoke).toHaveBeenCalledWith("stop_webdav_mount");
    expect(result).toEqual(mockMountStatus);
  });

  it("invokes getMountStatus and receives winfsp status", async () => {
    const mockMountStatus = {
      mounted: false,
      mountPoint: null,
      error: "WinFsp is not installed",
      winfspInstalled: false,
    };
    vi.mocked(invoke).mockResolvedValueOnce(mockMountStatus);

    const result = await getMountStatus();
    expect(invoke).toHaveBeenCalledWith("get_mount_status");
    expect(result).toEqual(mockMountStatus);
  });
});
