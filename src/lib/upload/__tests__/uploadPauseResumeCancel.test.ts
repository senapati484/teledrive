import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock, sendFileMock, getMeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  sendFileMock: vi.fn(),
  getMeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("@/lib/telegram/client", () => ({
  getClient: () => ({
    connected: true,
    invoke: invokeMock,
    sendFile: sendFileMock,
    getMe: getMeMock,
  }),
}));

import {
  UploadCancelledError,
  UploadPausedError,
  resetCachedPremiumStatus,
  uploadFileToTelegram,
} from "@/lib/telegram/uploader";
import { withTelegramRetry } from "@/lib/telegram/rateLimit";
import {
  buildUploadCheckpointKey,
  clearUploadCheckpoint,
  loadUploadCheckpoint,
} from "@/lib/upload/uploadCheckpoints";
import {
  cancelUploadItem,
  getUploadConcurrencyPreset,
  pauseAllUploads,
  pauseUploadItem,
  resolveMaxConcurrentUploads,
  resumeAllUploads,
  resumeUploadItem,
} from "@/lib/upload/uploadManager";
import { useFileStore } from "@/stores/fileStore";

beforeEach(() => {
  resetCachedPremiumStatus();
  invokeMock.mockReset().mockResolvedValue(true);
  sendFileMock.mockReset().mockResolvedValue({ id: 901 });
  getMeMock.mockReset().mockResolvedValue({ premium: false });
  useFileStore.setState({ uploadQueue: [] });
});

describe("upload concurrency modes (#242 item 4)", () => {
  it("supports conservative, balanced, and fast presets with backoff step-down", () => {
    expect(getUploadConcurrencyPreset("conservative")).toEqual({
      smallFiles: 2,
      largeFiles: 1,
      bigFiles: 1,
      partConcurrency: 2,
      workerConnections: 1,
    });
    expect(getUploadConcurrencyPreset("balanced")).toEqual({
      smallFiles: 4,
      largeFiles: 2,
      bigFiles: 1,
      partConcurrency: 4,
      workerConnections: 2,
    });
    expect(getUploadConcurrencyPreset("fast")).toEqual({
      smallFiles: 6,
      largeFiles: 4,
      bigFiles: 2,
      partConcurrency: 8,
      workerConnections: 4,
    });

    const bigA = { size: 50 * 1024 * 1024 };
    const bigB = { size: 50 * 1024 * 1024 };
    expect(resolveMaxConcurrentUploads([bigA], [bigB], 0, 10_000, "balanced")).toBe(1);
    expect(resolveMaxConcurrentUploads([bigA], [bigB], 0, 10_000, "fast")).toBe(2);
    // FloodWait backoff still forces big files back down to 1 even in fast mode.
    expect(resolveMaxConcurrentUploads([bigA], [bigB], 50_000, 10_000, "fast")).toBe(1);
    expect(resolveMaxConcurrentUploads([{ size: 50_000 }], [{ size: 50_000 }], 0, 10_000, "fast")).toBe(6);
    expect(resolveMaxConcurrentUploads([{ size: 50_000 }], [{ size: 50_000 }], 0, 10_000, "conservative")).toBe(2);
  });
});

describe("withTelegramRetry abort support (#242 item 5)", () => {
  it("aborts immediately during FLOOD_WAIT sleep without retrying", async () => {
    const controller = new AbortController();
    let calls = 0;

    const promise = withTelegramRetry(
      async () => {
        calls++;
        throw new Error("FLOOD_WAIT_120");
      },
      "SaveFilePart(0/2)",
      5,
      () => {
        controller.abort(new UploadPausedError());
      },
      controller.signal
    );

    await expect(promise).rejects.toBeInstanceOf(UploadPausedError);
    expect(calls).toBe(1);
  });
});

