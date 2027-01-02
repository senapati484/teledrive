import { gzipSync, Gunzip, strFromU8, strToU8 } from "fflate";
import type { RemoteVaultMetadata, TeleFile } from "../types";
import { normalizeFolderPath } from "../files/pathUtils";

export const INDEX_VERSION = 3;
export const TELEGRAM_TEXT_LIMIT = 4096;
export const CHUNK_TEXT_TARGET = 3900;
export const CHUNK_FILE_CAP = 60;
const COMPRESSED_PREFIX = "teledrive_index gz:";
const BASE64_CHUNK = 0x8000;
export const MAX_MANIFEST_BUDGET = 2400;
export const MANIFEST_OMIT_ESTIMATE = 3000;

export interface IndexChunkPayload {
  teledrive_index: true;
  version: number;
  chunkIndex: number;
  totalChunks: number;
  savedAt?: number;
  chunkMsgIds?: number[];
  e2ee?: RemoteVaultMetadata;
  files: TeleFile[];
}

export interface ParsedIndexChunk {
  msgId: number;
  version: number;
  chunkIndex: number;
  totalChunks: number;
  savedAt?: number;
  chunkMsgIds?: number[];
  e2ee?: RemoteVaultMetadata;
  files: TeleFile[];
  editedAt: number;
}

function isPositiveInt(value: unknown): value is number {
  return typeof value === "number" && Number.isInteger(value) && value > 0;
}

function toMs(value: unknown): number {
  if (value instanceof Date) return value.getTime();
  if (typeof value === "number" && Number.isFinite(value) && value > 0) {
    return value > 1e12 ? value : value * 1000;
  }
  return 0;
}

function messageTimestampMs(msg: any): number {
  const edited = toMs(msg?.editDate);
  if (edited > 0) return edited;
  return toMs(msg?.date);
}

export function isFolderMime(mime: string | undefined): boolean {
  return mime === "inode/directory" || mime === "application/x-directory";
}

export function encodeChunkIds(ids: number[]): string {
  if (ids.length === 0) return "";
  if (!ids.every(isPositiveInt)) {
    throw new Error("chunk ids must be positive integers");
  }
  const parts: string[] = [ids[0].toString(36)];
  for (let i = 1; i < ids.length; i++) {
    const delta = ids[i] - ids[i - 1];
    const magnitude = Math.abs(delta).toString(36);
    parts.push(delta < 0 ? `-${magnitude}` : magnitude);
  }
  return parts.join(",");
}

export function decodeChunkIds(encoded: string): number[] {
  if (encoded === "") return [];
  if (typeof encoded !== "string") {
    throw new Error("chunk ids encoding must be a string");
  }
  const parts = encoded.split(",");
  if (parts.some((part) => part.length === 0)) {
    throw new Error("chunk ids encoding has an empty segment");
  }

  const first = parts[0];
  if (!/^[0-9a-z]+$/i.test(first)) {
    throw new Error("chunk ids encoding has an invalid first id");
  }
  let current = parseInt(first, 36);
  if (!isPositiveInt(current)) {
    throw new Error("chunk ids encoding has a non-positive first id");
  }
  const ids: number[] = [current];

  for (let i = 1; i < parts.length; i++) {
    const part = parts[i];
    const negative = part.startsWith("-");
    const digits = negative ? part.slice(1) : part;
    if (!digits || !/^[0-9a-z]+$/i.test(digits)) {
      throw new Error("chunk ids encoding has an invalid delta");
    }
    const delta = parseInt(digits, 36) * (negative ? -1 : 1);
    current += delta;
    if (!isPositiveInt(current)) {
      throw new Error("chunk ids encoding resolves to a non-positive id");
    }
    ids.push(current);
  }
  return ids;
}

export function isValidManifest(chunk: ParsedIndexChunk): boolean {
  if (chunk.chunkIndex !== 0) return false;
  if (!Array.isArray(chunk.chunkMsgIds)) return false;
  if (chunk.chunkMsgIds.length !== chunk.totalChunks - 1) return false;
  if (!chunk.chunkMsgIds.every(isPositiveInt)) return false;
  if (new Set(chunk.chunkMsgIds).size !== chunk.chunkMsgIds.length) return false;
  return true;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += BASE64_CHUNK) {
    binary += String.fromCharCode(...bytes.subarray(i, i + BASE64_CHUNK));
  }
  return btoa(binary);
}

