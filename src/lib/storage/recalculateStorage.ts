import { logger } from "@/lib/logger";
import { useFileStore } from "../../stores/fileStore";
import { useBackupProgressStore } from "../../stores/backupProgressStore";
import { useRecoveryStore } from "../../stores/recoveryStore";
import { getClient } from "../telegram/client";
import { getFileMessageIds } from "../files/segmentHelpers";
import {
  extractChannelMediaFiles,
  isPartialMultiSegmentPlaceholder,
} from "./channelFileParser";
import {
  collapseDuplicateFolders,
  dedupeByContentKey,
  dedupeByMessageId,
  loadIndexOutcome,
  reconstructMissingFolders,
  resolveChannelInputPeer,
  withTimeout,
  type DiscoveryIncompleteReason,
} from "./metadataStore";
import {
  enqueueSave,
  getIndexQueue,
  getUncommittedIndexState,
  hasUncommittedIndexWork,
} from "./indexQueue";
import { readPendingMarker } from "./pendingIndex";
import { verifyExistingMessages } from "./recovery";
import { filterDeletedMessages } from "./tombstones";
import {
  flushUploadIndexSave,
  hasPendingUploadIndexSave,
} from "../upload/uploadManager";
import type { TeleFile } from "../types";

export type RecalculateStorageResult =
  | {
      status: "ready";
      files: TeleFile[];
      preservedCount: number;
      orphanRecoveredCount: number;
      olderOrphansFound: number;
    }
  | {
      status: "incomplete";
      reason: DiscoveryIncompleteReason;
      files: TeleFile[];
      preservedCount: number;
      orphanRecoveredCount: number;
      olderOrphansFound: number;
    };

function mergeQueueOverlay(
  remoteFiles: TeleFile[],
  localFiles: TeleFile[],
  overlayFullLocalChanges: boolean
): TeleFile[] {
  if (!overlayFullLocalChanges) return remoteFiles;
  const localById = new Map(localFiles.map((f) => [f.id, f]));
  const updatedRemote = remoteFiles.map((f) => localById.get(f.id) ?? f);
  return updatedRemote;
}

/**
 * Safely refreshes index & storage usage from Telegram without ever discarding
 * uncommitted uploads, pending/retrying/stuck queue entries, or still-live
 * channel files. Also scans recent messages for orphaned single/multi-segment
 * uploads and alerts RecoveryDialog if older unindexed files exist.
 */
