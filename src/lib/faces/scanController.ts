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

async function fetchUrlAsDataUrl(url: string): Promise<string | null> {
  try {
    const res = await fetch(url);
    if (!res.ok) return null;
    const blob = await res.blob();
    return await new Promise<string | null>((resolve) => {
      const reader = new FileReader();
      reader.onloadend = () =>
        resolve(typeof reader.result === "string" ? reader.result : null);
      reader.onerror = () => resolve(null);
      reader.readAsDataURL(blob);
    });
  } catch {
    return null;
  }
}

async function detectFromThumbUrl(url: string): Promise<FaceDetectionResult> {
  const dataUrl = await fetchUrlAsDataUrl(url);
  if (dataUrl) {
    const androidRes = detectFacesInBase64(dataUrl);
    if (androidRes.supported && androidRes.engine !== "none") {
      return androidRes;
    }
  }
  if (typeof Image === "undefined") {
    return { supported: false, engine: "none", faces: [] };
  }
  const img = new Image();
  img.crossOrigin = "anonymous";
  const loaded = await new Promise<boolean>((resolve) => {
    img.onload = () => resolve(true);
    img.onerror = () => resolve(false);
    img.src = dataUrl ?? url;
  });
  if (!loaded) {
    return { supported: true, engine: "none", faces: [], error: "decode_failed" };
  }
  return detectFacesInImageElement(img, { includeCrops: true });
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
      const finish = () => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        signal?.removeEventListener("abort", onAbort);
        cancel?.();
        resolve();
      };
      const onAbort = () => finish();
      const timer = setTimeout(finish, 18_000);
      signal?.addEventListener("abort", onAbort, { once: true });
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
        const detection = await detectFromThumbUrl(thumbUrl);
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
        }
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
