import { Api } from "telegram";
import { logger } from "@/lib/logger";
import { getClient } from "./client";
import { registerPremiumCacheResetListener } from "./sessionState";
import { canonicalChannelId } from "./peerId";
import {
  acquireUploadWorkerPool,
  recordPrimaryFloodWait,
  waitForPrimaryCooldown,
  type UploadWorkerPoolHandle,
} from "./uploadWorkerPool";
// NOTE: we deliberately do NOT import @tauri-apps/plugin-fs here. Its
// `open()` is gated by capability scopes (`fs:allow-open` etc.) — those
// scopes are baked at build time and can't accept the user's arbitrary
// backup source folders. For file-path inputs we read chunks via a Rust
// command (`read_file_chunk`) which has full filesystem access because
// Tauri Rust commands are not subject to the JS plugin-fs scope.
import bigInt from "big-integer";
import { Buffer } from "buffer";
import { invoke } from "@tauri-apps/api/core";
import { withTimeout } from "../storage/metadataStore";
import {
  shouldThrottleOnRetry,
  withTelegramRetry,
  type TelegramRetryEvent,
} from "./rateLimit";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";
import i18n from "@/i18n";
import {
  E2EE_BLOCK_SIZE,
  E2EE_FRAME_OVERHEAD,
  E2EE_HEADER_BYTES,
  StreamEncryptor,
  base64ToBytes,
} from "../secure/e2ee";
import {
  clearUploadCheckpoint,
  loadUploadCheckpoint,
  saveUploadCheckpoint,
  type UploadCheckpoint,
} from "../upload/uploadCheckpoints";
import {
  isAndroidLazyUploadSource,
  readAndroidLazyChunk,
  type AndroidLazyUploadSource,
} from "../upload/androidLazyFile";
import { acquireWakeLock, releaseWakeLock } from "@/lib/runtime/wakeLock";
import { buildUploadCaption } from "../storage/channelFileParser";
import type { TeleFileEncryption, TeleFileSegment } from "../types";
import {
  CHUNK_TIMEOUT_MS,
  CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY,
  DEFAULT_BIG_PART_CONCURRENCY,
  FloodWaitAbortError,
  FREE_MAX_FILE_PARTS,
  isHashedUploadResult,
  isUploadAbortError,
  nextConcurrencyAfterCleanAck,
  nextConcurrencyAfterFlood,
  planFileSegments,
  PREMIUM_MAX_FILE_PARTS,
  SAFE_FREE_SEGMENT_BYTES,
  SAFE_PREMIUM_SEGMENT_BYTES,
  UPLOAD_CHUNK_SIZE,
  UploadCancelledError,
  UploadPausedError,
  validateUploadSizeForAccount,
  type HashedUploadResult,
  type PlannedSegment,
  type UploadAdvancedOptions,
  type UploadRetryCallback,
  type UploadSizeValidation,
} from "./uploadMeta";

export {
  CHUNK_TIMEOUT_MS,
  CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY,
  DEFAULT_BIG_PART_CONCURRENCY,
  FloodWaitAbortError,
  FREE_MAX_FILE_PARTS,
  isHashedUploadResult,
  isUploadAbortError,
  nextConcurrencyAfterCleanAck,
  nextConcurrencyAfterFlood,
  planFileSegments,
  PREMIUM_MAX_FILE_PARTS,
  SAFE_FREE_SEGMENT_BYTES,
  SAFE_PREMIUM_SEGMENT_BYTES,
  UPLOAD_CHUNK_SIZE,
  UploadCancelledError,
  UploadPausedError,
  validateUploadSizeForAccount,
  type HashedUploadResult,
  type PlannedSegment,
  type UploadAdvancedOptions,
  type UploadRetryCallback,
  type UploadSizeValidation,
};

const CHUNK_SIZE = UPLOAD_CHUNK_SIZE;
const SENDFILE_TIMEOUT_MS = 90_000;
const PREMIUM_CACHE_TTL_MS = 5 * 60 * 1000;

let cachedPremium: { isPremium: boolean | null; checkedAt: number } | null = null;