export async function recalculateChannelStorage(
  channelId: string
): Promise<RecalculateStorageResult> {
  const store = useFileStore.getState();
  const hadPendingDebounce = hasPendingUploadIndexSave();
  flushUploadIndexSave(channelId);

  const queuePending = getUncommittedIndexState(channelId);
  const hadQueueWork = hasUncommittedIndexWork(channelId);
  const pendingMarker = readPendingMarker(channelId);
  const hadActiveTransfers =
    store.uploadQueue.some(
      (item) => item.status === "pending" || item.status === "uploading"
    ) || useBackupProgressStore.getState().active;
  const hadUncommittedWork =
    hadPendingDebounce ||
    hadQueueWork ||
    Boolean(pendingMarker) ||
    hadActiveTransfers;

  const localRaw: TeleFile[] = [];
  const seenLocalIds = new Set<string>();
  for (const sourceList of [queuePending ?? [], store.files]) {
    for (const f of sourceList) {
      if (seenLocalIds.has(f.id)) continue;
      seenLocalIds.add(f.id);
      localRaw.push(f);
    }
  }
  const localCandidates = filterDeletedMessages(channelId, localRaw);

  const outcome = await loadIndexOutcome(channelId);
  if (outcome.status !== "ready") {
    return {
      status: "incomplete",
      reason: outcome.reason,
      files: store.files,
      preservedCount: 0,
      orphanRecoveredCount: 0,
      olderOrphansFound: 0,
    };
  }

  const queue = getIndexQueue(channelId);
  const knownMeta = queue.getKnownIndexMeta();
  const remoteHighWater = Math.max(0, ...(knownMeta?.ids ?? []));

  const overlayLocalEdits =
    hadUncommittedWork &&
    (!pendingMarker ||
      pendingMarker.baseSavedAt === 0 ||
      pendingMarker.baseSavedAt >= outcome.savedAt);

  let workingFiles = mergeQueueOverlay(
    outcome.files,
    localCandidates,
    overlayLocalEdits
  );

  const workingIds = new Set(workingFiles.map((f) => f.id));
  const workingByMsgId = new Map<number, TeleFile>();
  for (const f of workingFiles) {
    for (const id of getFileMessageIds(f)) {
      if (!workingByMsgId.has(id)) workingByMsgId.set(id, f);
    }
  }

  const localOnlyMsgBacked: TeleFile[] = [];
  const localOnlyFolders: TeleFile[] = [];
  const localMultiSegUpgrades: Array<{ targetId: string; upgraded: TeleFile }> =
    [];

  for (const local of localCandidates) {
    const ids = getFileMessageIds(local);
    const overlapping = ids.map((id) => workingByMsgId.get(id)).find(Boolean);

    if (
      overlapping &&
      isPartialMultiSegmentPlaceholder(overlapping, ids.length)
    ) {
      localMultiSegUpgrades.push({
        targetId: overlapping.id,
        upgraded: {
          ...overlapping,
          ...local,
          id: overlapping.id,
          starred: overlapping.starred,
          archived: overlapping.archived,
          trashed: false,
        },
      });
      continue;
    }

    if (workingIds.has(local.id) || overlapping) continue;

    if (ids.length === 0) {
      if (hadUncommittedWork && !local.trashed) {
        localOnlyFolders.push(local);
      }
    } else if (!local.trashed) {
      localOnlyMsgBacked.push(local);
    }
  }

  for (const { targetId, upgraded } of localMultiSegUpgrades) {
    workingFiles = workingFiles.map((f) => (f.id === targetId ? upgraded : f));
    for (const id of getFileMessageIds(upgraded)) {
      workingByMsgId.set(id, upgraded);
    }
  }

  let liveLocalFiles: TeleFile[] = [];
  if (localOnlyMsgBacked.length > 0) {
    if (overlayLocalEdits) {
      liveLocalFiles = localOnlyMsgBacked;
    } else {
      try {
        const verified = await verifyExistingMessages(
          channelId,
          localOnlyMsgBacked
        );
        liveLocalFiles = verified.live;
      } catch (err) {
        logger.warn(
          "[recalculateStorage] Could not verify local-only entries against Telegram; preserving cautiously:",
          err
        );
        liveLocalFiles = localOnlyMsgBacked;
      }
    }
  }

  const preservedLocal = [...localOnlyFolders, ...liveLocalFiles];
  let preservedCount = preservedLocal.length + localMultiSegUpgrades.length;

  // Check recent channel history for finished uploads that never reached the index
  // (or partial multi-segment files needing assembly).
  const autoRecoveredOrphans: TeleFile[] = [];
  let olderOrphansFound = 0;

  try {
    const client = getClient();
    const peer = await resolveChannelInputPeer(channelId);
    const recentMsgs = await withTimeout(
      client.getMessages(peer, { limit: 200 }),
      8_000,
      "recalculateStorage.recent"
    );
    if (Array.isArray(recentMsgs) && recentMsgs.length > 0) {
      const assembled = filterDeletedMessages(
        channelId,
        extractChannelMediaFiles(recentMsgs, channelId)
      );

      const currentMsgIds = new Set<number>();
      const currentByMsgId = new Map<number, TeleFile>();
      for (const f of [...workingFiles, ...preservedLocal]) {
        for (const id of getFileMessageIds(f)) {
          currentMsgIds.add(id);
          if (!currentByMsgId.has(id)) currentByMsgId.set(id, f);
        }
      }

      for (const candidate of assembled) {
        const candidateIds = getFileMessageIds(candidate);
        const overlapping = candidateIds
          .map((id) => currentByMsgId.get(id))
          .find(Boolean);

        if (
          overlapping &&
          isPartialMultiSegmentPlaceholder(overlapping, candidateIds.length)
        ) {
          const upgraded: TeleFile = {
            ...overlapping,
            ...candidate,
            id: overlapping.id,
            starred: overlapping.starred,
            archived: overlapping.archived,
            trashed: false,
          };
          const inWorkingIdx = workingFiles.findIndex(
            (f) => f.id === overlapping.id
          );
          if (inWorkingIdx >= 0) {
            workingFiles = workingFiles.map((f, idx) =>
              idx === inWorkingIdx ? upgraded : f
            );
            preservedCount++;
          } else {
            autoRecoveredOrphans.push(upgraded);
          }
          continue;
        }

        if (candidateIds.some((id) => currentMsgIds.has(id))) continue;

        const primaryId = Number(candidate.messageId);
        if (remoteHighWater === 0 || primaryId > remoteHighWater) {
          autoRecoveredOrphans.push(candidate);
          for (const id of candidateIds) currentMsgIds.add(id);
        } else {
          olderOrphansFound++;
        }
      }
    }
  } catch (err) {
    logger.warn(
      "[recalculateStorage] Recent orphan check failed (non-fatal):",
      err
    );
  }

  const combined = [...workingFiles, ...preservedLocal, ...autoRecoveredOrphans];
  const { healedFiles } = reconstructMissingFolders(combined, channelId);
  let finalFiles = filterDeletedMessages(
    channelId,
    collapseDuplicateFolders(dedupeByContentKey(dedupeByMessageId(healedFiles)))
  );

  try {
    const { syncOfflineStatusWithDisk } = await import("./offlineStorage");
    finalFiles = await syncOfflineStatusWithDisk(finalFiles);
  } catch (err) {
    logger.warn("[recalculateStorage] Failed to sync offline status with disk:", err);
  }

  useFileStore.getState().setFiles(finalFiles);

  if (
    preservedCount > 0 ||
    autoRecoveredOrphans.length > 0 ||
    overlayLocalEdits
  ) {
    enqueueSave(channelId, finalFiles).catch((err) => {
      logger.warn(
        "[recalculateStorage] Deferred persistence of reconciled index failed:",
        err
      );
    });
  }

  if (olderOrphansFound > 0) {
    useRecoveryStore.getState().offer(channelId, olderOrphansFound);
  }

  return {
    status: "ready",
    files: finalFiles,
    preservedCount,
    orphanRecoveredCount: autoRecoveredOrphans.length,
    olderOrphansFound,
  };
}
