import { getActiveNativeCredentials } from "./sessionState";
import {
  cancelNativeDownload,
  downloadFileNative,
  downloadPrefixNative,
  downloadRangeNative,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listenNativeDownloadProgress,
  type NativeChannelRef,
  type NativeCredentials,
} from "./nativeBackend";
import { resolveNativeChannelRef } from "./rpcClient";
import { logger } from "@/lib/logger";
import { canonicalChannelId } from "./peerId";
import { getPlatform } from "../platform";
import { save as tauriSaveDialog } from "@tauri-apps/plugin-dialog";
import {
  discardDownloadFile,
  finalizeDownloadFile,
  writeDownloadChunk,
} from "../storage/downloadStreamWriter";
import { useTransferStore } from "../../stores/transferStore";
import {
  concatChunks,
  downloadEta,
  downloadPercent,
  downloadSpeed,
} from "../transfer/downloadMath";
import { toast } from "sonner";
import i18n from "@/i18n";
import type { TeleFile, TeleFileEncryption, TeleFileSegment } from "../types";
import {
  computeE2eeSeekPlan,
  E2EE_BLOCK_SIZE,
  E2EE_FRAME_OVERHEAD,
  E2EE_HEADER_BYTES,
  EncryptionError,
  parseE2eeHeader,
  requireEncryptionKey,
  StreamDecryptor,
  useEncryptionStore,
} from "../secure/e2ee";
import {
  SAFE_FREE_SEGMENT_BYTES,
  SAFE_PREMIUM_SEGMENT_BYTES,
} from "./uploadMeta";
import { isWebRuntime, triggerBrowserBlobDownload } from "../runtime/bridge";
import { acquireWakeLock, releaseWakeLock } from "@/lib/runtime/wakeLock";

const DEFAULT_DOWNLOAD_CONCURRENCY = 4;

export interface DownloadFileOptions {
  segments?: TeleFileSegment[];
  enc?: TeleFileEncryption;
  encryptionKey?: CryptoKey | null;
  plainSize?: number;
}

const DOWNLOAD_CHUNK_SIZE = 512 * 1024;
const DESKTOP_WRITE_BATCH_BYTES = 2 * 1024 * 1024;
// Keep Android WebView JNI IPC payloads compact (~682 KB base64 per flush).
const ANDROID_WRITE_BATCH_BYTES = 512 * 1024;
const PROGRESS_THROTTLE_MS = 200;
const PAUSE_POLL_MS = 100;

export function getWriteBatchBytes(): number {
  return getPlatform() === "android"
    ? ANDROID_WRITE_BATCH_BYTES
    : DESKTOP_WRITE_BATCH_BYTES;
}

export interface ExternalTransferControl {
  pause?: () => void;
  resume?: () => void;
  cancel?: () => void;
}

const externalTransferControls = new Map<string, ExternalTransferControl>();

export function registerExternalTransferControl(
  id: string,
  control: ExternalTransferControl
): void {
  externalTransferControls.set(id, control);
}

export function unregisterExternalTransferControl(id: string): void {
  externalTransferControls.delete(id);
}

interface ResolvedDownloadSegment {
  messageId: number;
  media: any;
  size: number;
}

