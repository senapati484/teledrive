import { isDeviceCharging } from "@/lib/runtime/androidBackground";
import { isLowMemoryPressure, subscribeLowMemory } from "@/lib/runtime/memoryGuard";
import {
  detectFacesInBase64,
  detectFacesInImageElement,
  detectFacesInLocalFile,
  isLocalFaceDetectionSupported,
  isPhotoCandidateForFaces,
} from "./faceDetector";
export { isPhotoCandidateForFaces };
import { getMediaStatusesForChannel, saveFacesForFile } from "./localFaceStore";
import type { FaceDetectionResult, StoredFaceRecord } from "./types";
import type { TeleFile } from "@/lib/types";

export const DEFAULT_FACE_SCAN_BATCH_SIZE = 5;
const YIELD_MS_BETWEEN_ITEMS = 60;

export interface FaceScanCandidate {
  fileId: string;
  messageId: number;
  localPath: string;
}

export interface FaceScanProgress {
  scanned: number;
  total: number;
  facesFound: number;
  stoppedReason: "complete" | "cancelled" | "low_memory" | "not_charging" | "unsupported";
}

function yieldBriefly(ms = YIELD_MS_BETWEEN_ITEMS): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

/**
 * Lightweight, battery- and RAM-friendly local face scanner.
 *
 * - Processes at most `batchSize` already-local files per pass (default 5)
 * - Yields between items so UI stays responsive and CPU stays cool
 * - Skips files already recorded in `media_status` v2 (resumable!)
 * - Aborts immediately on Android `onTrimMemory` / `onLowMemory`
 * - Respects `chargingOnly` so mobile battery isn't drained
 */
export async function runLightweightLocalFaceScan(params: {
  channelId: string;
  candidates: FaceScanCandidate[];
  batchSize?: number;
  chargingOnly?: boolean;
  includeCrops?: boolean;
  signal?: AbortSignal;
  onProgress?: (progress: FaceScanProgress) => void;
}): Promise<FaceScanProgress> {
  const {
    channelId,
    candidates,
    batchSize = DEFAULT_FACE_SCAN_BATCH_SIZE,
    chargingOnly = true,
    includeCrops = true,
    signal,
    onProgress,
  } = params;

  if (!isLocalFaceDetectionSupported()) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "unsupported" };
  }
  if (isLowMemoryPressure()) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "low_memory" };
  }
  if (chargingOnly && !(await isDeviceCharging())) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "not_charging" };
  }

  let abortedForMemory = false;
  const unsubMem = subscribeLowMemory(() => {
    abortedForMemory = true;
  });

  try {
    const existing = await getMediaStatusesForChannel(channelId);
    const doneIds = new Set(existing.map((s) => s.fileId));
    const pending = candidates
      .filter((c) => c.localPath && !doneIds.has(c.fileId))
      .slice(0, Math.max(1, batchSize));

    let scanned = 0;
    let facesFound = 0;
    const now = Date.now();

    for (const item of pending) {
      if (signal?.aborted) {
        return {
          scanned,
          total: pending.length,
          facesFound,
          stoppedReason: "cancelled",
        };
      }
      if (abortedForMemory || isLowMemoryPressure()) {
        return {
          scanned,
          total: pending.length,
          facesFound,
          stoppedReason: "low_memory",
        };
      }
      if (chargingOnly && !(await isDeviceCharging())) {
        return {
          scanned,
          total: pending.length,
          facesFound,
          stoppedReason: "not_charging",
        };
      }

      const detection = detectFacesInLocalFile(item.localPath, { includeCrops });
      if (detection.supported && !detection.error) {
        const records: StoredFaceRecord[] = detection.faces.map((face, idx) => ({
          id: `${item.fileId}_f${idx}`,
          channelId,
          fileId: item.fileId,
          messageId: item.messageId,
          bbox: {
            x: face.x,
            y: face.y,
            width: face.width,
            height: face.height,
          },
          confidence: face.confidence,
          qualityScore: face.qualityScore ?? 0.5,
          ...(face.cropDataUrl ? { faceCrop: face.cropDataUrl } : {}),
          ...(face.embedding ? { embedding: face.embedding } : {}),
          kernelId: null,
          clusterId: null,
          indexedAt: now,
        }));
        await saveFacesForFile(channelId, item.fileId, records, item.messageId);
        facesFound += records.length;
      } else if (detection.error) {
        // Record terminal failure as skipped so subsequent batches do not re-decode forever.
        await saveFacesForFile(channelId, item.fileId, [], item.messageId);
      }

      scanned++;
      onProgress?.({
        scanned,
        total: pending.length,
        facesFound,
        stoppedReason: "complete",
      });
      await yieldBriefly();
    }

    return {
      scanned,
      total: pending.length,
      facesFound,
      stoppedReason: "complete",
    };
  } finally {
    unsubMem();
  }
}

