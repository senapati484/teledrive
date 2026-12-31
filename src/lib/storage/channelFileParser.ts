import type { TeleFile, TeleFileSegment } from "../types";
import { normalizeFolderPath } from "../files/pathUtils";

export const TELEGRAM_CAPTION_LIMIT = 1024;
const FILE_CAPTION_PREFIX = "teledrive_file:";
const PART_CAPTION_PREFIX = "teledrive_file_part:";

export interface ParsedChannelMediaPart {
  msgId: number;
  kind: "single" | "segment";
  folderPath: string;
  fileName: string;
  size: number;
  mime: string;
  uploadedAt: number;
  seg: number;
  totalSegs: number;
  isPrimary: boolean;
}

function fitFolderForCaption(
  folderPath: string,
  build: (folder: string, name?: string) => string,
  fileName?: string
): string {
  const normalized = normalizeFolderPath(folderPath);
  const full = build(normalized, fileName);
  if (full.length <= TELEGRAM_CAPTION_LIMIT) return full;

  // Progressively trim deepest folder segments so the TeleDrive caption never
  // exceeds Telegram's 1024-char limit and falls back to `undefined`.
  let candidate = normalized;
  while (candidate !== "/") {
    const slash = candidate.lastIndexOf("/");
    candidate = slash <= 0 ? "/" : candidate.slice(0, slash);
    const attempt = build(candidate, fileName);
    if (attempt.length <= TELEGRAM_CAPTION_LIMIT) return attempt;
  }

  if (fileName) {
    for (let maxLen = Math.min(fileName.length, 240); maxLen >= 16; maxLen = Math.floor(maxLen / 2)) {
      const attempt = build("/", fileName.slice(0, maxLen));
      if (attempt.length <= TELEGRAM_CAPTION_LIMIT) return attempt;
    }
  }

  return `${FILE_CAPTION_PREFIX}${JSON.stringify({ folder: "/" })}`;
}

/**
 * Builds a Telegram caption guaranteed to fit within Telegram's 1024-char
 * document caption limit so channel-history recovery never loses the marker.
 */
export function buildUploadCaption(options: {
  folderPath: string;
  fileName: string;
  seg: number;
  totalSegs: number;
}): string {
  const { folderPath, fileName, seg, totalSegs } = options;
  const isMulti = totalSegs > 1;
  const isPrimary = seg === 0;
  const prefix = isPrimary ? FILE_CAPTION_PREFIX : PART_CAPTION_PREFIX;

  return fitFolderForCaption(
    folderPath,
    (folder, trimmedName) =>
      `${prefix}${JSON.stringify({
        folder,
        ...(isMulti
          ? { name: trimmedName ?? fileName, seg, totalSegs }
          : {}),
      })}`,
    isMulti ? fileName : undefined
  );
}

function docFilenameOf(doc: any): string | null {
  const attributes = Array.isArray(doc?.attributes) ? doc.attributes : [];
  const filenameAttr = attributes.find(
    (attr: any) =>
      attr?.className === "DocumentAttributeFilename" ||
      attr?._ === "documentAttributeFilename"
  );
  if (typeof filenameAttr?.fileName === "string" && filenameAttr.fileName.trim()) {
    return filenameAttr.fileName.trim();
  }
  return null;
}

function stripPartSuffix(name: string): string {
  return name.replace(/\.part\d{3,}$/i, "");
}

/**
 * Parses a TeleDrive uploaded message (`teledrive_file:` or `teledrive_file_part:`).
 * Returns null for non-TeleDrive messages, index chunks, or malformed captions.
 */
export function parseChannelMediaMessage(msg: any): ParsedChannelMediaPart | null {
  const doc = msg?.media?.document;
  const isNormalizedDoc = !doc && msg?.mediaKind === "document";
  if (!doc && !isNormalizedDoc) return null;

  const msgId = Number(msg?.id);
  if (!Number.isFinite(msgId) || msgId <= 0) return null;

  const caption = String(msg?.message ?? msg?.text ?? "").trim();
  const isPrimaryCaption = caption.startsWith(FILE_CAPTION_PREFIX);
  const isPartCaption = caption.startsWith(PART_CAPTION_PREFIX);
  if (!isPrimaryCaption && !isPartCaption) return null;

  const jsonStr = caption.slice(
    isPrimaryCaption ? FILE_CAPTION_PREFIX.length : PART_CAPTION_PREFIX.length
  );
  let meta: any;
  try {
    meta = JSON.parse(jsonStr);
  } catch {
    return null;
  }
  if (!meta || typeof meta.folder !== "string") return null;

  const folderPath = normalizeFolderPath(meta.folder);
  const size = isNormalizedDoc ? Number(msg.size) || 0 : Number(doc.size) || 0;
  const rawMime = isNormalizedDoc ? msg.mimeType : doc.mimeType;
  const mime =
    typeof rawMime === "string" && rawMime.length > 0
      ? rawMime
      : "application/octet-stream";
  const uploadedAt = (Number(msg.date) || 0) * 1000;
  const docName = isNormalizedDoc
    ? typeof msg.fileName === "string" && msg.fileName.trim()
      ? msg.fileName.trim()
      : null
    : docFilenameOf(doc);

  const totalSegs = Number(meta.totalSegs);
  const seg = Number(meta.seg);
  const isMulti = Number.isInteger(totalSegs) && totalSegs > 1;

  if (isPartCaption && (!isMulti || !Number.isInteger(seg) || seg < 0 || seg >= totalSegs)) {
    return null;
  }

  if (isMulti) {
    const segIdx = Number.isInteger(seg) && seg >= 0 && seg < totalSegs ? seg : 0;
    const rawMetaName =
      typeof meta.name === "string" && meta.name.trim() ? meta.name.trim() : null;
    const fileName =
      rawMetaName ||
      (docName ? stripPartSuffix(docName) : "") ||
      `file-${msgId}`;
    return {
      msgId,
      kind: "segment",
      folderPath,
      fileName,
      size,
      mime,
      uploadedAt,
      seg: segIdx,
      totalSegs,
      isPrimary: isPrimaryCaption && segIdx === 0,
    };
  }

  const rawMetaName =
    typeof meta.name === "string" && meta.name.trim() ? meta.name.trim() : null;
  return {
    msgId,
    kind: "single",
    folderPath,
    fileName: docName || rawMetaName || `file-${msgId}`,
    size,
    mime,
    uploadedAt,
    seg: 0,
    totalSegs: 1,
    isPrimary: true,
  };
}

