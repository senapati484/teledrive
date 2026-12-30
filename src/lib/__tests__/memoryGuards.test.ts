import { describe, expect, it, vi, beforeEach } from "vitest";
import { useFileStore } from "../../stores/fileStore";
import {
  clearThumbnailMemoryCache,
  getCachedThumbnailUrl,
  invalidateThumbnailCache,
  seedThumbnailCache,
  subscribeThumbnailCacheClear,
} from "../files/thumbnails";
import {
  clearUploadCheckpoint,
  getLiveCheckpointKeys,
  saveUploadCheckpoint,
} from "../upload/uploadCheckpoints";

describe("memory & resource optimization guards", () => {
  beforeEach(() => {
    useFileStore.getState().clearQueue();
    clearThumbnailMemoryCache();
  });

  it("clearFinishedUploads keeps active and paused items while clearing done/error/cancelled", () => {
    useFileStore.getState().addManyToQueue([
      { id: "a", name: "a.bin", size: 10, progress: 100, status: "done", folderPath: "/" },
      { id: "b", name: "b.bin", size: 10, progress: 50, status: "uploading", folderPath: "/" },
      { id: "c", name: "c.bin", size: 10, progress: 0, status: "pending", folderPath: "/" },
      { id: "d", name: "d.bin", size: 10, progress: 30, status: "paused", folderPath: "/" },
      { id: "e", name: "e.bin", size: 10, progress: 20, status: "error", folderPath: "/" },
      { id: "f", name: "f.bin", size: 10, progress: 10, status: "cancelled", folderPath: "/" },
    ]);

    useFileStore.getState().clearFinishedUploads();
    const remainingIds = useFileStore.getState().uploadQueue.map((item) => item.id);
    expect(remainingIds).toEqual(["b", "c", "d"]);
  });

  it("invalidateThumbnailCache revokes owned blob URL and clearThumbnailMemoryCache notifies listeners", async () => {
    const revokeSpy = vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
    const createSpy = vi
      .spyOn(URL, "createObjectURL")
      .mockReturnValue("blob:http://localhost/thumb-1");

    const listener = vi.fn();
    const unsubscribe = subscribeThumbnailCacheClear(listener);

    try {
      // Minimal valid JPEG header bytes (FF D8 FF)
      const jpegBytes = new Uint8Array([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10]);
      const url = await seedThumbnailCache("-100123", 42, jpegBytes);
      expect(url).toBe("blob:http://localhost/thumb-1");
      expect(getCachedThumbnailUrl({ channelId: "-100123", messageId: 42 })).toBe(
        "blob:http://localhost/thumb-1"
      );

      invalidateThumbnailCache({ channelId: "-100123", messageId: 42 });
      expect(revokeSpy).toHaveBeenCalledWith("blob:http://localhost/thumb-1");
      expect(getCachedThumbnailUrl({ channelId: "-100123", messageId: 42 })).toBeUndefined();

      clearThumbnailMemoryCache();
      expect(listener).toHaveBeenCalledTimes(1);
    } finally {
      unsubscribe();
      revokeSpy.mockRestore();
      createSpy.mockRestore();
    }
  });

  it("getLiveCheckpointKeys returns fresh checkpoints in one pass", () => {
    const key = "mem_guard_test_cp";
    saveUploadCheckpoint({
      key,
      segmentIndex: 0,
      fileIdStr: "123",
      totalParts: 4,
      completedParts: 2,
      completedSegments: [],
      encrypted: false,
      updatedAt: Date.now(),
    });
    try {
      expect(getLiveCheckpointKeys().has(key)).toBe(true);
    } finally {
      clearUploadCheckpoint(key);
    }
    expect(getLiveCheckpointKeys().has(key)).toBe(false);
  });
});
