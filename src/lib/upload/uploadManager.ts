import { invoke } from "@tauri-apps/api/core";
import { logger } from "@/lib/logger";
import { toast } from "sonner";
import i18n from "@/i18n";

import { useAuthStore } from "../../stores/authStore";
import { useFileStore } from "../../stores/fileStore";
import { useUIStore, type UploadConcurrencyMode } from "../../stores/uiStore";
import { isIndexReady } from "../telegram/indexReadiness";
import { useSupportStore } from "../../stores/supportStore";
import { logEvent } from "../events";
import { channelIdKey, getSecret, VAULT_KEY_CHANNEL_ID } from "../secure/vault";
import { enqueueSave, getIndexQueue } from "../storage/indexQueue";
import { writePendingMarker } from "../storage/pendingIndex";
import {
  findFoldersByPath,
  folderIdForPath,
  loadIndex,
  reconstructMissingFolders,
} from "../storage/metadataStore";
import { normalizeFolderFullPath, normalizeFolderPath } from "../utils";
import { getActiveNativeCredentials } from "../telegram/sessionState";
import {
  cancelNativeUpload,
  clearNativeUploadCheckpoint,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listenNativeUploadProgress,
  listenNativeUploadRetry,
  uploadFileNative,
} from "../telegram/nativeBackend";
import { exportEncryptionKeyB64, requireEncryptionKey, useEncryptionStore } from "../secure/e2ee";
import { resolveNativeChannelRef } from "../telegram/rpcClient";
import { buildUploadCaption } from "../storage/channelFileParser";
import { shouldThrottleOnRetry } from "../telegram/rateLimit";
import {
  isHashedUploadResult,
  UploadCancelledError,
  UploadPausedError,
} from "../telegram/uploadMeta";
import { TeleFile, UploadItem } from "../types";
import {
  joinVirtualFolderPath,
  resolveRelativeUploadFolder,
} from "./droppedFiles";
import {
  generateUploadThumbnail,
  generateUploadThumbnailFromPath,
  seedThumbnailCache,
} from "../files/thumbnails";
import { isLowMemoryPressure } from "../runtime/memoryGuard";
import {
  buildUploadCheckpointKey,
  clearUploadCheckpoint,
} from "./uploadCheckpoints";
import {
  cloneTelegramFileMessages,
  computeUploadSourceSha256,
  findUploadDuplicateMatch,
  hasUploadDuplicateSizeCandidate,
  MANUAL_UPLOAD_HASH_CAP_BYTES,
} from "./dedupeCheck";
import {
  isAndroidLazyUploadSource,
  releaseAndroidLazyFile,
  type AndroidLazyUploadSource,
} from "./androidLazyFile";
import {
  isIosLazyUploadSource,
  prepareIosLazyPhoto,
  releaseIosLazyPhoto,
  type IosLazyPhotoHandle,
} from "./iosLazyPhoto";

// ---------------------------------------------------------------------------
// MIME type inference from file extension
// Used when the OS/browser does not provide a MIME type (e.g. Tauri native pick)
// ---------------------------------------------------------------------------
const EXTENSION_MIME_MAP: Record<string, string> = {
  // Images
  jpg: "image/jpeg", jpeg: "image/jpeg", png: "image/png", gif: "image/gif",
  bmp: "image/bmp", webp: "image/webp", svg: "image/svg+xml", tiff: "image/tiff",
  tif: "image/tiff", heic: "image/heic", heif: "image/heif", ico: "image/x-icon",
  psd: "image/vnd.adobe.photoshop", ai: "application/postscript",

  // Videos
  mp4: "video/mp4", mkv: "video/x-matroska", avi: "video/x-msvideo",
  mov: "video/quicktime", wmv: "video/x-ms-wmv", flv: "video/x-flv",
  webm: "video/webm", m4v: "video/x-m4v", "3gp": "video/3gpp",
  mpeg: "video/mpeg", mpg: "video/mpeg",

  // Audio
  mp3: "audio/mpeg", wav: "audio/wav", ogg: "audio/ogg", m4a: "audio/mp4",
  flac: "audio/flac", aac: "audio/aac", wma: "audio/x-ms-wma", opus: "audio/opus",
  amr: "audio/amr",

  // Documents
  pdf: "application/pdf",
  doc: "application/msword",
  docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
  xls: "application/vnd.ms-excel",
  xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
  ppt: "application/vnd.ms-powerpoint",
  pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
  odt: "application/vnd.oasis.opendocument.text",
  ods: "application/vnd.oasis.opendocument.spreadsheet",
  odp: "application/vnd.oasis.opendocument.presentation",
  epub: "application/epub+zip",
  pages: "application/vnd.apple.pages",
  numbers: "application/vnd.apple.numbers",
  key: "application/vnd.apple.keynote",
  txt: "text/plain",
  md: "text/markdown",
  csv: "text/csv",
  rtf: "application/rtf",

  // Code / Text
  html: "text/html", htm: "text/html", css: "text/css",
  js: "text/javascript", ts: "text/typescript", jsx: "text/javascript",
  tsx: "text/typescript", json: "application/json", xml: "application/xml",
  yaml: "text/yaml", yml: "text/yaml",
  py: "text/x-python", go: "text/x-go", rs: "text/x-rust",
  c: "text/x-c", cpp: "text/x-c++", h: "text/x-c", cs: "text/x-csharp",
  java: "text/x-java-source", rb: "text/x-ruby", sh: "application/x-sh",
  bat: "application/x-bat", ps1: "application/x-powershell",
  sql: "application/sql", ini: "text/plain", conf: "text/plain",

  // Archives
  zip: "application/zip", rar: "application/vnd.rar",
  "7z": "application/x-7z-compressed", tar: "application/x-tar",
  gz: "application/gzip", bz2: "application/x-bzip2",
  xz: "application/x-xz", iso: "application/x-iso9660-image",
  dmg: "application/x-apple-diskimage",
};

export function getMimeFromExtension(fileName: string): string {
  const ext = fileName.split(".").pop()?.toLowerCase() ?? "";
  return EXTENSION_MIME_MAP[ext] ?? "application/octet-stream";
}

let uploadCommitChain = Promise.resolve();
let indexSaveDebounceTimer: ReturnType<typeof setTimeout> | null = null;
let activeSavingChannelId: string | null = null;
let lastCacheFlushAtMs = 0;

const CACHE_FLUSH_THROTTLE_MS = 2000;
const CHANNEL_ID_CACHE_TTL_MS = 15_000;
const BATCH_TOAST_THRESHOLD = 5;
const MAX_CONCURRENT_UPLOAD_THUMBS = 2;

let cachedChannelEntry: { phoneKey: string; channelId: string; atMs: number } | null = null;
let activeUploadThumbWorkers = 0;
const pendingUploadThumbTasks: Array<() => void> = [];

function logVaultStateAsync(state: string): void {
  void invoke("log_vault_state", { state }).catch(() => {});
}

function scheduleQueueKick(): void {
  if (typeof queueMicrotask === "function") {
    queueMicrotask(() => {
      void processQueue();
    });
  } else {
    void Promise.resolve().then(() => {
      void processQueue();
    });
  }
}

