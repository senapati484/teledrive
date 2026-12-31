import { getFileMessageIds } from "../files/segmentHelpers";
import type { TeleFile } from "../types";
import { parseChannelMediaMessage } from "./channelFileParser";

export const TELEGRAM_INBOX_FOLDER = "/From Telegram";

const INDEX_CAPTION_PREFIX = "teledrive_index";
const FILE_CAPTION_PREFIX = "teledrive_file:";
const PART_CAPTION_PREFIX = "teledrive_file_part:";

const MIME_EXTENSIONS: Record<string, string> = {
  "image/jpeg": "jpg",
  "image/png": "png",
  "image/webp": "webp",
  "image/gif": "gif",
  "image/heic": "heic",
  "video/mp4": "mp4",
  "video/quicktime": "mov",
  "video/webm": "webm",
  "video/x-matroska": "mkv",
  "audio/mpeg": "mp3",
  "audio/mp4": "m4a",
  "audio/ogg": "ogg",
  "audio/wav": "wav",
  "audio/flac": "flac",
  "application/pdf": "pdf",
  "application/zip": "zip",
  "application/x-7z-compressed": "7z",
  "application/x-rar-compressed": "rar",
  "text/plain": "txt",
};

function sanitizeFileName(raw: string, fallback: string): string {
  const cleaned = raw
    .replace(/[\u0000-\u001f\u007f]/g, "")
    .replace(/[\\/]+/g, "_")
    .trim();
  return cleaned || fallback;
}

function formatIsoDateUtc(timestampMs: number): string {
  if (!Number.isFinite(timestampMs) || timestampMs <= 0) return "";
  try {
    return new Date(timestampMs).toISOString().slice(0, 10);
  } catch {
    return "";
  }
}

function extensionForMime(mime: string, fallback = "bin"): string {
  const normalized = mime.toLowerCase().split(";")[0].trim();
  return MIME_EXTENSIONS[normalized] ?? fallback;
}

function extractLargestPhotoSize(photo: any): number {
  const sizes = Array.isArray(photo?.sizes) ? photo.sizes : [];
  let max = 0;
  for (const entry of sizes) {
    if (typeof entry?.size === "number" && entry.size > max) {
      max = entry.size;
    } else if (Array.isArray(entry?.sizes) && entry.sizes.length > 0) {
      const tail = entry.sizes[entry.sizes.length - 1];
      if (typeof tail === "number" && tail > max) {
        max = tail;
      }
    }
  }
  return max;
}

/**
 * Returns true when a Telegram channel message belongs to TeleDrive's own
 * internal protocol (index chunks or files uploaded with TeleDrive captions).
 */
export function isTeleDriveSystemMessage(msg: any): boolean {
  const caption = String(msg?.message ?? msg?.text ?? "").trim();
  if (
    caption.startsWith(INDEX_CAPTION_PREFIX) ||
    caption.startsWith(FILE_CAPTION_PREFIX) ||
    caption.startsWith(PART_CAPTION_PREFIX)
  ) {
    return true;
  }
  return parseChannelMediaMessage(msg) !== null;
}

/**
 * Parses a file, video, audio track, voice note, sticker, or photo uploaded
 * directly to the storage channel via Telegram into a TeleFile under
 * `/From Telegram`. Returns null for TeleDrive system messages, text-only
 * messages, webpages, polls, or unsupported media.
 */
