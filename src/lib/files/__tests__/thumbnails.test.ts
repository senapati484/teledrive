import { beforeEach, describe, expect, it, vi } from "vitest";

const {
  invokeMock,
  convertFileSrcMock,
  writeDownloadChunkMock,
  finalizeDownloadFileMock,
  getInputEntityMock,
  getMessagesMock,
  downloadMediaMock,
  reassertGramJsLayerMock,
} = vi.hoisted(() => ({
  invokeMock: vi.fn(),
  convertFileSrcMock: vi.fn((p: string) => `asset://localhost${p}`),
  writeDownloadChunkMock: vi.fn(),
  finalizeDownloadFileMock: vi.fn(),
  getInputEntityMock: vi.fn(),
  getMessagesMock: vi.fn(),
  downloadMediaMock: vi.fn(),
  reassertGramJsLayerMock: vi.fn(async () => true),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: invokeMock,
  convertFileSrc: convertFileSrcMock,
}));

vi.mock("../../storage/downloadStreamWriter", () => ({
  writeDownloadChunk: writeDownloadChunkMock,
  finalizeDownloadFile: finalizeDownloadFileMock,
}));

vi.mock("../../telegram/client", () => ({
  getActiveNativeCredentials: () => null,
  isTlLayerMismatchError: (err: unknown) => {
    const msg = err instanceof Error ? err.message : String(err ?? "");
    return msg.includes("Could not find a matching Constructor ID") || msg.includes("1979759059");
  },
  reassertGramJsLayer: reassertGramJsLayerMock,
  getClient: () => ({
    connected: true,
    connect: vi.fn(),
    getInputEntity: getInputEntityMock,
    getMessages: getMessagesMock,
    downloadMedia: downloadMediaMock,
  }),
}));

vi.mock("../../telegram/nativeBackend", () => ({
  cacheNativeChannelRef: vi.fn(),
  fetchThumbnailsNative: vi.fn(async () => []),
  generateThumbnailToCacheNative: vi.fn(async () => null),
  getCachedNativeChannelRef: vi.fn(() => null),
  getMtprotoBackendMode: () => "gramjs",
  isNativeMtprotoAvailable: vi.fn(async () => false),
  listChannelsNative: vi.fn(async () => []),
}));

import {
  clearThumbnailMemoryCache,
  getCachedThumbnailUrl,
  isLegacyRasterThumbCandidate,
  isLegacyVideoThumbCandidate,
  isNativeMacThumbCandidate,
  isPdfThumbCandidate,
  isThumbnailEligible,
  isValidRasterImageBytes,
  pickBestTelegramThumb,
  requestFileThumbnails,
  seedThumbnailCache,
  subscribeThumbnailResolved,
  thumbnailCacheFilename,
} from "../thumbnails";

beforeEach(() => {
  clearThumbnailMemoryCache();
  invokeMock.mockReset();
  writeDownloadChunkMock.mockReset().mockResolvedValue(undefined);
  finalizeDownloadFileMock.mockReset().mockResolvedValue(undefined);
  getInputEntityMock.mockReset();
  getMessagesMock.mockReset();
  downloadMediaMock.mockReset();
  reassertGramJsLayerMock.mockReset().mockResolvedValue(true);
  delete (globalThis as any).window;
  vi.unstubAllGlobals();
});

describe("pickBestTelegramThumb", () => {
  it("returns null when thumbs and photo sizes are empty or vector-only", () => {
    expect(pickBestTelegramThumb(null)).toBeNull();
    expect(pickBestTelegramThumb({ document: { thumbs: [] } })).toBeNull();
    expect(
      pickBestTelegramThumb({
        document: { thumbs: [{ className: "PhotoPathSize", bytes: new Uint8Array([1]) }] },
      })
    ).toBeNull();
  });

  it("prefers medium raster thumbnail while skipping vector outline paths", () => {
    const thumb = pickBestTelegramThumb({
      document: {
        thumbs: [
          { className: "PhotoPathSize", type: "j" },
          { className: "PhotoStrippedSize", type: "i", bytes: new Uint8Array([1, 2]) },
          { className: "PhotoSize", type: "m", size: 12_000 },
          { className: "PhotoSize", type: "w", size: 350_000 },
        ],
      },
    });
    expect(thumb?.type).toBe("m");
  });

  it("falls back cleanly to inline stripped thumb when no raster size exists", () => {
    const thumb = pickBestTelegramThumb({
      photo: {
        sizes: [{ className: "PhotoStrippedSize", type: "i", bytes: new Uint8Array([3, 4]) }],
      },
    });
    expect(thumb?.type).toBe("i");
  });

  it("prefers PhotoSizeProgressive raster sizes over inline stripped thumbs", () => {
    const thumb = pickBestTelegramThumb({
      photo: {
        sizes: [
          { className: "PhotoStrippedSize", type: "i", bytes: new Uint8Array([1, 20, 20]) },
          { className: "PhotoSizeProgressive", type: "x", sizes: [1200, 5400, 18000] },
        ],
      },
    });
    expect(thumb?.className).toBe("PhotoSizeProgressive");
    expect(thumb?.type).toBe("x");
  });
});