export function resetCachedPremiumStatus(): void {
  cachedPremium = null;
}

registerPremiumCacheResetListener(resetCachedPremiumStatus);

/**
 * Queries Telegram for the signed-in account's Premium status (cached 5 min).
 * Returns `null` if offline or if the mocked client lacks `getMe()`.
 */
export async function detectAccountIsPremium(): Promise<boolean | null> {
  const now = Date.now();
  if (cachedPremium && now - cachedPremium.checkedAt < PREMIUM_CACHE_TTL_MS) {
    return cachedPremium.isPremium;
  }
  try {
    const client = getClient() as any;
    if (typeof client?.getMe !== "function") {
      return null;
    }
    const me = await client.getMe();
    const isPremium = typeof me?.premium === "boolean" ? me.premium : null;
    cachedPremium = { isPremium, checkedAt: now };
    return isPremium;
  } catch {
    return null;
  }
}

async function readUploadChunk(
  filePathOrFile: string | File | AndroidLazyUploadSource,
  isPathInput: boolean,
  start: number,
  end: number
): Promise<Uint8Array> {
  if (isAndroidLazyUploadSource(filePathOrFile)) {
    return await readAndroidLazyChunk(
      filePathOrFile.androidLazyId,
      start,
      end - start
    );
  }
  if (isPathInput) {
    // Read the chunk via the Rust command. This bypasses the JS
    // plugin-fs scope restrictions (capability files) which would
    // otherwise reject arbitrary user-picked backup source folders.
    // The Rust side has full filesystem access; we just stream the
    // requested byte range back as a Vec<u8>.
    const rawRes = await invoke<ArrayBuffer | Uint8Array | number[]>("read_file_chunk", {
      path: filePathOrFile as string,
      offset: start,
      length: end - start,
    });
    if (rawRes instanceof Uint8Array) {
      return rawRes;
    }
    return new Uint8Array(rawRes);
  }
  // Read chunk from HTML File object (regular user upload path —
  // file is in the browser's File API, no Rust needed).
  const blobSlice = (filePathOrFile as File).slice(start, end);
  return new Uint8Array(await blobSlice.arrayBuffer());
}

function buildTelegramThumbFile(thumbBytes: Uint8Array): File | Buffer {
  if (typeof File !== "undefined") {
    const copy = new Uint8Array(thumbBytes.length);
    copy.set(thumbBytes);
    return new File([copy.buffer], "thumb.jpg", { type: "image/jpeg" });
  }
  const buf = Buffer.from(thumbBytes);
  return Object.assign(buf, { name: "thumb.jpg" });
}

interface UploadProgressCallback {
  (uploadedBytes: number, totalBytes: number): void;
}

function appendChunkBytes(a: Uint8Array, b: Uint8Array): Uint8Array {
  if (a.length === 0) return b;
  if (b.length === 0) return a;
  const merged = new Uint8Array(a.length + b.length);
  merged.set(a, 0);
  merged.set(b, a.length);
  return merged;
}

function isStaleResumeError(err: any): boolean {
  const msg = String(err?.errorMessage || err?.message || "").toUpperCase();
  return msg.includes("FILE_ID_INVALID") || msg.includes("FILE_PART_") || msg.includes("PART_INVALID");
}

/**
 * Uploads a file (either from local native path or browser File object) to Telegram storage channel.
 * Supports pipelined chunks, resumable checkpoints, >2/4 GB multi-segment splitting,
 * and optional streaming client-side E2EE (`TDE1`).
 */