function runBoundedUploadThumbnail(
  fileOrPath: File | string,
  fileName: string,
  mimeType: string
): Promise<Uint8Array | null> {
  return new Promise<Uint8Array | null>((resolve) => {
    let settled = false;
    let started = false;
    const finish = (bytes: Uint8Array | null) => {
      if (settled) return;
      settled = true;
      resolve(bytes);
    };

    const timer = setTimeout(() => finish(null), 5000);

    const run = () => {
      if (settled) {
        clearTimeout(timer);
        drainUploadThumbQueue();
        return;
      }
      started = true;
      activeUploadThumbWorkers++;
      const task =
        typeof fileOrPath === "string"
          ? generateUploadThumbnailFromPath(fileOrPath, fileName, mimeType)
          : generateUploadThumbnail(fileOrPath, fileName, mimeType);
      void task
        .then((bytes) => finish(bytes))
        .catch(() => finish(null))
        .finally(() => {
          clearTimeout(timer);
          activeUploadThumbWorkers = Math.max(0, activeUploadThumbWorkers - 1);
          drainUploadThumbQueue();
        });
    };

    pendingUploadThumbTasks.push(run);
    drainUploadThumbQueue();
    // If cancelled by timeout before starting, `run()` checks `settled` immediately.
    if (!started && settled) {
      clearTimeout(timer);
    }
  });
}

function drainUploadThumbQueue(): void {
  while (
    activeUploadThumbWorkers < MAX_CONCURRENT_UPLOAD_THUMBS &&
    pendingUploadThumbTasks.length > 0
  ) {
    const next = pendingUploadThumbTasks.shift()!;
    next();
  }
}

async function resolveActiveChannelId(): Promise<string | null> {
  const { phoneNumber, activeAccountId } = useAuthStore.getState();
  const phoneKey = `${activeAccountId ?? ""}:${phoneNumber ?? "__default__"}`;
  const now = Date.now();
  if (
    cachedChannelEntry &&
    cachedChannelEntry.phoneKey === phoneKey &&
    now - cachedChannelEntry.atMs < CHANNEL_ID_CACHE_TTL_MS
  ) {
    return cachedChannelEntry.channelId;
  }

  let channelId: string | null = null;
  if (phoneNumber) {
    channelId = await getSecret(channelIdKey(phoneNumber));
  }
  if (!channelId) {
    channelId = await getSecret(VAULT_KEY_CHANNEL_ID);
  }
  if (channelId) {
    cachedChannelEntry = { phoneKey, channelId, atMs: now };
  } else {
    cachedChannelEntry = null;
  }
  return channelId;
}

export function invalidateUploadChannelCache(): void {
  cachedChannelEntry = null;
}

export function hasPendingUploadIndexSave(): boolean {
  return indexSaveDebounceTimer !== null;
}

export function flushUploadIndexSave(channelId?: string): void {
  if (!indexSaveDebounceTimer) return;
  clearTimeout(indexSaveDebounceTimer);
  indexSaveDebounceTimer = null;
  const targetChannel = channelId || activeSavingChannelId;
  const currentFiles = useFileStore.getState().files;
  if (targetChannel && currentFiles.length > 0) {
    void enqueueSave(targetChannel, currentFiles).catch((err) => {
      logger.warn("[uploadManager] Flushed upload index save error:", err);
    });
  }
}

/**
 * Coalesces/debounces index saves to Telegram during active uploads.
 * If 100 files are uploading, we don't spam Telegram with 100 individual index saves.
 * Instead, we debounce saves while uploads are actively churning, and guarantee
 * a final immediate flush when the queue completes.
 */
export function scheduleUploadIndexSave(channelId: string, immediate = false): void {
  activeSavingChannelId = channelId;
  if (indexSaveDebounceTimer) {
    clearTimeout(indexSaveDebounceTimer);
    indexSaveDebounceTimer = null;
  }

  const runSave = () => {
    indexSaveDebounceTimer = null;
    const targetChannel = activeSavingChannelId || channelId;
    const currentFiles = useFileStore.getState().files;
    if (targetChannel && currentFiles.length > 0) {
      void enqueueSave(targetChannel, currentFiles).catch((err) => {
        logger.warn("[uploadManager] Coalesced index save error:", err);
      });
    }
  };

  const { uploadQueue } = useFileStore.getState();
  const hasMoreUploads = uploadQueue.some((i) => i.status === "uploading" || i.status === "pending");

  if (immediate || !hasMoreUploads) {
    lastCacheFlushAtMs = Date.now();
    runSave();
  } else {
    // Persist the uncommitted upload locally right away so closing/restarting
    // or recalculating during the 1.5s debounce window never loses finished files,
    // while throttling full snapshot serialization during large batches.
    const queue = getIndexQueue(channelId) as { getKnownEpoch?: () => number };
    const baseSavedAt =
      typeof queue?.getKnownEpoch === "function" ? queue.getKnownEpoch() : 0;
    writePendingMarker({
      channelId,
      baseSavedAt,
      at: Date.now(),
    });
    const now = Date.now();
    if (now - lastCacheFlushAtMs >= CACHE_FLUSH_THROTTLE_MS) {
      lastCacheFlushAtMs = now;
      useFileStore.getState().flushFileCacheNow();
    }
    indexSaveDebounceTimer = setTimeout(() => {
      lastCacheFlushAtMs = Date.now();
      useFileStore.getState().flushFileCacheNow();
      runSave();
    }, 1500);
  }
}

/**
 * Serializes the in-memory store commit across parallel uploads.
 * Prevents race conditions where concurrent uploads finish around the same millisecond
 * and overwrite each other's optimistic state array.
 */
async function commitUploadedFileToStore(channelId: string, newFile: TeleFile): Promise<TeleFile[]> {
  return new Promise<TeleFile[]>((resolve, reject) => {
    uploadCommitChain = uploadCommitChain
      .catch(() => {})
      .then(async () => {
        try {
          // The bytes are already on Telegram. If the index is not ready we
          // still keep the new entry visible locally; persistence happens once
          // discovery is ready (pending snapshot + healing save cover it).
          let existingFiles = useFileStore.getState().files;
          if (existingFiles.length === 0 && isIndexReady()) {
            try {
              existingFiles = await loadIndex(channelId);
            } catch (err) {
              logger.warn("[uploadManager] Direct loadIndex fallback error:", err);
            }
          }

          // Build optimistic state, avoiding duplicates by id and messageId
          const baseFiles = existingFiles.filter(
            (f) =>
              f.id !== newFile.id &&
              (!f.messageId || !newFile.messageId || Number(f.messageId) !== Number(newFile.messageId))
          );
          const rawFiles = [...baseFiles, newFile];

          // Reconstruct parent virtual folders dynamically for any user folder path so they exist in the file tree
          const { healedFiles } = reconstructMissingFolders(rawFiles, channelId);

          useFileStore.getState().setFiles(healedFiles);

          // Schedule debounced / coalesced index persistence to Telegram.
          // `enqueueSave` rejects while the index is not ready; the catch in
          // `runSave` logs it and the healing save after discovery persists it.
          scheduleUploadIndexSave(channelId);

          resolve(healedFiles);
        } catch (err) {
          reject(err);
        }
      });
  });
}

export const SMALL_UPLOAD_BATCH_MAX_BYTES = 2 * 1024 * 1024;
export const BIG_UPLOAD_SERIAL_BYTES = 10 * 1024 * 1024;
export const MAX_CONCURRENT_SMALL_UPLOADS = 4;
export const MAX_CONCURRENT_LARGE_UPLOADS = 2;
export const MAX_CONCURRENT_BIG_UPLOADS = 1;

export interface UploadConcurrencyPreset {
  smallFiles: number;
  largeFiles: number;
  bigFiles: number;
  partConcurrency: number;
  workerConnections: number;
}

