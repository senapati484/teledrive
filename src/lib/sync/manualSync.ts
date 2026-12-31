import { useAuthStore } from "../../stores/authStore";
import { useBackupProgressStore } from "../../stores/backupProgressStore";
import { useFileStore } from "../../stores/fileStore";
import { getIndexQueue, hasUncommittedIndexWork } from "../storage/indexQueue";
import {
  loadIndexOutcome,
  type DiscoveryIncompleteReason,
} from "../storage/metadataStore";
import { clearPendingMarker, readPendingMarker } from "../storage/pendingIndex";
import { filterDeletedMessages } from "../storage/tombstones";
import { bootstrapTeleDrive } from "../telegram/bootstrap";
import {
  ensureStorageChannel,
  getStorageChannelId,
} from "../telegram/channelManager";
import { getActiveNativeCredentials } from "../telegram/sessionState";
import { isIndexReady } from "../telegram/indexReadiness";
import { isPureRustBootEnabled } from "../telegram/nativeBackend";
import { canonicalChannelId } from "../telegram/peerId";
import { restoreSession } from "../telegram/restoreSession";
import { hasPendingUploadIndexSave } from "../upload/uploadManager";
import {
  diffFileLists,
  flashSyncIndicator,
  getRemoteSyncInterval,
  startRemoteSync,
} from "./remoteSync";
import { syncTelegramInbox } from "./telegramInboxSync";

export type ManualSyncBusyReason =
  | "transfers-active"
  | "backup-active"
  | "save-pending";

export interface ManualSyncOptions {
  channelId?: string | null;
  phoneNumber?: string | null;
}

export type ManualSyncResult =
  | {
      status: "synced";
      fileCount: number;
      addedOrUpdated: number;
      removed: number;
      channelId: string;
    }
  | {
      status: "up-to-date";
      fileCount: number;
      channelId: string;
    }
  | {
      status: "busy";
      reason: ManualSyncBusyReason;
      channelId: string;
    }
  | {
      status: "incomplete";
      reason: DiscoveryIncompleteReason;
      channelId: string;
    };

function getActiveWriteBusyReason(
  channelId: string,
  ignoreSyncingFlag = false,
): ManualSyncBusyReason | null {
  const store = useFileStore.getState();
  if (
    store.uploadQueue.some(
      (item) => item.status === "pending" || item.status === "uploading",
    )
  ) {
    return "transfers-active";
  }
  if (useBackupProgressStore.getState().active) {
    return "backup-active";
  }
  if (!ignoreSyncingFlag && store.isSyncing) {
    return "save-pending";
  }
  if (hasPendingUploadIndexSave() || hasUncommittedIndexWork(channelId)) {
    return "save-pending";
  }
  const queueState = store.indexQueueState;
  if (queueState !== "idle" && queueState !== "syncing-remote") {
    return "save-pending";
  }
  return null;
}

function getBusyReason(
  channelId: string,
  ignoreSyncingFlag = false,
): ManualSyncBusyReason | null {
  const active = getActiveWriteBusyReason(channelId, ignoreSyncingFlag);
  if (active) return active;
  if (readPendingMarker(channelId)) {
    return "save-pending";
  }
  return null;
}

async function ensureTelegramReady(): Promise<void> {
  if (isPureRustBootEnabled() && getActiveNativeCredentials()) {
    return;
  }

  const { ensureConnected, getClient } = await import("../telegram/client");
  let hasClient = false;
  try {
    getClient();
    hasClient = true;
  } catch {
    hasClient = false;
  }

  if (!hasClient) {
    const restored = await restoreSession();
    if (!restored) {
      throw new Error(
        "Unable to connect to Telegram. Check your internet connection or proxy settings and try again.",
      );
    }
    if (isPureRustBootEnabled() && getActiveNativeCredentials()) {
      return;
    }
  }

  const client = await ensureConnected();
  if (!client.connected) {
    throw new Error(
      "Telegram is disconnected. Check your internet connection or proxy settings and try again.",
    );
  }
}

async function resolveChannelForSync(
  phoneNumber: string,
  explicitChannelId?: string | null,
): Promise<string> {
  const trimmed = explicitChannelId?.trim();
  if (trimmed) return canonicalChannelId(trimmed);

  const stored = await getStorageChannelId(phoneNumber);
  if (stored) return stored;

  const ensured = await ensureStorageChannel(phoneNumber);
  if (!ensured) {
    throw new Error("Storage channel not initialised yet.");
  }
  return canonicalChannelId(ensured);
}

/**
 * Interactive user-triggered sync ("Sync Now").
 *
 * Unlike the lightweight background poller (`runSyncTickOnce`), manual sync:
 *   1. Restores/reconnects the Telegram client instead of silently returning false.
 *   2. Resolves or initializes the storage channel id when missing or stale.
 *   3. Bootstraps discovery if the index is still `loading` or `incomplete`.
 *   4. Performs an authoritative index reload when ready (does not rely solely on
 *      `hasIndexRevisionChanged` or `minId` cursors).
 *   5. Reports honest outcomes (`synced`, `up-to-date`, `busy`, `incomplete`)
 *      and throws actionable errors on connection/auth failures.
 */
