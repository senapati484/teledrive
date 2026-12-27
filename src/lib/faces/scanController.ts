import { isDeviceCharging } from "@/lib/runtime/androidBackground";
import { isLowMemoryPressure, subscribeLowMemory } from "@/lib/runtime/memoryGuard";
import { detectFacesInLocalFile, isLocalFaceDetectionSupported } from "./faceDetector";
import { getMediaStatusesForChannel, saveFacesForFile } from "./localFaceStore";
import type { StoredFaceRecord } from "./types";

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
