import { describe, expect, it } from "vitest";
import {
  BIG_UPLOAD_SERIAL_BYTES,
  MAX_CONCURRENT_BIG_UPLOADS,
  MAX_CONCURRENT_LARGE_UPLOADS,
  MAX_CONCURRENT_SMALL_UPLOADS,
  resolveMaxConcurrentUploads,
  SMALL_UPLOAD_BATCH_MAX_BYTES,
} from "../uploadManager";

describe("resolveMaxConcurrentUploads", () => {
  it("allows 4 parallel slots for batches of small files (< 2 MiB)", () => {
    expect(SMALL_UPLOAD_BATCH_MAX_BYTES).toBe(2 * 1024 * 1024);
    expect(MAX_CONCURRENT_SMALL_UPLOADS).toBe(4);
    expect(MAX_CONCURRENT_LARGE_UPLOADS).toBe(2);

    const active = [{ size: 512 * 1024 }, { size: 120 * 1024 }];
    const pending = [{ size: 1024 * 1024 }, { size: 400 * 1024 }];

    expect(resolveMaxConcurrentUploads(active, pending, 0, 10_000)).toBe(4);
  });

  it("caps concurrency to 2 when a large file (>= 2 MiB) is active or next in queue", () => {
    expect(
      resolveMaxConcurrentUploads(
        [{ size: SMALL_UPLOAD_BATCH_MAX_BYTES }],
        [{ size: 100 * 1024 }],
        0,
        10_000
      )
    ).toBe(2);

    expect(
      resolveMaxConcurrentUploads(
        [{ size: 100 * 1024 }],
        [{ size: SMALL_UPLOAD_BATCH_MAX_BYTES }],
        0,
        10_000
      )
    ).toBe(2);
  });

  it("drops concurrency to 2 during FLOOD_WAIT backoff and restores afterward", () => {
    const smallActive = [{ size: 64 * 1024 }];
    const smallPending = [{ size: 64 * 1024 }];

    expect(resolveMaxConcurrentUploads(smallActive, smallPending, 50_000, 30_000)).toBe(2);
    expect(resolveMaxConcurrentUploads(smallActive, smallPending, 50_000, 50_000)).toBe(4);
  });

  it("serializes big files (>= 10 MiB) to 1 concurrent upload to prevent MTProto socket congestion", () => {
    expect(BIG_UPLOAD_SERIAL_BYTES).toBe(10 * 1024 * 1024);
    expect(MAX_CONCURRENT_BIG_UPLOADS).toBe(1);

    const largeZipA = { size: 196 * 1024 * 1024 };
    const largeZipB = { size: 196 * 1024 * 1024 };

    expect(resolveMaxConcurrentUploads([], [largeZipA, largeZipB], 0, 10_000)).toBe(1);
    expect(resolveMaxConcurrentUploads([largeZipA], [largeZipB], 0, 10_000)).toBe(1);
    expect(resolveMaxConcurrentUploads([largeZipA], [{ size: 64 * 1024 }], 0, 10_000)).toBe(1);
    expect(resolveMaxConcurrentUploads([{ size: 5 * 1024 * 1024 }], [largeZipA], 0, 10_000)).toBe(1);
  });
});