export function getUploadConcurrencyPreset(
  mode: UploadConcurrencyMode = "balanced"
): UploadConcurrencyPreset {
  switch (mode) {
    case "conservative":
      return {
        smallFiles: 2,
        largeFiles: 1,
        bigFiles: 1,
        partConcurrency: 2,
        workerConnections: 1,
      };
    case "fast":
      return {
        smallFiles: 6,
        largeFiles: 4,
        bigFiles: 2,
        partConcurrency: 8,
        workerConnections: 4,
      };
    case "balanced":
    default:
      return {
        smallFiles: MAX_CONCURRENT_SMALL_UPLOADS,
        largeFiles: MAX_CONCURRENT_LARGE_UPLOADS,
        bigFiles: MAX_CONCURRENT_BIG_UPLOADS,
        partConcurrency: 4,
        workerConnections: 2,
      };
  }
}

interface ActiveUploadControl {
  controller: AbortController;
  reason: "paused" | "cancelled" | null;
  checkpointKey: string | null;
}

const activeUploadControllers = new Map<string, ActiveUploadControl>();

let isProcessing = false;
let queueRetryTimer: ReturnType<typeof setTimeout> | null = null;
let floodBackoffUntilMs = 0;

/**
 * Resolves the safe active upload slot ceiling based on item sizes, recent
 * Telegram rate-limit / congestion backoff, and the user's selected upload
 * parallelism mode (`conservative` | `balanced` | `fast`):
 * - In `balanced` (default): >= 10 MiB serializes at 1, 2-10 MiB caps at 2,
 *   and < 2 MiB overlaps up to 4 uploads.
 * - In `fast`: lifts caps (up to 2 parallel big files, 4 medium, 6 small),
 *   still stepping down automatically during FLOOD_WAIT / timeout backoff.
 * - In `conservative`: limits to 1 medium/big and 2 small uploads.
 */
export function resolveMaxConcurrentUploads(
  uploadingItems: Pick<UploadItem, "size">[],
  pendingItems: Pick<UploadItem, "size">[],
  backoffUntilMs: number,
  nowMs = Date.now(),
  mode: UploadConcurrencyMode = "balanced"
): number {
  const preset = getUploadConcurrencyPreset(mode);
  const nextPending = pendingItems[0];
  const hasBigActive = uploadingItems.some(
    (item) => (item.size || 0) >= BIG_UPLOAD_SERIAL_BYTES
  );
  const inBackoff = nowMs < backoffUntilMs;
  if (hasBigActive || (nextPending && (nextPending.size || 0) >= BIG_UPLOAD_SERIAL_BYTES)) {
    return inBackoff ? 1 : preset.bigFiles;
  }
  if (inBackoff) {
    return Math.min(preset.largeFiles, MAX_CONCURRENT_LARGE_UPLOADS);
  }
  const hasLargeActive = uploadingItems.some(
    (item) => (item.size || 0) >= SMALL_UPLOAD_BATCH_MAX_BYTES
  );
  if (hasLargeActive) {
    return preset.largeFiles;
  }
  if (nextPending && (nextPending.size || 0) >= SMALL_UPLOAD_BATCH_MAX_BYTES) {
    return preset.largeFiles;
  }
  return preset.smallFiles;
}

function scheduleQueueRetry(delayMs = 5000): void {
  if (queueRetryTimer) return;
  queueRetryTimer = setTimeout(() => {
    queueRetryTimer = null;
    if (!useAuthStore.getState().isAuthenticated) return;
    void processQueue();
  }, delayMs);
}

/**
 * Triggers the upload queue processor.
 * Starts up to 3 concurrent uploads from 'pending' status.
 */
