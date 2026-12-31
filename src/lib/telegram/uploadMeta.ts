/**
 * Zero-dependency upload constants, error classes, segment planning, and type
 * definitions shared across GramJS (`uploader.ts`) and pure-Rust callers so
 * non-GramJS runtime chunks never statically import `telegram` (~1.5 MB).
 */

import type { TeleFileEncryption, TeleFileSegment } from "../types";

export const UPLOAD_CHUNK_SIZE = 512 * 1024; // 512 KiB recommended chunk size for Telegram
export const FREE_MAX_FILE_PARTS = 4000; // ~2,000 MiB (1.95 GiB) Telegram non-Premium cap
export const PREMIUM_MAX_FILE_PARTS = 8000; // ~4,000 MiB (3.91 GiB) Telegram Premium cap
// Conservative plaintext segment ceilings aligned cleanly to 512 KiB blocks
// (leaves >= 199 parts headroom below Telegram's cap for E2EE framing overhead).
export const SAFE_FREE_SEGMENT_BYTES = 1_900 * 1024 * 1024;
export const SAFE_PREMIUM_SEGMENT_BYTES = 3_800 * 1024 * 1024;
export const DEFAULT_BIG_PART_CONCURRENCY = 4;
export const CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY = 12;
export const CHUNK_TIMEOUT_MS = 60_000;

export function nextConcurrencyAfterFlood(current: number): number {
  return Math.max(1, Math.floor(current / 2));
}

export function nextConcurrencyAfterCleanAck(
  current: number,
  target: number,
  cleanAcksSinceDrop: number
): { concurrency: number; cleanAcksSinceDrop: number } {
  if (current >= target) {
    return { concurrency: current, cleanAcksSinceDrop: 0 };
  }
  const nextClean = cleanAcksSinceDrop + 1;
  if (nextClean >= CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY) {
    return {
      concurrency: Math.min(target, current + 1),
      cleanAcksSinceDrop: 0,
    };
  }
  return { concurrency: current, cleanAcksSinceDrop: nextClean };
}

export interface PlannedSegment {
  index: number;
  offset: number;
  size: number;
}

/**
 * Splits `totalSize` into sequential upload segments bounded by `maxSegmentBytes`.
 * Returns a single segment `{ index: 0, offset: 0, size: totalSize }` when no split is needed.
 */
export function planFileSegments(
  totalSize: number,
  maxSegmentBytes: number
): PlannedSegment[] {
  if (totalSize <= 0 || maxSegmentBytes <= 0) return [];
  if (totalSize <= maxSegmentBytes) {
    return [{ index: 0, offset: 0, size: totalSize }];
  }
  const segments: PlannedSegment[] = [];
  let offset = 0;
  let index = 0;
  while (offset < totalSize) {
    const size = Math.min(maxSegmentBytes, totalSize - offset);
    segments.push({ index, offset, size });
    offset += size;
    index++;
  }
  return segments;
}

export type UploadSizeValidation =
  | { ok: true; totalParts: number; isBig: boolean }
  | {
      ok: false;
      reason: "empty" | "exceeds_free_limit" | "exceeds_premium_limit";
      totalParts: number;
      maxBytes: number;
    };

/**
 * Validates file size against Telegram's MTProto single-file part limits
 * (4,000 × 512 KiB parts for standard accounts, 8,000 × 512 KiB parts for Premium).
 * When `isPremium === null` (account status could not be determined), 2–4 GiB files
 * are allowed to attempt upload rather than being false-rejected.
 */
export function validateUploadSizeForAccount(
  fileSize: number,
  isPremium: boolean | null
): UploadSizeValidation {
  if (!Number.isFinite(fileSize) || fileSize <= 0) {
    return { ok: false, reason: "empty", totalParts: 0, maxBytes: 0 };
  }
  const totalParts = Math.ceil(fileSize / UPLOAD_CHUNK_SIZE);
  if (totalParts > PREMIUM_MAX_FILE_PARTS) {
    return {
      ok: false,
      reason: "exceeds_premium_limit",
      totalParts,
      maxBytes: PREMIUM_MAX_FILE_PARTS * UPLOAD_CHUNK_SIZE,
    };
  }
  if (isPremium === false && totalParts > FREE_MAX_FILE_PARTS) {
    return {
      ok: false,
      reason: "exceeds_free_limit",
      totalParts,
      maxBytes: FREE_MAX_FILE_PARTS * UPLOAD_CHUNK_SIZE,
    };
  }
  return {
    ok: true,
    totalParts,
    isBig: fileSize > 10 * 1024 * 1024,
  };
}

