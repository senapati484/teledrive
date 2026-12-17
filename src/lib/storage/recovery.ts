/**
 * Index recovery — read-only scan of channel history for files that are no
 * longer reachable from the live index, plus an explicit, user-triggered
 * replace that is the ONLY write allowed while discovery is incomplete.
 *
 * Scanning never writes and never deletes. Restore verifies that each file's
 * Telegram message still exists before persisting a fresh v2 generation.
 */

import { Api } from "telegram";
import { logger } from "@/lib/logger";
import { getClient } from "../telegram/client";
import {
  reconstructMissingFolders,
  resolveChannelInputPeer,
  withTimeout,
} from "./metadataStore";
import {
  parseIndexMessage,
  isValidManifest,
  splitChunksIntoEpochs,
  type ParsedIndexChunk,
} from "./indexFormat";
import { normalizeFolderPath } from "../utils";
import { enqueueSaveDuringRecovery, getIndexQueue } from "./indexQueue";
import { useFileStore } from "../../stores/fileStore";
import { clearPendingMarker, writePendingMarker } from "./pendingIndex";
import type { TeleFile } from "../types";
import { invoke } from "@tauri-apps/api/core";
import {
  clearDeletedMessages,
  filterDeletedMessages,
  getDeletedMessageIds,
} from "./tombstones";
import { getFileMessageIds } from "../files/segmentHelpers";
import {
  assembleChannelMediaFiles,
  isPartialMultiSegmentPlaceholder,
  parseChannelMediaMessage,
  type ParsedChannelMediaPart,
} from "./channelFileParser";
import { computeRetryDelay, isTransientError } from "../telegram/rateLimit";

const MAX_SCAN_CHUNKS = 5000;
const MAX_SCAN_MS = 60_000;
const HISTORY_FALLBACK_PAGES = 40;
const MAX_CHANNEL_FILE_MESSAGES = 10_000;
const MAX_CHANNEL_FILE_MS = 60_000;
const PAGE_SIZE = 100;

export interface RecoverableFile {
  file: TeleFile;
  epochAt: number;
  epochMsgIds: number[];
}

export interface RecoveryReport {
  scannedEpochs: number;
  scannedChunks: number;
  scannedChannelMessages: number;
  recoverable: RecoverableFile[];
  deletedRecoverable?: RecoverableFile[];
  truncated?: boolean;
  cancelled: boolean;
}

export interface RestoreResult {
  restored: number;
  skipped: number;
}

export interface MergeRestoreResult extends RestoreResult {
  alreadyPresent: number;
}

interface EpochCandidate {
  at: number;
  ids: number[];
  files: TeleFile[];
}

function contentKey(file: TeleFile): string {
  const parent = normalizeFolderPath(file.folderPath || "/");
  const parentKey = parent === "/" ? "" : parent.replace(/\/+$/, "");
  if (file.mime === "inode/directory" || file.mime === "application/x-directory") {
    // Folders need their own name too: two sibling folders under the same
    // parent are distinct and must not collapse into one another.
    return `folder:${parentKey}/${file.name}`;
  }
  return `${parentKey}::${file.name}::${file.size}`;
}

function epochTimestampOf(chunks: ParsedIndexChunk[]): number {
  let at = 0;
  for (const chunk of chunks) {
    if (chunk.savedAt && chunk.savedAt > at) at = chunk.savedAt;
    if (chunk.editedAt > at) at = chunk.editedAt;
  }
  return at;
}

function groupLegacyWindows(
  parsed: Map<number, ParsedIndexChunk>
): ParsedIndexChunk[][] {
  return splitChunksIntoEpochs(Array.from(parsed.values())).filter((window) => {
    const zero = window.find((c) => c.chunkIndex === 0);
    // A manifest epoch is handled separately; never treat it as legacy.
    return !(zero && isValidManifest(zero));
  });
}