export async function processQueue(): Promise<void> {
  // If already executing this function, do not overlap
  if (isProcessing) return;
  isProcessing = true;

  try {
    const { uploadQueue, updateQueueItem, bootstrapComplete } =
      useFileStore.getState();

    const pendingItems = uploadQueue.filter(
      (item) => item.status === "pending" && !activeUploadControllers.has(item.id)
    );
    const uploadingItems = uploadQueue.filter((item) => item.status === "uploading");

    // Never start uploads onto an unknown index. Items stay `pending`; the
    // bootstrap retry loop calls processQueue() as soon as discovery is ready.
    if (pendingItems.length > 0 && (!isIndexReady() || !bootstrapComplete)) {
      isProcessing = false;
      return;
    }

    logVaultStateAsync(
      `PROCESS_QUEUE: pending=${pendingItems.length} uploading=${uploadingItems.length} total=${uploadQueue.length}`
    );

    // If nothing is uploading or pending, ensure any pending index save is flushed immediately!
    if (uploadingItems.length === 0 && pendingItems.length === 0 && activeSavingChannelId) {
      scheduleUploadIndexSave(activeSavingChannelId, true);
    }

    const concurrencyMode = useUIStore.getState().uploadConcurrencyMode ?? "balanced";
    const lowMem = isLowMemoryPressure();
    const basePreset = getUploadConcurrencyPreset(lowMem ? "conservative" : concurrencyMode);
    const preset = lowMem
      ? { ...basePreset, smallFiles: 1, largeFiles: 1, bigFiles: 1, partConcurrency: 1, workerConnections: 1 }
      : basePreset;
    const maxConcurrentUploads = lowMem
      ? 1
      : resolveMaxConcurrentUploads(
          uploadingItems,
          pendingItems,
          floodBackoffUntilMs,
          Date.now(),
          concurrencyMode
        );
    if (uploadingItems.length >= maxConcurrentUploads || pendingItems.length === 0) {
      isProcessing = false;
      if (pendingItems.length > 0) {
        scheduleQueueRetry(3000);
      }
      return;
    }

    let channelId: string | null = null;
    try {
      channelId = await resolveActiveChannelId();
    } catch (err: any) {
      logVaultStateAsync(
        `PROCESS_QUEUE_VAULT_ERR: ${err?.message || JSON.stringify(err)}`
      );
      isProcessing = false;
      scheduleQueueRetry();
      return;
    }

    if (!channelId) {
      toast.error(i18n.t("messages:upload.channelNotConfigured"));
      logVaultStateAsync("PROCESS_QUEUE: channelId is empty/null");
      isProcessing = false;
      return;
    }

    const activeChannelId: string = channelId;

    // Determine how many parallel uploads we can start under the active concurrency preset
    const openSlots = maxConcurrentUploads - uploadingItems.length;
    const rawCandidates = pendingItems.slice(0, openSlots);
    const itemsToStart: typeof pendingItems = [];
    for (const candidate of rawCandidates) {
      const candidateSize = candidate.size || 0;
      const inFlightCount = uploadingItems.length + itemsToStart.length;
      const bigCap = Date.now() < floodBackoffUntilMs ? 1 : preset.bigFiles;
      const largeCap = Date.now() < floodBackoffUntilMs
        ? Math.min(preset.largeFiles, MAX_CONCURRENT_LARGE_UPLOADS)
        : preset.largeFiles;
      if (
        (candidateSize >= BIG_UPLOAD_SERIAL_BYTES && inFlightCount >= bigCap) ||
        (candidateSize >= SMALL_UPLOAD_BATCH_MAX_BYTES && inFlightCount >= largeCap)
      ) {
        break;
      }
      itemsToStart.push(candidate);
    }

    logVaultStateAsync(`PROCESS_QUEUE: Starting ${itemsToStart.length} uploads`);

    // Immediately set status to uploading to prevent double processing in concurrent processQueue calls.
    // Preserve prior progress on resumed items so the bar does not flash back to 0%.
    for (const item of itemsToStart) {
      const control: ActiveUploadControl = {
        controller: new AbortController(),
        reason: null,
        checkpointKey: null,
      };
      activeUploadControllers.set(item.id, control);
      updateQueueItem(item.id, {
        status: "uploading",
        progress: item.progress > 0 ? item.progress : 0,
        error: undefined,
      });
    }

    isProcessing = false; // Allow other calls to trigger if needed

    // Start each upload process asynchronously
    for (const item of itemsToStart) {
      const control = activeUploadControllers.get(item.id);
      if (!control) continue;
      // Run the upload task
      void (async () => {
        const iosLazyId = isIosLazyUploadSource(item.file) ? item.file.iosLazyId : null;
        const throwIfControlAborted = () => {
          if (control.reason === "cancelled") {
            throw new UploadCancelledError();
          }
          if (control.reason === "paused") {
            throw new UploadPausedError();
          }
        };
        try {
          throwIfControlAborted();
          let fileSource: string | File | AndroidLazyUploadSource;
          let resolvedName = item.name;
          let resolvedSize = item.size;

          if (iosLazyId) {
            const prepared = await prepareIosLazyPhoto(iosLazyId);
            throwIfControlAborted();
            if (!prepared.path || prepared.size <= 0) {
              releaseIosLazyPhoto(iosLazyId);
              throw new Error(`Could not prepare "${item.name}" for upload (empty or missing media).`);
            }
            fileSource = prepared.path;
            resolvedName = (prepared.name || item.name).normalize("NFC");
            resolvedSize = prepared.size;
            updateQueueItem(item.id, {
              name: resolvedName,
              size: resolvedSize,
              file: {
                name: resolvedName,
                size: resolvedSize,
                path: prepared.path,
                iosLazyId,
                type: prepared.mime || getMimeFromExtension(resolvedName),
              },
            });
          } else if (item.file && typeof item.file === "object" && "path" in item.file && item.file.path) {
            fileSource = item.file.path;
          } else if (isAndroidLazyUploadSource(item.file)) {
            fileSource = item.file;
          } else if (item.file instanceof File) {
            fileSource = item.file;
          } else if (item.file && "data" in item.file && item.file.data) {
            // Convert byte array to HTML File object
            fileSource = new File([item.file.data as BlobPart], item.name, { type: (item.file as any).type });
          } else {
            throw new Error("No valid file reference or path found.");
          }

          const destinationFolder = normalizeFolderPath(item.folderPath);

          // Ensure Telegram client is connected before starting the upload
          // (skipped in pure-Rust mode where no GramJS client is instantiated).
          const usingPureRustSession = getMtprotoBackendMode() === "rust";
          if (usingPureRustSession && !getActiveNativeCredentials()) {
            throw new Error("Native Pure-Rust session credentials are unavailable. Please sign in again.");
          }
          if (!usingPureRustSession) {
            const { getClient } = await import("../telegram/client");
            const client = getClient();
            if (!client.connected) {
              await invoke("log_vault_state", {
                state: `UPLOAD_RECONNECT: Client disconnected for item "${item.name}". Reconnecting...`
              }).catch(() => {});
              await client.connect();
            }
          }
          throwIfControlAborted();

          // --- Phase 1: Upload file bytes to Telegram ---
          // Throttle progress updates to ~120ms intervals to avoid
          // flooding the React render cycle on every 512KB chunk.
          // A rolling 3-second window gives a stable speed readout.
          const PROGRESS_THROTTLE_MS = 120;
          const SPEED_WINDOW_MS = 3000;

          let lastDispatchAt = 0;
          // Ring buffer: [timestampMs, bytesAtThatPoint]
          const speedSamples: Array<[number, number]> = [];

          // Resolve MIME early so thumbnail generation knows whether this is a
          // renderable image or browser-playable video.
          const rawMime =
            item.file instanceof File
              ? item.file.type
              : (item.file as any)?.type ?? "";
          const mimeType = rawMime && rawMime !== "application/octet-stream"
            ? rawMime
            : getMimeFromExtension(item.name);

          const encState = useEncryptionStore.getState();
          const shouldEncrypt = Boolean(
            encState.configured &&
              encState.encryptNewUploads &&
              (encState.config?.mode ?? "passphrase") === "passphrase"
          );
          let encryptionKey: CryptoKey | null = null;
          let encryptionSaltB64: string | null = null;
          if (shouldEncrypt) {
            encryptionSaltB64 = encState.config?.saltB64 ?? null;
            encryptionKey =
              (encryptionSaltB64 ? encState.keysBySalt[encryptionSaltB64] : null) ??
              encState.masterKey ??
              (await requireEncryptionKey(encryptionSaltB64 ?? undefined));
          }

          // Only pay a pre-upload disk read when an active drive file actually
          // shares the exact byte size & encryption state; otherwise stream SHA-256
          // in a single pass during upload (0ms pre-flight overhead).
          const candidateFiles = useFileStore.getState().files;
          const preHash = hasUploadDuplicateSizeCandidate(
            candidateFiles,
            resolvedSize,
            shouldEncrypt
          )
            ? await computeUploadSourceSha256(fileSource, resolvedSize)
            : null;
          let message: any = null;
          let resolvedHash: string | null = preHash;
          let uploadedSegments = undefined;
          let uploadedEnc = undefined;
          let clonedZeroByte = false;

          if (preHash) {
            throwIfControlAborted();
            const match = findUploadDuplicateMatch(
              useFileStore.getState().files,
              destinationFolder,
              resolvedName,
              resolvedSize,
              preHash,
              shouldEncrypt
            );

            if (match?.kind === "exact_in_folder") {
              throwIfControlAborted();
              if (isAndroidLazyUploadSource(fileSource)) {
                releaseAndroidLazyFile(fileSource.androidLazyId);
              }
              if (iosLazyId) {
                releaseIosLazyPhoto(iosLazyId);
              }
              // Drop strong File / Uint8Array ref once upload succeeds to free RAM immediately.
          updateQueueItem(item.id, { status: "done", progress: 100, file: undefined });
              toast.info(
                i18n.t("messages:upload.duplicateSkipped", {
                  name: resolvedName,
                  defaultValue: `"${resolvedName}" already exists in this folder with identical content.`,
                })
              );
              return;
            }

            if (match?.kind === "cloneable") {
              throwIfControlAborted();
              try {
                const cloned = await cloneTelegramFileMessages(
                  activeChannelId,
                  match.existing,
                  destinationFolder,
                  resolvedName
                );
                message = cloned.message;
                uploadedSegments = cloned.segments;
                uploadedEnc = shouldEncrypt && match.existing.enc
                  ? { ...match.existing.enc }
                  : undefined;
                clonedZeroByte = true;
              } catch (cloneErr) {
                logger.warn(
                  `[uploadManager] Clone failed for ${item.name}, falling back to upload:`,
                  cloneErr
                );
              }
            }
          }

          // Kick off thumbnail generation in parallel with chunk uploads (bounded to 2
          // concurrent workers) for both File objects and local file paths (including
          // native macOS HEIC/HEIF/DNG/RAW conversion via sips/qlmanage).
          let thumbPromise: Promise<Uint8Array | null> | undefined =
            !shouldEncrypt &&
            !clonedZeroByte &&
            (fileSource instanceof File || typeof fileSource === "string")
              ? runBoundedUploadThumbnail(fileSource, resolvedName, mimeType)
              : undefined;

          const sourceKey =
            fileSource instanceof File
              ? fileSource.lastModified
              : typeof fileSource === "string"
              ? fileSource
              : isAndroidLazyUploadSource(fileSource)
              ? fileSource.androidLazyId
              : "";
          const checkpointKey = buildUploadCheckpointKey({
            channelId: activeChannelId,
            folderPath: destinationFolder,
            name: resolvedName,
            size: resolvedSize,
            sourceKey,
          });
          control.checkpointKey = checkpointKey;
          updateQueueItem(item.id, { checkpointKey });
          throwIfControlAborted();

          if (!clonedZeroByte) {
            const wantHashInUpload =
              !preHash && resolvedSize <= MANUAL_UPLOAD_HASH_CAP_BYTES;

            let usedNativeRust = false;
            if (getMtprotoBackendMode() === "rust") {
              if (!(await isNativeMtprotoAvailable())) {
                throw new Error(
                  "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
                );
              }
              const creds = getActiveNativeCredentials();
              if (!creds) {
                throw new Error("Native Rust session credentials are unavailable for upload.");
              }
              const nativeChannel = await resolveNativeChannelRef(creds, activeChannelId);
              let e2eeKeyB64: string | undefined;
              if (shouldEncrypt && encryptionKey) {
                e2eeKeyB64 = await exportEncryptionKeyB64(encryptionKey);
              }
              let stagedUploadPath: string | null = null;
              let effectiveFilePath: string;
              if (typeof fileSource === "string") {
                effectiveFilePath = fileSource;
              } else {
                const { writeDownloadChunk, finalizeDownloadFile, discardDownloadFile } =
                  await import("../storage/downloadStreamWriter");
                const safeStageId = item.id.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 64);
                const stagePath = await invoke<string>("get_preview_cache_path", {
                  fileName: `up_stage_${safeStageId}.bin`,
                });
                const STAGE_SLICE_BYTES = 1024 * 1024;
                let offset = 0;
                try {
                  if (isAndroidLazyUploadSource(fileSource)) {
                    const { readAndroidLazyChunk } = await import("./androidLazyFile");
                    while (offset < resolvedSize) {
                      throwIfControlAborted();
                      const len = Math.min(STAGE_SLICE_BYTES, resolvedSize - offset);
                      const chunk = await readAndroidLazyChunk(
                        fileSource.androidLazyId,
                        offset,
                        len
                      );
                      if (chunk.length === 0) break;
                      await writeDownloadChunk(stagePath, chunk, offset > 0);
                      offset += chunk.length;
                    }
                  } else {
                    while (offset < fileSource.size) {
                      throwIfControlAborted();
                      const end = Math.min(fileSource.size, offset + STAGE_SLICE_BYTES);
                      const chunk = new Uint8Array(await fileSource.slice(offset, end).arrayBuffer());
                      if (chunk.length === 0) break;
                      await writeDownloadChunk(stagePath, chunk, offset > 0);
                      offset += chunk.length;
                    }
                  }
                  await finalizeDownloadFile(stagePath);
                  stagedUploadPath = stagePath;
                  effectiveFilePath = stagePath;
                  if (!thumbPromise && !shouldEncrypt && !clonedZeroByte) {
                    thumbPromise = runBoundedUploadThumbnail(
                      effectiveFilePath,
                      resolvedName,
                      mimeType
                    );
                  }
                } catch (stageErr) {
                  await discardDownloadFile(stagePath).catch(() => {});
                  throw stageErr;
                }
              }
              const unlisten = await listenNativeUploadProgress((p) => {
                if (p.transferId !== item.id || control.reason !== null) return;
                const now = Date.now();
                speedSamples.push([now, p.bytesSent]);
                const cutoff = now - SPEED_WINDOW_MS;
                while (speedSamples.length > 1 && speedSamples[0][0] < cutoff) {
                  speedSamples.shift();
                }
                let speed: number | undefined;
                let eta: number | undefined;
                if (speedSamples.length >= 2) {
                  const oldest = speedSamples[0];
                  const dt = (now - oldest[0]) / 1000;
                  if (dt > 0) {
                    speed = (p.bytesSent - oldest[1]) / dt;
                    const remaining = p.totalBytes - p.bytesSent;
                    eta = speed > 0 ? Math.round(remaining / speed) : undefined;
                  }
                }
                if (now - lastDispatchAt >= PROGRESS_THROTTLE_MS || p.bytesSent >= p.totalBytes) {
                  lastDispatchAt = now;
                  const pct = p.totalBytes > 0 ? Math.round((p.bytesSent / p.totalBytes) * 100) : 0;
                  updateQueueItem(item.id, {
                    progress: Math.min(pct, 95),
                    uploadedBytes: p.bytesSent,
                    speed,
                    eta,
                    ...(pct < 95 ? { error: undefined } : {}),
                  });
                }
              });
              const unlistenRetry = await listenNativeUploadRetry((ev) => {
                if (ev.transferId !== item.id || control.reason !== null) return;
                if (ev.floodSeconds && ev.floodSeconds >= 10) {
                  floodBackoffUntilMs = Math.max(
                    floodBackoffUntilMs,
                    Date.now() + Math.max(ev.waitMs, 30_000)
                  );
                }
                const sec = ev.floodSeconds ?? Math.ceil(ev.waitMs / 1000);
                updateQueueItem(item.id, {
                  error: ev.floodSeconds
                    ? `Telegram rate limit: pausing for ${sec}s...`
                    : `Network retry ${ev.attempt}/${ev.maxAttempts} in ${sec}s...`,
                });
              });
              const onNativeAbort = () => {
                void cancelNativeUpload(item.id).catch(() => {});
              };
              if (control.controller.signal.aborted) {
                if (stagedUploadPath) {
                  const { remove } = await import("@tauri-apps/plugin-fs");
                  await remove(stagedUploadPath).catch(() => {});
                }
                unlisten();
                unlistenRetry();
                throwIfControlAborted();
              }
              control.controller.signal.addEventListener("abort", onNativeAbort, {
                once: true,
              });
              let tmpThumbPath: string | null = null;
              let fsRemove: ((p: string) => Promise<void>) | null = null;
              try {
                if (thumbPromise) {
                  const thumbBytes = await Promise.race([
                    thumbPromise.catch(() => null),
                    new Promise<null>((resolve) => setTimeout(() => resolve(null), 1500)),
                  ]);
                  if (thumbBytes && thumbBytes.length > 0 && thumbBytes.length <= 200 * 1024) {
                    try {
                      const { writeFile, remove } = await import("@tauri-apps/plugin-fs");
                      const safeId = item.id.replace(/[^a-zA-Z0-9_-]/g, "_").slice(0, 64);
                      const candidate = await invoke<string>("get_preview_cache_path", {
                        fileName: `up_thumb_${safeId}.jpg`,
                      });
                      await writeFile(candidate, thumbBytes);
                      tmpThumbPath = candidate;
                      fsRemove = (p) => remove(p);
                    } catch {
                      tmpThumbPath = null;
                    }
                  }
                }
                if (control.controller.signal.aborted) {
                  throwIfControlAborted();
                }
                const nativeRes = await uploadFileNative(creds, {
                  transferId: item.id,
                  channel: nativeChannel,
                  folderPath: destinationFolder,
                  filePath: effectiveFilePath,
                  fileName: shouldEncrypt ? `${item.id}.tde` : resolvedName,
                  mimeType: shouldEncrypt ? "application/octet-stream" : mimeType,
                  caption: shouldEncrypt
                    ? ""
                    : buildUploadCaption({
                        folderPath: destinationFolder,
                        fileName: resolvedName,
                        seg: 0,
                        totalSegs: 1,
                      }),
                  isPremium: Boolean(useAuthStore.getState().isPremium),
                  ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
                  sourceKey: String(sourceKey ?? ""),
                  checkpointKey,
                  concurrency: Math.min(preset.partConcurrency, 4),
                  maxFloodWaitSeconds: 60,
                  ...(tmpThumbPath ? { thumbPath: tmpThumbPath } : {}),
                });
                const orderedSegs = [...nativeRes.segments].sort((a, b) => a.index - b.index);
                const firstSeg = orderedSegs[0];
                message = { id: firstSeg?.messageId ?? 0 };
                resolvedHash = resolvedHash || nativeRes.plainSha256Hex;
                uploadedSegments =
                  orderedSegs.length > 1
                    ? orderedSegs.map((s) => ({
                        messageId: s.messageId,
                        size: s.size,
                      }))
                    : undefined;
                if (nativeRes.encrypted) {
                  if (!encryptionSaltB64) {
                    throw new Error(
                      "Encrypted upload completed without a master salt; refusing to save corrupted encryption metadata."
                    );
                  }
                  uploadedEnc = {
                    v: 1 as const,
                    s: encryptionSaltB64,
                    plainSize: nativeRes.plainSize,
                  };
                }
                usedNativeRust = true;
              } finally {
                if (tmpThumbPath && fsRemove) {
                  await fsRemove(tmpThumbPath).catch(() => {});
                }
                if (stagedUploadPath) {
                  const { remove } = await import("@tauri-apps/plugin-fs");
                  await remove(stagedUploadPath).catch(() => {});
                }
                control.controller.signal.removeEventListener("abort", onNativeAbort);
                unlisten();
                unlistenRetry();
              }
            }

            if (!usedNativeRust) {
            if (getMtprotoBackendMode() === "rust") {
              throw new Error("Pure-Rust upload did not complete.");
            }
            const { uploadFileToTelegram } = await import("../telegram/uploader");
            const uploadResult = await uploadFileToTelegram(
              activeChannelId,
              resolvedName,
              resolvedSize,
              fileSource,
              destinationFolder,
              (uploaded, total) => {
                if (control.reason !== null) return;
                const now = Date.now();

                // Record sample
                speedSamples.push([now, uploaded]);
                // Prune samples older than the rolling window
                const cutoff = now - SPEED_WINDOW_MS;
                while (speedSamples.length > 1 && speedSamples[0][0] < cutoff) {
                  speedSamples.shift();
                }

                // Compute rolling speed (bytes/s)
                let speed: number | undefined;
                let eta: number | undefined;
                if (speedSamples.length >= 2) {
                  const oldest = speedSamples[0];
                  const dt = (now - oldest[0]) / 1000; // seconds
                  if (dt > 0) {
                    speed = (uploaded - oldest[1]) / dt;
                    const remaining = total - uploaded;
                    eta = speed > 0 ? Math.round(remaining / speed) : undefined;
                  }
                }

                // Throttle state dispatch
                if (now - lastDispatchAt >= PROGRESS_THROTTLE_MS || uploaded >= total) {
                  lastDispatchAt = now;
                  const pct = Math.round((uploaded / total) * 100);
                  updateQueueItem(item.id, {
                    progress: Math.min(pct, 95),
                    uploadedBytes: uploaded,
                    speed,
                    eta,
                    ...(pct < 95 ? { error: undefined } : {}),
                  });
                }
              },
              (retryEvent) => {
                if (control.reason !== null) return;
                if (shouldThrottleOnRetry(retryEvent)) {
                  floodBackoffUntilMs = Math.max(
                    floodBackoffUntilMs,
                    Date.now() + Math.max(retryEvent.waitMs, 30_000)
                  );
                }
                const sec = retryEvent.floodSeconds ?? Math.ceil(retryEvent.waitMs / 1000);
                updateQueueItem(item.id, {
                  error: retryEvent.floodSeconds
                    ? `Telegram rate limit: pausing for ${sec}s...`
                    : `Network retry ${retryEvent.attempt}/${retryEvent.maxAttempts} in ${sec}s...`,
                });
              },
              wantHashInUpload,
              null,
              {
                checkpointKey,
                allowMultiSegment: true,
                encryptionKey,
                encryptionSaltB64,
                anonymizedFileName: shouldEncrypt ? `${item.id}.tde` : undefined,
                partConcurrency: preset.partConcurrency,
                workerConnections: preset.workerConnections,
                signal: control.controller.signal,
                abortReason: () => control.reason,
                floodWaitAbortSeconds: 60,
                thumbPromise,
              }
            );

            if (isHashedUploadResult(uploadResult)) {
              message = uploadResult.message;
              resolvedHash = resolvedHash || uploadResult.hash;
              uploadedSegments = uploadResult.segments;
              uploadedEnc = uploadResult.enc;
            } else {
              message = uploadResult;
            }
            }
          }

          if (thumbPromise && message?.id) {
            const msgId = Number(message.id);
            void thumbPromise
              .then((bytes) => {
                if (bytes && bytes.length > 0) {
                  return seedThumbnailCache(activeChannelId, msgId, bytes);
                }
                return null;
              })
              .catch(() => {});
          }

          const newFile: TeleFile = {
            id: item.id,
            name: resolvedName,
            size: resolvedSize,
            mime: mimeType,
            folderPath: destinationFolder,
            messageId: message.id,
            channelId: activeChannelId,
            uploadedAt: Date.now(),
            ...(resolvedHash ? { hash: resolvedHash } : {}),
            ...(uploadedSegments ? { segments: uploadedSegments } : {}),
            ...(uploadedEnc ? { enc: uploadedEnc } : {}),
            starred: false,
            trashed: false,
          };

          // --- Phase 2: Save metadata to store and schedule coalesced index persistence ---
          // The bytes are already on Telegram at this point. Never leave the
          // queue item stuck in "uploading" if the local metadata commit fails;
          // a retry would upload the same bytes again.
          let optimisticFiles: TeleFile[] = [];
          try {
            optimisticFiles = await commitUploadedFileToStore(activeChannelId, newFile);
          } catch (indexErr: any) {
            logger.error(`Store commit error for ${item.name}:`, indexErr);
            await invoke("log_vault_state", {
              state: `UPLOAD_STORE_COMMIT_ERR name=${item.name} err=${indexErr?.message ?? indexErr}`,
            }).catch(() => {});
            const current = useFileStore.getState().files;
            const visible = current.some((f) => Number(f.messageId) === Number(message.id));
            if (!visible) {
              try {
                const { healedFiles } = reconstructMissingFolders(
                  [...current, newFile],
                  activeChannelId,
                );
                useFileStore.getState().setFiles(healedFiles);
                scheduleUploadIndexSave(activeChannelId, true);
                optimisticFiles = healedFiles;
              } catch (fallbackErr) {
                logger.error(`Store fallback error for ${item.name}:`, fallbackErr);
              }
            } else {
              optimisticFiles = current;
            }
          }

          if (isAndroidLazyUploadSource(fileSource)) {
            releaseAndroidLazyFile(fileSource.androidLazyId);
          }
          if (iosLazyId) {
            releaseIosLazyPhoto(iosLazyId);
          }
          // Drop strong File / Uint8Array ref once upload succeeds to free RAM immediately.
          updateQueueItem(item.id, { status: "done", progress: 100, file: undefined });
          useSupportStore.getState().incrementUploadCount();
          const currentQueueAfterDone = useFileStore.getState().uploadQueue;
          if (currentQueueAfterDone.length <= BATCH_TOAST_THRESHOLD) {
            toast.success(i18n.t("messages:upload.success", { name: item.name }));
          } else {
            const stillRemaining = currentQueueAfterDone.some(
              (q) => q.status === "pending" || q.status === "uploading" || q.status === "paused"
            );
            if (!stillRemaining) {
              const doneTotal = currentQueueAfterDone.filter((q) => q.status === "done").length;
              if (doneTotal > 0) {
                toast.success(
                  i18n.t("messages:upload.batchComplete", {
                    count: doneTotal,
                    defaultValue: `Uploaded ${doneTotal} files`,
                  })
                );
              }
            }
          }

          logVaultStateAsync(
            `UPLOAD_INDEX_OK name=${item.name} files=${optimisticFiles.length}`
          );
          logEvent({
            type: "file.uploaded",
            payload: { name: item.name, size: Number(newFile.size) || 0 },
          });
        } catch (err: any) {
          if (err instanceof UploadPausedError || control.reason === "paused") {
            updateQueueItem(item.id, {
              status: "paused",
              speed: undefined,
              eta: undefined,
              error: undefined,
            });
            return;
          }
          if (err instanceof UploadCancelledError || control.reason === "cancelled") {
            const key = control.checkpointKey ?? item.checkpointKey;
            if (key) {
              clearUploadCheckpoint(key);
            }
            if (iosLazyId) {
              releaseIosLazyPhoto(iosLazyId);
            }
            if (isAndroidLazyUploadSource(item.file)) {
              releaseAndroidLazyFile(item.file.androidLazyId);
            }
            useFileStore.getState().removeFromQueue(item.id);
            return;
          }
          const errMessage = err?.message ?? String(err ?? "");
          logger.error(`Upload error for ${item.name}:`, err);
          await invoke("log_vault_state", {
            state: `UPLOAD_ERR: ${item.name} size=${item.size} err=${errMessage || JSON.stringify(err)}\nStack: ${err?.stack || "no_stack"}`
          }).catch(() => {});
          updateQueueItem(item.id, {
            status: "error",
            error: errMessage || i18n.t("messages:upload.failedFallback"),
          });
          toast.error(i18n.t("messages:upload.failed", { name: item.name, message: errMessage || i18n.t("messages:common.unknownError") }));
        } finally {
          if (activeUploadControllers.get(item.id) === control) {
            activeUploadControllers.delete(item.id);
          }
          // Re-trigger processQueue to pull the next pending items
          void processQueue();
        }
      })();
    }
  } catch (error) {
    logger.error("Failed inside processQueue:", error);
    isProcessing = false;
  } finally {
    // Safety net: always release the lock even if we missed a path
    isProcessing = false;
  }
}

