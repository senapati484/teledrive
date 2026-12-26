import { logger } from "@/lib/logger";
import { useBackupProgressStore } from "../../stores/backupProgressStore";
import { useFileStore } from "../../stores/fileStore";
import { useUIStore } from "../../stores/uiStore";
import { logEvent } from "../events";
import { hasUncommittedIndexWork } from "../storage/indexQueue";
import {
  addFilesBatch,
  reconstructMissingFolders,
  resolveChannelInputPeer,
  withTimeout,
} from "../storage/metadataStore";
import { readPendingMarker } from "../storage/pendingIndex";
import {
  collectNewExternalTelegramFiles,
  TELEGRAM_INBOX_FOLDER,
} from "../storage/telegramInboxParser";
import { getDeletedMessageIds } from "../storage/tombstones";
import { getClient } from "../telegram/client";
import { isIndexReady } from "../telegram/indexReadiness";
import { canonicalChannelId } from "../telegram/peerId";

const PAGE_SIZE = 100;
const FIRST_RUN_MANUAL_PAGES = 3;
const FIRST_RUN_BACKGROUND_PAGES = 1;
const INCREMENTAL_MANUAL_PAGES = 5;
const INCREMENTAL_BACKGROUND_PAGES = 1;
const FETCH_TIMEOUT_MS = 10_000;
const CURSOR_STORAGE_PREFIX = "teledrive_tg_inbox_cursor:";

const inFlightChannels = new Set<string>();
const memoryCursors = new Map<string, number>();

export interface TelegramInboxSyncOptions {
  channelId: string;
  mode: "background" | "manual";
  signal?: AbortSignal;
}

export interface TelegramInboxSyncResult {
  imported: number;
  skipped: boolean;
  folderPath?: string;
}

function cursorKey(channelId: string): string {
  return `${CURSOR_STORAGE_PREFIX}${canonicalChannelId(channelId)}`;
}

export function readInboxCursor(channelId: string): number {
  const key = cursorKey(channelId);
  try {
    if (typeof localStorage !== "undefined") {
      const raw = localStorage.getItem(key);
      const parsed = raw ? Number(raw) : 0;
      if (Number.isInteger(parsed) && parsed > 0) return parsed;
    }
  } catch {
    // Fall back to in-memory cursor in restricted environments.
  }
  return memoryCursors.get(key) ?? 0;
}

export function writeInboxCursor(channelId: string, msgId: number): void {
  if (!Number.isInteger(msgId) || msgId <= 0) return;
  const key = cursorKey(channelId);
  const current = readInboxCursor(channelId);
  if (msgId <= current) return;
  memoryCursors.set(key, msgId);
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(key, String(msgId));
    }
  } catch {
    // Ignore storage quota/privacy failures; memory cursor remains valid.
  }
}

export function resetInboxCursorsForTests(): void {
  memoryCursors.clear();
  inFlightChannels.clear();
}

function isSafeToPersist(channelId: string): boolean {
  if (!isIndexReady()) return false;
  const store = useFileStore.getState();
  if (useBackupProgressStore.getState().active) return false;
  if (
    store.uploadQueue.some(
      (item) => item.status === "pending" || item.status === "uploading"
    )
  ) {
    return false;
  }
  if (
    hasUncommittedIndexWork(channelId) ||
    Boolean(readPendingMarker(channelId))
  ) {
    return false;
  }
  const queueState = store.indexQueueState;
  return queueState === "idle" || queueState === "syncing-remote";
}

/**
 * Scans recent channel messages for files, videos, audio, and photos uploaded
 * directly via Telegram (issue #159) and imports them into `/From Telegram`.
 *
 * Safety invariants:
 * - Never writes when index discovery is incomplete (`isIndexReady()` false).
 * - Deduplicates strictly by Telegram `messageId`, so renaming or moving an
 *   imported file never creates duplicates.
 * - Honors `tombstones.ts`, so deleting an imported file inside TeleDrive
 *   never resurrects it on subsequent syncs.
 * - Caps pages per call to stay well under Telegram `FLOOD_WAIT` limits.
 */