describe("uploadFileToTelegram pause, resume, and cancel (#242 item 5)", () => {
  it("preserves the contiguous checkpoint on pause and resumes remaining parts only", async () => {
    const size = 2 * 1024 * 1024 + 512 * 1024; // 5 x 512 KiB parts
    const payload = new Uint8Array(size);
    const fakeFile = new File([payload], "pause-test.bin", { type: "application/octet-stream" });
    const checkpointKey = buildUploadCheckpointKey({
      channelId: "-100123",
      folderPath: "/",
      name: "pause-test.bin",
      size,
      sourceKey: "src-pause-1",
    });
    clearUploadCheckpoint(checkpointKey);

    const controller = new AbortController();
    const sentBeforePause: number[] = [];

    invokeMock.mockImplementation(async (req: any) => {
      sentBeforePause.push(req.filePart);
      if (req.filePart === 1) {
        controller.abort(new UploadPausedError());
      }
      return true;
    });

    await expect(
      uploadFileToTelegram(
        "-100123",
        "pause-test.bin",
        size,
        fakeFile,
        "/",
        undefined,
        undefined,
        false,
        null,
        {
          checkpointKey,
          partConcurrency: 1,
          signal: controller.signal,
          abortReason: () => (controller.signal.aborted ? "paused" : null),
        }
      )
    ).rejects.toBeInstanceOf(UploadPausedError);

    expect(sendFileMock).not.toHaveBeenCalled();
    const saved = loadUploadCheckpoint(checkpointKey);
    expect(saved).not.toBeNull();
    expect(saved!.completedParts).toBe(1);

    const sentAfterResume: number[] = [];
    invokeMock.mockImplementation(async (req: any) => {
      sentAfterResume.push(req.filePart);
      return true;
    });

    await uploadFileToTelegram(
      "-100123",
      "pause-test.bin",
      size,
      fakeFile,
      "/",
      undefined,
      undefined,
      false,
      null,
      {
        checkpointKey,
        partConcurrency: 1,
      }
    );

    expect(sentAfterResume).toEqual([1, 2, 3, 4]);
    expect(sendFileMock).toHaveBeenCalledTimes(1);
    expect(loadUploadCheckpoint(checkpointKey)).toBeNull();
  });

  it("clears the checkpoint immediately on cancel", async () => {
    const size = 2 * 1024 * 1024 + 512 * 1024;
    const payload = new Uint8Array(size);
    const fakeFile = new File([payload], "cancel-test.bin", { type: "application/octet-stream" });
    const checkpointKey = buildUploadCheckpointKey({
      channelId: "-100123",
      folderPath: "/",
      name: "cancel-test.bin",
      size,
      sourceKey: "src-cancel-1",
    });
    clearUploadCheckpoint(checkpointKey);

    const controller = new AbortController();
    invokeMock.mockImplementation(async (req: any) => {
      if (req.filePart === 1) {
        controller.abort(new UploadCancelledError());
      }
      return true;
    });

    await expect(
      uploadFileToTelegram(
        "-100123",
        "cancel-test.bin",
        size,
        fakeFile,
        "/",
        undefined,
        undefined,
        false,
        null,
        {
          checkpointKey,
          partConcurrency: 1,
          signal: controller.signal,
          abortReason: () => (controller.signal.aborted ? "cancelled" : null),
        }
      )
    ).rejects.toBeInstanceOf(UploadCancelledError);

    expect(sendFileMock).not.toHaveBeenCalled();
    expect(loadUploadCheckpoint(checkpointKey)).toBeNull();
  });

  it("supports per-item and bulk queue pause / resume / cancel helpers", () => {
    useFileStore.setState({
      uploadQueue: [
        { id: "u1", name: "a.bin", size: 100, progress: 40, status: "uploading" },
        { id: "u2", name: "b.bin", size: 100, progress: 0, status: "pending" },
        { id: "u3", name: "c.bin", size: 100, progress: 100, status: "done" },
      ],
    });

    expect(pauseUploadItem("u1")).toBe(true);
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u1")?.status).toBe("paused");
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u1")?.progress).toBe(40);

    expect(pauseAllUploads()).toBe(1); // u2 only; u1 already paused, u3 done
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u2")?.status).toBe("paused");

    expect(resumeUploadItem("u1")).toBe(true);
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u1")?.status).toBe("pending");
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u1")?.progress).toBe(40);

    expect(resumeAllUploads()).toBe(1); // u2
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u2")?.status).toBe("pending");

    expect(cancelUploadItem("u2")).toBe(true);
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u2")).toBeUndefined();
    expect(useFileStore.getState().uploadQueue.find((u) => u.id === "u3")?.status).toBe("done");
  });

  it("uploads chunk 0 before thumbPromise resolves and awaits it only before sendFile", async () => {
    const payload = new Uint8Array(64 * 1024);
    const fakeFile = new File([payload], "photo.jpg", { type: "image/jpeg" });

    let resolveThumb!: (bytes: Uint8Array | null) => void;
    const thumbPromise = new Promise<Uint8Array | null>((resolve) => {
      resolveThumb = resolve;
    });

    const events: string[] = [];
    invokeMock.mockImplementation(async () => {
      events.push("chunk");
      // Resolve thumbnail only after chunk 0 has already been sent!
      resolveThumb(new Uint8Array([0xff, 0xd8, 0xff, 0xe0]));
      return true;
    });
    sendFileMock.mockImplementation(async (_peer: any, opts: any) => {
      events.push(opts?.thumb ? "sendFile:withThumb" : "sendFile:noThumb");
      return { id: 902 };
    });

    await uploadFileToTelegram(
      "-100123",
      "photo.jpg",
      payload.length,
      fakeFile,
      "/",
      undefined,
      undefined,
      false,
      null,
      { thumbPromise }
    );

    expect(events).toEqual(["chunk", "sendFile:withThumb"]);
  });
});