// ─── Index saving ──────────────────────────────────────────────────────────
// Index writes from uploads now go through the shared IndexQueue (see
// enqueueSave above). That queue coalesces concurrent uploads and interleaves
// them with user-driven actions (rename, star, move, etc.) into a single
// Telegram edit, so we no longer maintain a separate pendingIndexFiles /
// flushIndexQueue / scheduleIndexFlush pipeline here.

/**
 * Pauses a pending or active upload item, preserving its last contiguous
 * checkpoint so resuming continues where it stopped.
 */
export function pauseUploadItem(itemId: string): boolean {
  const { uploadQueue, updateQueueItem } = useFileStore.getState();
  const item = uploadQueue.find((entry) => entry.id === itemId);
  if (!item || (item.status !== "uploading" && item.status !== "pending")) {
    return false;
  }

  updateQueueItem(itemId, {
    status: "paused",
    speed: undefined,
    eta: undefined,
    error: undefined,
  });

  const control = activeUploadControllers.get(itemId);
  if (control && control.reason === null) {
    control.reason = "paused";
    control.controller.abort(new UploadPausedError());
  }
  return true;
}

/**
 * Resumes a paused upload item by returning it to `pending` so `processQueue`
 * picks it up from its persisted part checkpoint.
 */
export function resumeUploadItem(itemId: string): boolean {
  const { uploadQueue, updateQueueItem } = useFileStore.getState();
  const item = uploadQueue.find((entry) => entry.id === itemId);
  if (!item || item.status !== "paused") return false;

  updateQueueItem(itemId, {
    status: "pending",
    speed: undefined,
    eta: undefined,
    error: undefined,
  });
  scheduleQueueKick();
  return true;
}