export async function uploadFileToTelegram(
  channelId: string,
  fileName: string,
  fileSize: number,
  filePathOrFile: string | File | AndroidLazyUploadSource,
  folderPath: string = "/",
  onProgress?: UploadProgressCallback,
  onRetry?: UploadRetryCallback,
  hash = false,
  thumbBytes?: Uint8Array | null,
  advanced?: UploadAdvancedOptions,
): Promise<any> {
  if (fileSize <= 0) {
    throw new Error(`Cannot upload 0-byte file "${fileName}": Telegram MTProto requires at least 1 byte.`);
  }

  await acquireWakeLock();
  const targetWorkerConnections =
    typeof advanced?.workerConnections === "number" &&
    Number.isFinite(advanced.workerConnections)
      ? Math.max(1, Math.min(4, Math.round(advanced.workerConnections)))
      : 1;
  let workerPool: UploadWorkerPoolHandle | null = null;
  const signal = advanced?.signal;
  let onRaceAbort: (() => void) | null = null;
  try {
    if (targetWorkerConnections > 1) {
      workerPool = await acquireUploadWorkerPool(targetWorkerConnections, {
        nonBlocking: true,
      });
    }
    const allowMultiSegment = advanced?.allowMultiSegment ?? true;
  const isEncrypted = Boolean(advanced?.encryptionKey);
  const effectiveWireTotalEstimate = isEncrypted
    ? E2EE_HEADER_BYTES +
      fileSize +
      Math.ceil(fileSize / E2EE_BLOCK_SIZE) * E2EE_FRAME_OVERHEAD
    : fileSize;

  let maxPlainSegmentBytes = SAFE_FREE_SEGMENT_BYTES;
  if (advanced?.maxSegmentBytesOverride && advanced.maxSegmentBytesOverride > 0) {
    maxPlainSegmentBytes = advanced.maxSegmentBytesOverride;
  } else if (!allowMultiSegment) {
    const rawValidation = validateUploadSizeForAccount(effectiveWireTotalEstimate, null);
    if (!rawValidation.ok) {
      throw new Error(
        i18n.t("messages:upload.exceedsPremiumLimit", {
          name: fileName,
          defaultValue: `"${fileName}" exceeds Telegram's ~4 GB single-file limit.`,
        })
      );
    }
    if (rawValidation.totalParts > FREE_MAX_FILE_PARTS) {
      const isPremium = await detectAccountIsPremium();
      const accountValidation = validateUploadSizeForAccount(effectiveWireTotalEstimate, isPremium);
      if (!accountValidation.ok) {
        throw new Error(
          i18n.t("messages:upload.exceedsFreeLimit", {
            name: fileName,
            defaultValue: `"${fileName}" exceeds Telegram's ~2 GB upload limit for standard accounts (Telegram Premium supports up to ~4 GB).`,
          })
        );
      }
    }
    maxPlainSegmentBytes = Math.max(fileSize, SAFE_PREMIUM_SEGMENT_BYTES);
  } else if (Math.ceil(effectiveWireTotalEstimate / CHUNK_SIZE) > FREE_MAX_FILE_PARTS) {
    const isPremium = await detectAccountIsPremium();
    maxPlainSegmentBytes =
      isPremium === true ? SAFE_PREMIUM_SEGMENT_BYTES : SAFE_FREE_SEGMENT_BYTES;
  } else {
    maxPlainSegmentBytes = SAFE_FREE_SEGMENT_BYTES;
  }

  const plannedSegments = planFileSegments(fileSize, maxPlainSegmentBytes);
  const totalSegs = plannedSegments.length;
  const isPathInput = typeof filePathOrFile === "string";
  const client = getClient();

  let hasher: ReturnType<typeof sha256.create> | null = null;
  if (hash) {
    try {
      hasher = sha256.create();
    } catch (err) {
      logger.warn("[uploader] SHA-256 init failed; uploading without hash:", err);
    }
  }

  const checkpointKey = advanced?.checkpointKey;
  const makeAbortError = () =>
    advanced?.abortReason?.() === "cancelled"
      ? new UploadCancelledError()
      : new UploadPausedError();
  const isCancelledAbort = () =>
    Boolean(signal?.aborted) && advanced?.abortReason?.() === "cancelled";
  const throwIfAborted = () => {
    if (signal?.aborted) {
      throw makeAbortError();
    }
  };
  const abortRacePromise = signal
    ? new Promise<never>((_, reject) => {
        if (signal.aborted) {
          reject(makeAbortError());
          return;
        }
        onRaceAbort = () => reject(makeAbortError());
        signal.addEventListener("abort", onRaceAbort, { once: true });
      })
    : null;
  // Prevent unhandled rejection warnings when uploads complete normally without aborting.
  abortRacePromise?.catch(() => {});

  const requestedPartConcurrency =
    typeof advanced?.partConcurrency === "number" && Number.isFinite(advanced.partConcurrency)
      ? Math.max(1, Math.min(16, Math.round(advanced.partConcurrency)))
      : DEFAULT_BIG_PART_CONCURRENCY;

  let activeCheckpoint: UploadCheckpoint | null =
    checkpointKey ? loadUploadCheckpoint(checkpointKey) : null;
  if (
    activeCheckpoint &&
    (activeCheckpoint.encrypted !== isEncrypted ||
      (activeCheckpoint.maxPlainSegmentBytes !== undefined &&
        activeCheckpoint.maxPlainSegmentBytes !== maxPlainSegmentBytes))
  ) {
    clearUploadCheckpoint(checkpointKey!);
    activeCheckpoint = null;
  }

  let presetFileSalt: Uint8Array | undefined;
  if (isEncrypted && activeCheckpoint?.fileSaltB64) {
    try {
      const parsedSalt = base64ToBytes(activeCheckpoint.fileSaltB64);
      if (parsedSalt.length === 16) presetFileSalt = parsedSalt;
    } catch {
      presetFileSalt = undefined;
    }
  }
  // Never resume an encrypted checkpoint without its exact original file salt
  // — mixing two salts produces an undecryptable ciphertext.
  if (isEncrypted && activeCheckpoint && !presetFileSalt) {
    clearUploadCheckpoint(checkpointKey!);
    activeCheckpoint = null;
  }

  const encryptor = advanced?.encryptionKey
    ? new StreamEncryptor(advanced.encryptionKey, E2EE_BLOCK_SIZE, presetFileSalt)
    : null;

  const uploadedSegments: TeleFileSegment[] = [];
  let primaryMessage: any = null;
  let completedPlainPriorSegs = 0;

  // Replay completed segments locally for deterministic SHA-256 & nonce state
  const priorCompletedCount = activeCheckpoint?.completedSegments?.length ?? 0;
  for (let i = 0; i < totalSegs; i++) {
    throwIfAborted();
    const seg = plannedSegments[i];
    const isMulti = totalSegs > 1;
    const baseTelegramFileName = isEncrypted
      ? advanced?.anonymizedFileName || `encrypted_${Math.random().toString(36).slice(2, 10)}.tde`
      : isMulti
      ? `${fileName}.part${String(i + 1).padStart(3, "0")}`
      : fileName;

    const segWireSize = encryptor
      ? (i === 0 ? E2EE_HEADER_BYTES : 0) +
        seg.size +
        Math.ceil(seg.size / E2EE_BLOCK_SIZE) * E2EE_FRAME_OVERHEAD
      : seg.size;
    const segTotalParts = Math.ceil(segWireSize / CHUNK_SIZE);
    const isBigSeg = segWireSize > 10 * 1024 * 1024;

    if (
      activeCheckpoint &&
      i < priorCompletedCount &&
      activeCheckpoint.completedSegments[i]?.messageId > 0
    ) {
      if (activeCheckpoint.completedSegments[i].size !== segWireSize) {
        // Segment plan shifted (e.g. Premium status changed); restart cleanly.
        clearUploadCheckpoint(checkpointKey!);
        activeCheckpoint = null;
      } else {
        if (hasher) {
          for (let off = 0; off < seg.size; off += CHUNK_SIZE) {
            const end = Math.min(off + CHUNK_SIZE, seg.size);
            const buf = await readUploadChunk(
              filePathOrFile,
              isPathInput,
              seg.offset + off,
              seg.offset + end
            );
            try {
              hasher.update(buf);
            } catch {
              hasher = null;
              break;
            }
          }
        }
        if (encryptor) {
          encryptor.advanceBlockIndex(Math.ceil(seg.size / E2EE_BLOCK_SIZE));
        }
        uploadedSegments.push(activeCheckpoint.completedSegments[i]);
        completedPlainPriorSegs += seg.size;
        onProgress?.(completedPlainPriorSegs, fileSize);
        continue;
      }
    }

    const uploadThisSegment = async (
      allowResumeCheckpoint: boolean,
      skipHashUpdate: boolean
    ): Promise<{ sentMsg: any; wireSize: number }> => {
      const canResume =
        allowResumeCheckpoint &&
        activeCheckpoint &&
        activeCheckpoint.segmentIndex === i &&
        activeCheckpoint.totalParts === segTotalParts &&
        activeCheckpoint.completedParts > 0 &&
        activeCheckpoint.completedParts < segTotalParts;

      const randomFileId = () => {
        const buf = new BigUint64Array(1);
        crypto.getRandomValues(buf);
        return bigInt((buf[0] & 0x7fff_ffff_ffff_ffffn).toString());
      };
      const segFileId = canResume
        ? bigInt(activeCheckpoint!.fileIdStr)
        : randomFileId();
      const resumeFromPart = canResume ? activeCheckpoint!.completedParts : 0;

      const targetConcurrency = segTotalParts > 1 ? requestedPartConcurrency : 1;
      let partConcurrency = targetConcurrency;
      let cleanAcksSinceDrop = 0;
      let wireSentBytes = 0;
      let abortedError: any = null;
      const inFlight = new Set<Promise<void>>();
      const ackedParts = new Set<number>();
      let contiguousAcked = resumeFromPart;
      for (let p = 0; p < resumeFromPart; p++) ackedParts.add(p);

      const persistProgress = () => {
        if (!checkpointKey || isCancelledAbort()) return;
        saveUploadCheckpoint({
          key: checkpointKey,
          segmentIndex: i,
          fileIdStr: segFileId.toString(),
          totalParts: segTotalParts,
          completedParts: contiguousAcked,
          fileSaltB64: encryptor?.fileSaltB64,
          completedSegments: [...uploadedSegments],
          maxPlainSegmentBytes,
          encrypted: isEncrypted,
          updatedAt: Date.now(),
        });
      };

      const onAbortListener = () => {
        if (!abortedError) {
          abortedError = makeAbortError();
        }
      };
      signal?.addEventListener("abort", onAbortListener, { once: true });

      // Segment-local AbortController lets a FloodWaitAbortError cancel sibling
      // in-flight chunk retries immediately instead of leaking RPCs to Telegram.
      const partAbortController = new AbortController();
      const forwardCallerAbort = () => {
        if (!partAbortController.signal.aborted) {
          partAbortController.abort(signal?.reason ?? makeAbortError());
        }
      };
      if (signal?.aborted) {
        forwardCallerAbort();
      } else {
        signal?.addEventListener("abort", forwardCallerAbort, { once: true });
      }
      const partSignal = partAbortController.signal;
      const maxCooldownWaitMs =
        advanced?.floodWaitAbortSeconds !== undefined
          ? Math.max(0, advanced.floodWaitAbortSeconds * 1000)
          : undefined;

      const dispatchPart = async (partIndex: number, wireBytes: Uint8Array) => {
        while (inFlight.size >= partConcurrency && !abortedError && !partSignal.aborted) {
          const racers: Promise<unknown>[] = [Promise.race(inFlight)];
          if (abortRacePromise) racers.push(abortRacePromise);
          await Promise.race(racers).catch((err) => {
            if (isUploadAbortError(err) && !abortedError) {
              abortedError = err;
            }
          });
        }
        if (signal?.aborted && !abortedError) {
          abortedError = makeAbortError();
        }
        if (abortedError || partSignal.aborted) return;

        const chunkLabel = `${isBigSeg ? "SaveBigFilePart" : "SaveFilePart"}(${partIndex}/${segTotalParts})`;
        let retriedThisPart = false;
        let task!: Promise<void>;
        task = (async () => {
          await withTelegramRetry(
            async () => {
              const wireBuffer = Buffer.isBuffer(wireBytes)
                ? wireBytes
                : Buffer.from(wireBytes.buffer, wireBytes.byteOffset, wireBytes.byteLength);
              const req = isBigSeg
                ? new Api.upload.SaveBigFilePart({
                    fileId: segFileId,
                    filePart: partIndex,
                    fileTotalParts: segTotalParts,
                    bytes: wireBuffer,
                  })
                : new Api.upload.SaveFilePart({
                    fileId: segFileId,
                    filePart: partIndex,
                    bytes: wireBuffer,
                  });
              if (workerPool) {
                // Cooldown sleep runs inside invokePart BEFORE timeoutMs starts,
                // so a long FLOOD_WAIT never triggers a spurious 60s timeout error.
                return workerPool.invokePart(client, req, {
                  signal: partSignal,
                  maxCooldownWaitMs,
                  timeoutMs: CHUNK_TIMEOUT_MS,
                  timeoutLabel: chunkLabel,
                });
              }
              await waitForPrimaryCooldown({ signal: partSignal, maxCooldownWaitMs });
              return withTimeout(client.invoke(req), CHUNK_TIMEOUT_MS, chunkLabel);
            },
            chunkLabel,
            5,
            (e) => {
              if (partSignal.aborted) return;
              if (e.floodSeconds !== null && !workerPool) {
                recordPrimaryFloodWait(e.floodSeconds);
              }
              if (
                e.floodSeconds !== null &&
                advanced?.floodWaitAbortSeconds !== undefined &&
                e.floodSeconds > advanced.floodWaitAbortSeconds
              ) {
                const abortErr = new FloodWaitAbortError(e.floodSeconds);
                if (!abortedError) abortedError = abortErr;
                partAbortController.abort(abortErr);
                throw abortErr;
              }
              retriedThisPart = true;
              if (shouldThrottleOnRetry(e) && partConcurrency > 1) {
                partConcurrency = nextConcurrencyAfterFlood(partConcurrency);
                cleanAcksSinceDrop = 0;
              }
              onRetry?.({
                ...e,
                label: chunkLabel,
              });
            },
            partSignal
          );

          if (partSignal.aborted) return;

          if (!retriedThisPart) {
            const recovered = nextConcurrencyAfterCleanAck(
              partConcurrency,
              targetConcurrency,
              cleanAcksSinceDrop
            );
            partConcurrency = recovered.concurrency;
            cleanAcksSinceDrop = recovered.cleanAcksSinceDrop;
          }

          wireSentBytes += wireBytes.length;
          ackedParts.add(partIndex);
          while (ackedParts.has(contiguousAcked)) {
            contiguousAcked++;
          }
          if (checkpointKey && (contiguousAcked % 5 === 0 || contiguousAcked === segTotalParts)) {
            persistProgress();
          }

          const segFraction = segWireSize > 0 ? Math.min(1, wireSentBytes / segWireSize) : 1;
          const approxPlainDone =
            completedPlainPriorSegs + Math.round(seg.size * segFraction);
          onProgress?.(Math.min(approxPlainDone, fileSize), fileSize);
        })()
          .catch((err) => {
            if (!abortedError) abortedError = err;
            if (!partAbortController.signal.aborted) {
              partAbortController.abort(err);
            }
          })
          .finally(() => {
            inFlight.delete(task);
          });
        inFlight.add(task);
      };

      try {
        if (encryptor) {
          let pendingCipher: Uint8Array = i === 0 ? encryptor.header : new Uint8Array(0);
          let plainCursor = 0;
          let outPartIndex = 0;

          while ((plainCursor < seg.size || pendingCipher.length > 0) && !abortedError && !signal?.aborted) {
            while (pendingCipher.length < CHUNK_SIZE && plainCursor < seg.size && !signal?.aborted) {
              const take = Math.min(E2EE_BLOCK_SIZE, seg.size - plainCursor);
              const rawBlock = await readUploadChunk(
                filePathOrFile,
                isPathInput,
                seg.offset + plainCursor,
                seg.offset + plainCursor + take
              );
              plainCursor += take;

              if (hasher && !skipHashUpdate) {
                try {
                  hasher.update(rawBlock);
                } catch (err) {
                  logger.warn("[uploader] SHA-256 update failed; uploading without hash:", err);
                  hasher = null;
                }
              }

              const encryptedFrame = await encryptor.encryptBlock(rawBlock);
              pendingCipher = appendChunkBytes(pendingCipher, encryptedFrame);
            }
            if (signal?.aborted && !abortedError) {
              abortedError = makeAbortError();
              break;
            }

            const emitLen = Math.min(CHUNK_SIZE, pendingCipher.length);
            const wirePart = pendingCipher.slice(0, emitLen);
            pendingCipher = pendingCipher.slice(emitLen);
            const currentPartIdx = outPartIndex++;

            if (currentPartIdx < resumeFromPart) {
              wireSentBytes += wirePart.length;
              continue;
            }
            await dispatchPart(currentPartIdx, wirePart);
          }
        } else {
          for (let partIndex = 0; partIndex < segTotalParts; partIndex++) {
            if (abortedError || signal?.aborted) {
              if (!abortedError) abortedError = makeAbortError();
              break;
            }
            const start = partIndex * CHUNK_SIZE;
            const end = Math.min(start + CHUNK_SIZE, seg.size);

            // Skip disk read completely for resumed parts when hash isn't requested
            if (partIndex < resumeFromPart && (!hasher || skipHashUpdate)) {
              wireSentBytes += end - start;
              continue;
            }

            const chunkBytes = await readUploadChunk(
              filePathOrFile,
              isPathInput,
              seg.offset + start,
              seg.offset + end
            );

            if (hasher && !skipHashUpdate) {
              try {
                hasher.update(chunkBytes);
              } catch (err) {
                logger.warn("[uploader] SHA-256 update failed; uploading without hash:", err);
                hasher = null;
              }
            }

            if (partIndex < resumeFromPart) {
              wireSentBytes += chunkBytes.length;
              continue;
            }
            await dispatchPart(partIndex, chunkBytes);
          }
        }

        if (signal?.aborted && !abortedError) {
          abortedError = makeAbortError();
        }
        if (inFlight.size > 0 && !abortedError) {
          const waitAll = Promise.allSettled(inFlight);
          if (abortRacePromise) {
            await Promise.race([waitAll, abortRacePromise]).catch((err) => {
              if (isUploadAbortError(err) && !abortedError) {
                abortedError = err;
              }
            });
          } else {
            await waitAll;
          }
        }
        if (abortedError) {
          if (isUploadAbortError(abortedError)) {
            if (abortedError instanceof UploadCancelledError && checkpointKey) {
              clearUploadCheckpoint(checkpointKey);
            } else {
              persistProgress();
            }
          } else {
            persistProgress();
          }
          throw abortedError;
        }
      } finally {
        if (!partAbortController.signal.aborted) {
          partAbortController.abort(abortedError ?? new UploadPausedError());
        }
        signal?.removeEventListener("abort", onAbortListener);
        signal?.removeEventListener("abort", forwardCallerAbort);
      }

      throwIfAborted();

      const inputFile: Api.TypeInputFile = isBigSeg
        ? new Api.InputFileBig({
            id: segFileId,
            parts: segTotalParts,
            name: baseTelegramFileName,
          })
        : new Api.InputFile({
            id: segFileId,
            parts: segTotalParts,
            name: baseTelegramFileName,
            md5Checksum: "",
          });

      const caption = buildUploadCaption({
        folderPath,
        fileName,
        seg: i,
        totalSegs,
      });

      const finalizeLabel = "client.sendFile";
      const resolvedThumbBytes =
        i === 0 && !isEncrypted
          ? thumbBytes ??
            (advanced?.thumbPromise
              ? await Promise.race([
                  advanced.thumbPromise.catch(() => null),
                  new Promise<null>((r) => setTimeout(() => r(null), 5000)),
                ])
              : null)
          : null;
      const thumbFile =
        resolvedThumbBytes && resolvedThumbBytes.length > 0
          ? buildTelegramThumbFile(resolvedThumbBytes)
          : undefined;

      const sendFileOnRetry = (e: TelegramRetryEvent) => {
        if (e.floodSeconds !== null) {
          recordPrimaryFloodWait(e.floodSeconds);
        }
        if (
          e.floodSeconds !== null &&
          advanced?.floodWaitAbortSeconds !== undefined &&
          e.floodSeconds > advanced.floodWaitAbortSeconds
        ) {
          throw new FloodWaitAbortError(e.floodSeconds);
        }
        onRetry?.({
          ...e,
          label: finalizeLabel,
        });
      };

      const sentMsg = await withTelegramRetry(
        async () => {
          await waitForPrimaryCooldown({ signal, maxCooldownWaitMs });
          return withTimeout(
            client.sendFile(canonicalChannelId(channelId), {
              file: inputFile,
              forceDocument: true,
              caption,
              parseMode: false,
              ...(thumbFile ? { thumb: thumbFile as any } : {}),
            }),
            SENDFILE_TIMEOUT_MS,
            finalizeLabel
          );
        },
        finalizeLabel,
        3,
        sendFileOnRetry,
        signal
      );

      return { sentMsg, wireSize: segWireSize };
    };

    let segResult: { sentMsg: any; wireSize: number };
    const segStartBlockIndex = Math.ceil(seg.offset / E2EE_BLOCK_SIZE);
    const segStartHasher = (() => {
      if (!hasher || typeof hasher.clone !== "function") return null;
      try {
        return hasher.clone();
      } catch {
        return null;
      }
    })();
    try {
      encryptor?.setBlockIndex(segStartBlockIndex);
      segResult = await uploadThisSegment(true, false);
    } catch (err: any) {
      if (isUploadAbortError(err)) {
        throw err;
      }
      if (checkpointKey && activeCheckpoint && isStaleResumeError(err)) {
        clearUploadCheckpoint(checkpointKey);
        activeCheckpoint = null;
        // Restore exact pre-segment SHA-256 state so stale retry hashes all parts cleanly.
        if (segStartHasher && typeof segStartHasher.clone === "function") {
          hasher = segStartHasher.clone();
          encryptor?.setBlockIndex(segStartBlockIndex);
          segResult = await uploadThisSegment(false, false);
        } else {
          // Cannot rewind partial hasher safely; drop hash instead of saving a corrupt prefix hash.
          hasher = null;
          encryptor?.setBlockIndex(segStartBlockIndex);
          segResult = await uploadThisSegment(false, true);
        }
      } else {
        throw err;
      }
    }

    if (i === 0) primaryMessage = segResult.sentMsg;
    uploadedSegments.push({
      messageId: Number(segResult.sentMsg.id),
      size: segResult.wireSize,
    });
    completedPlainPriorSegs += seg.size;
    onProgress?.(completedPlainPriorSegs, fileSize);

    if (checkpointKey && i + 1 < totalSegs) {
      saveUploadCheckpoint({
        key: checkpointKey,
        segmentIndex: i + 1,
        fileIdStr: "0",
        totalParts: 0,
        completedParts: 0,
        fileSaltB64: encryptor?.fileSaltB64,
        completedSegments: [...uploadedSegments],
        maxPlainSegmentBytes,
        encrypted: isEncrypted,
        updatedAt: Date.now(),
      });
    }
  }

  if (checkpointKey) {
    clearUploadCheckpoint(checkpointKey);
  }

  const finalSegments = uploadedSegments.length > 1 ? uploadedSegments : undefined;
  const encMeta: TeleFileEncryption | undefined = isEncrypted
    ? {
        v: 1,
        s: advanced?.encryptionSaltB64 || encryptor!.fileSaltB64,
        plainSize: fileSize,
      }
    : undefined;

  if (!hash && !finalSegments && !encMeta) {
    return primaryMessage;
  }

  let contentHash: string | null = null;
  if (hasher) {
    try {
      contentHash = bytesToHex(hasher.digest());
    } catch (err) {
      logger.warn("[uploader] SHA-256 digest failed; uploading without hash:", err);
    }
  }

    return {
      message: primaryMessage,
      hash: contentHash,
      ...(finalSegments ? { segments: finalSegments } : {}),
      ...(encMeta ? { enc: encMeta } : {}),
    } satisfies HashedUploadResult;
  } finally {
    if (signal && onRaceAbort) {
      signal.removeEventListener("abort", onRaceAbort);
      onRaceAbort = null;
    }
    workerPool?.release();
    await releaseWakeLock();
  }
}