export function parseExternalTelegramMessage(
  msg: any,
  channelId: string
): TeleFile | null {
  const msgId = Number(msg?.id);
  if (!Number.isFinite(msgId) || msgId <= 0) return null;
  if (!msg?.media && !msg?.hasMedia) return null;
  if (isTeleDriveSystemMessage(msg)) return null;

  const uploadedAt = (Number(msg.date) || 0) * 1000;
  const dateTag = formatIsoDateUtc(uploadedAt);
  const media = msg.media;

  if (!media && msg.mediaKind === "document") {
    const mime =
      typeof msg.mimeType === "string" && msg.mimeType.trim().length > 0
        ? msg.mimeType.trim()
        : "application/octet-stream";
    const size = Number(msg.size) || 0;
    const ext = extensionForMime(mime);
    const fallbackName = `Telegram_File_${msgId}.${ext}`;
    const rawName =
      typeof msg.fileName === "string" && msg.fileName.trim()
        ? msg.fileName
        : fallbackName;
    return {
      id: `tg_${msgId}`,
      name: sanitizeFileName(rawName, fallbackName),
      size,
      mime,
      folderPath: TELEGRAM_INBOX_FOLDER,
      messageId: msgId,
      channelId,
      uploadedAt,
      starred: false,
      trashed: false,
      archived: false,
    };
  }

  if (!media && msg.mediaKind === "photo") {
    const name = dateTag
      ? `Photo_${dateTag}_${msgId}.jpg`
      : `Photo_${msgId}.jpg`;
    return {
      id: `tg_${msgId}`,
      name,
      size: Number(msg.size) || 0,
      mime: "image/jpeg",
      folderPath: TELEGRAM_INBOX_FOLDER,
      messageId: msgId,
      channelId,
      uploadedAt,
      starred: false,
      trashed: false,
      archived: false,
    };
  }

  if (!media) return null;

  if (media.document) {
    const doc = media.document;
    const attrs = Array.isArray(doc.attributes) ? doc.attributes : [];
    const filenameAttr = attrs.find(
      (a: any) =>
        a?.className === "DocumentAttributeFilename" ||
        a?._ === "documentAttributeFilename"
    );
    const audioAttr = attrs.find(
      (a: any) =>
        a?.className === "DocumentAttributeAudio" ||
        a?._ === "documentAttributeAudio"
    );
    const videoAttr = attrs.find(
      (a: any) =>
        a?.className === "DocumentAttributeVideo" ||
        a?._ === "documentAttributeVideo"
    );
    const stickerAttr = attrs.find(
      (a: any) =>
        a?.className === "DocumentAttributeSticker" ||
        a?._ === "documentAttributeSticker"
    );

    const mime =
      typeof doc.mimeType === "string" && doc.mimeType.trim().length > 0
        ? doc.mimeType.trim()
        : "application/octet-stream";
    const size = Number(doc.size) || 0;
    const ext = extensionForMime(mime);

    let fallbackName = `Telegram_File_${msgId}.${ext}`;
    if (audioAttr?.voice) {
      fallbackName = dateTag
        ? `Voice_${dateTag}_${msgId}.${extensionForMime(mime, "ogg")}`
        : `Voice_${msgId}.${extensionForMime(mime, "ogg")}`;
    } else if (audioAttr) {
      const title =
        typeof audioAttr.title === "string" && audioAttr.title.trim()
          ? audioAttr.title.trim()
          : "";
      fallbackName = title
        ? `${title}_${msgId}.${extensionForMime(mime, "mp3")}`
        : `Audio_${msgId}.${extensionForMime(mime, "mp3")}`;
    } else if (videoAttr) {
      fallbackName = dateTag
        ? `Video_${dateTag}_${msgId}.${extensionForMime(mime, "mp4")}`
        : `Video_${msgId}.${extensionForMime(mime, "mp4")}`;
    } else if (stickerAttr) {
      fallbackName = `Sticker_${msgId}.${extensionForMime(mime, "webp")}`;
    }

    const rawName =
      typeof filenameAttr?.fileName === "string" && filenameAttr.fileName.trim()
        ? filenameAttr.fileName
        : fallbackName;

    return {
      id: `tg_${msgId}`,
      name: sanitizeFileName(rawName, fallbackName),
      size,
      mime,
      folderPath: TELEGRAM_INBOX_FOLDER,
      messageId: msgId,
      channelId,
      uploadedAt,
      starred: false,
      trashed: false,
      archived: false,
    };
  }

  if (media.photo) {
    const size = extractLargestPhotoSize(media.photo);
    const name = dateTag
      ? `Photo_${dateTag}_${msgId}.jpg`
      : `Photo_${msgId}.jpg`;
    return {
      id: `tg_${msgId}`,
      name,
      size,
      mime: "image/jpeg",
      folderPath: TELEGRAM_INBOX_FOLDER,
      messageId: msgId,
      channelId,
      uploadedAt,
      starred: false,
      trashed: false,
      archived: false,
    };
  }

  return null;
}

export interface CollectExternalFilesInput {
  messages: any[];
  existingFiles: TeleFile[];
  deletedMessageIds: Set<number>;
  channelId: string;
}

export interface CollectExternalFilesResult {
  importedFiles: TeleFile[];
  highestScannedMsgId: number;
}

/**
 * Extracts newly uploaded direct-Telegram media files while deduplicating by
 * Telegram `messageId` (including multi-segment uploads and renamed/moved
 * imports) and honoring delete tombstones.
 */
export function collectNewExternalTelegramFiles(
  input: CollectExternalFilesInput
): CollectExternalFilesResult {
  const { messages, existingFiles, deletedMessageIds, channelId } = input;
  const knownMessageIds = new Set<number>();
  for (const file of existingFiles) {
    if (file.messageId > 0) knownMessageIds.add(file.messageId);
    for (const segMsgId of getFileMessageIds(file)) {
      if (segMsgId > 0) knownMessageIds.add(segMsgId);
    }
  }

  const importedFiles: TeleFile[] = [];
  let highestScannedMsgId = 0;

  for (const msg of Array.isArray(messages) ? messages : []) {
    const msgId = Number(msg?.id);
    if (Number.isFinite(msgId) && msgId > highestScannedMsgId) {
      highestScannedMsgId = msgId;
    }
    if (!Number.isFinite(msgId) || msgId <= 0) continue;
    if (knownMessageIds.has(msgId) || deletedMessageIds.has(msgId)) continue;

    const parsed = parseExternalTelegramMessage(msg, channelId);
    if (!parsed) continue;
    knownMessageIds.add(msgId);
    importedFiles.push(parsed);
  }

  return { importedFiles, highestScannedMsgId };
}