export interface HashedUploadResult {
  message: any;
  hash: string | null;
  segments?: TeleFileSegment[];
  enc?: TeleFileEncryption;
}

export class UploadPausedError extends Error {
  constructor(message = "Upload paused") {
    super(message);
    this.name = "UploadPausedError";
  }
}

export class UploadCancelledError extends Error {
  constructor(message = "Upload cancelled") {
    super(message);
    this.name = "UploadCancelledError";
  }
}

export function isUploadAbortError(
  err: unknown
): err is UploadPausedError | UploadCancelledError {
  return err instanceof UploadPausedError || err instanceof UploadCancelledError;
}

/**
 * Thrown when `floodWaitAbortSeconds` asks an upload to fail fast instead of
 * waiting out a long Telegram `FLOOD_WAIT`.
 */
export class FloodWaitAbortError extends Error {
  readonly code = "FLOOD_WAIT_ABORT";
  readonly floodSeconds: number;
  readonly floodWaitSeconds: number;
  constructor(floodSeconds: number) {
    super(`Telegram FLOOD_WAIT_${floodSeconds}: requested a ${floodSeconds}s cooldown`);
    this.name = "FloodWaitAbortError";
    this.floodSeconds = floodSeconds;
    this.floodWaitSeconds = floodSeconds;
  }
}

export interface UploadAdvancedOptions {
  /** Stable fingerprint key enabling part-level & segment-level checkpoint resume. */
  checkpointKey?: string;
  /** Split files exceeding Telegram single-file caps into sequential messages (default: true). */
  allowMultiSegment?: boolean;
  /** Override segment threshold (for tests). */
  maxSegmentBytesOverride?: number;
  /** Active E2EE AES-GCM master key (enables TDE1 streaming envelope encryption). */
  encryptionKey?: CryptoKey | null;
  /** Public PBKDF2 KDF salt base64 embedded into `TeleFile.enc.s`. */
  encryptionSaltB64?: string | null;
  /** Optional anonymized Telegram document filename when encrypting (e.g., `<id>.tde`). */
  anonymizedFileName?: string;
  /** Override per-file pipelined chunk concurrency (clamped to 1..16). */
  partConcurrency?: number;
  /** Target MTProto worker connections (1 = primary only, up to 4 total). */
  workerConnections?: number;
  /** AbortSignal used to pause or cancel an in-flight upload immediately. */
  signal?: AbortSignal;
  /** Distinguishes pause (keep checkpoint) from cancel (clear checkpoint). */
  abortReason?: () => "paused" | "cancelled" | null;
  /**
   * WebDAV: abort with `FloodWaitAbortError` when Telegram asks to wait longer
   * than this, so the HTTP client gets `503 + Retry-After` instead of hanging
   * for the full cooldown. Short cooldowns are still waited out normally.
   */
  floodWaitAbortSeconds?: number;
  /**
   * Optional in-flight thumbnail generation promise awaited only right before
   * `client.sendFile()` so chunk 0 starts uploading immediately.
   */
  thumbPromise?: Promise<Uint8Array | null>;
}

/**
 * Distinguish the hashed wrapper from a raw GramJS message. Regular callers
 * still receive the message object unchanged.
 */
export function isHashedUploadResult(value: unknown): value is HashedUploadResult {
  return (
    Boolean(value) &&
    typeof value === "object" &&
    "message" in (value as Record<string, unknown>) &&
    "hash" in (value as Record<string, unknown>)
  );
}

/**
 * Optional callback fired when a chunk or the finalize step is about
 * to be retried. The backup runner wires this to the progress store
 * so the user sees "Retrying 3/5 — waiting 30s" in the overlay
 * instead of a frozen counter. Optional because the regular upload
 * path doesn't have a progress store equivalent.
 */
export type UploadRetryCallback = (event: {
  attempt: number;
  maxAttempts: number;
  waitMs: number;
  floodSeconds: number | null;
  label: string;
  error: any;
}) => void;