/**
 * Cancels an active, pending, or paused upload item, clears its checkpoint,
 * removes it from the queue, and frees the concurrency slot immediately.
 */
export function cancelUploadItem(itemId: string): boolean {
  const { uploadQueue, removeFromQueue } = useFileStore.getState();
  const item = uploadQueue.find((entry) => entry.id === itemId);
  if (!item) return false;

  const control = activeUploadControllers.get(itemId);
  const checkpointKey = control?.checkpointKey ?? item.checkpointKey;
  if (checkpointKey) {
    clearUploadCheckpoint(checkpointKey);
    if (getMtprotoBackendMode() === "rust") {
      void clearNativeUploadCheckpoint(checkpointKey).catch(() => {});
    }
  }
  if (control) {
    control.reason = "cancelled";
    control.controller.abort(new UploadCancelledError());
    activeUploadControllers.delete(itemId);
  }
  if (isAndroidLazyUploadSource(item.file)) {
    releaseAndroidLazyFile(item.file.androidLazyId);
  }
  if (isIosLazyUploadSource(item.file)) {
    releaseIosLazyPhoto(item.file.iosLazyId);
  }
  removeFromQueue(itemId);

  scheduleQueueKick();
  return true;
}

/**
 * Pauses every pending and active upload in the current queue.
 */
