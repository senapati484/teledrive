import { loadPdfJs } from "./pdfjsLoader";
import { logger } from "../logger";
import {
  getActiveNativeCredentials,
  isTlLayerMismatchError,
} from "../telegram/sessionState";
import { useFileStore } from "../../stores/fileStore";
import {
  cacheNativeChannelRef,
  fetchThumbnailsNative,
  generateThumbnailToCacheNative,
  getCachedNativeChannelRef,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listChannelsNative,
} from "../telegram/nativeBackend";
import { canonicalChannelId } from "../telegram/peerId";
import { finalizeDownloadFile, writeDownloadChunk } from "../storage/downloadStreamWriter";
import {
  getFileExtension,
  IMAGE_EXTS,
  QUICKLOOK_PREVIEW_EXTS,
  UNRENDERABLE_IMAGE_EXTS,
  VIDEO_EXTS,
} from "./fileUtils";
import type { TeleFile } from "../types";

export const THUMB_MAX_DIMENSION = 320;
export const LEGACY_IMAGE_THUMB_MAX_BYTES = 5 * 1024 * 1024;
export const LEGACY_VIDEO_THUMB_MAX_BYTES = 12 * 1024 * 1024;
export const PDF_THUMB_MAX_BYTES = 8 * 1024 * 1024;
export const LEGACY_HEIC_THUMB_MAX_BYTES = 25 * 1024 * 1024;
export const NATIVE_RAW_THUMB_MAX_BYTES = 45 * 1024 * 1024;
export const NATIVE_QUICKLOOK_THUMB_MAX_BYTES = 25 * 1024 * 1024;
export const UPLOAD_THUMB_MAX_BYTES = 40 * 1024 * 1024;

const THUMB_BATCH_SIZE = 20;
// Keep full-file fallback downloads strictly sequential (1 at a time) so background
// thumbnails use minimal RAM and never starve index saves or user uploads.
const LEGACY_THUMB_CONCURRENCY = 1;
const TRANSIENT_RETRY_BACKOFF_MS = 15_000;
const UNSUPPORTED_RETRY_BACKOFF_MS = 5 * 60_000;
const THUMB_ERROR_LOG_INTERVAL_MS = 10_000;
let lastThumbErrorLogAt = 0;

function warnThumbOnce(label: string, err: unknown): void {
  const now = Date.now();
  if (now - lastThumbErrorLogAt < THUMB_ERROR_LOG_INTERVAL_MS) return;
  lastThumbErrorLogAt = now;
  logger.warn(`[thumbnails] ${label}:`, err);
}

/** Yields briefly while the index queue is saving or an upload is actively transferring. */
async function yieldIfMtprotoBusy(isCancelled: () => boolean): Promise<boolean> {
  const deadline = Date.now() + 10_000;
  while (Date.now() < deadline) {
    if (isCancelled()) return false;
    try {
      const state = useFileStore.getState?.();
      const indexSaving = state?.indexQueueState === "saving";
      const uploading = Boolean(state?.uploadQueue?.some((u) => u.status === "uploading"));
      if (!indexSaving && !uploading) return true;
    } catch {
      return true;
    }
    await new Promise((r) => setTimeout(r, 400));
  }
  return !isCancelled();
}

const NATIVE_QUICKLOOK_THUMB_EXTS = new Set([
  "docx",
  "xlsx",
  "pptx",
  "odt",
  "ods",
  "odp",
  "rtf",
]);

const BROWSER_THUMB_IMAGE_EXTS = new Set([
  "jpg",
  "jpeg",
  "png",
  "webp",
  "gif",
  "bmp",
  "avif",
]);

const BROWSER_THUMB_VIDEO_EXTS = new Set(["mp4", "m4v", "webm", "mov", "ogv"]);

function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    Boolean((window as any).__TAURI_INTERNALS__)
  );
}

function isMacTauriRuntime(): boolean {
  if (!isTauriRuntime() || typeof navigator === "undefined") return false;
  const ua = `${navigator.platform || ""} ${navigator.userAgent || ""}`;
  return /mac/i.test(ua);
}

export function isValidRasterImageBytes(bytes: Uint8Array | null | undefined): boolean {
  if (!bytes || bytes.length < 4) return false;
  // JPEG (FF D8 FF)
  if (bytes[0] === 0xff && bytes[1] === 0xd8 && bytes[2] === 0xff) return true;
  // PNG (89 50 4E 47)
  if (bytes[0] === 0x89 && bytes[1] === 0x50 && bytes[2] === 0x4e && bytes[3] === 0x47) return true;
  // GIF8 (47 49 46 38)
  if (bytes[0] === 0x47 && bytes[1] === 0x49 && bytes[2] === 0x46 && bytes[3] === 0x38) return true;
  // BMP (42 4D)
  if (bytes[0] === 0x42 && bytes[1] === 0x4d) return true;
  // WebP (RIFF....WEBP)
  if (
    bytes.length >= 12 &&
    bytes[0] === 0x52 &&
    bytes[1] === 0x49 &&
    bytes[2] === 0x46 &&
    bytes[3] === 0x46 &&
    bytes[8] === 0x57 &&
    bytes[9] === 0x45 &&
    bytes[10] === 0x42 &&
    bytes[11] === 0x50
  ) {
    return true;
  }
  return false;
}

export function isThumbnailEligible(
  file: Pick<TeleFile, "name" | "mime" | "messageId" | "trashed" | "enc">,
  options?: { nativePreview?: boolean }
): boolean {
  if (!file.messageId || file.messageId <= 0 || file.trashed) return false;
  if (file.enc && file.enc.v === 1) return false;
  const ext = getFileExtension(file.name);
  if (ext === "svg") return false;
  const mime = (file.mime || "").toLowerCase();
  if (mime === "image/svg+xml") return false;
  const nativePreview = options?.nativePreview ?? isMacTauriRuntime();
  if (UNRENDERABLE_IMAGE_EXTS.has(ext)) return nativePreview;
  if (ext === "pdf" || mime === "application/pdf") return true;
  if (
    nativePreview &&
    (QUICKLOOK_PREVIEW_EXTS.has(ext) || NATIVE_QUICKLOOK_THUMB_EXTS.has(ext))
  ) {
    return true;
  }
  if (mime.startsWith("image/") || mime.startsWith("video/")) {
    return true;
  }
  return IMAGE_EXTS.has(ext) || VIDEO_EXTS.has(ext);
}

