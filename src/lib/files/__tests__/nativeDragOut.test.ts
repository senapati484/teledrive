import { beforeEach, describe, expect, it, vi } from "vitest";
import type { TeleFile } from "@/lib/types";

const { invokeMock, getPlatformMock, isTauriMock, isCachedOfflineMock, getOfflinePathMock, streamMock } =
  vi.hoisted(() => ({
    invokeMock: vi.fn(),
    getPlatformMock: vi.fn(() => "desktop"),
    isTauriMock: vi.fn(() => true),
    isCachedOfflineMock: vi.fn(async () => false),
    getOfflinePathMock: vi.fn(async () => "/cache/offline_files/offline_f1"),
    streamMock: vi.fn(async () => {}),
  }));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
}));

vi.mock("@tauri-apps/api/path", () => ({
  appLocalDataDir: async () => "/cache",
  join: async (...parts: string[]) => parts.join("/"),
}));

vi.mock("@/lib/platform", () => ({
  getPlatform: getPlatformMock,
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isTauriRuntime: isTauriMock,
}));

vi.mock("@/lib/storage/offlineStorage", () => ({
  isCachedOffline: isCachedOfflineMock,
  getOfflineFilePath: getOfflinePathMock,
}));

vi.mock("@/lib/telegram/downloader", () => ({
  streamFileToLocalPath: streamMock,
}));

vi.mock("sonner", () => ({
  toast: {
    loading: vi.fn(() => "tid"),
    success: vi.fn(),
    error: vi.fn(),
  },
}));

import {
  isNativeDragOutSupported,
  sanitizeDragOutFilename,
  triggerNativeDragOut,
} from "../nativeDragOut";

function makeFile(overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id: overrides.id ?? "f1",
    name: overrides.name ?? "report.pdf",
    size: overrides.size ?? 1024,
    mime: overrides.mime ?? "application/pdf",
    folderPath: overrides.folderPath ?? "/",
    messageId: overrides.messageId ?? 10,
    channelId: "-100123",
    uploadedAt: 1_700_000_000_000,
  };
}

beforeEach(() => {
  invokeMock.mockReset();
  getPlatformMock.mockReturnValue("desktop");
  isTauriMock.mockReturnValue(true);
  isCachedOfflineMock.mockResolvedValue(false);
  streamMock.mockResolvedValue(undefined);
});

describe("nativeDragOut (#1b)", () => {
  it("reports support only on desktop Tauri platforms", () => {
    expect(isNativeDragOutSupported()).toBe(true);
    getPlatformMock.mockReturnValue("android");
    expect(isNativeDragOutSupported()).toBe(false);
    getPlatformMock.mockReturnValue("ios");
    expect(isNativeDragOutSupported()).toBe(false);
    getPlatformMock.mockReturnValue("desktop");
    isTauriMock.mockReturnValue(false);
    expect(isNativeDragOutSupported()).toBe(false);
  });

  it("sanitizes invalid filename characters cleanly", () => {
    expect(sanitizeDragOutFilename("a/b\\c:d?.pdf")).toBe("a_b_c_d_.pdf");
    expect(sanitizeDragOutFilename("   ")).toBe("file");
  });

  it("starts native OS drag immediately when file is already in preview cache", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "check_preview_cache") return "/cache/preview_cache/f1_report.pdf";
      if (cmd === "stage_file_for_drag") return "/cache/preview_cache/drag_out/f1/report.pdf";
      if (cmd === "start_native_file_drag") return "started";
      return null;
    });

    const outcome = await triggerNativeDragOut([makeFile()]);
    expect(outcome).toBe("started");
    expect(invokeMock).toHaveBeenCalledWith("start_native_file_drag", {
      paths: ["/cache/preview_cache/drag_out/f1/report.pdf"],
    });
    expect(streamMock).not.toHaveBeenCalled();
  });

  it("uses offline cache copy when preview cache misses", async () => {
    isCachedOfflineMock.mockResolvedValueOnce(true);
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "check_preview_cache") return null;
      if (cmd === "stage_file_for_drag") return "/cache/preview_cache/drag_out/f1/report.pdf";
      if (cmd === "start_native_file_drag") return "started";
      return null;
    });

    const outcome = await triggerNativeDragOut([makeFile()]);
    expect(outcome).toBe("started");
    expect(invokeMock).toHaveBeenCalledWith("stage_file_for_drag", {
      sourcePath: "/cache/offline_files/offline_f1",
      fileName: "report.pdf",
      fileId: "f1",
    });
  });

  it("downloads uncached files into preview cache instead of blocking drag start", async () => {
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "check_preview_cache") return null;
      if (cmd === "stage_file_for_drag") return "/cache/preview_cache/drag_out/f1/report.pdf";
      return null;
    });

    const outcome = await triggerNativeDragOut([makeFile()]);
    expect(outcome).toBe("preparing");
    expect(invokeMock).not.toHaveBeenCalledWith("start_native_file_drag", expect.anything());
  });

  it("skips directories cleanly and returns empty", async () => {
    const outcome = await triggerNativeDragOut([
      makeFile({ mime: "inode/directory", name: "Docs" }),
    ]);
    expect(outcome).toBe("empty");
    expect(invokeMock).not.toHaveBeenCalled();
  });
});