export function pauseAllUploads(): number {
  const { uploadQueue } = useFileStore.getState();
  const targets = uploadQueue
    .filter((entry) => entry.status === "uploading" || entry.status === "pending")
    .map((entry) => entry.id);
  for (const id of targets) {
    pauseUploadItem(id);
  }
  return targets.length;
}

/**
 * Resumes every paused upload in the current queue.
 */
export function resumeAllUploads(): number {
  let resumed = 0;
  useFileStore.setState((state) => {
    const nextQueue = state.uploadQueue.map((item) => {
      if (item.status !== "paused") return item;
      resumed++;
      return {
        ...item,
        status: "pending" as const,
        speed: undefined,
        eta: undefined,
        error: undefined,
      };
    });
    return resumed > 0 ? { uploadQueue: nextQueue } : state;
  });
  if (resumed > 0) {
    scheduleQueueKick();
  }
  return resumed;
}

/**
 * Resets a failed upload item back to `pending` and kicks the queue.
 * Keeps the original File/path reference so no re-picking is required.
 */
export function retryUploadItem(itemId: string): boolean {
  const { uploadQueue, updateQueueItem } = useFileStore.getState();
  const item = uploadQueue.find((entry) => entry.id === itemId);
  if (!item || item.status !== "error") return false;

  updateQueueItem(itemId, {
    status: "pending",
    progress: 0,
    error: undefined,
    speed: undefined,
    eta: undefined,
    uploadedBytes: 0,
  });
  scheduleQueueKick();
  return true;
}

/**
 * Resets all failed upload items in the active batch back to `pending` and restarts the queue.
 */
export function retryAllFailedUploads(): number {
  let retried = 0;
  useFileStore.setState((state) => {
    const nextQueue = state.uploadQueue.map((item) => {
      if (item.status !== "error") return item;
      retried++;
      return {
        ...item,
        status: "pending" as const,
        progress: 0,
        error: undefined,
        speed: undefined,
        eta: undefined,
        uploadedBytes: 0,
      };
    });
    return retried > 0 ? { uploadQueue: nextQueue } : state;
  });
  if (retried > 0) {
    scheduleQueueKick();
  }
  return retried;
}

export interface NativeCollectedUploadFile {
  abs_path: string;
  name: string;
  size: number;
  relative_path?: string | null;
}

export interface NativeCollectedUploadResult {
  files: NativeCollectedUploadFile[];
  empty_folder_paths: string[];
  skipped_errors: Array<{ path: string; code: string }>;
  truncated: boolean;
}

/**
 * Walks native OS files/folders via Rust (`collect_upload_paths`), creates empty
 * dropped subfolders, and queues all discovered files for streaming upload.
 */