export function isLegacyRasterThumbCandidate(
  file: Pick<TeleFile, "name" | "mime" | "size" | "messageId" | "trashed" | "enc">
): boolean {
  if (!isThumbnailEligible(file)) return false;
  if (file.size <= 0 || file.size > LEGACY_IMAGE_THUMB_MAX_BYTES) return false;
  const ext = getFileExtension(file.name);
  if (BROWSER_THUMB_IMAGE_EXTS.has(ext)) return true;
  const mime = (file.mime || "").toLowerCase();
  return (
    mime === "image/jpeg" ||
    mime === "image/jpg" ||
    mime === "image/png" ||
    mime === "image/webp" ||
    mime === "image/gif" ||
    mime === "image/bmp" ||
    mime === "image/avif"
  );
}

export function isLegacyVideoThumbCandidate(
  file: Pick<TeleFile, "name" | "mime" | "size" | "messageId" | "trashed" | "enc">
): boolean {
  if (!isThumbnailEligible(file)) return false;
  if (file.size <= 0 || file.size > LEGACY_VIDEO_THUMB_MAX_BYTES) return false;
  const ext = getFileExtension(file.name);
  if (BROWSER_THUMB_VIDEO_EXTS.has(ext)) return true;
  const mime = (file.mime || "").toLowerCase();
  return (
    mime === "video/mp4" ||
    mime === "video/webm" ||
    mime === "video/quicktime" ||
    mime === "video/x-m4v"
  );
}

export function isPdfThumbCandidate(
  file: Pick<TeleFile, "name" | "mime" | "size" | "messageId" | "trashed" | "enc">
): boolean {
  if (!isThumbnailEligible(file)) return false;
  if (file.size <= 0 || file.size > PDF_THUMB_MAX_BYTES) return false;
  const ext = getFileExtension(file.name);
  const mime = (file.mime || "").toLowerCase();
  return ext === "pdf" || mime === "application/pdf";
}

export function thumbnailCacheFilename(channelId: string, messageId: number): string {
  const safeChannel = String(channelId || "default").replace(/[^a-zA-Z0-9_-]/g, "_");
  return `thumb_${safeChannel}_${messageId}.jpg`;
}

function getThumbByteSize(t: any): number | null {
  if (typeof t?.size === "number" && Number.isFinite(t.size)) {
    return t.size;
  }
  if (Array.isArray(t?.sizes) && t.sizes.length > 0) {
    const nums = t.sizes.map(Number).filter((n: number) => Number.isFinite(n) && n > 0);
    if (nums.length > 0) return Math.max(...nums);
  }
  return null;
}

function getThumbClassName(t: any): string {
  return t?.className || t?.constructor?.name || "";
}

/**
 * Selects the best compact thumbnail object from a Telegram `MessageMedia`
 * while ignoring vector outline paths (`PhotoPathSize`). Returns `null` if no
 * thumbnail exists so callers never accidentally fall back to a full download.
 */
export function pickBestTelegramThumb(media: any): any | null {
  const rawSizes: any[] | undefined =
    media?.document?.thumbs ?? media?.photo?.sizes;
  if (!Array.isArray(rawSizes) || rawSizes.length === 0) {
    return null;
  }

  const valid = rawSizes.filter((s) => {
    if (!s || typeof s !== "object") return false;
    if (getThumbClassName(s) === "PhotoPathSize") return false;
    return true;
  });

  if (valid.length === 0) return null;

  // Prefer crisp medium raster sizes ('m' = 320px, 'x' = 800px, 's' = 100px)
  // within 200 KB before falling back to tiny inline PhotoStrippedSize.
  const preferredOrder = ["m", "s", "x", "y"];
  for (const typeCode of preferredOrder) {
    const match = valid.find((t) => {
      if (t.type !== typeCode) return false;
      const byteSize = getThumbByteSize(t);
      return byteSize === null || byteSize <= 200 * 1024;
    });
    if (match) return match;
  }

  // Prefer any non-stripped raster thumb under 200 KB (including PhotoSizeProgressive).
  const smallRaster = valid.find((t) => {
    if (getThumbClassName(t) === "PhotoStrippedSize") return false;
    const byteSize = getThumbByteSize(t);
    return byteSize !== null && byteSize > 0 && byteSize <= 200 * 1024;
  });
  if (smallRaster) return smallRaster;

  // Fall back cleanly to inline stripped thumb (tiny JPEG rendered with 0 extra RPCs).
  return valid[0] ?? null;
}

function scaleDimensions(
  srcWidth: number,
  srcHeight: number,
  maxDim: number = THUMB_MAX_DIMENSION
): { width: number; height: number } {
  if (srcWidth <= 0 || srcHeight <= 0) {
    return { width: maxDim, height: maxDim };
  }
  const ratio = Math.min(1, maxDim / Math.max(srcWidth, srcHeight));
  return {
    width: Math.max(1, Math.round(srcWidth * ratio)),
    height: Math.max(1, Math.round(srcHeight * ratio)),
  };
}

async function canvasToJpegBytes(
  canvas: HTMLCanvasElement,
  quality = 0.76
): Promise<Uint8Array | null> {
  const blob = await new Promise<Blob | null>((resolve) => {
    try {
      canvas.toBlob((b) => resolve(b), "image/jpeg", quality);
    } catch {
      resolve(null);
    }
  });
  if (!blob || blob.size === 0) return null;
  return new Uint8Array(await blob.arrayBuffer());
}