describe("thumbnail eligibility and caching", () => {
  it("excludes SVG, RAW/PSD, trashed, and non-media entries, and includes PDFs", () => {
    expect(
      isThumbnailEligible({ name: "photo.jpg", mime: "image/jpeg", messageId: 10, trashed: false })
    ).toBe(true);
    expect(
      isThumbnailEligible({ name: "clip.mp4", mime: "video/mp4", messageId: 11, trashed: false })
    ).toBe(true);
    expect(
      isThumbnailEligible({ name: "paper.pdf", mime: "application/pdf", messageId: 15, trashed: false })
    ).toBe(true);
    expect(
      isThumbnailEligible({
        name: "secret.pdf",
        mime: "application/pdf",
        messageId: 16,
        trashed: false,
        enc: { v: 1, s: "abc", plainSize: 100 },
      })
    ).toBe(false);
    expect(
      isThumbnailEligible({ name: "vector.svg", mime: "image/svg+xml", messageId: 12, trashed: false })
    ).toBe(false);
    expect(
      isThumbnailEligible({ name: "camera.cr2", mime: "image/x-canon-cr2", messageId: 13, trashed: false })
    ).toBe(false);
    expect(
      isThumbnailEligible({ name: "deleted.png", mime: "image/png", messageId: 14, trashed: true })
    ).toBe(false);
  });

  it("validates raster image magic bytes and rejects stripped or HTML payloads", () => {
    expect(isValidRasterImageBytes(new Uint8Array([0xff, 0xd8, 0xff, 0xe0]))).toBe(true);
    expect(isValidRasterImageBytes(new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d]))).toBe(true);
    expect(isValidRasterImageBytes(new Uint8Array([0x47, 0x49, 0x46, 0x38, 0x39]))).toBe(true);
    expect(
      isValidRasterImageBytes(
        new Uint8Array([0x52, 0x49, 0x46, 0x46, 0x20, 0x00, 0x00, 0x00, 0x57, 0x45, 0x42, 0x50])
      )
    ).toBe(true);
    expect(isValidRasterImageBytes(new Uint8Array([0x01, 0x1e, 0x28, 0x30]))).toBe(false);
    expect(isValidRasterImageBytes(new TextEncoder().encode("<html>bad</html>"))).toBe(false);
    expect(isValidRasterImageBytes(new Uint8Array([]))).toBe(false);
  });

  it("caps legacy raster, video, and PDF fallback candidates appropriately", () => {
    expect(
      isLegacyRasterThumbCandidate({
        name: "small.png",
        mime: "image/png",
        size: 1024 * 1024,
        messageId: 1,
        trashed: false,
      })
    ).toBe(true);
    expect(
      isLegacyRasterThumbCandidate({
        name: "huge.png",
        mime: "image/png",
        size: 8 * 1024 * 1024,
        messageId: 2,
        trashed: false,
      })
    ).toBe(false);
    expect(
      isLegacyVideoThumbCandidate({
        name: "Screen Recording.mov",
        mime: "video/quicktime",
        size: 366 * 1024,
        messageId: 3,
        trashed: false,
      })
    ).toBe(true);
    expect(
      isLegacyVideoThumbCandidate({
        name: "movie.mkv",
        mime: "video/x-matroska",
        size: 32 * 1024 * 1024,
        messageId: 4,
        trashed: false,
      })
    ).toBe(false);
    expect(
      isPdfThumbCandidate({
        name: "2604.27202v1.pdf",
        mime: "application/pdf",
        size: 1.4 * 1024 * 1024,
        messageId: 5,
        trashed: false,
      })
    ).toBe(true);
    expect(
      isPdfThumbCandidate({
        name: "huge.pdf",
        mime: "application/pdf",
        size: 20 * 1024 * 1024,
        messageId: 6,
        trashed: false,
      })
    ).toBe(false);
  });

  it("sanitizes thumbnail cache filenames, rejects invalid bytes, and persists valid JPEG via Tauri", async () => {
    expect(thumbnailCacheFilename("-100123/45", 99)).toBe("thumb_-100123_45_99.jpg");

    (globalThis as any).window = { __TAURI_INTERNALS__: {} };
    const invalidUrl = await seedThumbnailCache("-100123", 99, new Uint8Array([0x01, 0x10, 0x20]));
    expect(invalidUrl).toBeNull();
    expect(writeDownloadChunkMock).not.toHaveBeenCalled();

    invokeMock.mockResolvedValueOnce("/app/cache/thumb_-100123_99.jpg");

    const bytes = new Uint8Array([0xff, 0xd8, 0xff, 0xd9]);
    const url = await seedThumbnailCache("-100123", 99, bytes);

    expect(url).toBe("asset://localhost/app/cache/thumb_-100123_99.jpg");
    expect(writeDownloadChunkMock).toHaveBeenCalledWith(
      "/app/cache/thumb_-100123_99.jpg",
      bytes,
      false
    );
    expect(finalizeDownloadFileMock).toHaveBeenCalledWith("/app/cache/thumb_-100123_99.jpg");
    expect(
      getCachedThumbnailUrl({ channelId: "-100123", messageId: 99 })
    ).toBe("asset://localhost/app/cache/thumb_-100123_99.jpg");
  });

  it("enables universal macOS native thumbnails (RAW/DNG/PSD/HEIC/Office/3D) with bounded size caps", () => {
    vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "Mozilla/5.0 Macintosh" });
    (globalThis as any).window = { __TAURI_INTERNALS__: {} };

    expect(
      isThumbnailEligible(
        { name: "IMG_0262.DNG", mime: "image/x-adobe-dng", messageId: 21, trashed: false },
        { nativePreview: true }
      )
    ).toBe(true);
    expect(
      isThumbnailEligible(
        { name: "deck.key", mime: "application/octet-stream", messageId: 22, trashed: false },
        { nativePreview: true }
      )
    ).toBe(true);
    expect(
      isThumbnailEligible(
        { name: "vector.svg", mime: "image/svg+xml", messageId: 23, trashed: false },
        { nativePreview: true }
      )
    ).toBe(false);
    expect(
      isNativeMacThumbCandidate({
        name: "IMG_0159.HEIC",
        mime: "image/heic",
        size: 18 * 1024 * 1024,
        messageId: 24,
        trashed: false,
      })
    ).toBe(true);
    expect(
      isNativeMacThumbCandidate({
        name: "IMG_0262.DNG",
        mime: "image/x-adobe-dng",
        size: 33.6 * 1024 * 1024,
        messageId: 25,
        trashed: false,
      })
    ).toBe(true);
    expect(
      isNativeMacThumbCandidate({
        name: "huge.dng",
        mime: "image/x-adobe-dng",
        size: 60 * 1024 * 1024,
        messageId: 26,
        trashed: false,
      })
    ).toBe(false);
    expect(
      isNativeMacThumbCandidate({
        name: "report.docx",
        mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        size: 2 * 1024 * 1024,
        messageId: 27,
        trashed: false,
      })
    ).toBe(true);
  });

  it("persists HEIC direct conversion even if cancelled mid-flight and broadcasts to listeners", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "Mozilla/5.0 Macintosh" });
    (globalThis as any).window = { __TAURI_INTERNALS__: {} };

    let resolveDownload!: (val: Uint8Array) => void;
    const downloadPromise = new Promise<Uint8Array>((res) => {
      resolveDownload = res;
    });

    getInputEntityMock.mockResolvedValue({ channelId: "100", accessHash: "1" });
    getMessagesMock.mockResolvedValue([{ id: 501, media: { document: { thumbs: [] } } }]);
    downloadMediaMock.mockReturnValueOnce(downloadPromise);
    invokeMock.mockImplementation(async (cmd: string, args: any) => {
      if (cmd === "cleanup_preview_cache") return undefined;
      if (cmd === "check_preview_cache") return null;
      if (cmd === "get_preview_cache_path") return `/app/cache/${args.fileName}`;
      if (cmd === "convert_image_for_preview") {
        expect(args.destFileName).toBe("thumb_-100_501.jpg");
        expect(args.deleteSource).toBe(true);
        return `/app/cache/${args.destFileName}`;
      }
      return null;
    });

    const resolvedViaListener: string[] = [];
    const unsub = subscribeThumbnailResolved((ch, msgId, url) => {
      resolvedViaListener.push(`${ch}:${msgId}=${url}`);
    });
    const onResolved = vi.fn();
    const cancel = requestFileThumbnails(
      [
        {
          id: "heic-501",
          name: "IMG_0159.HEIC",
          mime: "image/heic",
          size: 2_892_615,
          channelId: "-100",
          messageId: 501,
          folderPath: "/Photos",
          uploadedAt: Date.now(),
          trashed: false,
          starred: false,
        } as any,
      ],
      onResolved
    );

    // Wait until downloadMedia is actively in flight, then cancel as if user scrolled away.
    await vi.waitFor(() => expect(downloadMediaMock).toHaveBeenCalledTimes(1));
    cancel();

    resolveDownload(new Uint8Array([0x00, 0x00, 0x00, 0x18]));

    await vi.waitFor(() => {
      expect(getCachedThumbnailUrl({ channelId: "-100", messageId: 501 })).toBe(
        "asset://localhost/app/cache/thumb_-100_501.jpg"
      );
    });
    expect(onResolved).not.toHaveBeenCalled();
    expect(resolvedViaListener).toEqual([
      "-100:501=asset://localhost/app/cache/thumb_-100_501.jpg",
    ]);
    unsub();
  });

  it("does not permanently poison thumbMemoryCache with null after transient errors", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "Mozilla/5.0 Macintosh" });
    (globalThis as any).window = { __TAURI_INTERNALS__: {} };

    getInputEntityMock.mockResolvedValue({ channelId: "100", accessHash: "1" });
    getMessagesMock.mockResolvedValue([{ id: 601, media: { document: { thumbs: [] } } }]);
    downloadMediaMock.mockRejectedValueOnce(new Error("FLOOD_WAIT_5"));
    invokeMock.mockImplementation(async (cmd: string) => {
      if (cmd === "check_preview_cache") return null;
      return undefined;
    });

    const onResolved = vi.fn();
    requestFileThumbnails(
      [
        {
          id: "heic-601",
          name: "IMG_0160.HEIC",
          mime: "image/heic",
          size: 1_087_696,
          channelId: "-100",
          messageId: 601,
          folderPath: "/Photos",
          uploadedAt: Date.now(),
          trashed: false,
          starred: false,
        } as any,
      ],
      onResolved
    );

    await vi.waitFor(() => expect(downloadMediaMock).toHaveBeenCalledTimes(1));
    // Give finally block a tick to settle
    await new Promise((r) => setTimeout(r, 20));

    // Must remain undefined (not cached null) so retry after backoff succeeds.
    expect(getCachedThumbnailUrl({ channelId: "-100", messageId: 601 })).toBeUndefined();
    expect(onResolved).not.toHaveBeenCalled();
  });

  it("reuses already-cached full preview files locally without hitting Telegram", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "Mozilla/5.0 Macintosh" });
    (globalThis as any).window = { __TAURI_INTERNALS__: {} };

    invokeMock.mockImplementation(async (cmd: string, args: any) => {
      if (cmd === "cleanup_preview_cache") return undefined;
      if (cmd === "check_preview_cache") {
        if (args.fileName === "thumb_-100_701.jpg") return null;
        if (args.fileName === "heic-701_IMG_0208.HEIC") {
          return "/app/cache/heic-701_IMG_0208.HEIC";
        }
      }
      if (cmd === "convert_image_for_preview") {
        expect(args.sourcePath).toBe("/app/cache/heic-701_IMG_0208.HEIC");
        expect(args.destFileName).toBe("thumb_-100_701.jpg");
        expect(args.deleteSource).toBe(false);
        return "/app/cache/thumb_-100_701.jpg";
      }
      return null;
    });

    const onResolved = vi.fn();
    requestFileThumbnails(
      [
        {
          id: "heic-701",
          name: "IMG_0208.HEIC",
          mime: "image/heic",
          size: 2_590_000,
          channelId: "-100",
          messageId: 701,
          folderPath: "/Photos",
          uploadedAt: Date.now(),
          trashed: false,
          starred: false,
        } as any,
      ],
      onResolved
    );

    await vi.waitFor(() => {
      expect(onResolved).toHaveBeenCalledWith(
        "heic-701",
        "asset://localhost/app/cache/thumb_-100_701.jpg"
      );
    });
    expect(getInputEntityMock).not.toHaveBeenCalled();
    expect(getMessagesMock).not.toHaveBeenCalled();
    expect(downloadMediaMock).not.toHaveBeenCalled();
  });

  it("re-asserts GramJS TL layer and avoids null-poisoning when getMessages hits Layer 233 mismatch", async () => {
    vi.stubGlobal("navigator", { platform: "MacIntel", userAgent: "Mozilla/5.0 Macintosh" });
    (globalThis as any).window = { __TAURI_INTERNALS__: {} };

    invokeMock.mockResolvedValue(null);
    getInputEntityMock.mockResolvedValue({ channelId: "100", accessHash: "1" });
    getMessagesMock.mockRejectedValueOnce(
      new Error("Could not find a matching Constructor ID for the TLObject ... ID 1979759059")
    );

    requestFileThumbnails(
      [
        {
          id: "heic-801",
          name: "IMG_0161.HEIC",
          mime: "image/heic",
          size: 1_150_000,
          channelId: "-100",
          messageId: 801,
          folderPath: "/Photos",
          uploadedAt: Date.now(),
          trashed: false,
          starred: false,
        } as any,
      ],
      vi.fn()
    );

    await vi.waitFor(() => expect(reassertGramJsLayerMock).toHaveBeenCalledTimes(1));
    expect(getCachedThumbnailUrl({ channelId: "-100", messageId: 801 })).toBeUndefined();
  });
});