async function sleepAbortable(ms: number, signal?: AbortSignal): Promise<void> {
  if (ms <= 0 || signal?.aborted) return;
  await new Promise<void>((resolve) => {
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    const onAbort = () => {
      clearTimeout(timer);
      resolve();
    };
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

async function withRecoveryRetry<T>(
  fn: () => Promise<T>,
  label: string,
  signal?: AbortSignal,
  maxAttempts = 3
): Promise<T> {
  let lastErr: unknown;
  for (let attempt = 1; attempt <= maxAttempts; attempt++) {
    if (signal?.aborted) {
      throw new Error("Recovery scan aborted");
    }
    try {
      return await withTimeout(fn(), 12_000, label);
    } catch (err) {
      lastErr = err;
      if (signal?.aborted || attempt >= maxAttempts || !isTransientError(err)) {
        throw err;
      }
      const delayMs = Math.min(computeRetryDelay(attempt, err), 30_000);
      logger.warn(
        `[recovery] ${label} transient error (attempt ${attempt}/${maxAttempts}); retrying in ${Math.ceil(delayMs / 1000)}s`,
        err
      );
      await sleepAbortable(delayMs, signal);
    }
  }
  throw lastErr;
}

async function fetchMessagesByIds(
  client: any,
  peer: any,
  ids: number[],
  signal?: AbortSignal
): Promise<Map<number, any>> {
  const found = new Map<number, any>();
  for (let i = 0; i < ids.length; i += PAGE_SIZE) {
    if (signal?.aborted) return found;
    const batch = ids.slice(i, i + PAGE_SIZE);
    const messages = await withRecoveryRetry(
      () => client.getMessages(peer, { ids: batch }),
      "recovery.getMessages(ids)",
      signal,
      4
    );
    for (const msg of Array.isArray(messages) ? messages : []) {
      const id = Number(msg?.id);
      if (Number.isFinite(id) && id > 0) found.set(id, msg);
    }
  }
  return found;
}

/**
 * Scan TeleDrive media documents (`teledrive_file:` and `teledrive_file_part:`)
 * across channel history so large >1.9/3.8 GB multi-segment files and older
 * archives remain recoverable even when index snapshots are missing.
 */
async function scanChannelFileMessages(
  client: any,
  peer: any,
  rawMediaParts: Map<number, ParsedChannelMediaPart>,
  signal: AbortSignal | undefined
): Promise<{ scanned: number; truncated: boolean; cancelled: boolean }> {
  let offsetId = 0;
  let scanned = 0;
  let truncated = false;
  let cancelled = false;
  const started = Date.now();

  while (
    scanned < MAX_CHANNEL_FILE_MESSAGES &&
    Date.now() - started < MAX_CHANNEL_FILE_MS
  ) {
    if (signal?.aborted) {
      cancelled = true;
      break;
    }

    let page: any[] = [];
    try {
      page = await withRecoveryRetry(
        () =>
          client.getMessages(peer, {
            filter: new Api.InputMessagesFilterDocument(),
            limit: PAGE_SIZE,
            ...(offsetId > 0 ? { offsetId } : {}),
          }),
        "recovery.channelFiles",
        signal,
        3
      );
    } catch (err) {
      logger.warn("[recovery] Document scan stopped early after retries:", err);
      if (!signal?.aborted) truncated = true;
      break;
    }
    if (!Array.isArray(page) || page.length === 0) break;

    let oldest = offsetId;
    for (const msg of page) {
      const id = Number(msg?.id);
      if (!Number.isFinite(id) || id <= 0) continue;
      oldest = oldest === 0 ? id : Math.min(oldest, id);
      scanned++;
      if (!rawMediaParts.has(id)) {
        const part = parseChannelMediaMessage(msg);
        if (part) rawMediaParts.set(id, part);
      }
    }

    if (oldest === offsetId) break;
    offsetId = oldest;
    if (page.length < PAGE_SIZE) break;
  }

  if (
    !cancelled &&
    (scanned >= MAX_CHANNEL_FILE_MESSAGES || Date.now() - started >= MAX_CHANNEL_FILE_MS)
  ) {
    truncated = true;
  }

  return {
    scanned,
    truncated,
    cancelled: cancelled || signal?.aborted === true,
  };
}

/**
 * Scan channel history for index chunks and uploaded files. Read-only: it never
 * calls the queue, saveIndex, deleteMessages, or editMessage.
 */
export async function scanIndexHistory(
  channelId: string,
  signal?: AbortSignal
): Promise<RecoveryReport> {
  if (signal?.aborted) {
    return {
      scannedEpochs: 0,
      scannedChunks: 0,
      scannedChannelMessages: 0,
      recoverable: [],
      cancelled: true,
    };
  }

  const client = getClient();
  const peer = await resolveChannelInputPeer(channelId);
  const started = Date.now();

  const parsed = new Map<number, ParsedIndexChunk>();
  const rawMediaParts = new Map<number, ParsedChannelMediaPart>();
  const seenMsgIds = new Set<number>();
  let cancelled = false;
  let truncated = false;

  const collectFromMessages = (messages: any[]): number | null => {
    let oldest: number | null = null;
    for (const msg of messages) {
      const id = Number(msg?.id);
      if (Number.isFinite(id) && id > 0) {
        oldest = oldest === null ? id : Math.min(oldest, id);
        seenMsgIds.add(id);
      }
      const chunk = parseIndexMessage(msg);
      if (chunk) parsed.set(chunk.msgId, chunk);
      if (Number.isFinite(id) && id > 0 && !rawMediaParts.has(id)) {
        const part = parseChannelMediaMessage(msg);
        if (part) rawMediaParts.set(id, part);
      }
    }
    return oldest;
  };

  // 1. Pinned messages often hold chunk 0 or older epochs regardless of server search.
  try {
    const pinned = await withRecoveryRetry(
      () =>
        client.getMessages(peer, {
          filter: new Api.InputMessagesFilterPinned(),
          limit: PAGE_SIZE,
        }),
      "recovery.pinned",
      signal,
      3
    );
    if (Array.isArray(pinned)) collectFromMessages(pinned);
  } catch (err) {
    logger.warn("[recovery] Pinned index check failed (continuing):", err);
  }

  // 2. Server-side search for all historical `teledrive_index` chunks.
  let offsetId = 0;
  while (parsed.size < MAX_SCAN_CHUNKS && Date.now() - started < MAX_SCAN_MS) {
    if (signal?.aborted) {
      cancelled = true;
      break;
    }
    let page: any = [];
    try {
      page = await withRecoveryRetry(
        () =>
          client.getMessages(peer, {
            search: "teledrive_index",
            limit: PAGE_SIZE,
            offsetId,
          }),
        "recovery.scan",
        signal,
        3
      );
    } catch (err) {
      logger.warn("[recovery] Search scan page failed (continuing to fallback):", err);
      break;
    }
    const messages = Array.isArray(page) ? page : [];
    if (messages.length === 0) break;

    const pageOldest = collectFromMessages(messages);
    if (pageOldest === null || pageOldest === offsetId) break;
    offsetId = pageOldest;
    if (messages.length < PAGE_SIZE) break;
  }

  // 3. Always walk recent unfiltered channel history so compressed
  // `teledrive_index gz:` chunks missed by Telegram search AND non-document
  // media uploads are recovered even when pinned chunks already exist.
  if (!signal?.aborted) {
    let historyOffset = 0;
    for (
      let pageIdx = 0;
      pageIdx < HISTORY_FALLBACK_PAGES && Date.now() - started < MAX_SCAN_MS;
      pageIdx++
    ) {
      if (signal?.aborted) {
        cancelled = true;
        break;
      }
      let page: any = [];
      try {
        page = await withRecoveryRetry(
          () =>
            client.getMessages(peer, {
              limit: PAGE_SIZE,
              ...(historyOffset > 0 ? { offsetId: historyOffset } : {}),
            }),
          "recovery.historyFallback",
          signal,
          3
        );
      } catch (err) {
        logger.warn("[recovery] History walk stopped early:", err);
        if (!signal?.aborted) truncated = true;
        break;
      }
      const messages = Array.isArray(page) ? page : [];
      if (messages.length === 0) break;
      const pageOldest = collectFromMessages(messages);
      if (pageOldest === null || pageOldest === historyOffset) break;
      historyOffset = pageOldest;
      if (messages.length < PAGE_SIZE) break;
    }
  }

  const candidates: EpochCandidate[] = [];

  // Manifest epochs name their chunks explicitly; fetch any not in the scan.
  for (const chunk of parsed.values()) {
    if (chunk.chunkIndex !== 0 || !isValidManifest(chunk) || !chunk.savedAt) {
      continue;
    }
    const ids = [chunk.msgId, ...(chunk.chunkMsgIds ?? [])];
    const missing = ids.filter((id) => !parsed.has(id));
    let extra = new Map<number, any>();
    if (missing.length > 0) {
      if (signal?.aborted) {
        cancelled = true;
        break;
      }
      extra = await fetchMessagesByIds(client, peer, missing, signal);
    }
    const chunks: ParsedIndexChunk[] = [];
    for (const id of ids) {
      const item = parsed.get(id);
      if (item) {
        chunks.push(item);
        continue;
      }
      const msg = extra.get(id);
      const parsedExtra = msg ? parseIndexMessage(msg) : null;
      if (parsedExtra) chunks.push(parsedExtra);
    }
    if (chunks.length === 0) continue;
    const files: TeleFile[] = [];
    for (const c of chunks) {
      for (const f of c.files) {
        files.push(f);
      }
    }
    candidates.push({
      at: chunk.savedAt,
      ids,
      files,
    });
  }

  const windows = groupLegacyWindows(parsed);
  for (const window of windows) {
    const files: TeleFile[] = [];
    for (const chunk of window) {
      for (const f of chunk.files) {
        files.push(f);
      }
    }
    if (files.length === 0) continue;
    candidates.push({
      at: epochTimestampOf(window),
      ids: window.map((c) => c.msgId),
      files,
    });
  }

  // Index snapshots can be deleted after a commit. The actual uploaded
  // documents cannot, so scan older document messages as a final safety net
  // and reassemble all discovered single/multi-segment files together.
  const raw = await scanChannelFileMessages(client, peer, rawMediaParts, signal);
  const assembledChannelFiles = assembleChannelMediaFiles(
    Array.from(rawMediaParts.values()),
    channelId
  );
  const multiSegmentByPrimaryId = new Map<number, TeleFile>();
  for (const assembled of assembledChannelFiles) {
    if ((assembled.segments?.length ?? 0) > 1 && assembled.messageId > 0) {
      multiSegmentByPrimaryId.set(Number(assembled.messageId), assembled);
    }
  }

  const current = useFileStore.getState().files;
  const currentIds = new Set(current.map((f) => f.id));
  const currentByMsgId = new Map<number, TeleFile>();
  const currentActivePathKeys = new Set<string>();
  const seenMessageIds = new Set<number>();
  for (const f of current) {
    if (!f.trashed) currentActivePathKeys.add(pathKey(f));
    for (const id of getFileMessageIds(f)) {
      seenMessageIds.add(id);
      if (!currentByMsgId.has(id)) currentByMsgId.set(id, f);
    }
  }
  const seenIds = new Set<string>();
  const seenContent = new Set<string>();
  const recoverableAll: RecoverableFile[] = [];

  candidates.sort((a, b) => b.at - a.at);
  for (const epoch of candidates) {
    for (const rawFile of epoch.files) {
      const upgraded =
        rawFile.messageId > 0
          ? multiSegmentByPrimaryId.get(Number(rawFile.messageId))
          : undefined;
      const file =
        upgraded &&
        isPartialMultiSegmentPlaceholder(
          rawFile,
          upgraded.segments?.length ?? 0
        )
          ? {
              ...rawFile,
              name: upgraded.name,
              size: upgraded.size,
              segments: upgraded.segments,
            }
          : rawFile;

      const fileMsgIds = getFileMessageIds(file);
      const overlappingCurrent = fileMsgIds
        .map((id) => currentByMsgId.get(id))
        .find(Boolean);
      const upgradesCurrent = isPartialMultiSegmentPlaceholder(
        overlappingCurrent,
        fileMsgIds.length
      );

      if (!upgradesCurrent) {
        if (currentIds.has(file.id)) continue;
        if (fileMsgIds.some((id) => seenMessageIds.has(id))) continue;
      }
      if (seenIds.has(file.id)) continue;
      const key = contentKey(file);
      if (seenContent.has(key)) continue;

      seenIds.add(file.id);
      for (const id of fileMsgIds) seenMessageIds.add(id);
      seenContent.add(key);
      recoverableAll.push({
        file,
        epochAt: epoch.at,
        epochMsgIds: epoch.ids,
      });
    }
  }

  const rawPaths = new Set(currentActivePathKeys);
  for (const entry of recoverableAll) {
    if (!entry.file.trashed) rawPaths.add(pathKey(entry.file));
  }

  for (const channelFile of assembledChannelFiles) {
    const fileMsgIds = getFileMessageIds(channelFile);
    const overlappingCurrent = fileMsgIds
      .map((id) => currentByMsgId.get(id))
      .find(Boolean);
    const upgradesCurrent = isPartialMultiSegmentPlaceholder(
      overlappingCurrent,
      fileMsgIds.length
    );

    if (!upgradesCurrent) {
      if (currentIds.has(channelFile.id)) continue;
      if (fileMsgIds.some((id) => seenMessageIds.has(id))) continue;
      if (rawPaths.has(pathKey(channelFile))) continue;
      if (seenContent.has(contentKey(channelFile))) continue;
    } else if (seenIds.has(channelFile.id)) {
      continue;
    }

    rawPaths.add(pathKey(channelFile));
    for (const id of fileMsgIds) seenMessageIds.add(id);
    seenContent.add(contentKey(channelFile));
    seenIds.add(channelFile.id);
    recoverableAll.push({
      file: channelFile,
      epochAt: -1,
      epochMsgIds: fileMsgIds,
    });
  }

  const deleted = getDeletedMessageIds(channelId);
  const visibleRecoverable: RecoverableFile[] = [];
  const deletedRecoverable: RecoverableFile[] = [];

  for (const entry of recoverableAll) {
    const entryMsgIds = getFileMessageIds(entry.file);
    const isDeleted =
      deleted.size > 0 && entryMsgIds.some((id) => deleted.has(id));
    if (!isDeleted) {
      visibleRecoverable.push(entry);
    } else if (entry.epochAt === -1) {
      // Document is physically still present in Telegram despite a local tombstone.
      deletedRecoverable.push(entry);
    }
  }

  return {
    scannedEpochs: candidates.length,
    scannedChunks: parsed.size,
    scannedChannelMessages: Math.max(seenMsgIds.size, raw.scanned),
    recoverable: visibleRecoverable,
    ...(deletedRecoverable.length > 0 ? { deletedRecoverable } : {}),
    ...(truncated || raw.truncated ? { truncated: true } : {}),
    cancelled:
      cancelled || raw.cancelled || signal?.aborted === true,
  };
}

/**
 * Verify that message-backed files still have a live Telegram message.
 * Folders (messageId <= 0) are always considered live.
 */
export async function verifyExistingMessages(
  channelId: string,
  files: TeleFile[]
): Promise<{ live: TeleFile[]; missing: TeleFile[] }> {
  const client = getClient();
  const peer = await resolveChannelInputPeer(channelId);
  const ids = [...new Set(files.flatMap((f) => getFileMessageIds(f)))];
  const found = await fetchMessagesByIds(client, peer, ids);
  const live: TeleFile[] = [];
  const missing: TeleFile[] = [];
  for (const file of files) {
    const fileIds = getFileMessageIds(file);
    if (fileIds.length === 0) {
      live.push(file);
      continue;
    }
    const anyMissing = fileIds.some((id) => {
      const msg = found.get(id);
      return (
        !msg ||
        msg.className === "MessageEmpty" ||
        msg._ === "messageEmpty" ||
        msg?.empty === true
      );
    });
    if (anyMissing) missing.push(file);
    else live.push(file);
  }
  return { live, missing };
}

function pathKey(file: TeleFile): string {
  const parent = normalizeFolderPath(file.folderPath ?? "/").replace(/\/+$/, "");
  const isFolder =
    file.mime === "inode/directory" || file.mime === "application/x-directory";
  return isFolder
    ? `folder:${parent}/${file.name}`
    : `file:${parent}/${file.name}`;
}

/**
 * Add recovered files to the current drive. Current files always win, so a
 * restore never removes or replaces anything the user can already see.
 */
export async function mergeIndexFromRecovery(
  channelId: string,
  files: TeleFile[],
  options?: { trustedMessageIds?: Set<number>; clearTombstoneIds?: Iterable<number> }
): Promise<MergeRestoreResult> {
  const trusted = options?.trustedMessageIds;
  const untrusted = trusted
    ? files.filter((f) => {
        const ids = getFileMessageIds(f);
        return ids.length === 0 || !ids.every((id) => trusted.has(id));
      })
    : files;

  let live = files;
  let missing: TeleFile[] = [];
  if (untrusted.length > 0) {
    const verified = await verifyExistingMessages(channelId, untrusted);
    const missingSet = new Set(verified.missing);
    missing = verified.missing;
    live = files.filter((f) => !missingSet.has(f));
  }
  if (missing.length > 0) {
    await invoke("log_vault_state", {
      state: `INDEX_RECOVERY_SKIP_MISSING count=${missing.length} ids=[${missing
        .map((f) => f.messageId)
        .join(",")}]`,
    }).catch(() => {});
  }

  if (options?.clearTombstoneIds) {
    const clearSet = new Set<number>();
    for (const id of options.clearTombstoneIds) {
      if (Number.isFinite(id) && id > 0) clearSet.add(id);
    }
    const allowedIds = live
      .flatMap((f) => getFileMessageIds(f))
      .filter((id) => clearSet.has(id));
    if (allowedIds.length > 0) {
      clearDeletedMessages(channelId, allowedIds);
    }
  }

  // A permanently deleted file may still have its Telegram document if the
  // original delete failed. Recovery must not resurrect it unless explicitly requested.
  live = filterDeletedMessages(channelId, live);

  const current = useFileStore.getState().files;
  const updatedCurrent = [...current];
  const currentIds = new Set(current.map((f) => f.id));
  const currentByMsgId = new Map<number, TeleFile>();
  const currentActivePaths = new Set<string>();
  for (const f of current) {
    if (!f.trashed) currentActivePaths.add(pathKey(f));
    for (const id of getFileMessageIds(f)) {
      if (!currentByMsgId.has(id)) currentByMsgId.set(id, f);
    }
  }

  const additions: TeleFile[] = [];
  let alreadyPresent = 0;
  let upgradedCount = 0;
  for (const file of live) {
    const fileMsgIds = getFileMessageIds(file);
    const overlapping = fileMsgIds
      .map((id) => currentByMsgId.get(id))
      .find(Boolean);

    if (
      overlapping &&
      isPartialMultiSegmentPlaceholder(overlapping, fileMsgIds.length)
    ) {
      const idx = updatedCurrent.findIndex((f) => f.id === overlapping.id);
      const upgradedFile: TeleFile = {
        ...overlapping,
        ...file,
        id: overlapping.id,
        starred: overlapping.starred,
        archived: overlapping.archived,
        trashed: false,
      };
      if (idx >= 0) {
        updatedCurrent[idx] = upgradedFile;
        upgradedCount++;
      } else {
        additions.push(upgradedFile);
      }
      for (const id of fileMsgIds) currentByMsgId.set(id, upgradedFile);
      currentActivePaths.add(pathKey(upgradedFile));
      continue;
    }

    if (currentIds.has(file.id) || overlapping) {
      alreadyPresent++;
      continue;
    }
    const key = pathKey(file);
    if (!file.trashed && currentActivePaths.has(key)) {
      alreadyPresent++;
      continue;
    }
    additions.push(file);
    currentIds.add(file.id);
    for (const id of fileMsgIds) currentByMsgId.set(id, file);
    if (!file.trashed) currentActivePaths.add(key);
  }

  const merged = reconstructMissingFolders(
    [...updatedCurrent, ...additions],
    channelId
  ).healedFiles;

  // Make the restored files visible and crash-safe before touching Telegram.
  // A 460-file index can hit a 5-minute FLOOD_WAIT; the dialog must never sit
  // on a spinner while Telegram cools down.
  const store = useFileStore.getState();
  store.setFiles(merged);
  store.setIndexLoadState("ready", null);
  store.setBootstrapComplete(true);
  store.flushFileCacheNow();
  const q = getIndexQueue(channelId) as { getKnownEpoch?: () => number };
  writePendingMarker({
    channelId,
    baseSavedAt: typeof q?.getKnownEpoch === "function" ? q.getKnownEpoch() : 0,
    at: Date.now(),
  });

  const save = enqueueSaveDuringRecovery(channelId, merged)
    .then(() => {
      clearPendingMarker(channelId);
      return true;
    })
    .catch((err) => {
      logger.warn("[recovery] Background index save failed:", err);
      void invoke("log_vault_state", {
        state: `INDEX_RECOVERY_SAVE_FAIL reason=${String(err?.message ?? err).slice(0, 200)}`,
      }).catch(() => {});
      return false;
    });

  const settled = await Promise.race([
    save,
    new Promise<boolean>((resolve) => setTimeout(() => resolve(false), 1_500)),
  ]);

  await invoke("log_vault_state", {
    state: `INDEX_RECOVERY_MERGE current=${current.length} added=${additions.length} upgraded=${upgradedCount} already=${alreadyPresent} skipped=${missing.length} queued=${settled ? 0 : 1}`,
  }).catch(() => {});

  return {
    restored: additions.length + upgradedCount,
    skipped: missing.length,
    alreadyPresent,
  };
}

/**
 * Replace the live index with a recovered set. This is the only writer
 * permitted while discovery is incomplete. Missing Telegram messages are
 * skipped (and logged), never restored.
 */
export async function replaceIndexFromRecovery(
  channelId: string,
  files: TeleFile[]
): Promise<RestoreResult> {
  const verified = await verifyExistingMessages(channelId, files);
  const { missing } = verified;
  const live = filterDeletedMessages(channelId, verified.live);
  if (missing.length > 0) {
    await invoke("log_vault_state", {
      state: `INDEX_RECOVERY_SKIP_MISSING count=${missing.length} ids=[${missing
        .map((f) => f.messageId)
        .join(",")}]`,
    }).catch(() => {});
  }

  await enqueueSaveDuringRecovery(channelId, live);
  clearPendingMarker(channelId);

  const store = useFileStore.getState();
  store.setFiles(live);
  store.setIndexLoadState("ready", null);
  store.setBootstrapComplete(true);
  await invoke("log_vault_state", {
    state: `INDEX_RECOVERY_OK files=${live.length} skipped=${missing.length}`,
  }).catch(() => {});

  return { restored: live.length, skipped: missing.length };
}

const SCAN_MARKER_PREFIX = "teledrive_recovery_scanned:";

/**
 * One-time-per-channel recovery offer. Runs after the first ready bootstrap.
 * Never restores automatically; it only reports candidates to the caller.
 */
export async function maybeOfferRecovery(
  channelId: string,
  onFound: (report: RecoveryReport) => void
): Promise<void> {
  if (typeof localStorage === "undefined") return;
  const key = SCAN_MARKER_PREFIX + channelId;
  try {
    if (localStorage.getItem(key)) return;
  } catch {
    return;
  }

  try {
    const report = await scanIndexHistory(channelId);
    if (report.cancelled) return;
    try {
      localStorage.setItem(key, "1");
    } catch {
      // Non-fatal.
    }
    if (report.recoverable.length > 0) onFound(report);
  } catch (err) {
    logger.warn("[recovery] Background scan failed:", err);
  }
}