async function renderImageBlobToThumbBytes(blob: Blob): Promise<Uint8Array | null> {
  if (typeof document === "undefined") return null;

  if (typeof createImageBitmap === "function") {
    try {
      const bitmap = await createImageBitmap(blob);
      const canvas = document.createElement("canvas");
      try {
        const { width, height } = scaleDimensions(bitmap.width, bitmap.height);
        canvas.width = width;
        canvas.height = height;
        const ctx = canvas.getContext("2d");
        if (!ctx) return null;
        ctx.drawImage(bitmap, 0, 0, width, height);
        return await canvasToJpegBytes(canvas);
      } finally {
        canvas.width = 0;
        canvas.height = 0;
        bitmap.close();
      }
    } catch {
      // Fallback to HTMLImageElement below
    }
  }

  const url = URL.createObjectURL(blob);
  const canvas = document.createElement("canvas");
  let imgEl: HTMLImageElement | null = null;
  try {
    const img = await new Promise<HTMLImageElement>((resolve, reject) => {
      const el = new Image();
      imgEl = el;
      const timer = window.setTimeout(() => reject(new Error("image thumb timeout")), 5000);
      el.onload = () => {
        window.clearTimeout(timer);
        resolve(el);
      };
      el.onerror = () => {
        window.clearTimeout(timer);
        reject(new Error("image thumb load failed"));
      };
      el.src = url;
    });
    const { width, height } = scaleDimensions(
      img.naturalWidth || img.width,
      img.naturalHeight || img.height
    );
    canvas.width = width;
    canvas.height = height;
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;
    ctx.drawImage(img, 0, 0, width, height);
    return await canvasToJpegBytes(canvas);
  } catch {
    return null;
  } finally {
    const cleanupImg = imgEl as HTMLImageElement | null;
    if (cleanupImg) {
      cleanupImg.onload = null;
      cleanupImg.onerror = null;
      cleanupImg.src = "";
    }
    canvas.width = 0;
    canvas.height = 0;
    URL.revokeObjectURL(url);
  }
}

async function renderVideoFileToThumbBytes(file: Blob): Promise<Uint8Array | null> {
  if (typeof document === "undefined") return null;
  const url = URL.createObjectURL(file);
  const video = document.createElement("video");
  video.muted = true;
  video.playsInline = true;
  video.preload = "metadata";

  try {
    await new Promise<void>((resolve, reject) => {
      const timer = window.setTimeout(() => {
        reject(new Error("video thumb timeout"));
      }, 3000);

      const cleanup = () => window.clearTimeout(timer);

      video.onloadedmetadata = () => {
        const duration = Number.isFinite(video.duration) ? video.duration : 0;
        const targetTime = duration > 0.2 ? Math.min(1, duration * 0.1) : 0;
        if (targetTime > 0 && video.currentTime !== targetTime) {
          video.currentTime = targetTime;
        } else {
          cleanup();
          resolve();
        }
      };

      video.onseeked = () => {
        cleanup();
        resolve();
      };

      video.onloadeddata = () => {
        if (video.readyState >= 2 && (!Number.isFinite(video.duration) || video.duration <= 0.2)) {
          cleanup();
          resolve();
        }
      };

      video.onerror = () => {
        cleanup();
        reject(new Error("video thumb decode failed"));
      };

      video.src = url;
    });

    if (video.videoWidth <= 0 || video.videoHeight <= 0) {
      return null;
    }
    const { width, height } = scaleDimensions(video.videoWidth, video.videoHeight);
    const canvas = document.createElement("canvas");
    try {
      canvas.width = width;
      canvas.height = height;
      const ctx = canvas.getContext("2d");
      if (!ctx) return null;
      ctx.drawImage(video, 0, 0, width, height);
      return await canvasToJpegBytes(canvas);
    } finally {
      canvas.width = 0;
      canvas.height = 0;
    }
  } catch {
    return null;
  } finally {
    video.onloadedmetadata = null;
    video.onseeked = null;
    video.onloadeddata = null;
    video.onerror = null;
    video.removeAttribute("src");
    video.load();
    URL.revokeObjectURL(url);
  }
}

export function isNativeMacThumbCandidate(
  file: Pick<TeleFile, "name" | "mime" | "size" | "messageId" | "trashed" | "enc">
): boolean {
  if (!isMacTauriRuntime() || !isThumbnailEligible(file, { nativePreview: true })) return false;
  if (file.size <= 0) return false;
  const ext = getFileExtension(file.name);
  const mime = (file.mime || "").toLowerCase();
  if (ext === "heic" || ext === "heif" || mime === "image/heic" || mime === "image/heif") {
    return file.size <= LEGACY_HEIC_THUMB_MAX_BYTES;
  }
  if (ext === "tiff" || ext === "tif" || UNRENDERABLE_IMAGE_EXTS.has(ext)) {
    return file.size <= NATIVE_RAW_THUMB_MAX_BYTES;
  }
  if (QUICKLOOK_PREVIEW_EXTS.has(ext) || NATIVE_QUICKLOOK_THUMB_EXTS.has(ext)) {
    return file.size <= NATIVE_QUICKLOOK_THUMB_MAX_BYTES;
  }
  return false;
}

/**
 * Generates a compact JPEG preview thumbnail (`<= 320px`) natively from a local
 * file path on macOS (supports HEIC/HEIF, DNG/RAW, PSD, TIFF, Office/iWork/3D,
 * and standard rasters). Returns `null` cleanly on other platforms or unsupported formats.
 */