export async function syncTelegramInbox(
  options: TelegramInboxSyncOptions
): Promise<TelegramInboxSyncResult> {
  const { mode, signal } = options;
  const channelId = canonicalChannelId(options.channelId);
  if (!channelId) return { imported: 0, skipped: true };
  if (!useUIStore.getState().syncTelegramUploads) {
    return { imported: 0, skipped: true };
  }
  if (!isIndexReady()) {
    return { imported: 0, skipped: true };
  }
  if (inFlightChannels.has(channelId)) {
    return { imported: 0, skipped: true };
  }

  let client: any;
  try {
    client = getClient();
  } catch {
    return { imported: 0, skipped: true };
  }
  if (!client?.connected) {
    return { imported: 0, skipped: true };
  }

  inFlightChannels.add(channelId);
  try {
    const peer = await withTimeout(
      resolveChannelInputPeer(channelId),
      FETCH_TIMEOUT_MS,
      "telegramInboxSync.resolvePeer"
    );
    const cursor = readInboxCursor(channelId);
    const maxPages =
      cursor > 0
        ? mode === "manual"
          ? INCREMENTAL_MANUAL_PAGES
          : INCREMENTAL_BACKGROUND_PAGES
        : mode === "manual"
        ? FIRST_RUN_MANUAL_PAGES
        : FIRST_RUN_BACKGROUND_PAGES;

    const collectedMessages: any[] = [];
    let offsetId = 0;

    for (let page = 0; page < maxPages; page++) {
      if (signal?.aborted) break;
      const params: Record<string, any> = { limit: PAGE_SIZE };
      if (cursor > 0) params.minId = cursor;
      if (offsetId > 0) params.offsetId = offsetId;

      const batch = await withTimeout(
        client.getMessages(peer, params),
        FETCH_TIMEOUT_MS,
        "telegramInboxSync.getMessages"
      );
      const list = Array.isArray(batch) ? batch : [];
      if (list.length === 0) break;

      collectedMessages.push(...list);
      const lowestId = list.reduce((min: number, m: any) => {
        const id = Number(m?.id);
        return Number.isFinite(id) && id > 0 && id < min ? id : min;
      }, Number.MAX_SAFE_INTEGER);
      if (list.length < PAGE_SIZE || lowestId === Number.MAX_SAFE_INTEGER) {
        break;
      }
      if (cursor > 0 && lowestId <= cursor) break;
      offsetId = lowestId;
    }

    if (collectedMessages.length === 0) {
      return { imported: 0, skipped: false };
    }

    const existingBefore = useFileStore.getState().files;
    const deletedIds = getDeletedMessageIds(channelId);
    const { importedFiles, highestScannedMsgId } =
      collectNewExternalTelegramFiles({
        messages: collectedMessages,
        existingFiles: existingBefore,
        deletedMessageIds: deletedIds,
        channelId,
      });

    if (importedFiles.length === 0) {
      if (highestScannedMsgId > cursor) {
        writeInboxCursor(channelId, highestScannedMsgId);
      }
      return { imported: 0, skipped: false };
    }

    if (!isSafeToPersist(channelId)) {
      // Do NOT advance cursor so these files are picked up once writes settle.
      return { imported: 0, skipped: true };
    }

    // Re-filter against the latest store state after awaiting Telegram so a
    // concurrent upload/delete never races with this import.
    const latestFiles = useFileStore.getState().files;
    const freshCheck = collectNewExternalTelegramFiles({
      messages: collectedMessages,
      existingFiles: latestFiles,
      deletedMessageIds: getDeletedMessageIds(channelId),
      channelId,
    });
    if (freshCheck.importedFiles.length === 0) {
      if (highestScannedMsgId > cursor) {
        writeInboxCursor(channelId, highestScannedMsgId);
      }
      return { imported: 0, skipped: false };
    }

    const existingIds = new Set(latestFiles.map((f) => f.id));
    const { healedFiles } = reconstructMissingFolders(
      [...latestFiles, ...freshCheck.importedFiles],
      channelId
    );
    const newEntries = healedFiles.filter((f) => !existingIds.has(f.id));

    await addFilesBatch(channelId, newEntries);

    if (highestScannedMsgId > cursor) {
      writeInboxCursor(channelId, highestScannedMsgId);
    }

    logEvent({
      type: "sync.remoteDelta",
      payload: {
        fileCount: freshCheck.importedFiles.length,
        reason: "telegram-inbox",
      },
    });

    return {
      imported: freshCheck.importedFiles.length,
      skipped: false,
      folderPath: TELEGRAM_INBOX_FOLDER,
    };
  } catch (err) {
    logger.warn("[telegramInboxSync] scan failed (non-fatal):", err);
    return { imported: 0, skipped: true };
  } finally {
    inFlightChannels.delete(channelId);
  }
}