async function fetchUrlAsDataUrl(url: string, signal?: AbortSignal): Promise<string | null> {
  try {
    const res = await fetch(url, signal ? { signal } : undefined);
    if (!res.ok) return null;
    const blob = await res.blob();
    if (signal?.aborted) return null;
    return await new Promise<string | null>((resolve) => {
      const reader = new FileReader();
      const onAbort = () => {
        try {
          reader.abort();
        } catch {
          // ignore
        }
        resolve(null);
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      reader.onloadend = () => {
        signal?.removeEventListener("abort", onAbort);
        resolve(typeof reader.result === "string" ? reader.result : null);
      };
      reader.onerror = () => {
        signal?.removeEventListener("abort", onAbort);
        resolve(null);
      };
      reader.readAsDataURL(blob);
    });
  } catch {
    return null;
  }
}

async function detectFromThumbUrl(
  url: string,
  signal?: AbortSignal
): Promise<FaceDetectionResult> {
  const hasAndroidBridge =
    typeof window !== "undefined" &&
    Boolean((window as unknown as { AndroidFaces?: { detectFacesFromBase64?: unknown } }).AndroidFaces?.detectFacesFromBase64);
  let dataUrl: string | null = null;
  if (hasAndroidBridge) {
    dataUrl = await fetchUrlAsDataUrl(url, signal);
    if (dataUrl) {
      const androidRes = detectFacesInBase64(dataUrl);
      if (androidRes.supported && androidRes.engine !== "none") {
        return androidRes;
      }
    }
  }
  if (signal?.aborted) {
    return { supported: true, engine: "none", faces: [], error: "aborted" };
  }
  if (typeof Image === "undefined") {
    return { supported: false, engine: "none", faces: [] };
  }
  const img = new Image();
  img.crossOrigin = "anonymous";
  const loaded = await new Promise<boolean>((resolve) => {
    const onAbort = () => {
      img.onload = null;
      img.onerror = null;
      img.src = "";
      resolve(false);
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    img.onload = () => {
      signal?.removeEventListener("abort", onAbort);
      resolve(true);
    };
    img.onerror = () => {
      signal?.removeEventListener("abort", onAbort);
      resolve(false);
    };
    img.src = dataUrl ?? url;
  });
  try {
    if (!loaded) {
      return {
        supported: true,
        engine: "none",
        faces: [],
        error: signal?.aborted ? "aborted" : "decode_failed",
      };
    }
    return detectFacesInImageElement(img, { includeCrops: true });
  } finally {
    img.onload = null;
    img.onerror = null;
    img.src = "";
  }
}

/**
 * Indexes already-uploaded unencrypted Telegram images by scanning ONLY their
 * lightweight cached/Telegram thumbnails (<= 320px). Never downloads full-size
 * 5MB photos and never sends face data to any server.
 *
 * Resumable via `media_status` v2 so stopping or hitting low memory picks up
 * where the previous pass left off.
 */
export async function runRemoteThumbnailFaceScan(params: {
  channelId: string;
  files: TeleFile[];
  batchSize?: number;
  chargingOnly?: boolean;
  signal?: AbortSignal;
  onProgress?: (progress: FaceScanProgress) => void;
}): Promise<FaceScanProgress> {
  const {
    channelId,
    files,
    batchSize = 20,
    chargingOnly = false,
    signal,
    onProgress,
  } = params;

  if (!isLocalFaceDetectionSupported()) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "unsupported" };
  }
  if (isLowMemoryPressure()) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "low_memory" };
  }
  if (chargingOnly && !(await isDeviceCharging())) {
    return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "not_charging" };
  }

  let abortedForMemory = false;
  const unsubMem = subscribeLowMemory(() => {
    abortedForMemory = true;
  });

  try {
    const existing = await getMediaStatusesForChannel(channelId);
    const doneIds = new Set(existing.map((s) => s.fileId));
    const pending = files
      .filter((f) => isPhotoCandidateForFaces(f) && !doneIds.has(f.id))
      .slice(0, Math.max(1, batchSize));

    if (pending.length === 0) {
      return { scanned: 0, total: 0, facesFound: 0, stoppedReason: "complete" };
    }

    const { requestFileThumbnails } = await import("@/lib/files/thumbnails");
    const thumbUrls = new Map<string, string>();
    await new Promise<void>((resolve) => {
      let settled = false;
      let cancel: (() => void) | null = null;
      let unsubMemInner: (() => void) | null = null;
      const finish = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        signal?.removeEventListener("abort", onAbort);
        unsubMemInner?.();
        cancel?.();
        resolve();
      };
      const onAbort = () => finish();
      const timer = setTimeout(finish, 18_000);
      signal?.addEventListener("abort", onAbort, { once: true });
      unsubMemInner = subscribeLowMemory(() => {
        abortedForMemory = true;
        finish();
      });
      cancel = requestFileThumbnails(pending, (fileId, url) => {
        thumbUrls.set(fileId, url);
        if (thumbUrls.size >= pending.length || signal?.aborted || abortedForMemory) {
          finish();
        }
      });
      if (signal?.aborted || abortedForMemory) finish();
    });

    let scanned = 0;
    let facesFound = 0;
    const now = Date.now();

    for (const file of pending) {
      if (signal?.aborted) {
        return { scanned, total: pending.length, facesFound, stoppedReason: "cancelled" };
      }
      if (abortedForMemory || isLowMemoryPressure()) {
        return { scanned, total: pending.length, facesFound, stoppedReason: "low_memory" };
      }
      if (chargingOnly && !(await isDeviceCharging())) {
        return { scanned, total: pending.length, facesFound, stoppedReason: "not_charging" };
      }

      const thumbUrl = thumbUrls.get(file.id);
      if (thumbUrl) {
        const detection = await detectFromThumbUrl(thumbUrl, signal);
        if (detection.error === "aborted") {
          return { scanned, total: pending.length, facesFound, stoppedReason: "cancelled" };
        }
        if (detection.supported && !detection.error) {
          const records: StoredFaceRecord[] = detection.faces.map((face, idx) => ({
            id: `${file.id}_f${idx}`,
            channelId,
            fileId: file.id,
            messageId: file.messageId,
            bbox: {
              x: face.x,
              y: face.y,
              width: face.width,
              height: face.height,
            },
            confidence: face.confidence,
            qualityScore: face.qualityScore ?? 0.5,
            ...(face.cropDataUrl ? { faceCrop: face.cropDataUrl } : {}),
            ...(face.embedding ? { embedding: face.embedding } : {}),
            kernelId: null,
            clusterId: null,
            indexedAt: now,
          }));
          await saveFacesForFile(channelId, file.id, records, file.messageId);
          facesFound += records.length;
        } else if (detection.error === "decode_failed") {
          await saveFacesForFile(channelId, file.id, [], file.messageId);
        }
      } else {
        // Confirmed missing thumbnail: mark skipped so scan makes forward progress
        await saveFacesForFile(channelId, file.id, [], file.messageId);
      }

      scanned++;
      onProgress?.({
        scanned,
        total: pending.length,
        facesFound,
        stoppedReason: "complete",
      });
      await yieldBriefly(90);
    }

    return {
      scanned,
      total: pending.length,
      facesFound,
      stoppedReason: "complete",
    };
  } finally {
    unsubMem();
  }
}