export async function generateUploadThumbnailFromPath(
  sourcePath: string,
  fileName: string,
  mime: string
): Promise<Uint8Array | null> {
  if (!isMacTauriRuntime() || !sourcePath) return null;
  const ext = getFileExtension(fileName);
  const mimeLower = (mime || "").toLowerCase();
  const isImageLike =
    mimeLower.startsWith("image/") ||
    IMAGE_EXTS.has(ext) ||
    ext === "heic" ||
    ext === "heif" ||
    UNRENDERABLE_IMAGE_EXTS.has(ext) ||
    QUICKLOOK_PREVIEW_EXTS.has(ext) ||
    NATIVE_QUICKLOOK_THUMB_EXTS.has(ext);
  if (!isImageLike || ext === "svg" || mimeLower === "image/svg+xml") {
    return null;
  }
  try {
    const convertedPath = await invoke<string | null>("convert_image_for_preview", {
      sourcePath,
      maxDimension: THUMB_MAX_DIMENSION,
    });
    if (!convertedPath) return null;
    const raw = await invoke<ArrayBuffer | Uint8Array | number[]>("read_file_prefix", {
      path: convertedPath,
      maxBytes: 512 * 1024,
    });
    const bytes = toUint8Array(raw) ?? (Array.isArray(raw) ? new Uint8Array(raw) : null);
    return bytes && isValidRasterImageBytes(bytes) ? bytes : null;
  } catch {
    return null;
  }
}

/**
 * Generates a compact JPEG preview thumbnail (`<= 320px`) for newly uploaded
 * images or browser-playable videos. Never throws — returns `null` cleanly
 * for unsupported codecs or oversized files so uploads never block.
 */
export async function generateUploadThumbnail(
  file: Blob,
  fileName: string,
  mime: string
): Promise<Uint8Array | null> {
  if (file.size <= 0 || file.size > UPLOAD_THUMB_MAX_BYTES) return null;
  const ext = getFileExtension(fileName);
  const mimeLower = (mime || "").toLowerCase();

  if (
    BROWSER_THUMB_IMAGE_EXTS.has(ext) ||
    (mimeLower.startsWith("image/") &&
      mimeLower !== "image/svg+xml" &&
      !UNRENDERABLE_IMAGE_EXTS.has(ext) &&
      ext !== "heic" &&
      ext !== "heif")
  ) {
    return renderImageBlobToThumbBytes(file);
  }

  if (
    BROWSER_THUMB_VIDEO_EXTS.has(ext) ||
    mimeLower === "video/mp4" ||
    mimeLower === "video/webm" ||
    mimeLower === "video/quicktime"
  ) {
    return renderVideoFileToThumbBytes(file);
  }

  return null;
}

import { convertFileSrc, invoke } from "@tauri-apps/api/core";
// Runtime session cache (`channelId:messageId` -> asset:// or blob: URL, or `null` if confirmed missing).
const MAX_THUMB_CACHE_ENTRIES =
  typeof navigator !== "undefined" && /Android|iPhone|iPad|iPod/i.test(navigator.userAgent)
    ? 600
    : 1500;
const MAX_LEGACY_QUEUE_LEN = 64;
const thumbMemoryCache = new Map<string, string | null>();
const inflightThumbKeys = new Set<string>();
const activeThumbKeys = new Set<string>();
const failedThumbRetryAt = new Map<string, number>();
const createdBlobUrls = new Set<string>();
const cacheClearListeners = new Set<() => void>();
const thumbResolvedListeners = new Set<
  (channelId: string, messageId: number, url: string) => void
>();
let previewCleanupScheduled = false;

function schedulePreviewCacheCleanup(): void {
  if (previewCleanupScheduled || !isTauriRuntime()) return;
  previewCleanupScheduled = true;
  void invoke("cleanup_preview_cache", {}).catch(() => {});
}

export function subscribeThumbnailResolved(
  listener: (channelId: string, messageId: number, url: string) => void
): () => void {
  thumbResolvedListeners.add(listener);
  return () => {
    thumbResolvedListeners.delete(listener);
  };
}

function notifyThumbnailResolved(channelId: string, messageId: number, url: string): void {
  for (const listener of thumbResolvedListeners) {
    try {
      listener(channelId, messageId, url);
    } catch {
      // ignore listener errors
    }
  }
}

function markThumbRetryBackoff(key: string, delayMs: number): void {
  failedThumbRetryAt.set(key, Date.now() + delayMs);
}

export function subscribeThumbnailCacheClear(listener: () => void): () => void {
  cacheClearListeners.add(listener);
  return () => {
    cacheClearListeners.delete(listener);
  };
}

function revokeIfOwnedBlobUrl(url: string | null | undefined): void {
  if (!url || !createdBlobUrls.has(url)) return;
  createdBlobUrls.delete(url);
  if (typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    URL.revokeObjectURL(url);
  }
}

function setThumbCacheEntry(key: string, value: string | null): void {
  if (thumbMemoryCache.has(key)) {
    const prev = thumbMemoryCache.get(key);
    if (prev !== value) revokeIfOwnedBlobUrl(prev);
    thumbMemoryCache.delete(key);
  }
  thumbMemoryCache.set(key, value);
  while (thumbMemoryCache.size > MAX_THUMB_CACHE_ENTRIES) {
    const oldestKey = thumbMemoryCache.keys().next().value;
    if (oldestKey === undefined) break;
    const oldestVal = thumbMemoryCache.get(oldestKey);
    thumbMemoryCache.delete(oldestKey);
    revokeIfOwnedBlobUrl(oldestVal);
  }
}

function thumbCacheKey(channelId: string, messageId: number): string {
  return `${channelId}:${messageId}`;
}

export function getCachedThumbnailUrl(
  file: Pick<TeleFile, "channelId" | "messageId" | "thumbnailUrl">
): string | undefined {
  if (file.thumbnailUrl) return file.thumbnailUrl;
  if (!file.messageId) return undefined;
  const key = thumbCacheKey(file.channelId, file.messageId);
  if (!thumbMemoryCache.has(key)) return undefined;
  const cached = thumbMemoryCache.get(key) ?? null;
  // Touch entry for LRU ordering
  thumbMemoryCache.delete(key);
  thumbMemoryCache.set(key, cached);
  return cached ?? undefined;
}

