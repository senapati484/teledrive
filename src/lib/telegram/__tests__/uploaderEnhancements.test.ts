import { beforeEach, describe, expect, it, vi } from "vitest";
import { createHash } from "node:crypto";

const { invokeMock, sendFileMock, getMeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  sendFileMock: vi.fn(),
  getMeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

vi.mock("../client", () => ({
  getClient: () => ({
    connected: true,
    invoke: invokeMock,
    sendFile: sendFileMock,
    getMe: getMeMock,
  }),
}));

import {
  CHUNK_TIMEOUT_MS,
  CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY,
  DEFAULT_BIG_PART_CONCURRENCY,
  FloodWaitAbortError,
  FREE_MAX_FILE_PARTS,
  nextConcurrencyAfterCleanAck,
  nextConcurrencyAfterFlood,
  PREMIUM_MAX_FILE_PARTS,
  resetCachedPremiumStatus,
  UPLOAD_CHUNK_SIZE,
  uploadFileToTelegram,
  validateUploadSizeForAccount,
} from "../uploader";
import { shouldThrottleOnRetry } from "../rateLimit";

beforeEach(() => {
  resetCachedPremiumStatus();
  invokeMock.mockReset().mockResolvedValue(true);
  sendFileMock.mockReset().mockResolvedValue({ id: 500 });
  getMeMock.mockReset().mockResolvedValue({ premium: false });
});

describe("validateUploadSizeForAccount", () => {
  it("enforces standard 4,000-part (~2 GB) and Premium 8,000-part (~4 GB) limits", () => {
    const freeCap = FREE_MAX_FILE_PARTS * UPLOAD_CHUNK_SIZE;
    const premiumCap = PREMIUM_MAX_FILE_PARTS * UPLOAD_CHUNK_SIZE;

    expect(validateUploadSizeForAccount(0, true)).toMatchObject({ ok: false, reason: "empty" });
    expect(validateUploadSizeForAccount(freeCap, false)).toMatchObject({ ok: true });
    expect(validateUploadSizeForAccount(freeCap + 1, false)).toMatchObject({
      ok: false,
      reason: "exceeds_free_limit",
    });
    expect(validateUploadSizeForAccount(freeCap + 1, true)).toMatchObject({
      ok: true,
      isBig: true,
    });
    expect(validateUploadSizeForAccount(premiumCap + 1, true)).toMatchObject({
      ok: false,
      reason: "exceeds_premium_limit",
    });
    // Unknown account status does not false-reject 2-4 GB uploads
    expect(validateUploadSizeForAccount(freeCap + 1024, null)).toMatchObject({ ok: true });
  });
});

describe("uploadFileToTelegram enhancements", () => {
  it("rejects pre-flight when non-Premium account exceeds ~2 GB without uploading chunks", async () => {
    getMeMock.mockResolvedValueOnce({ premium: false });
    const overFreeSize = FREE_MAX_FILE_PARTS * UPLOAD_CHUNK_SIZE + 512;
    const fakeFile = new File([new Uint8Array(1)], "oversize.iso");

    await expect(
      uploadFileToTelegram(
        "-100123",
        "oversize.iso",
        overFreeSize,
        fakeFile,
        "/",
        undefined,
        undefined,
        false,
        null,
        { allowMultiSegment: false }
      )
    ).rejects.toThrow();

    expect(invokeMock).not.toHaveBeenCalled();
    expect(sendFileMock).not.toHaveBeenCalled();
  });

  it("pipelines big-file chunks (>10 MB), keeps SHA-256 deterministic, and passes thumb to sendFile", async () => {
    // 10.5 MiB -> 21 chunks (SaveBigFilePart)
    const size = 10 * 1024 * 1024 + 512 * 1024;
    const payload = new Uint8Array(size);
    for (let i = 0; i < size; i += 4096) {
      payload[i] = (i >> 12) & 0xff;
    }
    const expectedHash = createHash("sha256").update(payload).digest("hex");
    const fakeFile = new File([payload], "movie.mp4", { type: "video/mp4" });
    const thumbBytes = new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);

    const seenParts = new Set<number>();
    invokeMock.mockImplementation(async (req: any) => {
      seenParts.add(req.filePart);
      return true;
    });

    const progresses: number[] = [];
    const res = await uploadFileToTelegram(
      "-100123",
      "movie.mp4",
      size,
      fakeFile,
      "/Movies",
      (uploaded) => progresses.push(uploaded),
      undefined,
      true,
      thumbBytes
    );

    expect(seenParts.size).toBe(21);
    expect(progresses[progresses.length - 1]).toBe(size);
    expect(res.hash).toBe(expectedHash);
    expect(sendFileMock).toHaveBeenCalledTimes(1);
    expect(sendFileMock.mock.calls[0][1].thumb).toBeDefined();
    expect(sendFileMock.mock.calls[0][1].caption).toBe('teledrive_file:{"folder":"/Movies"}');
  });

  it("pipelines multi-part small/medium uploads (<=10 MB) up to 4 concurrent SaveFilePart RPCs and preserves SHA-256", async () => {
    expect(DEFAULT_BIG_PART_CONCURRENCY).toBe(4);

    // 2.5 MiB -> 5 parts using SaveFilePart (not SaveBigFilePart)
    const size = 2 * 1024 * 1024 + 512 * 1024;
    const payload = new Uint8Array(size);
    for (let i = 0; i < size; i += 251) {
      payload[i] = i & 0xff;
    }
    const expectedHash = createHash("sha256").update(payload).digest("hex");
    const fakeFile = new File([payload], "bundle.zip", { type: "application/zip" });

    let inFlight = 0;
    let maxInFlight = 0;
    const uploadedParts = new Map<number, Uint8Array>();
    invokeMock.mockImplementation(async (req: any) => {
      inFlight++;
      maxInFlight = Math.max(maxInFlight, inFlight);
      await new Promise((r) => setTimeout(r, 15));
      inFlight--;
      uploadedParts.set(req.filePart, new Uint8Array(req.bytes));
      return true;
    });

    const res = await uploadFileToTelegram(
      "-100123",
      "bundle.zip",
      size,
      fakeFile,
      "/",
      undefined,
      undefined,
      true
    );

    expect(maxInFlight).toBe(4);
    expect(uploadedParts.size).toBe(5);
    expect(res.hash).toBe(expectedHash);
  }, 15_000);

  it("disables GramJS markdown parsing on teledrive_file captions so punctuation like ** and __ is preserved", async () => {
    const payload = new Uint8Array([1, 2, 3, 4]);
    const fakeFile = new File([payload], "note__v1**.txt", { type: "text/plain" });

    await uploadFileToTelegram(
      "-100123",
      "note__v1**.txt",
      payload.length,
      fakeFile,
      "/__Work__/**Drafts**"
    );

    expect(sendFileMock).toHaveBeenCalledTimes(1);
    expect(sendFileMock.mock.calls[0][1].parseMode).toBe(false);
    expect(sendFileMock.mock.calls[0][1].caption).toBe(
      'teledrive_file:{"folder":"/__Work__/**Drafts**"}'
    );
  });

  it("halves concurrency on flood wait and gradually recovers after sustained clean ACKs (#213)", () => {
    expect(nextConcurrencyAfterFlood(4)).toBe(2);
    expect(nextConcurrencyAfterFlood(2)).toBe(1);
    expect(nextConcurrencyAfterFlood(1)).toBe(1);

    let concurrency = 2;
    let clean = 0;
    for (let k = 0; k < CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY - 1; k++) {
      const next = nextConcurrencyAfterCleanAck(concurrency, 4, clean);
      concurrency = next.concurrency;
      clean = next.cleanAcksSinceDrop;
    }
    expect(concurrency).toBe(2);
    expect(clean).toBe(CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY - 1);

    const recovered = nextConcurrencyAfterCleanAck(concurrency, 4, clean);
    expect(recovered).toEqual({ concurrency: 3, cleanAcksSinceDrop: 0 });
  });

  it("throttles part concurrency on chunk timeout errors and allows 60s per chunk window", async () => {
    expect(CHUNK_TIMEOUT_MS).toBe(60_000);
    expect(
      shouldThrottleOnRetry({
        floodSeconds: null,
        error: new Error("Timeout of 60000ms exceeded for SaveBigFilePart(4/351)"),
      })
    ).toBe(true);
    expect(
      shouldThrottleOnRetry({
        floodSeconds: 12,
        error: new Error("FLOOD_WAIT_12"),
      })
    ).toBe(true);
    expect(
      shouldThrottleOnRetry({
        floodSeconds: null,
        error: new Error("CHAT_WRITE_FORBIDDEN"),
      })
    ).toBe(false);

    // Simulate part 4 timing out once inside a 21-part big file (> 10 MiB)
    const size = 10 * 1024 * 1024 + 512 * 1024;
    const payload = new Uint8Array(size);
    const fakeFile = new File([payload], "archive.zip", { type: "application/zip" });

    let failedPart4Once = false;
    let inFlight = 0;
    let postTimeoutDispatchedConcurrency = 0;
    const uploadedParts = new Set<number>();

    invokeMock.mockImplementation(async (req: any) => {
      if (req.filePart === 4 && !failedPart4Once) {
        failedPart4Once = true;
        throw new Error("Timeout of 60000ms exceeded for SaveBigFilePart(4/21)");
      }
      inFlight++;
      if (failedPart4Once && req.filePart > 6) {
        postTimeoutDispatchedConcurrency = Math.max(postTimeoutDispatchedConcurrency, inFlight);
      }
      await new Promise((r) => setTimeout(r, 15));
      inFlight--;
      uploadedParts.add(req.filePart);
      return true;
    });

    const retryEvents: number[] = [];
    await uploadFileToTelegram(
      "-100123",
      "archive.zip",
      size,
      fakeFile,
      "/",
      undefined,
      (ev) => retryEvents.push(ev.attempt),
      true
    );

    expect(failedPart4Once).toBe(true);
    expect(retryEvents).toEqual([1]);
    expect(uploadedParts.size).toBe(21);
    // Dropping from 4 -> 2 guarantees subsequent dispatches never exceed 2 concurrent chunks
    expect(postTimeoutDispatchedConcurrency).toBeLessThanOrEqual(2);
  }, 15_000);

  it("aborts immediately on long FLOOD_WAIT when floodWaitAbortSeconds is set, while throttling without it (m16)", async () => {
    const size = 2 * 1024 * 1024 + 512 * 1024; // 5 parts (>1 part for concurrency)
    const fakeFile = new File([new Uint8Array(size)], "flood.bin", {
      type: "application/octet-stream",
    });

    // 1. With floodWaitAbortSeconds=10, FLOOD_WAIT_25 throws FloodWaitAbortError without sleeping
    invokeMock.mockImplementation(async (req: any) => {
      if (req.filePart === 0) {
        throw Object.assign(new Error("A wait of 25 seconds is required"), { seconds: 25 });
      }
      return true;
    });

    const start = Date.now();
    await expect(
      uploadFileToTelegram(
        "-100123",
        "flood.bin",
        size,
        fakeFile,
        "/",
        undefined,
        undefined,
        false,
        null,
        { floodWaitAbortSeconds: 10 }
      )
    ).rejects.toBeInstanceOf(FloodWaitAbortError);
    expect(Date.now() - start).toBeLessThan(2000);
    expect(sendFileMock).not.toHaveBeenCalled();

    // 2. Without floodWaitAbortSeconds (or when floodSeconds <= threshold), adaptive throttle kicks in and retries
    let floodedOnce = false;
    let inFlight = 0;
    let maxAfterFlood = 0;
    const seenParts = new Set<number>();
    invokeMock.mockImplementation(async (req: any) => {
      if (req.filePart === 0 && !floodedOnce) {
        floodedOnce = true;
        throw Object.assign(new Error("A wait of 1 seconds is required"), { seconds: 1 });
      }
      inFlight++;
      if (floodedOnce && req.filePart > 2) {
        maxAfterFlood = Math.max(maxAfterFlood, inFlight);
      }
      await new Promise((r) => setTimeout(r, 15));
      inFlight--;
      seenParts.add(req.filePart);
      return true;
    });

    await uploadFileToTelegram("-100123", "flood.bin", size, fakeFile, "/", undefined, undefined, false);
    expect(floodedOnce).toBe(true);
    expect(seenParts.size).toBe(5);
    expect(maxAfterFlood).toBeLessThanOrEqual(2);
  }, 15_000);

  it("aborts immediately with FloodWaitAbortError on finalizing sendFile FLOOD_WAIT (m6)", async () => {
    const size = 1024;
    const fakeFile = new File([new Uint8Array(size)], "finalize-flood.bin", {
      type: "application/octet-stream",
    });

    invokeMock.mockResolvedValue(true);
    sendFileMock.mockRejectedValueOnce(
      Object.assign(new Error("A wait of 30 seconds is required"), { seconds: 30 })
    );

    const start = Date.now();
    await expect(
      uploadFileToTelegram(
        "-100123",
        "finalize-flood.bin",
        size,
        fakeFile,
        "/",
        undefined,
        undefined,
        false,
        null,
        { floodWaitAbortSeconds: 10 }
      )
    ).rejects.toBeInstanceOf(FloodWaitAbortError);
    expect(Date.now() - start).toBeLessThan(2000);
    expect(sendFileMock).toHaveBeenCalledTimes(1);
  });
});