interface DownloadJob {
  id: string;
  channelId: string;
  messageId: number;
  name: string;
  targetPath: string;
  peer: any;
  media: any;
  segments: ResolvedDownloadSegment[];
  decryptor: StreamDecryptor | null;
  encSaltB64?: string;
  size: number;
  received: number;
  written: number;
  pending: Uint8Array[];
  pendingBytes: number;
  state: "running" | "paused" | "cancelling";
  abortController: AbortController;
  running: boolean;
  lastTickAt: number;
  lastTickBytes: number;
  onProgress?: (progress: number) => void;
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

const activeDownloads = new Map<string, DownloadJob>();

/**
 * Writes buffered chunks in batches so a large download keeps only a few MiB
 * in memory without paying IPC overhead for every 512 KiB Telegram chunk.
 */
async function flushDownloadBuffer(job: DownloadJob): Promise<void> {
  if (job.pendingBytes <= 0) return;
  const merged = concatChunks(job.pending, job.pendingBytes);
  job.pending = [];
  job.pendingBytes = 0;
  await writeDownloadChunk(job.targetPath, merged, job.written > 0);
  job.written += merged.length;
}

function updateProgress(job: DownloadJob, force = false): void {
  const now = Date.now();
  const elapsed = now - job.lastTickAt;
  if (!force && elapsed < PROGRESS_THROTTLE_MS) return;

  const bytes = job.received;
  const progress = Math.min(99, downloadPercent(bytes, job.size));
  const rawSpeed = downloadSpeed(bytes, job.lastTickBytes, elapsed);
  const speed = rawSpeed > 0 ? rawSpeed : undefined;
  const eta =
    speed !== undefined ? downloadEta(job.size, bytes, speed) : undefined;

  useTransferStore.getState().updateDownload(job.id, {
    progress,
    receivedBytes: bytes,
    speed,
    eta,
  });
  job.lastTickAt = now;
  job.lastTickBytes = bytes;
  job.onProgress?.(progress);
}

async function runDownload(job: DownloadJob): Promise<void> {
  if (job.running) return;
  job.running = true;

  const store = useTransferStore.getState();
  store.updateDownload(job.id, { status: "downloading", error: undefined });

  job.lastTickAt = Date.now();
  job.lastTickBytes = job.received;

  await acquireWakeLock();
  try {
    const [{ getClient }, { iteratePipelinedDownloadParts }] = await Promise.all([
      import("./client"),
      import("./pipelinedDownload"),
    ]);
    const client = getClient();
    if (!client.connected) {
      await client.connect();
    }

    const waitWhilePaused = async (): Promise<boolean> => {
      while ((job.state as string) === "paused") {
        await sleep(PAUSE_POLL_MS);
      }
      return (job.state as string) !== "cancelling";
    };

    for (const seg of job.segments) {
      if ((job.state as string) === "cancelling") break;

      const iterator = iteratePipelinedDownloadParts({
        client,
        media: seg.media,
        peer: job.peer,
        messageId: seg.messageId,
        fileSize: seg.size,
        requestSize: DOWNLOAD_CHUNK_SIZE,
        concurrency: DEFAULT_DOWNLOAD_CONCURRENCY,
        signal: job.abortController.signal,
        waitWhilePaused,
      });

      for await (const wireChunk of iterator) {
        if ((job.state as string) === "cancelling") break;
        const outChunk = job.decryptor
          ? await job.decryptor.pushChunk(wireChunk)
          : wireChunk;

        if (outChunk.length > 0) {
          job.pending.push(outChunk);
          job.pendingBytes += outChunk.length;
          job.received += outChunk.length;
          if (job.pendingBytes >= getWriteBatchBytes()) {
            await flushDownloadBuffer(job);
          }
          updateProgress(job);
        }
      }
    }

    if ((job.state as string) === "cancelling") {
      await discardDownloadFile(job.targetPath);
      activeDownloads.delete(job.id);
      useTransferStore.getState().updateDownload(job.id, {
        status: "cancelled",
        speed: undefined,
        eta: undefined,
      });
      return;
    }

    if (job.decryptor) {
      job.decryptor.finish();
    }

    if (job.received <= 0) {
      throw new Error(i18n.t("messages:download.errors.mediaFailed"));
    }

    await flushDownloadBuffer(job);
    updateProgress(job, true);

    useTransferStore.getState().updateDownload(job.id, {
      status: "saving",
      progress: 100,
      receivedBytes: job.received,
      speed: undefined,
      eta: undefined,
    });
    job.onProgress?.(100);

    await finalizeDownloadFile(job.targetPath);

    activeDownloads.delete(job.id);
    useTransferStore.getState().updateDownload(job.id, {
      status: "done",
      progress: 100,
      receivedBytes: job.received,
    });
  } catch (error: any) {
    if (error instanceof EncryptionError && error.code === "invalid_passphrase") {
      void useEncryptionStore.getState().evictDerivedKey(job.encSaltB64);
    }
    const cancelled = job.state === "cancelling";
    await discardDownloadFile(job.targetPath);
    activeDownloads.delete(job.id);
    useTransferStore.getState().updateDownload(job.id, {
      status: cancelled ? "cancelled" : "error",
      error: cancelled ? undefined : error?.message || String(error),
      speed: undefined,
      eta: undefined,
    });
    if (!cancelled) {
      logger.error("[downloader] Download failed:", error);
      toast.error(error?.message || i18n.t("messages:download.failed"));
    }
  } finally {
    job.running = false;
    await releaseWakeLock();
  }
}

/**
 * Pause an in-flight download. The iterator stays open and the bytes already
 * written are kept, so resuming continues from the same position.
 */
export function pauseDownload(id: string): void {
  const ext = externalTransferControls.get(id);
  if (ext?.pause) {
    ext.pause();
    return;
  }
  const job = activeDownloads.get(id);
  if (!job || !job.running || job.state !== "running") return;
  if (job.size > 0 && job.received >= job.size) return;
  job.state = "paused";
  updateProgress(job, true);
  useTransferStore.getState().updateDownload(id, {
    status: "paused",
    speed: undefined,
    eta: undefined,
  });
}

/** Resume a paused download from the last fully received chunk. */
export function resumeDownload(id: string): void {
  const ext = externalTransferControls.get(id);
  if (ext?.resume) {
    ext.resume();
    return;
  }
  const job = activeDownloads.get(id);
  if (!job || !job.running || job.state !== "paused") return;
  job.state = "running";
  job.lastTickAt = Date.now();
  job.lastTickBytes = job.received;
  useTransferStore.getState().updateDownload(id, {
    status: "downloading",
    error: undefined,
  });
}

/** Cancel a download and discard its partial file. */
export function cancelDownload(id: string): void {
  const ext = externalTransferControls.get(id);
  if (ext?.cancel) {
    ext.cancel();
    return;
  }
  const job = activeDownloads.get(id);
  if (!job) {
    useTransferStore.getState().removeDownload(id);
    return;
  }
  job.state = "cancelling";
  job.abortController.abort();
  activeDownloads.delete(id);
  useTransferStore.getState().updateDownload(id, {
    status: "cancelled",
    speed: undefined,
    eta: undefined,
  });
}

/**
 * Safely converts any value (number, bigint, or bigInt.BigInteger object) to a standard JS number.
 */
function toNumber(val: any): number {
  if (val == null) return 0;
  if (typeof val === "number") return val;
  if (typeof val === "bigint") return Number(val);
  if (typeof val === "object" && typeof val.toJSNumber === "function") {
    return val.toJSNumber();
  }
  const n = Number(val);
  return isFinite(n) ? n : 0;
}

/**
 * Safely resolves a channel ID string to a peer entity for GramJS client queries.
 */
async function resolvePeer(channelId: string): Promise<any> {
  const { getClient } = await import("./client");
  const client = getClient();
  const id = canonicalChannelId(channelId);
  try {
    return await client.getInputEntity(id);
  } catch (err) {
    logger.warn(`[downloader] getInputEntity failed for ${id}, trying getEntity:`, err);
    return await client.getEntity(id);
  }
}

export async function resolveDownloadSegments(
  channelId: string,
  messageId: number,
  options?: DownloadFileOptions
): Promise<{ peer: any; segments: ResolvedDownloadSegment[]; totalSize: number }> {
  const { getClient } = await import("./client");
  const client = getClient();
  if (!client.connected) {
    await client.connect();
  }

  const peer = await resolvePeer(channelId);
  const segSpecs =
    options?.segments && options.segments.length > 0
      ? options.segments
      : [{ messageId, size: 0 }];

  const messages = await client.getMessages(peer, {
    ids: segSpecs.map((s) => s.messageId),
  });
  const byId = new Map<number, any>();
  for (const m of Array.isArray(messages) ? messages : []) {
    if (m?.id) byId.set(Number(m.id), m);
  }

  const resolved: ResolvedDownloadSegment[] = [];
  let wireTotal = 0;

  for (let i = 0; i < segSpecs.length; i++) {
    const spec = segSpecs[i];
    let msg = byId.get(Number(spec.messageId));
    if (!msg && segSpecs.length === 1 && Array.isArray(messages) && messages.length === 1) {
      msg = messages[0];
    }
    if (!msg || !msg.media) {
      throw new Error(i18n.t("messages:download.errors.mediaNotFound"));
    }
    const segSize = toNumber(
      (msg as any).file?.size ??
        (msg.media as any)?.document?.size ??
        spec.size ??
        0
    );
    wireTotal += segSize;
    resolved.push({
      messageId: Number(spec.messageId),
      media: msg.media,
      size: segSize,
    });
  }

  const totalSize = options?.plainSize ?? options?.enc?.plainSize ?? wireTotal;
  return { peer, segments: resolved, totalSize };
}

/**
 * Unified multi-segment & E2EE plaintext chunk stream used across disk streaming,
 * preview prefix reads, ZIP bundling, and memory buffer fallbacks.
 */
export async function* iterateTelegramPlainChunks(params: {
  peer: any;
  segments: ResolvedDownloadSegment[];
  enc?: TeleFileEncryption;
  encryptionKey?: CryptoKey | null;
  requestSize?: number;
  signal?: AbortSignal;
}): AsyncGenerator<Uint8Array> {
  const [{ getClient }, { iteratePipelinedDownloadParts }] = await Promise.all([
    import("./client"),
    import("./pipelinedDownload"),
  ]);
  const client = getClient();
  const decryptor =
    params.enc && params.enc.v === 1
      ? new StreamDecryptor(
          params.encryptionKey ?? (await requireEncryptionKey(params.enc.s))
        )
      : null;

  let finishedAllSegments = false;
  try {
    for (const seg of params.segments) {
      if (params.signal?.aborted) {
        throw new DOMException("Download aborted", "AbortError");
      }
      const iterator = iteratePipelinedDownloadParts({
        client,
        media: seg.media,
        peer: params.peer,
        messageId: seg.messageId,
        fileSize: seg.size,
        requestSize: params.requestSize ?? DOWNLOAD_CHUNK_SIZE,
        concurrency: DEFAULT_DOWNLOAD_CONCURRENCY,
        signal: params.signal,
      });

      for await (const wireChunk of iterator) {
        if (params.signal?.aborted) {
          throw new DOMException("Download aborted", "AbortError");
        }
        const outChunk = decryptor ? await decryptor.pushChunk(wireChunk) : wireChunk;
        if (outChunk.length > 0) {
          yield outChunk;
        }
      }
    }

    if (params.signal?.aborted) {
      throw new DOMException("Download aborted", "AbortError");
    }
    if (decryptor) {
      decryptor.finish();
    }
    finishedAllSegments = true;
  } catch (err: any) {
    if (err instanceof EncryptionError && err.code === "invalid_passphrase") {
      void useEncryptionStore.getState().evictDerivedKey(params.enc?.s);
    }
    throw err;
  } finally {
    // Do not validate stream EOF truncation if caller intentionally broke early
    // (e.g., prefix inspection at 64 KiB).
    void finishedAllSegments;
  }
}

async function exportKeyToBase64(key: CryptoKey | null): Promise<string | null> {
  if (!key) return null;
  if (typeof crypto === "undefined" || !crypto.subtle) {
    throw new Error("WebCrypto SubtleCrypto is required to export the active encryption key.");
  }
  const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
  let bin = "";
  for (let i = 0; i < raw.length; i++) bin += String.fromCharCode(raw[i]);
  return btoa(bin);
}

/**
 * Downloads a file from the Telegram channel and saves it to disk using Tauri file dialog.
 */
export async function downloadFileFromTelegram(
  channelId: string,
  messageId: number,
  fileName: string,
  onProgress?: (progress: number) => void,
  options?: DownloadFileOptions
): Promise<void> {
  await acquireWakeLock();
  try {
    let decryptionKey: CryptoKey | null = options?.encryptionKey ?? null;
    if (options?.enc && options.enc.v === 1 && !decryptionKey) {
      decryptionKey = await requireEncryptionKey(options.enc.s);
    }

    const safeFileName =
      fileName.replace(/[/\\?%*:|"<>]/g, "_").trim() || "download";

    // Pure-Rust zero-JS download path (supports single, multi-segment, and TDE1 E2EE).
    if (!isWebRuntime() && getMtprotoBackendMode() === "rust") {
      const nativeCtx = await tryResolveNativeChannel(channelId);
      if (nativeCtx) {
        const targetPath = await tauriSaveDialog({ defaultPath: safeFileName });
        if (!targetPath) {
          toast.info(i18n.t("messages:download.cancelled"));
          return;
        }
        const msgIds =
          options?.segments && options.segments.length > 0
            ? options.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
            : [Number(messageId)];
        const expectedSize =
          options?.plainSize ??
          options?.enc?.plainSize ??
          (options?.segments?.reduce((sum, s) => sum + (Number(s.size) || 0), 0) ?? 0);
        const e2eeKeyB64 = await exportKeyToBase64(decryptionKey);
        const id = `${channelId}:${messageId}:${Date.now()}`;
        useTransferStore.getState().addDownload({
          id,
          name: fileName,
          size: expectedSize,
          progress: 5,
          receivedBytes: 0,
          status: "downloading",
          channelId,
          messageId,
          segments: options?.segments,
          enc: options?.enc,
          plainSize: options?.plainSize,
          supportsPause: false,
        });
        onProgress?.(5);
        const isContentUri = targetPath.startsWith("content://");
        const downloadDest = isContentUri
          ? await (await import("@tauri-apps/api/core")).invoke<string>("get_preview_cache_path", {
              fileName: `dl_stage_${Date.now()}_${Math.random().toString(36).slice(2, 8)}_${messageId}.bin`,
            })
          : targetPath;
        const copyController = new AbortController();
        let cancelled = false;
        let lastTickAt = Date.now();
        let lastTickBytes = 0;
        registerExternalTransferControl(id, {
          cancel: () => {
            cancelled = true;
            copyController.abort();
            void cancelNativeDownload(id).catch(() => {});
            unregisterExternalTransferControl(id);
            useTransferStore.getState().updateDownload(id, {
              status: "cancelled",
              speed: undefined,
              eta: undefined,
            });
          },
        });
        const unlisten = await listenNativeDownloadProgress((p) => {
          if (p.transferId !== id || cancelled) return;
          const now = Date.now();
          const dt = (now - lastTickAt) / 1000;
          const denom = p.totalBytes > 0 ? p.totalBytes : expectedSize;
          const cap = isContentUri ? 90 : 99;
          const pct = denom > 0 ? Math.min(cap, Math.round((p.bytesReceived / denom) * cap)) : 5;
          const speed = dt >= 0.25 ? (p.bytesReceived - lastTickBytes) / dt : undefined;
          if (dt >= 0.25) {
            lastTickAt = now;
            lastTickBytes = p.bytesReceived;
          }
          const eta =
            speed && speed > 0 && denom > p.bytesReceived
              ? Math.round((denom - p.bytesReceived) / speed)
              : undefined;
          onProgress?.(pct);
          useTransferStore.getState().updateDownload(id, {
            progress: pct,
            receivedBytes: p.bytesReceived,
            ...(speed !== undefined ? { speed } : {}),
            ...(eta !== undefined ? { eta } : {}),
          });
        });
        try {
          if (cancelled) {
            throw new DOMException("Download cancelled", "AbortError");
          }
          const bytes = await downloadFileNative(
            nativeCtx.creds,
            {
              channel: nativeCtx.channel,
              messageIds: msgIds,
              plainSize: expectedSize,
              ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
            },
            downloadDest,
            id
          );
          if (cancelled) {
            if (isContentUri) {
              const { remove } = await import("@tauri-apps/plugin-fs");
              await remove(downloadDest).catch(() => {});
            }
            return;
          }
          if (isContentUri) {
            await copyLocalFileToContentUri(
              downloadDest,
              targetPath,
              bytes,
              copyController.signal,
              (copied, total) => {
                if (cancelled || total <= 0) return;
                const copyPct = Math.min(99, 90 + Math.round((copied / total) * 9));
                onProgress?.(copyPct);
                useTransferStore.getState().updateDownload(id, { progress: copyPct });
              }
            );
          }
          if (cancelled) return;
          onProgress?.(100);
          useTransferStore.getState().updateDownload(id, {
            status: "done",
            progress: 100,
            receivedBytes: bytes,
            speed: undefined,
            eta: undefined,
          });
          toast.success(i18n.t("messages:download.success", { defaultValue: `Saved "${fileName}"` }));
          return;
        } catch (err: any) {
          if (isContentUri) {
            const { remove } = await import("@tauri-apps/plugin-fs");
            await remove(downloadDest).catch(() => {});
          }
          if (cancelled) return;
          useTransferStore.getState().updateDownload(id, {
            status: "error",
            error: err?.message || String(err),
            speed: undefined,
            eta: undefined,
          });
          throw err;
        } finally {
          unregisterExternalTransferControl(id);
          unlisten();
        }
      }
    }

    const { peer, segments, totalSize } = await resolveDownloadSegments(
      channelId,
      messageId,
      options
    );

    if (isWebRuntime()) {
      const BROWSER_DOWNLOAD_RAM_LIMIT = 1.5 * 1024 * 1024 * 1024;
      if (totalSize > BROWSER_DOWNLOAD_RAM_LIMIT) {
        throw new Error(
          "Files larger than 1.5 GiB require the desktop or mobile app to stream directly to disk."
        );
      }
      const id = `${channelId}:${messageId}:${Date.now()}`;
      const ac = new AbortController();
      let paused = false;
      registerExternalTransferControl(id, {
        pause: () => {
          paused = true;
          useTransferStore.getState().updateDownload(id, { status: "paused", speed: undefined, eta: undefined });
        },
        resume: () => {
          paused = false;
          useTransferStore.getState().updateDownload(id, { status: "downloading", error: undefined });
        },
        cancel: () => {
          ac.abort();
          unregisterExternalTransferControl(id);
          useTransferStore.getState().updateDownload(id, { status: "cancelled", speed: undefined, eta: undefined });
        },
      });
      useTransferStore.getState().addDownload({
        id,
        name: fileName,
        size: totalSize,
        progress: 0,
        receivedBytes: 0,
        status: "downloading",
        channelId,
        messageId,
      });

      const chunks: Uint8Array[] = [];
      let received = 0;
      let lastTickAt = Date.now();
      let lastTickBytes = 0;
      try {
        for await (const chunk of iterateTelegramPlainChunks({
          peer,
          segments,
          enc: options?.enc,
          encryptionKey: decryptionKey,
          requestSize: DOWNLOAD_CHUNK_SIZE,
          signal: ac.signal,
        })) {
          while (paused && !ac.signal.aborted) {
            await sleep(PAUSE_POLL_MS);
          }
          if (ac.signal.aborted) break;
          chunks.push(chunk);
          received += chunk.length;
          const now = Date.now();
          const elapsed = now - lastTickAt;
          if (elapsed >= PROGRESS_THROTTLE_MS) {
            const pct = Math.min(99, downloadPercent(received, totalSize));
            const rawSpeed = downloadSpeed(received, lastTickBytes, elapsed);
            const speed = rawSpeed > 0 ? rawSpeed : undefined;
            const eta = speed !== undefined ? downloadEta(totalSize, received, speed) : undefined;
            useTransferStore.getState().updateDownload(id, {
              progress: pct,
              receivedBytes: received,
              speed,
              eta,
            });
            onProgress?.(pct);
            lastTickAt = now;
            lastTickBytes = received;
          }
        }
        if (ac.signal.aborted) return;
        const blob = new Blob(chunks as BlobPart[]);
        chunks.length = 0;
        triggerBrowserBlobDownload(blob, safeFileName);
        onProgress?.(100);
        useTransferStore.getState().updateDownload(id, {
          status: "done",
          progress: 100,
          receivedBytes: received,
          speed: undefined,
          eta: undefined,
        });
      } catch (err: any) {
        if (!ac.signal.aborted) {
          useTransferStore.getState().updateDownload(id, {
            status: "error",
            error: err?.message || String(err),
            speed: undefined,
            eta: undefined,
          });
          throw err;
        }
      } finally {
        unregisterExternalTransferControl(id);
      }
      return;
    }

    const targetPath = await tauriSaveDialog({
      defaultPath: safeFileName,
    });

    if (!targetPath) {
      toast.info(i18n.t("messages:download.cancelled"));
      return;
    }

    const id = `${channelId}:${messageId}:${Date.now()}`;
    useTransferStore.getState().addDownload({
      id,
      name: fileName,
      size: totalSize,
      progress: 0,
      receivedBytes: 0,
      status: "downloading",
      channelId,
      messageId,
    });

    const job: DownloadJob = {
      id,
      channelId,
      messageId,
      name: fileName,
      targetPath,
      peer,
      media: segments[0].media,
      segments,
      decryptor: decryptionKey ? new StreamDecryptor(decryptionKey) : null,
      encSaltB64: options?.enc?.s,
      size: totalSize,
      received: 0,
      written: 0,
      pending: [],
      pendingBytes: 0,
      state: "running",
      abortController: new AbortController(),
      running: false,
      lastTickAt: Date.now(),
      lastTickBytes: 0,
      onProgress,
    };

    activeDownloads.set(id, job);
    void runDownload(job);
  } catch (error: any) {
    logger.error("Failed to download file:", error);
    if (error instanceof EncryptionError && error.code === "locked") {
      return;
    }
    toast.error(error?.message || i18n.t("messages:download.failed"));
    throw error;
  } finally {
    await releaseWakeLock();
  }
}

/**
 * Streams a Telegram file (single or multi-segment, plain or E2EE) directly to
 * a local filesystem path in bounded batches without buffering in JavaScript RAM.
 */
async function tryResolveNativeChannel(
  channelId: string
): Promise<{ creds: NativeCredentials; channel: NativeChannelRef } | null> {
  if (getMtprotoBackendMode() !== "rust") return null;
  if (!(await isNativeMtprotoAvailable())) {
    throw new Error(
      "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
    );
  }
  const creds = getActiveNativeCredentials();
  if (!creds) {
    throw new Error("Native Rust session credentials are unavailable.");
  }
  const channel = await resolveNativeChannelRef(creds, channelId);
  return { creds, channel };
}

/**
 * Streams a local staged temp file into an Android SAF `content://` URI in
 * bounded 512 KiB chunks via `read_file_chunk` + `writeDownloadChunk`, then
 * deletes the staged temp file.
 */
export async function copyLocalFileToContentUri(
  localPath: string,
  contentUri: string,
  totalBytes: number,
  signal?: AbortSignal,
  onCopyProgress?: (copied: number, total: number) => void
): Promise<number> {
  const { invoke } = await import("@tauri-apps/api/core");
  const { remove } = await import("@tauri-apps/plugin-fs");
  const CHUNK_BYTES = 512 * 1024;
  let offset = 0;
  try {
    if (totalBytes <= 0) {
      if (signal?.aborted) {
        await discardDownloadFile(contentUri);
        throw new DOMException("Download aborted", "AbortError");
      }
      await finalizeDownloadFile(contentUri);
      onCopyProgress?.(0, 0);
      return 0;
    }
    while (offset < totalBytes) {
      if (signal?.aborted) {
        await discardDownloadFile(contentUri);
        throw new DOMException("Download aborted", "AbortError");
      }
      const length = Math.min(CHUNK_BYTES, totalBytes - offset);
      const raw = await invoke<ArrayBuffer | Uint8Array | number[]>("read_file_chunk", {
        path: localPath,
        offset,
        length,
      });
      const chunk = raw instanceof Uint8Array ? raw : new Uint8Array(raw);
      if (chunk.length === 0) break;
      await writeDownloadChunk(contentUri, chunk, offset > 0);
      offset += chunk.length;
      onCopyProgress?.(offset, totalBytes);
    }
    await finalizeDownloadFile(contentUri);
    return offset;
  } catch (err) {
    await discardDownloadFile(contentUri).catch(() => {});
    throw err;
  } finally {
    await remove(localPath).catch(() => {});
  }
}

export async function streamFileToLocalPath(
  channelId: string,
  messageId: number,
  targetPath: string,
  onProgress?: (progress: number) => void,
  signal?: AbortSignal,
  expectedSize = 0,
  options?: DownloadFileOptions
): Promise<number> {
  if (signal?.aborted) {
    throw new DOMException("Download aborted", "AbortError");
  }

  onProgress?.(5);

  let decryptionKey: CryptoKey | null = options?.encryptionKey ?? null;
  if (options?.enc && options.enc.v === 1 && !decryptionKey) {
    decryptionKey = await requireEncryptionKey(options.enc.s);
  }

  // Zero-JS native Rust download path (plain + TDE1 E2EE), including Android SAF staging.
  {
    const nativeCtx = await tryResolveNativeChannel(channelId);
    if (nativeCtx) {
      const msgIds =
        options?.segments && options.segments.length > 0
          ? options.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
          : [Number(messageId)];
      const nativePlainSize =
        expectedSize > 0
          ? expectedSize
          : options?.plainSize ?? options?.enc?.plainSize ?? 0;
      const e2eeKeyB64 = await exportKeyToBase64(decryptionKey);
      const isContentUri = targetPath.startsWith("content://");
      const downloadDest = isContentUri
        ? await (await import("@tauri-apps/api/core")).invoke<string>("get_preview_cache_path", {
            fileName: `dl_stage_${Date.now()}_${Math.random().toString(36).slice(2, 8)}_${messageId}.bin`,
          })
        : targetPath;
      const transferId = `stream:${Date.now()}:${messageId}`;
      const onAbort = () => {
        void cancelNativeDownload(transferId).catch(() => {});
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      const unlisten = onProgress
        ? await listenNativeDownloadProgress((p) => {
            if (p.transferId !== transferId) return;
            if (p.totalBytes > 0) {
              const cap = isContentUri ? 90 : 99;
              onProgress(Math.min(cap, Math.round((p.bytesReceived / p.totalBytes) * cap)));
            }
          })
        : null;
      try {
        const bytes = await downloadFileNative(
          nativeCtx.creds,
          {
            channel: nativeCtx.channel,
            messageIds: msgIds,
            plainSize: nativePlainSize,
            ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
          },
          downloadDest,
          transferId
        );
        if (isContentUri) {
          await copyLocalFileToContentUri(downloadDest, targetPath, bytes, signal);
        }
        onProgress?.(100);
        return bytes;
      } catch (err) {
        if (isContentUri) {
          const { remove } = await import("@tauri-apps/plugin-fs");
          await remove(downloadDest).catch(() => {});
        }
        if (getMtprotoBackendMode() === "rust") {
          throw err;
        }
        logger.warn("[downloader] native Rust download failed, falling back to GramJS:", err);
      } finally {
        signal?.removeEventListener("abort", onAbort);
        unlisten?.();
      }
    }
  }

  const { peer, segments, totalSize } = await resolveDownloadSegments(
    channelId,
    messageId,
    options
  );
  onProgress?.(15);
  const effectiveSize = totalSize > 0 ? totalSize : expectedSize;

  const batchLimit = getWriteBatchBytes();
  let pending: Uint8Array[] = [];
  let pendingBytes = 0;
  let received = 0;
  let written = 0;
  let lastProgressPct = -1;

  const flushBatch = async () => {
    if (pendingBytes <= 0) return;
    const merged = concatChunks(pending, pendingBytes);
    pending = [];
    pendingBytes = 0;
    await writeDownloadChunk(targetPath, merged, written > 0);
    written += merged.length;
  };

  await acquireWakeLock();
  try {
    for await (const chunk of iterateTelegramPlainChunks({
      peer,
      segments,
      enc: options?.enc,
      encryptionKey: decryptionKey,
      requestSize: DOWNLOAD_CHUNK_SIZE,
      signal,
    })) {
      if (signal?.aborted) {
        await discardDownloadFile(targetPath);
        throw new DOMException("Download aborted", "AbortError");
      }
      pending.push(chunk);
      pendingBytes += chunk.length;
      received += chunk.length;

      if (pendingBytes >= batchLimit) {
        await flushBatch();
      }

      if (effectiveSize > 0) {
        const rawPct = downloadPercent(received, effectiveSize);
        const pct = Math.min(99, 15 + Math.round((rawPct / 100) * 84));
        if (pct !== lastProgressPct) {
          lastProgressPct = pct;
          onProgress?.(pct);
        }
      }
    }

    if (signal?.aborted) {
      await discardDownloadFile(targetPath);
      throw new DOMException("Download aborted", "AbortError");
    }

    if (received <= 0) {
      throw new Error(i18n.t("messages:download.errors.mediaFailed"));
    }
    if (effectiveSize > 0 && !options?.enc && received !== effectiveSize) {
      throw new Error(
        `Incomplete download: expected ${effectiveSize} bytes, received ${received}.`
      );
    }

    await flushBatch();
    await finalizeDownloadFile(targetPath);
    onProgress?.(100);
    return received;
  } catch (err) {
    await discardDownloadFile(targetPath);
    throw err;
  } finally {
    await releaseWakeLock();
  }
}

/**
 * Streams an arbitrary plaintext byte range of a catalog file to `targetPath`.
 *
 * Used by the local WebDAV bridge so HTTP `Range` requests fetch only the
 * needed wire bytes through the existing pipelined downloader. Plain and
 * single-segment E2EE files never decode data before the requested range;
 * legacy multi-segment E2EE files whose segment boundaries cannot be inferred
 * fall back to sequential decryption from the start of the file.
 */
export async function streamTeleFileRangeToLocalPath(
  channelId: string,
  file: TeleFile,
  rangeStart: number,
  rangeEnd: number,
  targetPath: string,
  options: { encryptionKey?: CryptoKey | null; signal?: AbortSignal } = {}
): Promise<number> {
  const signal = options.signal;
  if (signal?.aborted) throw new DOMException("Download aborted", "AbortError");

  const totalSize = Number(file.size);
  if (!Number.isFinite(totalSize) || totalSize <= 0) {
    throw new RangeError("File has no plaintext bytes to serve");
  }
  const start = Math.max(0, Math.floor(rangeStart));
  const end = Math.min(totalSize - 1, Math.floor(rangeEnd));
  if (!Number.isFinite(start) || !Number.isFinite(end) || start > end) {
    throw new RangeError("Invalid byte range");
  }

  // Zero-JS native Rust range streaming for WebDAV GET/Range (plain + TDE1 E2EE),
  // including Android SAF `content://` staging via a temp file.
  if (getMtprotoBackendMode() === "rust") {
    const nativeCtx = await tryResolveNativeChannel(channelId);
    if (nativeCtx) {
      const encrypted = Boolean(file.enc && file.enc.v === 1);
      let key: CryptoKey | null = options.encryptionKey ?? null;
      if (encrypted && !key) {
        const encState = useEncryptionStore.getState();
        key = file.enc?.s
          ? encState.keysBySalt[file.enc.s] ??
            (encState.config?.saltB64 === file.enc.s ? encState.masterKey : null)
          : encState.masterKey;
      }
      if (encrypted && !key) {
        throw new EncryptionError(
          "locked",
          file.enc?.s && useEncryptionStore.getState().masterKey
            ? "No unlocked encryption key matches this file's salt; unlock TeleDrive with the matching passphrase."
            : "Encryption key is locked; unlock TeleDrive before reading encrypted files."
        );
      }
      const e2eeKeyB64 = await exportKeyToBase64(key);
      const msgIds =
        file.segments && file.segments.length > 0
          ? file.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
          : [Number(file.messageId)];
      const isContentUri = targetPath.startsWith("content://");
      const rangeDest = isContentUri
        ? await (await import("@tauri-apps/api/core")).invoke<string>("get_preview_cache_path", {
            fileName: `dl_stage_r_${Date.now()}_${Math.random().toString(36).slice(2, 8)}_${file.messageId}.bin`,
          })
        : targetPath;
      const transferId = `range:${Date.now()}:${file.messageId}`;
      const onAbort = () => {
        void cancelNativeDownload(transferId).catch(() => {});
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      try {
        const written = await downloadRangeNative(
          nativeCtx.creds,
          {
            channel: nativeCtx.channel,
            messageIds: msgIds,
            plainSize: file.enc?.plainSize ?? totalSize,
            ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
          },
          start,
          end,
          rangeDest,
          transferId
        );
        if (isContentUri) {
          await copyLocalFileToContentUri(rangeDest, targetPath, written, signal);
        }
        return written;
      } catch (err) {
        if (isContentUri) {
          const { remove } = await import("@tauri-apps/plugin-fs");
          await remove(rangeDest).catch(() => {});
        }
        throw err;
      } finally {
        signal?.removeEventListener("abort", onAbort);
      }
    }
  }
  const needed = end - start + 1;

  const { peer, segments } = await resolveDownloadSegments(
    channelId,
    file.messageId,
    { segments: file.segments, enc: file.enc, plainSize: file.size }
  );
  if (segments.length === 0) {
    throw new Error("File has no downloadable Telegram segments");
  }

  const encrypted = Boolean(file.enc && file.enc.v === 1);
  let encryptionKey: CryptoKey | null = options.encryptionKey ?? null;
  if (encrypted && !encryptionKey) {
    // Never open the interactive unlock prompt from a background WebDAV
    // request; the bridge turns this into a 403 the client can show.
    const encState = useEncryptionStore.getState();
    encryptionKey = file.enc?.s
      ? encState.keysBySalt[file.enc.s] ??
        (encState.config?.saltB64 === file.enc.s ? encState.masterKey : null)
      : encState.masterKey;
  }
  if (encrypted && !encryptionKey) {
    throw new EncryptionError(
      "locked",
      file.enc?.s && useEncryptionStore.getState().masterKey
        ? "No unlocked encryption key matches this file's salt; unlock TeleDrive with the matching passphrase."
        : "Encryption key is locked; unlock TeleDrive before reading encrypted files."
    );
  }

  const [{ getClient }, { iteratePipelinedDownloadParts }] = await Promise.all([
    import("./client"),
    import("./pipelinedDownload"),
  ]);
  const client = getClient();
  const batchLimit = getWriteBatchBytes();
  // Set by the segment loop before streamSegmentRange() runs.
  let currentSegmentPlainSize = totalSize;
  let pending: Uint8Array[] = [];
  let pendingBytes = 0;
  let written = 0;

  const flush = async () => {
    if (pendingBytes <= 0) return;
    const merged = concatChunks(pending, pendingBytes);
    pending = [];
    pendingBytes = 0;
    await writeDownloadChunk(targetPath, merged, written > 0);
    written += merged.length;
  };

  const push = async (bytes: Uint8Array, limit: number) => {
    if (bytes.length > limit) bytes = bytes.subarray(0, limit);
    if (bytes.length === 0) return;
    pending.push(bytes);
    pendingBytes += bytes.length;
    if (pendingBytes >= batchLimit) await flush();
  };

  /** Reads `count` raw wire bytes from the start of one segment. */
  const readWirePrefix = async (
    segment: { messageId: number; media: any; size: number },
    count: number
  ): Promise<Uint8Array> => {
    const parts: Uint8Array[] = [];
    let received = 0;
    for await (const chunk of iteratePipelinedDownloadParts({
      client,
      media: segment.media,
      peer,
      messageId: segment.messageId,
      fileSize: segment.size,
      startOffset: 0,
      endOffset: Math.max(0, count - 1),
      requestSize: 64 * 1024,
      concurrency: 1,
      signal,
    })) {
      if (received >= count) break;
      const take = Math.min(chunk.length, count - received);
      parts.push(chunk.subarray(0, take));
      received += take;
      if (received >= count) break;
    }
    if (received < count) {
      throw new EncryptionError("truncated_stream", "Encrypted header is truncated.");
    }
    return concatChunks(parts, received);
  };

  let cachedE2eeHeader: Uint8Array | null = null;

  const streamSegmentRange = async (
    segmentIndex: number,
    priorBlockOffset: number,
    segment: { messageId: number; media: any; size: number },
    localStart: number,
    localEnd: number,
    limit: number
  ): Promise<void> => {
    if (!encrypted) {
      let produced = 0;
      for await (const chunk of iteratePipelinedDownloadParts({
        client,
        media: segment.media,
        peer,
        messageId: segment.messageId,
        fileSize: segment.size,
        startOffset: localStart,
        endOffset: localEnd,
        requestSize: DOWNLOAD_CHUNK_SIZE,
        concurrency: DEFAULT_DOWNLOAD_CONCURRENCY,
        signal,
      })) {
        const before = written + pendingBytes;
        await push(chunk, limit - produced);
        produced += written + pendingBytes - before;
        if (produced >= limit) break;
      }
      return;
    }

    if (!cachedE2eeHeader) {
      cachedE2eeHeader = await readWirePrefix(segments[0], E2EE_HEADER_BYTES);
    }
    let startBlock: number;
    let wireStartOffset: number;
    let wireEndOffset: number;
    let firstBlockSkipBytes: number;
    let plainLengthNeeded: number;
    let fileSalt: Uint8Array;
    let blockSize: number;

    if (segmentIndex === 0) {
      const plan = computeE2eeSeekPlan(
        cachedE2eeHeader,
        currentSegmentPlainSize,
        localStart,
        localEnd
      );
      fileSalt = plan.fileSalt;
      blockSize = plan.blockSize;
      startBlock = plan.startBlock;
      wireStartOffset = plan.wireStartOffset;
      wireEndOffset = plan.wireEndOffset;
      firstBlockSkipBytes = plan.firstBlockSkipBytes;
      plainLengthNeeded = plan.plainLengthNeeded;
    } else {
      // Continuation segments carry NO TDE1 header (only segment 0 does).
      const parsedHeader = parseE2eeHeader(cachedE2eeHeader);
      fileSalt = parsedHeader.fileSalt;
      blockSize = parsedHeader.blockSize;
      const clampedStart = Math.max(0, Math.min(currentSegmentPlainSize - 1, localStart));
      const clampedEnd = Math.max(clampedStart, Math.min(currentSegmentPlainSize - 1, localEnd));
      const frameStride = blockSize + E2EE_FRAME_OVERHEAD;
      startBlock = Math.floor(clampedStart / blockSize);
      const endBlock = Math.floor(clampedEnd / blockSize);
      const endBlockPlainLen = Math.min(
        blockSize,
        currentSegmentPlainSize - endBlock * blockSize
      );
      wireStartOffset = startBlock * frameStride;
      wireEndOffset = Math.min(
        segment.size - 1,
        endBlock * frameStride + endBlockPlainLen + E2EE_FRAME_OVERHEAD - 1
      );
      firstBlockSkipBytes = clampedStart - startBlock * blockSize;
      plainLengthNeeded = clampedEnd - clampedStart + 1;
    }

    const decryptor = new StreamDecryptor(encryptionKey as CryptoKey);
    decryptor.initSeekState(fileSalt, blockSize, priorBlockOffset + startBlock);
    let skip = firstBlockSkipBytes;
    let remaining = Math.min(limit, plainLengthNeeded);
    for await (const wireChunk of iteratePipelinedDownloadParts({
      client,
      media: segment.media,
      peer,
      messageId: segment.messageId,
      fileSize: segment.size,
      startOffset: wireStartOffset,
      endOffset: wireEndOffset,
      requestSize: DOWNLOAD_CHUNK_SIZE,
      concurrency: DEFAULT_DOWNLOAD_CONCURRENCY,
      signal,
    })) {
      let plain = await decryptor.pushChunk(wireChunk);
      if (skip > 0) {
        const drop = Math.min(skip, plain.length);
        skip -= drop;
        plain = plain.subarray(drop);
      }
      if (plain.length === 0) continue;
      const before = written + pendingBytes;
      await push(plain, remaining);
      remaining -= written + pendingBytes - before;
      if (remaining <= 0) break;
    }
  };

  // Segment plaintext sizes: plain wire sizes are plaintext sizes. Encrypted
  // segments are sized from the app's two upload thresholds, which makes the
  // mapping exact for every file this app produced.
  const plainSizes: number[] | null = (() => {
    if (!encrypted) return segments.map((seg) => seg.size);
    const sizes: number[] = [];
    let assigned = 0;
    for (let index = 0; index < segments.length - 1; index++) {
      const wire = segments[index].size;
      const headerBytes = index === 0 ? E2EE_HEADER_BYTES : 0;
      const candidate = [SAFE_FREE_SEGMENT_BYTES, SAFE_PREMIUM_SEGMENT_BYTES].find(
        (plain) =>
          headerBytes +
            plain +
            Math.ceil(plain / E2EE_BLOCK_SIZE) * E2EE_FRAME_OVERHEAD ===
          wire
      );
      if (!candidate) return null;
      sizes.push(candidate);
      assigned += candidate;
    }
    const tail = totalSize - assigned;
    if (tail <= 0) return null;
    sizes.push(tail);
    return sizes;
  })();

  try {
    if (plainSizes) {
      let base = 0;
      let produced = 0;
      for (let index = 0; index < segments.length && produced < needed; index++) {
        currentSegmentPlainSize = plainSizes[index];
        const segStart = base;
        const segEnd = base + plainSizes[index] - 1;
        const priorBlockOffset = Math.ceil(segStart / E2EE_BLOCK_SIZE);
        base += plainSizes[index];
        if (segEnd < start || segStart > end) continue;
        const localStart = Math.max(0, start - segStart);
        const localEnd = Math.min(plainSizes[index] - 1, end - segStart);
        const limit = needed - produced;
        const before = written + pendingBytes;
        await streamSegmentRange(
          index,
          priorBlockOffset,
          segments[index],
          localStart,
          localEnd,
          limit
        );
        produced += written + pendingBytes - before;
      }
    } else {
      // Fallback: decode from the beginning and drop bytes before `start`.
      let skip = start;
      let remaining = needed;
      for await (const chunk of iterateTelegramPlainChunks({
        peer,
        segments,
        enc: file.enc,
        encryptionKey,
        requestSize: DOWNLOAD_CHUNK_SIZE,
        signal,
      })) {
        let bytes = chunk;
        if (skip > 0) {
          const drop = Math.min(skip, bytes.length);
          skip -= drop;
          bytes = bytes.subarray(drop);
        }
        if (bytes.length === 0) continue;
        const before = written + pendingBytes;
        await push(bytes, remaining);
        remaining -= written + pendingBytes - before;
        if (remaining <= 0) break;
      }
    }

    await flush();
    if (written !== needed) {
      throw new EncryptionError(
        "truncated_stream",
        `Telegram returned ${written} of ${needed} requested bytes.`
      );
    }
    await finalizeDownloadFile(targetPath);
    return written;
  } catch (err) {
    await discardDownloadFile(targetPath);
    throw err;
  }
}

/**
 * Downloads at most `maxBytes` of plaintext from the start of a Telegram file into memory.
 */
export async function downloadFilePrefixToBuffer(
  channelId: string,
  messageId: number,
  maxBytes: number,
  onProgress?: (progress: number) => void,
  signal?: AbortSignal,
  options?: DownloadFileOptions
): Promise<{ data: Uint8Array; truncated: boolean; totalSize: number }> {
  if (signal?.aborted) {
    throw new DOMException("Download aborted", "AbortError");
  }

  onProgress?.(10);

  let decryptionKey: CryptoKey | null = options?.encryptionKey ?? null;
  if (options?.enc && options.enc.v === 1 && !decryptionKey) {
    decryptionKey = await requireEncryptionKey(options.enc.s);
  }

  // Zero-JS native Rust prefix read (plain + TDE1 E2EE).
  if (getMtprotoBackendMode() === "rust") {
    const nativeCtx = await tryResolveNativeChannel(channelId);
    if (nativeCtx) {
      const msgIds =
        options?.segments && options.segments.length > 0
          ? options.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
          : [Number(messageId)];
      const plainSize = options?.plainSize ?? options?.enc?.plainSize ?? 0;
      if (!decryptionKey || plainSize > 0) {
        const e2eeKeyB64 = await exportKeyToBase64(decryptionKey);
        const data = await downloadPrefixNative(
          nativeCtx.creds,
          {
            channel: nativeCtx.channel,
            messageIds: msgIds,
            plainSize,
            ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
          },
          maxBytes
        );
        onProgress?.(100);
        const totalSize = options?.plainSize ?? options?.enc?.plainSize ?? 0;
        const truncated = totalSize > 0 ? totalSize > data.length : data.length >= maxBytes;
        return { data, truncated, totalSize };
      }
      throw new Error("Encrypted prefix preview requires known plainSize.");
    }
  }

  const { peer, segments, totalSize } = await resolveDownloadSegments(
    channelId,
    messageId,
    options
  );
  onProgress?.(25);

  // For E2EE streams, block 0 framing requires >= 512 KiB chunks to yield decrypted output cleanly.
  const requestSize =
    options?.enc?.v === 1
      ? DOWNLOAD_CHUNK_SIZE
      : maxBytes <= 64 * 1024
      ? 64 * 1024
      : DOWNLOAD_CHUNK_SIZE;
  const progressDenominator =
    totalSize > 0 ? Math.min(totalSize, maxBytes) : maxBytes;

  const chunks: Uint8Array[] = [];
  let received = 0;

  for await (const chunk of iterateTelegramPlainChunks({
    peer,
    segments,
    enc: options?.enc,
    encryptionKey: decryptionKey,
    requestSize,
    signal,
  })) {
    if (signal?.aborted) {
      throw new DOMException("Download aborted", "AbortError");
    }
    if (chunk.length === 0) continue;

    const remaining = maxBytes - received;
    if (remaining <= 0) break;

    if (chunk.length > remaining) {
      chunks.push(chunk.subarray(0, remaining));
      received += remaining;
    } else {
      chunks.push(chunk);
      received += chunk.length;
    }

    if (progressDenominator > 0) {
      const rawPct = downloadPercent(received, progressDenominator);
      const pct = Math.min(99, 25 + Math.round((rawPct / 100) * 74));
      onProgress?.(pct);
    }
    if (received >= maxBytes) {
      break;
    }
  }

  if (signal?.aborted) {
    throw new DOMException("Download aborted", "AbortError");
  }
  if (received <= 0) {
    throw new Error(i18n.t("messages:download.errors.mediaFailed"));
  }

  onProgress?.(100);
  const data = concatChunks(chunks, received);
  const truncated = totalSize > 0 ? totalSize > data.length : received >= maxBytes;
  return { data, truncated, totalSize };
}

/**
 * Downloads a file's media (plain, encrypted, or multi-segment) into memory.
 */
export async function downloadFileToBuffer(
  channelId: string,
  messageId: number,
  onProgress?: (progress: number) => void,
  signal?: AbortSignal,
  options?: DownloadFileOptions
): Promise<Uint8Array> {
  if (signal?.aborted) {
    throw new DOMException("Download aborted", "AbortError");
  }

  onProgress?.(5);

  // Always stream via iterateTelegramPlainChunks so AbortSignal stops active
  // RPCs immediately and avoids GramJS BinaryWriter + Buffer.concat 2x peak RAM.
  let decryptionKey: CryptoKey | null = options?.encryptionKey ?? null;
  if (options?.enc && options.enc.v === 1 && !decryptionKey) {
    decryptionKey = await requireEncryptionKey(options.enc.s);
  }

  // Zero-JS native Rust preview/buffer download (plain + multi-segment + TDE1 E2EE).
  if (!isWebRuntime() && getMtprotoBackendMode() === "rust") {
    const nativeCtx = await tryResolveNativeChannel(channelId);
    if (nativeCtx) {
      const msgIds =
        options?.segments && options.segments.length > 0
          ? options.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
          : [Number(messageId)];
      const plainSize =
        options?.plainSize ??
        options?.enc?.plainSize ??
        (!options?.enc
          ? options?.segments?.reduce((sum, s) => sum + (Number(s.size) || 0), 0) ?? 0
          : 0);
      const e2eeKeyB64 = await exportKeyToBase64(decryptionKey);
      const spec = {
        channel: nativeCtx.channel,
        messageIds: msgIds,
        plainSize,
        ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
      };
      if (plainSize > 0 && plainSize <= 8 * 1024 * 1024) {
        const data = await downloadPrefixNative(nativeCtx.creds, spec, plainSize);
        onProgress?.(100);
        return data;
      }
      const { invoke } = await import("@tauri-apps/api/core");
      const { readFile, remove } = await import("@tauri-apps/plugin-fs");
      const tmpPath = await invoke<string>("get_preview_cache_path", {
        fileName: `buf_${Date.now()}_${Math.random().toString(36).slice(2, 8)}_${messageId}.bin`,
      });
      const transferId = `buf:${Date.now()}:${Math.random().toString(36).slice(2, 8)}:${messageId}`;
      const onAbort = () => {
        void cancelNativeDownload(transferId).catch(() => {});
      };
      signal?.addEventListener("abort", onAbort, { once: true });
      const unlisten = await listenNativeDownloadProgress((p) => {
        if (p.transferId !== transferId) return;
        const denom = p.totalBytes > 0 ? p.totalBytes : plainSize;
        if (denom > 0) {
          onProgress?.(Math.min(99, Math.round((p.bytesReceived / denom) * 99)));
        }
      });
      try {
        await downloadFileNative(nativeCtx.creds, spec, tmpPath, transferId);
        if (signal?.aborted) {
          throw new DOMException("Download aborted", "AbortError");
        }
        const bytes = await readFile(tmpPath);
        onProgress?.(100);
        return bytes;
      } finally {
        signal?.removeEventListener("abort", onAbort);
        unlisten();
        await remove(tmpPath).catch(() => {});
      }
    }
  }
  const chunks: Uint8Array[] = [];
  try {
    if (signal?.aborted) {
      throw new DOMException("Download aborted", "AbortError");
    }
    const { peer, segments, totalSize } = await resolveDownloadSegments(
      channelId,
      messageId,
      options
    );
    if (signal?.aborted) {
      throw new DOMException("Download aborted", "AbortError");
    }
    onProgress?.(15);
    let received = 0;
    for await (const chunk of iterateTelegramPlainChunks({
      peer,
      segments,
      enc: options?.enc,
      encryptionKey: decryptionKey,
      requestSize: DOWNLOAD_CHUNK_SIZE,
      signal,
    })) {
      chunks.push(chunk);
      received += chunk.length;
      if (totalSize > 0) {
        const streamPct = Math.min(99, 15 + Math.round((received / totalSize) * 84));
        onProgress?.(streamPct);
      }
    }
    if (signal?.aborted) {
      throw new DOMException("Download aborted", "AbortError");
    }
    if (received <= 0) {
      throw new Error(i18n.t("messages:download.errors.mediaFailed"));
    }
    if (totalSize > 0 && !options?.enc && received !== totalSize) {
      throw new Error(
        `Incomplete download: expected ${totalSize} bytes, received ${received}.`
      );
    }
    onProgress?.(100);
    // Avoid 2x copy for single-chunk downloads
    if (chunks.length === 1) {
      const only = chunks[0];
      chunks.length = 0;
      return only;
    }
    const merged = concatChunks(chunks, received);
    chunks.length = 0;
    return merged;
  } catch (error: any) {
    if (error?.name !== "AbortError") {
      logger.error("Failed to download file to buffer:", error);
    }
    throw error;
  } finally {
    chunks.length = 0;
  }
}