export function clearThumbnailMemoryCache(): void {
  if (typeof URL !== "undefined" && typeof URL.revokeObjectURL === "function") {
    for (const url of createdBlobUrls) {
      URL.revokeObjectURL(url);
    }
  }
  createdBlobUrls.clear();
  thumbMemoryCache.clear();
  inflightThumbKeys.clear();
  activeThumbKeys.clear();
  failedThumbRetryAt.clear();
  for (const listener of cacheClearListeners) {
    try {
      listener();
    } catch {
      // ignore listener errors
    }
  }
}

export function invalidateThumbnailCache(
  file: Pick<TeleFile, "channelId" | "messageId">
): void {
  if (!file.messageId) return;
  setThumbCacheEntry(thumbCacheKey(file.channelId, file.messageId), null);
}

async function renderPdfBytesToThumbBytes(bytes: Uint8Array): Promise<Uint8Array | null> {
  if (typeof window === "undefined" || typeof document === "undefined") return null;
  const pdfjs = await loadPdfJs().catch(() => null);
  if (!pdfjs) return null;
  let doc: any = null;
  let page: any = null;
  const canvas = document.createElement("canvas");
  try {
    const copy = new Uint8Array(bytes.length);
    copy.set(bytes);
    const loadTask = pdfjs.getDocument({
      data: copy,
      disableRange: true,
      disableStream: true,
      disableAutoFetch: true,
      isEvalSupported: false,
    });
    doc = await loadTask.promise;
    page = await doc.getPage(1);
    const baseVp = page.getViewport({ scale: 1 });
    const scale = Math.min(1.5, THUMB_MAX_DIMENSION / Math.max(baseVp.width || 1, baseVp.height || 1));
    const vp = page.getViewport({ scale: Math.max(0.2, scale) });

    canvas.width = Math.max(1, Math.round(vp.width));
    canvas.height = Math.max(1, Math.round(vp.height));
    const ctx = canvas.getContext("2d");
    if (!ctx) return null;

    ctx.fillStyle = "#ffffff";
    ctx.fillRect(0, 0, canvas.width, canvas.height);

    await page.render({ canvasContext: ctx, viewport: vp }).promise;
    return await canvasToJpegBytes(canvas);
  } catch {
    return null;
  } finally {
    canvas.width = 0;
    canvas.height = 0;
    try {
      page?.cleanup?.();
    } catch {
      // ignore cleanup errors
    }
    try {
      await doc?.destroy?.();
    } catch {
      // ignore cleanup errors
    }
  }
}

/**
 * Persists raw JPEG thumbnail bytes to Tauri `preview_cache` (or an in-memory
 * Blob URL in browser mode) and updates the session cache immediately.
 */
export async function seedThumbnailCache(
  channelId: string,
  messageId: number,
  bytes: Uint8Array
): Promise<string | null> {
  if (!messageId || messageId <= 0 || !isValidRasterImageBytes(bytes)) return null;
  const key = thumbCacheKey(channelId, messageId);

  if (isTauriRuntime()) {
    try {
      const targetPath = await invoke<string>("get_preview_cache_path", {
        fileName: thumbnailCacheFilename(channelId, messageId),
      });
      await writeDownloadChunk(targetPath, bytes, false);
      await finalizeDownloadFile(targetPath);
      const url = convertFileSrc(targetPath);
      setThumbCacheEntry(key, url);
      failedThumbRetryAt.delete(key);
      notifyThumbnailResolved(channelId, messageId, url);
      return url;
    } catch {
      // Fallback to in-memory Blob URL below if cache write fails
    }
  }

  if (typeof URL !== "undefined" && typeof Blob !== "undefined") {
    const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: "image/jpeg" }));
    createdBlobUrls.add(url);
    setThumbCacheEntry(key, url);
    failedThumbRetryAt.delete(key);
    notifyThumbnailResolved(channelId, messageId, url);
    return url;
  }

  return null;
}

// Shared bounded concurrency runner for legacy image downscaling fallbacks.
let activeLegacyWorkers = 0;
const legacyQueue: Array<{ key: string; isCancelled: () => boolean; run: () => Promise<void> }> = [];

function enqueueLegacyThumbWork(
  key: string,
  isCancelled: () => boolean,
  run: () => Promise<void>
): void {
  // Drop stale cancelled entries so fast scrolling never accumulates closures/messages.
  for (let i = legacyQueue.length - 1; i >= 0; i--) {
    if (legacyQueue[i].isCancelled()) {
      const removed = legacyQueue.splice(i, 1)[0];
      inflightThumbKeys.delete(removed.key);
    }
  }
  if (legacyQueue.length >= MAX_LEGACY_QUEUE_LEN) {
    inflightThumbKeys.delete(key);
    return;
  }
  legacyQueue.push({ key, isCancelled, run });
  drainLegacyQueue();
}

function drainLegacyQueue(): void {
  while (activeLegacyWorkers < LEGACY_THUMB_CONCURRENCY && legacyQueue.length > 0) {
    const next = legacyQueue.shift()!;
    if (next.isCancelled()) {
      inflightThumbKeys.delete(next.key);
      continue;
    }
    activeLegacyWorkers++;
    void next.run().finally(() => {
      activeLegacyWorkers--;
      drainLegacyQueue();
    });
  }
}