function buildMultiSegmentFile(
  orderedParts: ParsedChannelMediaPart[],
  channelId: string
): TeleFile {
  const primary = orderedParts[0];
  const segments: TeleFileSegment[] = orderedParts.map((p) => ({
    messageId: p.msgId,
    size: p.size,
  }));
  const totalSize = segments.reduce((sum, s) => sum + s.size, 0);
  return {
    id: `recovered_${primary.msgId}`,
    name: primary.fileName,
    size: totalSize,
    mime: primary.mime,
    folderPath: primary.folderPath,
    messageId: primary.msgId,
    channelId,
    uploadedAt: primary.uploadedAt,
    segments,
    starred: false,
    trashed: false,
    archived: false,
  };
}

/**
 * Reconstructs TeleFiles from raw parsed channel media messages, reassembling
 * multi-segment (>1.9/3.8 GB) uploads into complete TeleFile entries with
 * full summed size and `segments` arrays.
 */
export function assembleChannelMediaFiles(
  parts: ParsedChannelMediaPart[],
  channelId: string
): TeleFile[] {
  if (parts.length === 0) return [];

  const singles: TeleFile[] = [];
  const segmentGroups = new Map<string, ParsedChannelMediaPart[]>();

  for (const part of parts) {
    if (part.kind === "single") {
      singles.push({
        id: `recovered_${part.msgId}`,
        name: part.fileName,
        size: part.size,
        mime: part.mime,
        folderPath: part.folderPath,
        messageId: part.msgId,
        channelId,
        uploadedAt: part.uploadedAt,
        starred: false,
        trashed: false,
        archived: false,
      });
      continue;
    }

    const groupKey = `${part.folderPath}\u0000${part.fileName}\u0000${part.totalSegs}`;
    const list = segmentGroups.get(groupKey);
    if (list) list.push(part);
    else segmentGroups.set(groupKey, [part]);
  }

  const assembledMulti: TeleFile[] = [];
  for (const group of segmentGroups.values()) {
    const sorted = [...group].sort((a, b) => a.msgId - b.msgId);
    const total = sorted[0].totalSegs;
    const activeRuns: Array<Array<ParsedChannelMediaPart | undefined>> = [];

    for (const part of sorted) {
      if (part.seg === 0) {
        const slot: Array<ParsedChannelMediaPart | undefined> = Array.from(
          { length: total },
          () => undefined
        );
        slot[0] = part;
        activeRuns.push(slot);
        continue;
      }

      // Attach to the earliest active run whose next missing expected segment
      // matches `part.seg` (handles retries where an earlier run aborted part-way).
      let targetRun: Array<ParsedChannelMediaPart | undefined> | undefined;
      for (const run of activeRuns) {
        if (run[0] && run[part.seg] === undefined && run[part.seg - 1] !== undefined) {
          targetRun = run;
          break;
        }
      }
      if (!targetRun) {
        // Fallback: latest run that still lacks this slot
        for (let i = activeRuns.length - 1; i >= 0; i--) {
          if (activeRuns[i][part.seg] === undefined) {
            targetRun = activeRuns[i];
            break;
          }
        }
      }
      if (targetRun) {
        targetRun[part.seg] = part;
      }
    }

    for (const run of activeRuns) {
      if (run.every((item): item is ParsedChannelMediaPart => Boolean(item))) {
        assembledMulti.push(buildMultiSegmentFile(run, channelId));
      }
    }
  }

  return [...singles, ...assembledMulti];
}

/** Convenience helper for one-shot message list reconstruction. */
export function extractChannelMediaFiles(
  messages: any[],
  channelId: string
): TeleFile[] {
  const parts: ParsedChannelMediaPart[] = [];
  for (const msg of messages) {
    const parsed = parseChannelMediaMessage(msg);
    if (parsed) parts.push(parsed);
  }
  return assembleChannelMediaFiles(parts, channelId);
}

/**
 * Returns true when `existing` is a single-part fallback entry (e.g. `*.part001`
 * or `recovered_*` without segments) that can be upgraded to `candidate`.
 */
export function isPartialMultiSegmentPlaceholder(
  existing: Pick<TeleFile, "id" | "name" | "segments"> | undefined | null,
  candidateSegmentCount: number
): boolean {
  if (!existing || candidateSegmentCount <= 1) return false;
  const existingSegs = Array.isArray(existing.segments)
    ? existing.segments.length
    : 0;
  if (existingSegs > 1) return false;
  return (
    existing.id.startsWith("recovered_") || /\.part\d{3,}$/i.test(existing.name)
  );
}