function base64ToBytes(encoded: string): Uint8Array {
  const binary = atob(encoded);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) bytes[i] = binary.charCodeAt(i);
  return bytes;
}

/**
 * Telegram charges one message per 4096-char chunk. Large libraries with long
 * backup paths used to need 40+ messages, which immediately hit FLOOD_WAIT.
 * gzip + base64 keeps the same JSON payload but packs far more files into each
 * Telegram message, so a 500-file index is ~8-10 messages instead of 47.
 */
export function stripLocalOnlyFields(file: TeleFile): TeleFile {
  if (!("offline" in file) || file.offline === undefined) return file;
  const { offline: _offline, ...rest } = file;
  return rest;
}

export function serializeChunk(chunk: IndexChunkPayload): string {
  // Never persist device-local flags (like `offline`) inside the shared Telegram index.
  const sanitizedChunk: IndexChunkPayload = {
    ...chunk,
    files: chunk.files.map(stripLocalOnlyFields),
  };
  const json = JSON.stringify(sanitizedChunk);
  const compressed = gzipSync(strToU8(json), { level: 6 });
  return COMPRESSED_PREFIX + bytesToBase64(compressed);
}

const MAX_DECOMPRESSED_INDEX_CHUNK_BYTES = 2 * 1024 * 1024;
const UNSAFE_ID_OR_NAME_RE = /[/\\\0\u0001-\u001f\u007f]/;