async function resolveFromLocalDiskCache(file: TeleFile): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  try {
    const destThumbName = thumbnailCacheFilename(file.channelId, file.messageId);
    const thumbPath = await invoke<string | null>("check_preview_cache", {
      fileName: destThumbName,
    });
    if (thumbPath) {
      return convertFileSrc(thumbPath);
    }

    // Reuse an already-downloaded full preview or offline copy locally (0 network bytes).
    if (isMacTauriRuntime() && isNativeMacThumbCandidate(file)) {
      const safeName = file.name.replace(/[/\\?%*:|"<>]/g, "_").trim() || "file.bin";
      let localSourcePath = await invoke<string | null>("check_preview_cache", {
        fileName: `${file.id}_${safeName}`,
      }).catch(() => null);
      if (!localSourcePath && file.offline) {
        const offlineMod = await import("../storage/offlineStorage").catch(() => null);
        if (offlineMod && (await offlineMod.isCachedOffline(file.id).catch(() => false))) {
          localSourcePath = await offlineMod.getOfflineFilePath(file.id).catch(() => null);
        }
      }
      if (localSourcePath) {
        const convertedPath = await invoke<string | null>("convert_image_for_preview", {
          sourcePath: localSourcePath,
          maxDimension: THUMB_MAX_DIMENSION,
          destFileName: destThumbName,
          deleteSource: false,
        }).catch(() => null);
        if (convertedPath) {
          return convertFileSrc(convertedPath);
        }
      }
    }
  } catch (err) {
    warnThumbOnce("local cache lookup failed", err);
  }
  return null;
}

function toUint8Array(raw: unknown): Uint8Array | null {
  if (!raw) return null;
  if (raw instanceof Uint8Array) return raw;
  if (raw instanceof ArrayBuffer) return new Uint8Array(raw);
  if (typeof raw === "string") return null;
  if (ArrayBuffer.isView(raw)) {
    return new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength);
  }
  return null;
}

/**
 * Resolves thumbnails for a batch of visible Grid items:
 * 1. Reuses in-memory and `$APPLOCALDATA/preview_cache` hits with zero network RPCs.
 * 2. Batches Telegram `getMessages` (`<= 20` IDs/RPC) and downloads compact `doc.thumbs`/`photo.sizes`.
 * 3. Falls back safely (`<= 3 MiB` raster images, 2-worker limit) when legacy uploads lack `doc.thumbs`.
 */