export async function runManualSync(
  options: ManualSyncOptions = {},
): Promise<ManualSyncResult> {
  const phoneNumber = (
    options.phoneNumber ??
    useAuthStore.getState().phoneNumber ??
    ""
  ).trim();

  await ensureTelegramReady();
  const channelId = await resolveChannelForSync(phoneNumber, options.channelId);

  const activeBusy = getActiveWriteBusyReason(channelId);
  if (activeBusy) {
    return { status: "busy", reason: activeBusy, channelId };
  }
  const staleMarker = readPendingMarker(channelId);
  if (staleMarker && staleMarker.baseSavedAt <= 0) {
    return { status: "busy", reason: "save-pending", channelId };
  }

  const store = useFileStore.getState();
  const filesBefore = store.files;
  store.setSyncing(true);

  try {
    const needsBootstrap = !isIndexReady() || !store.bootstrapComplete;
    if (needsBootstrap) {
      if (staleMarker) {
        return { status: "busy", reason: "save-pending", channelId };
      }
      const bootstrappedChannelId = canonicalChannelId(
        (await bootstrapTeleDrive(undefined, phoneNumber)) || channelId,
      );
      const afterBootstrap = useFileStore.getState();
      if (afterBootstrap.indexLoadState !== "ready") {
        const reason =
          (afterBootstrap.indexLoadError as DiscoveryIncompleteReason) ||
          "network";
        return {
          status: "incomplete",
          reason,
          channelId: bootstrappedChannelId,
        };
      }
      startRemoteSync(bootstrappedChannelId, getRemoteSyncInterval());
      const inbox = await syncTelegramInbox({
        channelId: bootstrappedChannelId,
        mode: "manual",
      });
      const afterBootstrapWithInbox = useFileStore.getState();
      const diff = diffFileLists(filesBefore, afterBootstrapWithInbox.files);
      if (diff.changed || inbox.imported > 0) {
        flashSyncIndicator(bootstrappedChannelId);
        return {
          status: "synced",
          fileCount: afterBootstrapWithInbox.files.length,
          addedOrUpdated: diff.addedOrUpdated || inbox.imported,
          removed: diff.removed,
          channelId: bootstrappedChannelId,
        };
      }
      return {
        status: "up-to-date",
        fileCount: afterBootstrapWithInbox.files.length,
        channelId: bootstrappedChannelId,
      };
    }

    const outcome = await loadIndexOutcome(channelId, {
      preserveReadyOnIncomplete: true,
      skipHealSave: true,
    });
    if (outcome.status !== "ready") {
      return {
        status: "incomplete",
        reason: outcome.reason,
        channelId,
      };
    }

    // If a leftover pending marker existed while nothing is active in memory,
    // clear it once Telegram proves a strictly newer epoch already landed.
    if (staleMarker) {
      if (outcome.savedAt > staleMarker.baseSavedAt) {
        clearPendingMarker(channelId);
      } else {
        return { status: "busy", reason: "save-pending", channelId };
      }
    }

    // Re-check guards after awaiting Telegram so we never clobber local work
    // that started while discovery was in flight.
    const busyAfterFetch = getBusyReason(channelId, true);
    if (busyAfterFetch) {
      return { status: "busy", reason: busyAfterFetch, channelId };
    }
    if (useFileStore.getState().files !== filesBefore) {
      return { status: "busy", reason: "save-pending", channelId };
    }

    const visibleRemote = filterDeletedMessages(channelId, outcome.files);
    await useFileStore
      .getState()
      .setRemoteSnapshot(visibleRemote, filesBefore, channelId);

    startRemoteSync(channelId, getRemoteSyncInterval());

    // Keep writer cursor aligned with the discovered index high-water mark.
    const knownMeta = getIndexQueue(channelId).getKnownIndexMeta();
    const maxKnownId = (knownMeta?.ids ?? []).reduce(
      (max, id) => Math.max(max, id),
      0,
    );
    if (maxKnownId > useFileStore.getState().lastIndexMsgId) {
      useFileStore.getState().setLastIndexMsgId(maxKnownId);
    }

    const inbox = await syncTelegramInbox({ channelId, mode: "manual" });

    const afterFiles = useFileStore.getState().files;
    const diff = diffFileLists(filesBefore, afterFiles);
    if (diff.changed || inbox.imported > 0) {
      flashSyncIndicator(channelId);
      return {
        status: "synced",
        fileCount: afterFiles.length,
        addedOrUpdated: diff.addedOrUpdated || inbox.imported,
        removed: diff.removed,
        channelId,
      };
    }
    return {
      status: "up-to-date",
      fileCount: afterFiles.length,
      channelId,
    };
  } finally {
    useFileStore.getState().setSyncing(false);
  }
}