function safeGunzipChunk(bytes: Uint8Array, maxBytes = MAX_DECOMPRESSED_INDEX_CHUNK_BYTES): Uint8Array {
  const parts: Uint8Array[] = [];
  let total = 0;
  let overflow = false;
  const gz = new Gunzip((chunk) => {
    total += chunk.length;
    if (total > maxBytes) {
      overflow = true;
      return;
    }
    parts.push(chunk);
  });
  gz.push(bytes, true);
  if (overflow) {
    throw new Error("Compressed index chunk exceeds safe size limit.");
  }
  const out = new Uint8Array(total);
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function isSafeRemoteFileId(id: string): boolean {
  return (
    id.length > 0 &&
    id.length <= 128 &&
    id !== "." &&
    id !== ".." &&
    !id.includes("..") &&
    !UNSAFE_ID_OR_NAME_RE.test(id)
  );
}

function isSafeRemoteEntryName(name: unknown): boolean {
  if (typeof name !== "string" || name.length === 0) return false;
  return name !== "." && name !== ".." && !UNSAFE_ID_OR_NAME_RE.test(name);
}

function isSafeRemoteFolderPath(raw: unknown): boolean {
  if (raw === undefined || raw === null || raw === "") return true;
  if (typeof raw !== "string") return false;
  if (/[\\\0\u0001-\u001f\u007f]/.test(raw)) return false;
  return !raw.split("/").some((seg) => seg === "..");
}

function decodeChunkText(text: string): any {
  if (text.startsWith(COMPRESSED_PREFIX)) {
    const bytes = base64ToBytes(text.slice(COMPRESSED_PREFIX.length));
    return JSON.parse(strFromU8(safeGunzipChunk(bytes)));
  }
  return JSON.parse(text);
}

export function parseIndexMessage(msg: any): ParsedIndexChunk | null {
  const text = msg?.text ?? msg?.message;
  if (typeof text !== "string" || !text.includes("teledrive_index")) return null;

  let data: any;
  try {
    data = decodeChunkText(text);
  } catch {
    return null;
  }

  if (!data || data.teledrive_index !== true) return null;

  const chunkIndex = data.chunkIndex;
  const totalChunks = data.totalChunks;
  if (
    !Number.isInteger(chunkIndex) ||
    !Number.isInteger(totalChunks) ||
    totalChunks <= 0 ||
    chunkIndex < 0 ||
    chunkIndex >= totalChunks
  ) {
    return null;
  }
  if (!Array.isArray(data.files)) return null;

  const msgId = Number(msg?.id);
  if (!Number.isFinite(msgId) || msgId <= 0) return null;

  const files = (data.files as TeleFile[])
    .filter(
      (f) =>
        f &&
        typeof f.id === "string" &&
        isSafeRemoteFileId(f.id) &&
        isSafeRemoteEntryName(f.name) &&
        isSafeRemoteFolderPath(f.folderPath)
    )
    .map((f) => stripLocalOnlyFields({ ...f, folderPath: normalizeFolderPath(f.folderPath) }));

  let chunkMsgIds: number[] | undefined;
  if (Array.isArray(data.chunkMsgIds)) {
    const ids = data.chunkMsgIds.filter(isPositiveInt);
    if (ids.length === data.chunkMsgIds.length) chunkMsgIds = ids;
  }

  const savedAt =
    typeof data.savedAt === "number" && Number.isFinite(data.savedAt) && data.savedAt > 0
      ? data.savedAt
      : undefined;

  const version =
    typeof data.version === "number" && Number.isFinite(data.version) ? data.version : 1;

  const e2ee = chunkIndex === 0 ? parseRemoteVaultMetadata(data.e2ee) : undefined;

  return {
    msgId,
    version,
    chunkIndex,
    totalChunks,
    savedAt,
    chunkMsgIds,
    ...(e2ee ? { e2ee } : {}),
    files,
    editedAt: messageTimestampMs(msg),
  };
}

function isNonEmptyString(value: unknown): value is string {
  return typeof value === "string" && value.length > 0;
}

export function parseRemoteVaultMetadata(raw: unknown): RemoteVaultMetadata | undefined {
  if (!raw || typeof raw !== "object") return undefined;
  const candidate = raw as Record<string, unknown>;
  const v = candidate.v;
  if (v !== 1 && v !== 2) return undefined;
  if (
    !isNonEmptyString(candidate.vaultId) ||
    !isNonEmptyString(candidate.saltB64) ||
    !isNonEmptyString(candidate.canaryIvB64) ||
    !isNonEmptyString(candidate.canaryCtB64)
  ) {
    return undefined;
  }
  const mode = candidate.mode === "auto" || candidate.mode === "passphrase"
    ? candidate.mode
    : v === 1
      ? "passphrase"
      : undefined;
  if (!mode) return undefined;

  const accountKeyB64 =
    mode === "auto" && isNonEmptyString(candidate.accountKeyB64)
      ? candidate.accountKeyB64
      : undefined;
  if (mode === "auto" && !accountKeyB64) return undefined;

  const updatedAt =
    typeof candidate.updatedAt === "number" &&
    Number.isFinite(candidate.updatedAt) &&
    candidate.updatedAt >= 0
      ? candidate.updatedAt
      : 0;

  return {
    v,
    vaultId: candidate.vaultId,
    saltB64: candidate.saltB64,
    canaryIvB64: candidate.canaryIvB64,
    canaryCtB64: candidate.canaryCtB64,
    mode,
    ...(accountKeyB64 ? { accountKeyB64 } : {}),
    ...(typeof candidate.encryptNewUploads === "boolean"
      ? { encryptNewUploads: candidate.encryptNewUploads }
      : {}),
    updatedAt,
  };
}

export function epochTimestamp(chunks: ParsedIndexChunk[]): number {
  let saved = 0;
  let edited = 0;
  for (const chunk of chunks) {
    if (chunk.savedAt && chunk.savedAt > saved) saved = chunk.savedAt;
    if (chunk.editedAt > edited) edited = chunk.editedAt;
  }
  return saved > 0 ? saved : edited;
}

/**
 * Splits parsed index chunks (ordered by ascending Telegram message id) into
 * candidate save epochs. Handles both sequential 0..N-1 epochs and COW
 * sendAllNew epochs where chunk 0 is emitted last with the same `savedAt`.
 */
export function splitChunksIntoEpochs(
  chunks: ParsedIndexChunk[]
): ParsedIndexChunk[][] {
  if (chunks.length === 0) return [];
  const sorted = [...chunks].sort((a, b) => a.msgId - b.msgId);

  const epochs: ParsedIndexChunk[][] = [];
  let current: ParsedIndexChunk[] = [];
  let maxChunkIdx = -1;
  let seenIndices = new Set<number>();

  const flush = () => {
    if (current.length > 0) epochs.push(current);
    current = [];
    maxChunkIdx = -1;
    seenIndices = new Set<number>();
  };

  for (const c of sorted) {
    if (current.length === 0) {
      current = [c];
      maxChunkIdx = c.chunkIndex;
      seenIndices.add(c.chunkIndex);
      continue;
    }

    const head = current[0];
    const sameTotal = head.totalChunks === c.totalChunks;
    const sameSavedAt =
      head.savedAt != null &&
      c.savedAt != null &&
      head.savedAt === c.savedAt;
    const savedAtConflict =
      head.savedAt != null &&
      c.savedAt != null &&
      head.savedAt !== c.savedAt;
    const isTrailingCommitChunk0 =
      sameTotal &&
      c.chunkIndex === 0 &&
      !seenIndices.has(0) &&
      maxChunkIdx > 0 &&
      sameSavedAt;

    if (isTrailingCommitChunk0) {
      current.push(c);
      flush();
      continue;
    }

    if (
      !sameTotal ||
      savedAtConflict ||
      seenIndices.has(c.chunkIndex) ||
      c.chunkIndex <= maxChunkIdx
    ) {
      flush();
    }

    current.push(c);
    maxChunkIdx = Math.max(maxChunkIdx, c.chunkIndex);
    seenIndices.add(c.chunkIndex);
  }
  flush();
  return epochs;
}

export function manifestBudget(totalChunks: number): number {
  return Math.min(MAX_MANIFEST_BUDGET, 24 + 12 * Math.max(1, totalChunks));
}

function serializedChunkLength(files: TeleFile[]): number {
  return serializeChunk({
    teledrive_index: true,
    version: INDEX_VERSION,
    chunkIndex: 1,
    totalChunks: 99,
    savedAt: 1,
    files,
  }).length;
}

function fileChars(file: TeleFile): number {
  return JSON.stringify(file).length + 2;
}

function packRaw(files: TeleFile[], rawLimit: number): TeleFile[][] {
  if (files.length === 0) return [[]];
  const chunks: TeleFile[][] = [];
  let current: TeleFile[] = [];
  let chars = 120;
  for (const file of files) {
    const len = fileChars(file);
    if (
      current.length > 0 &&
      (chars + len > rawLimit || current.length >= CHUNK_FILE_CAP)
    ) {
      chunks.push(current);
      current = [];
      chars = 120;
    }
    current.push(file);
    chars += len;
  }
  if (current.length > 0) chunks.push(current);
  return chunks;
}

function splitToSerializedLimit(
  files: TeleFile[],
  limit: number
): TeleFile[][] {
  if (files.length <= 1 || serializedChunkLength(files) <= limit) {
    return [files];
  }
  const mid = Math.ceil(files.length / 2);
  return [
    ...splitToSerializedLimit(files.slice(0, mid), limit),
    ...splitToSerializedLimit(files.slice(mid), limit),
  ];
}

function packWithFirstBudget(files: TeleFile[], firstLimit: number): TeleFile[][] {
  if (files.length === 0) return [[]];
  const raw = packRaw(files, 40_000);
  const chunks: TeleFile[][] = [];
  raw.forEach((chunk, i) => {
    chunks.push(
      ...splitToSerializedLimit(
        chunk,
        i === 0 ? firstLimit : TELEGRAM_TEXT_LIMIT - 24
      )
    );
  });
  return chunks;
}

function packWithLayout(
  files: TeleFile[],
  previousChunks: TeleFile[][],
  firstLimit: number
): TeleFile[][] {
  const remaining = new Map<string, TeleFile>();
  for (const file of files) {
    remaining.set(file.id, file);
  }

  const buckets: TeleFile[][] = [];
  for (const prevChunk of previousChunks) {
    const slot: TeleFile[] = [];
    for (const prev of prevChunk) {
      const updated = remaining.get(prev.id);
      if (updated) {
        slot.push(updated);
        remaining.delete(prev.id);
      }
    }
    if (slot.length > 0) {
      buckets.push(slot);
    }
  }

  const added: TeleFile[] = [];
  for (const file of files) {
    if (remaining.has(file.id)) {
      added.push(remaining.get(file.id)!);
      remaining.delete(file.id);
    }
  }

  if (added.length > 0) {
    if (buckets.length === 0) {
      buckets.push(...packRaw(added, 40_000));
    } else {
      let tail = buckets[buckets.length - 1];
      let tailChars =
        120 + tail.reduce((sum, item) => sum + fileChars(item), 0);

      for (const file of added) {
        const len = fileChars(file);
        const tailLimit =
          buckets.length === 1 ? firstLimit : TELEGRAM_TEXT_LIMIT - 24;
        const rawFits =
          tail.length > 0 &&
          tailChars + len <= 40_000 &&
          tail.length < CHUNK_FILE_CAP;
        const candidate = rawFits ? [...tail, file] : null;
        if (
          candidate &&
          serializedChunkLength(candidate) <= tailLimit
        ) {
          tail.push(file);
          tailChars += len;
        } else {
          tail = [file];
          tailChars = 120 + len;
          buckets.push(tail);
        }
      }
    }
  }

  if (buckets.length === 0) return [[]];

  const finalChunks: TeleFile[][] = [];
  for (let i = 0; i < buckets.length; i++) {
    const isFirst = finalChunks.length === 0;
    const limit = isFirst ? firstLimit : TELEGRAM_TEXT_LIMIT - 24;
    const bucket = buckets[i];
    // Respect CHUNK_FILE_CAP per slot first if any caller passed oversized chunk
    for (let j = 0; j < bucket.length; j += CHUNK_FILE_CAP) {
      const slice = bucket.slice(j, j + CHUNK_FILE_CAP);
      finalChunks.push(
        ...splitToSerializedLimit(
          slice,
          finalChunks.length === 0 ? firstLimit : limit
        )
      );
    }
  }
  return finalChunks;
}

function estimateChunkCount(
  files: TeleFile[],
  previousChunks?: TeleFile[][],
  extraFirstBytes = 0
): number {
  const firstLimit = Math.max(400, TELEGRAM_TEXT_LIMIT - 24 - extraFirstBytes);
  if (previousChunks && previousChunks.length > 0) {
    return packWithLayout(files, previousChunks, firstLimit).length;
  }
  return packWithFirstBudget(files, firstLimit).length;
}

export function packChunks(
  files: TeleFile[],
  previousChunks?: TeleFile[][],
  headerBytes = 0
): {
  chunks: TeleFile[][];
  manifestOmitted: boolean;
} {
  if (files.length === 0) {
    return { chunks: [[]], manifestOmitted: false };
  }

  const extra = Math.max(0, Math.round(headerBytes));
  const useLayout = Boolean(previousChunks && previousChunks.length > 0);
  const runPack = (limit: number) =>
    useLayout
      ? packWithLayout(files, previousChunks!, limit)
      : packWithFirstBudget(files, limit);

  let totalChunks = Math.max(1, estimateChunkCount(files, previousChunks, extra));
  let chunks = runPack(Math.max(400, TELEGRAM_TEXT_LIMIT - 24 - extra));

  for (let attempt = 0; attempt < 6; attempt++) {
    const budget = manifestBudget(totalChunks);
    const firstBudget = Math.max(400, 3600 - budget - extra);
    const candidate = runPack(firstBudget);
    chunks = candidate;
    if (candidate.length === totalChunks) break;
    totalChunks = candidate.length;
  }

  const manifestOmitted =
    chunks.length > 300 || 24 + 4 * chunks.length > MANIFEST_OMIT_ESTIMATE;
  return { chunks, manifestOmitted };
}