export function requestFileThumbnails(
  files: TeleFile[],
  onResolved: (fileId: string, url: string) => void
): () => void {
  schedulePreviewCacheCleanup();
  let cancelled = false;
  const seenKeys = new Set<string>();
  const now = Date.now();

  const candidates = files.filter((file) => {
    if (!isThumbnailEligible(file)) return false;
    const key = thumbCacheKey(file.channelId, file.messageId);
    if (seenKeys.has(key)) return false;
    if (thumbMemoryCache.has(key)) {
      const existing = thumbMemoryCache.get(key);
      if (existing) onResolved(file.id, existing);
      return false;
    }
    const retryAt = failedThumbRetryAt.get(key);
    if (retryAt !== undefined && now < retryAt) return false;
    if (inflightThumbKeys.has(key)) return false;
    seenKeys.add(key);
    return true;
  });

  if (candidates.length === 0) {
    return () => {
      cancelled = true;
    };
  }

  for (const file of candidates) {
    inflightThumbKeys.add(thumbCacheKey(file.channelId, file.messageId));
  }

  void (async () => {
    try {
      const uncachedByChannel = new Map<string, TeleFile[]>();

      const DISK_CHECK_CONCURRENCY = 16;
      for (let i = 0; i < candidates.length && !cancelled; i += DISK_CHECK_CONCURRENCY) {
        const batch = candidates.slice(i, i + DISK_CHECK_CONCURRENCY);
        await Promise.all(
          batch.map(async (file) => {
            const key = thumbCacheKey(file.channelId, file.messageId);
            const localUrl = await resolveFromLocalDiskCache(file);
            if (localUrl) {
              setThumbCacheEntry(key, localUrl);
              failedThumbRetryAt.delete(key);
              inflightThumbKeys.delete(key);
              notifyThumbnailResolved(file.channelId, file.messageId, localUrl);
              if (!cancelled) onResolved(file.id, localUrl);
              return;
            }
            if (cancelled) {
              inflightThumbKeys.delete(key);
              return;
            }
            const list = uncachedByChannel.get(file.channelId) ?? [];
            list.push(file);
            uncachedByChannel.set(file.channelId, list);
          })
        );
      }

      if (cancelled || uncachedByChannel.size === 0) return;

      // Pure native Rust path (zero GramJS, zero JS chunk IPC, pure TL Layer 233).
      if (
        getMtprotoBackendMode() === "rust" &&
        (await isNativeMtprotoAvailable())
      ) {
        const creds = getActiveNativeCredentials();
        if (creds) {
          for (const [channelId, channelFiles] of uncachedByChannel.entries()) {
            if (cancelled) break;
            let ref = getCachedNativeChannelRef(channelId);
            if (!ref) {
              for (const folder of [0, 1]) {
                const channels = await listChannelsNative(creds, 200, folder).catch(() => []);
                for (const info of channels) {
                  cacheNativeChannelRef(info);
                  if (canonicalChannelId(info.channelId) === canonicalChannelId(channelId)) {
                    ref = { channelId: info.channelId, accessHash: info.accessHash };
                  }
                }
                if (ref) break;
              }
            }
            if (!ref) {
              for (const f of channelFiles) {
                inflightThumbKeys.delete(thumbCacheKey(f.channelId, f.messageId));
              }
              continue;
            }
            let cursor = 0;
            const workers = Array.from(
              { length: Math.min(3, channelFiles.length) },
              async () => {
                while (!cancelled) {
                  const idx = cursor++;
                  if (idx >= channelFiles.length) break;
                  const file = channelFiles[idx];
                  const key = thumbCacheKey(file.channelId, file.messageId);
                  if (cancelled) {
                    if (!activeThumbKeys.has(key)) inflightThumbKeys.delete(key);
                    break;
                  }
                  const canProceed = await yieldIfMtprotoBusy(() => cancelled);
                  if (!canProceed) {
                    inflightThumbKeys.delete(key);
                    continue;
                  }
                  activeThumbKeys.add(key);
                  try {
                    const path = await generateThumbnailToCacheNative(
                      creds,
                      ref,
                      file.messageId,
                      file.name,
                      thumbnailCacheFilename(file.channelId, file.messageId),
                      THUMB_MAX_DIMENSION
                    );
                    if (path) {
                      const url = convertFileSrc(path);
                      setThumbCacheEntry(key, url);
                      failedThumbRetryAt.delete(key);
                      notifyThumbnailResolved(file.channelId, file.messageId, url);
                      if (!cancelled) onResolved(file.id, url);
                    } else {
                      markThumbRetryBackoff(key, UNSUPPORTED_RETRY_BACKOFF_MS);
                    }
                  } catch (err) {
                    warnThumbOnce(`native rust thumb failed for ${file.name}`, err);
                    markThumbRetryBackoff(key, TRANSIENT_RETRY_BACKOFF_MS);
                  } finally {
                    activeThumbKeys.delete(key);
                    inflightThumbKeys.delete(key);
                  }
                }
              }
            );
            await Promise.all(workers);
            if (cancelled) {
              for (let idx = cursor; idx < channelFiles.length; idx++) {
                const f = channelFiles[idx];
                inflightThumbKeys.delete(thumbCacheKey(f.channelId, f.messageId));
              }
            }
          }
          return;
        }
      }
      if (getMtprotoBackendMode() === "rust") {
        for (const channelFiles of uncachedByChannel.values()) {
          for (const f of channelFiles) {
            inflightThumbKeys.delete(thumbCacheKey(f.channelId, f.messageId));
          }
        }
        return;
      }

      const { getClient, reassertGramJsLayer } = await import("../telegram/client");
      const client = getClient();
      if (!client.connected) {
        await client.connect().catch(() => {});
      }

      for (const [channelId, channelFiles] of uncachedByChannel.entries()) {
        if (cancelled) break;
        const peer = await client.getInputEntity(canonicalChannelId(channelId)).catch(() => null);
        if (!peer) {
          for (const f of channelFiles) {
            inflightThumbKeys.delete(thumbCacheKey(f.channelId, f.messageId));
          }
          continue;
        }

        for (let offset = 0; offset < channelFiles.length && !cancelled; offset += THUMB_BATCH_SIZE) {
          let slice = channelFiles.slice(offset, offset + THUMB_BATCH_SIZE);

          // Fast native Rust thumbnail batch when the experimental Rust engine is active.
          if (
            getMtprotoBackendMode() === "rust" &&
            (await isNativeMtprotoAvailable())
          ) {
            const creds = getActiveNativeCredentials();
            const rawPeer: any = peer;
            if (creds && rawPeer?.channelId != null && rawPeer?.accessHash != null) {
              try {
                const nativeThumbs = await fetchThumbnailsNative(
                  creds,
                  {
                    channelId: rawPeer.channelId.toString(),
                    accessHash: rawPeer.accessHash.toString(),
                  },
                  slice.map((f) => f.messageId)
                );
                const resolvedIds = new Set<number>();
                for (const item of nativeThumbs) {
                  if (!item.bytes || item.bytes.length === 0) continue;
                  const f = slice.find((sf) => Number(sf.messageId) === Number(item.messageId));
                  if (!f) continue;
                  const rawBytes = new Uint8Array(item.bytes);
                  if (!isValidRasterImageBytes(rawBytes)) continue;
                  const url = await seedThumbnailCache(f.channelId, f.messageId, rawBytes);
                  if (url) {
                    if (!cancelled) onResolved(f.id, url);
                    inflightThumbKeys.delete(thumbCacheKey(f.channelId, f.messageId));
                    resolvedIds.add(Number(f.messageId));
                  }
                }
                slice = slice.filter((f) => !resolvedIds.has(Number(f.messageId)));
                if (slice.length === 0) continue;
              } catch {
                // Fall back seamlessly to GramJS batch below.
              }
            }
          }

          let messages: any[] = [];
          try {
            messages = await client.getMessages(peer, {
              ids: slice.map((f) => f.messageId),
            });
          } catch (err) {
            if (isTlLayerMismatchError(err)) {
              void reassertGramJsLayer();
            }
            warnThumbOnce("getMessages batch failed", err);
            for (const f of slice) {
              const fk = thumbCacheKey(f.channelId, f.messageId);
              markThumbRetryBackoff(fk, TRANSIENT_RETRY_BACKOFF_MS);
              inflightThumbKeys.delete(fk);
            }
            continue;
          }

          const byMsgId = new Map<number, any>();
          for (const msg of messages) {
            if (msg?.id) byMsgId.set(Number(msg.id), msg);
          }

          for (const file of slice) {
            const key = thumbCacheKey(file.channelId, file.messageId);
            if (cancelled) {
              if (!activeThumbKeys.has(key)) inflightThumbKeys.delete(key);
              continue;
            }
            const msg = byMsgId.get(Number(file.messageId));
            if (!msg?.media) {
              setThumbCacheEntry(key, null);
              inflightThumbKeys.delete(key);
              continue;
            }

            const bestThumb = pickBestTelegramThumb(msg.media);
            const canLegacyRaster =
              (!file.segments || file.segments.length <= 1) && isLegacyRasterThumbCandidate(file);
            const canLegacyVideo =
              !canLegacyRaster &&
              (!file.segments || file.segments.length <= 1) &&
              isLegacyVideoThumbCandidate(file);
            const canPdf =
              !canLegacyRaster &&
              !canLegacyVideo &&
              (!file.segments || file.segments.length <= 1) &&
              isPdfThumbCandidate(file);
            const canNativeMac =
              !canLegacyRaster &&
              !canLegacyVideo &&
              !canPdf &&
              (!file.segments || file.segments.length <= 1) &&
              isNativeMacThumbCandidate(file);
            const hasLegacyGenerator =
              canLegacyRaster || canLegacyVideo || canPdf || canNativeMac;

            // Skip low-res stripped preview when full raster downscale is cheap & crisp.
            const preferLegacyOverStripped =
              bestThumb && getThumbClassName(bestThumb) === "PhotoStrippedSize" && canLegacyRaster;

            if (bestThumb && !preferLegacyOverStripped) {
              activeThumbKeys.add(key);
              try {
                // Pass `.type` string so GramJS matches `PhotoSizeProgressive` too.
                const thumbParam =
                  typeof bestThumb.type === "string" && bestThumb.type ? bestThumb.type : bestThumb;
                const raw = await client.downloadMedia(msg, { thumb: thumbParam } as any);
                const bytes = toUint8Array(raw);
                if (bytes && isValidRasterImageBytes(bytes)) {
                  const url = await seedThumbnailCache(file.channelId, file.messageId, bytes);
                  if (url) {
                    if (!cancelled) onResolved(file.id, url);
                    continue;
                  }
                }
              } catch {
                // Fall through to legacy generation when applicable
              } finally {
                activeThumbKeys.delete(key);
                if (!hasLegacyGenerator || cancelled) {
                  inflightThumbKeys.delete(key);
                }
              }
            }

            if (cancelled) {
              inflightThumbKeys.delete(key);
              continue;
            }

            if (hasLegacyGenerator) {
              enqueueLegacyThumbWork(
                key,
                () => cancelled,
                async () => {
                  if (cancelled) {
                    inflightThumbKeys.delete(key);
                    return;
                  }
                  const canProceed = await yieldIfMtprotoBusy(() => cancelled);
                  if (!canProceed) {
                    inflightThumbKeys.delete(key);
                    return;
                  }
                  activeThumbKeys.add(key);
                  try {
                    const raw = await client.downloadMedia(msg, {});
                    const bytes = toUint8Array(raw);
                    if (!bytes || bytes.length === 0) {
                      markThumbRetryBackoff(key, TRANSIENT_RETRY_BACKOFF_MS);
                      return;
                    }
                    // Once bytes have been downloaded, ALWAYS convert & persist to disk
                    // even if the initiating scroll batch was cancelled, so work is never wasted
                    // and thumbMemoryCache is never poisoned with null.
                    if (canNativeMac && isTauriRuntime()) {
                      const safeChannel = String(file.channelId || "default").replace(
                        /[^a-zA-Z0-9_-]/g,
                        "_"
                      );
                      const safeExt =
                        getFileExtension(file.name).replace(/[^a-z0-9]/g, "") || "bin";
                      const rawCachePath = await invoke<string>("get_preview_cache_path", {
                        fileName: `thumb_src_${safeChannel}_${file.messageId}.${safeExt}`,
                      });
                      await writeDownloadChunk(rawCachePath, bytes, false);
                      await finalizeDownloadFile(rawCachePath);
                      const convertedPath = await invoke<string | null>(
                        "convert_image_for_preview",
                        {
                          sourcePath: rawCachePath,
                          maxDimension: THUMB_MAX_DIMENSION,
                          destFileName: thumbnailCacheFilename(file.channelId, file.messageId),
                          deleteSource: true,
                        }
                      );
                      if (convertedPath) {
                        const url = convertFileSrc(convertedPath);
                        setThumbCacheEntry(key, url);
                        failedThumbRetryAt.delete(key);
                        notifyThumbnailResolved(file.channelId, file.messageId, url);
                        if (!cancelled) onResolved(file.id, url);
                        return;
                      }
                      markThumbRetryBackoff(key, UNSUPPORTED_RETRY_BACKOFF_MS);
                      return;
                    }

                    let thumbBytes: Uint8Array | null = null;
                    if (canLegacyRaster) {
                      const blob = new Blob([bytes as BlobPart], { type: file.mime || "image/jpeg" });
                      thumbBytes = await renderImageBlobToThumbBytes(blob);
                      if (!thumbBytes && bytes.length <= 150 * 1024 && isValidRasterImageBytes(bytes)) {
                        thumbBytes = bytes;
                      }
                    } else if (canLegacyVideo) {
                      const ext = getFileExtension(file.name);
                      const inferredVideoMime =
                        file.mime && file.mime.startsWith("video/")
                          ? file.mime
                          : ext === "mov"
                            ? "video/quicktime"
                            : ext === "webm"
                              ? "video/webm"
                              : "video/mp4";
                      thumbBytes = await renderVideoFileToThumbBytes(
                        new Blob([bytes as BlobPart], { type: inferredVideoMime })
                      );
                    } else if (canPdf) {
                      thumbBytes = await renderPdfBytesToThumbBytes(bytes);
                    }

                    if (thumbBytes) {
                      const url = await seedThumbnailCache(file.channelId, file.messageId, thumbBytes);
                      if (url) {
                        if (!cancelled) onResolved(file.id, url);
                        return;
                      }
                    }
                    markThumbRetryBackoff(key, UNSUPPORTED_RETRY_BACKOFF_MS);
                  } catch (err) {
                    if (isTlLayerMismatchError(err)) {
                      void import("../telegram/client").then((m) => m.reassertGramJsLayer());
                    }
                    warnThumbOnce(`legacy thumb failed for ${file.name}`, err);
                    markThumbRetryBackoff(key, TRANSIENT_RETRY_BACKOFF_MS);
                  } finally {
                    activeThumbKeys.delete(key);
                    inflightThumbKeys.delete(key);
                  }
                }
              );
            } else {
              markThumbRetryBackoff(key, UNSUPPORTED_RETRY_BACKOFF_MS);
              inflightThumbKeys.delete(key);
            }
          }
        }
      }
    } catch {
      for (const file of candidates) {
        const key = thumbCacheKey(file.channelId, file.messageId);
        if (!activeThumbKeys.has(key)) inflightThumbKeys.delete(key);
      }
    }
  })();

  return () => {
    cancelled = true;
    for (const file of candidates) {
      const key = thumbCacheKey(file.channelId, file.messageId);
      if (!thumbMemoryCache.has(key) && !activeThumbKeys.has(key)) {
        inflightThumbKeys.delete(key);
      }
    }
  };
}

