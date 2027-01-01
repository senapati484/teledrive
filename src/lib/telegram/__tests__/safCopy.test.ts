import { beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  invoke: vi.fn(),
  remove: vi.fn(async (..._args: unknown[]) => {}),
  saveDialog: vi.fn(),
  downloadFileNative: vi.fn(),
  listenNativeDownloadProgress: vi.fn(async (..._args: unknown[]) => () => {}),
  cancelNativeDownload: vi.fn(async (..._args: unknown[]) => {}),
  getChannelEntity: vi.fn(),
  getActiveNativeCredentials: vi.fn(),
  writeDownloadChunk: vi.fn(async (..._args: unknown[]) => {}),
  finalizeDownloadFile: vi.fn(async (..._args: unknown[]) => {}),
  discardDownloadFile: vi.fn(async (..._args: unknown[]) => {}),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => h.invoke(...args),
}));

vi.mock("@tauri-apps/plugin-fs", () => ({
  remove: (...args: unknown[]) => h.remove(...args),
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: (...args: unknown[]) => h.saveDialog(...args),
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isWebRuntime: () => false,
  isTauriRuntime: () => true,
  acquireWakeLock: async () => {},
  releaseWakeLock: async () => {},
  tauriSaveDialog: (...args: unknown[]) => h.saveDialog(...args),
}));

vi.mock("@/lib/storage/downloadStreamWriter", () => ({
  writeDownloadChunk: (...args: unknown[]) => h.writeDownloadChunk(...args),
  finalizeDownloadFile: (...args: unknown[]) => h.finalizeDownloadFile(...args),
  discardDownloadFile: (...args: unknown[]) => h.discardDownloadFile(...args),
}));

vi.mock("@/lib/telegram/nativeBackend", () => ({
  getMtprotoBackendMode: () => "rust",
  isNativeMtprotoAvailable: async () => true,
  getCachedNativeChannelRef: () => ({ channelId: "1001", accessHash: "2002" }),
  downloadFileNative: (...args: unknown[]) => h.downloadFileNative(...args),
  listenNativeDownloadProgress: (...args: unknown[]) => h.listenNativeDownloadProgress(...args),
  cancelNativeDownload: (...args: unknown[]) => h.cancelNativeDownload(...args),
}));

vi.mock("@/lib/telegram/sessionState", () => ({
  getActiveNativeCredentials: () => h.getActiveNativeCredentials(),
}));

vi.mock("@/lib/telegram/channelManager", () => ({
  getChannelEntity: (...args: unknown[]) => h.getChannelEntity(...args),
}));

vi.mock("sonner", () => ({
  toast: { success: vi.fn(), info: vi.fn(), error: vi.fn() },
}));

import {
  copyLocalFileToContentUri,
  downloadFileFromTelegram,
} from "../downloader";
import { useTransferStore } from "@/stores/transferStore";

describe("SAF copy & Pure-Rust content:// download staging", () => {
  beforeEach(() => {
    h.invoke.mockReset();
    h.remove.mockReset().mockResolvedValue(undefined);
    h.saveDialog.mockReset();
    h.downloadFileNative.mockReset();
    h.listenNativeDownloadProgress.mockReset().mockResolvedValue(() => {});
    h.cancelNativeDownload.mockReset().mockResolvedValue(undefined);
    h.getChannelEntity.mockReset();
    h.getActiveNativeCredentials.mockReset();
    h.writeDownloadChunk.mockReset().mockResolvedValue(undefined);
    h.finalizeDownloadFile.mockReset().mockResolvedValue(undefined);
    h.discardDownloadFile.mockReset().mockResolvedValue(undefined);
    useTransferStore.setState({ downloads: [] });
  });

  it.each([0, 1, 524287, 524288, 524289])(
    "clamps read_file_chunk length strictly within EOF for %i-byte files",
    async (totalBytes) => {
      const requestedRanges: Array<{ offset: number; length: number }> = [];
      h.invoke.mockImplementation(async (cmd: string, args: any) => {
        expect(cmd).toBe("read_file_chunk");
        expect(args.offset + args.length).toBeLessThanOrEqual(totalBytes);
        requestedRanges.push({ offset: args.offset, length: args.length });
        return new Uint8Array(args.length).buffer;
      });

      const progress: Array<[number, number]> = [];
      const copied = await copyLocalFileToContentUri(
        "/tmp/stage.bin",
        "content://tree/doc/out.bin",
        totalBytes,
        undefined,
        (c, t) => progress.push([c, t])
      );

      expect(copied).toBe(totalBytes);
      if (totalBytes === 0) {
        expect(requestedRanges).toHaveLength(0);
      } else {
        expect(requestedRanges.reduce((s, r) => s + r.length, 0)).toBe(totalBytes);
        expect(h.writeDownloadChunk).toHaveBeenCalledTimes(requestedRanges.length);
      }
      expect(h.finalizeDownloadFile).toHaveBeenCalledWith("content://tree/doc/out.bin");
      expect(h.remove).toHaveBeenCalledWith("/tmp/stage.bin");
      expect(progress[progress.length - 1]).toEqual([totalBytes, totalBytes]);
    }
  );

  it("stages Pure-Rust downloads into preview cache before copying to content://", async () => {
    const stagePath = "/cache/dl_stage_test.bin";
    const contentUri = "content://com.android.externalstorage/doc/photo.jpg";
    h.getActiveNativeCredentials.mockReturnValue({
      apiId: 123,
      sessionString: "1AAA",
      proxySettings: { enabled: false, proxyType: "direct", host: "", port: 443, secret: "", username: "", password: "" },
    });
    h.getChannelEntity.mockResolvedValue({ channelId: "1001", accessHash: "2002" });
    h.saveDialog.mockResolvedValue(contentUri);
    h.invoke.mockImplementation(async (cmd: string, args: any) => {
      if (cmd === "get_preview_cache_path") return stagePath;
      if (cmd === "read_file_chunk") {
        expect(args.path).toBe(stagePath);
        return new Uint8Array(args.length).buffer;
      }
      return null;
    });
    h.downloadFileNative.mockResolvedValue(1024);

    const progressValues: number[] = [];
    await downloadFileFromTelegram(
      "-1001",
      77,
      "photo.jpg",
      (p) => progressValues.push(p),
      { plainSize: 1024 }
    );

    expect(h.downloadFileNative).toHaveBeenCalledWith(
      expect.any(Object),
      expect.objectContaining({ messageIds: [77], plainSize: 1024 }),
      stagePath,
      expect.any(String)
    );
    expect(h.writeDownloadChunk).toHaveBeenCalledWith(
      contentUri,
      expect.any(Uint8Array),
      false
    );
    expect(h.finalizeDownloadFile).toHaveBeenCalledWith(contentUri);
    expect(h.remove).toHaveBeenCalledWith(stagePath);
    expect(progressValues[progressValues.length - 1]).toBe(100);
    expect(useTransferStore.getState().downloads[0]?.status).toBe("done");
  });
});