export async function enqueueNativePathsForUpload(
  paths: string[],
  baseFolderOverride?: string
): Promise<void> {
  if (!paths || paths.length === 0) return;

  let scanToastId: string | number | undefined;
  const scanToastTimer = setTimeout(() => {
    scanToastId = toast.loading(
      i18n.t("messages:upload.scanningFolders", {
        defaultValue: "Scanning dropped folders…",
      })
    );
  }, 450);

  let collected: NativeCollectedUploadResult;
  try {
    collected = await invoke<NativeCollectedUploadResult>("collect_upload_paths", {
      paths,
    });
  } catch (err) {
    clearTimeout(scanToastTimer);
    if (scanToastId !== undefined) toast.dismiss(scanToastId);
    logger.error("[uploadManager] Native path scan failed:", err);
    toast.error(
      i18n.t("messages:upload.scanFailed", {
        defaultValue: "Could not read dropped files or folders.",
      })
    );
    return;
  }

  clearTimeout(scanToastTimer);
  if (scanToastId !== undefined) toast.dismiss(scanToastId);

  if (collected.empty_folder_paths.length > 0) {
    await ensureDroppedEmptyFolders(
      collected.empty_folder_paths,
      baseFolderOverride
    ).catch((err) => {
      logger.warn("[uploadManager] Failed to create empty folders:", err);
    });
  }

  if (collected.files.length > 0) {
    const entries: UploadQueueEntry[] = collected.files.map((f) => ({
      name: f.name,
      size: f.size,
      path: f.abs_path,
      type: getMimeFromExtension(f.name),
      relativePath: f.relative_path ?? undefined,
    }));
    addFilesToUploadQueue(entries, baseFolderOverride);
  } else if (collected.empty_folder_paths.length === 0) {
    toast.info(
      i18n.t("messages:upload.nothingToUpload", {
        defaultValue: "No uploadable files or folders found.",
      })
    );
  }

  if (collected.skipped_errors.length > 0) {
    toast.warning(
      i18n.t("messages:upload.skippedUnreadable", {
        count: collected.skipped_errors.length,
        defaultValue: `Skipped ${collected.skipped_errors.length} unreadable item(s).`,
      })
    );
  }

  if (collected.truncated) {
    toast.warning(
      i18n.t("messages:upload.folderTruncated", {
        defaultValue: "Large folder tree reached the maximum scan limit; some entries were skipped.",
      })
    );
  }
}

type UploadQueueInput =
  | File
  | AndroidLazyUploadSource
  | IosLazyPhotoHandle
  | { name: string; size: number; path: string; type: string; relativePath?: string };

export type UploadQueueEntry =
  | UploadQueueInput
  | { file: File; relativePath?: string };

function isWrappedUploadEntry(
  entry: UploadQueueEntry
): entry is { file: File; relativePath?: string } {
  return (
    typeof entry === "object" &&
    entry !== null &&
    "file" in entry &&
    entry.file instanceof File
  );
}

/**
 * Ensures empty dropped subfolders (which contain 0 files and therefore would
 * not otherwise trigger `reconstructMissingFolders`) are created in the drive.
 */
export async function ensureDroppedEmptyFolders(
  emptyRelativeFolderPaths: string[],
  baseFolderOverride?: string
): Promise<void> {
  if (!emptyRelativeFolderPaths || emptyRelativeFolderPaths.length === 0) return;
  const { phoneNumber } = useAuthStore.getState();
  let channelId: string | null = null;
  if (phoneNumber) {
    channelId = await getSecret(channelIdKey(phoneNumber)).catch(() => null);
  }
  if (!channelId) {
    channelId = await getSecret(VAULT_KEY_CHANNEL_ID).catch(() => null);
  }
  if (!channelId) return;

  const baseFolder = normalizeFolderPath(
    baseFolderOverride ?? useFileStore.getState().currentFolder
  );

  await new Promise<void>((resolve) => {
    uploadCommitChain = uploadCommitChain
      .catch(() => {})
      .then(async () => {
        const currentFiles = useFileStore.getState().files;
        const existingFolderPaths = new Set<string>();
        for (const f of currentFiles) {
          if (f.mime === "inode/directory" || f.mime === "application/x-directory") {
            existingFolderPaths.add(normalizeFolderFullPath(f.folderPath, f.name));
          }
        }
        let nextFiles = [...currentFiles];
        let mutated = false;

        for (const relFolder of emptyRelativeFolderPaths) {
          const fullTarget = joinVirtualFolderPath(baseFolder, relFolder);
          if (fullTarget === "/") continue;
          const segments = fullTarget.split("/").filter(Boolean);
          let curParent = "/";
          for (const seg of segments) {
            const candidateFull = curParent === "/" ? `/${seg}` : `${curParent}/${seg}`;
            if (
              !existingFolderPaths.has(candidateFull) &&
              findFoldersByPath(nextFiles, candidateFull).length === 0
            ) {
              existingFolderPaths.add(candidateFull);
              nextFiles.push({
                id: folderIdForPath(candidateFull),
                name: seg,
                size: 0,
                mime: "inode/directory",
                folderPath: curParent,
                messageId: 0,
                channelId,
                uploadedAt: Date.now(),
                starred: false,
                trashed: false,
              });
              mutated = true;
            }
            curParent = candidateFull;
          }
        }

        if (mutated) {
          useFileStore.getState().setFiles(nextFiles);
          scheduleUploadIndexSave(channelId);
        }
        resolve();
      });
  });
}

/**
 * Enqueues a list of files and starts the upload processing queue.
 * Preserves relative folder hierarchies from `webkitRelativePath` (folder
 * picker) or `relativePath` (recursive drag-and-drop).
 */
export function addFilesToUploadQueue(
  files: UploadQueueEntry[],
  baseFolderOverride?: string
) {
  const { addManyToQueue, currentFolder } = useFileStore.getState();
  const baseFolder = normalizeFolderPath(baseFolderOverride ?? currentFolder);
  const queuedItems: UploadItem[] = [];
  const emptyNames: string[] = [];

  for (const entry of files) {
    const rawFile: UploadQueueInput = isWrappedUploadEntry(entry)
      ? entry.file
      : entry;
    const explicitRel = "relativePath" in entry ? entry.relativePath : undefined;
    const webkitRel =
      rawFile instanceof File
        ? (rawFile as File & { webkitRelativePath?: string }).webkitRelativePath
        : undefined;
    const destinationFolder = resolveRelativeUploadFolder(
      baseFolder,
      explicitRel || webkitRel
    );
    const normalizedName = rawFile.name ? rawFile.name.normalize("NFC") : rawFile.name;

    if (rawFile.size === 0) {
      emptyNames.push(normalizedName || "file");
      continue;
    }

    queuedItems.push({
      id: Math.random().toString(36).substring(2, 11),
      name: normalizedName,
      size: rawFile.size,
      progress: 0,
      status: "pending",
      file: rawFile,
      folderPath: destinationFolder,
    });
  }

  if (emptyNames.length === 1) {
    toast.error(i18n.t("messages:upload.emptyFile", { name: emptyNames[0] }), {
      duration: 4000,
    });
  } else if (emptyNames.length > 1) {
    toast.error(
      i18n.t("messages:upload.emptyFilesSkipped", {
        count: emptyNames.length,
        name: emptyNames[0],
        defaultValue: `${emptyNames.length} empty (0-byte) files were skipped (Telegram does not accept 0-byte files).`,
      }),
      { duration: 5000 }
    );
  }

  if (queuedItems.length > 0) {
    addManyToQueue(queuedItems);
    scheduleQueueKick();
  }
}
