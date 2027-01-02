import { invoke } from "@tauri-apps/api/core";
import { useAuthStore } from "../../stores/authStore";
import { useFileStore } from "../../stores/fileStore";
import type { TeleFile, TeleFileSegment } from "../types";
import { logger } from "../logger";
import { toast } from "sonner";
import { buildCacheScope, isDiskCacheSupported } from "../cache/settings";
import { exportEncryptionKeyB64, useEncryptionStore } from "../secure/e2ee";
import { channelIdKey, getSecret, VAULT_KEY_CHANNEL_ID } from "../secure/vault";
import {
  deleteTelegramMessage,
  reconstructMissingFolders,
} from "../storage/metadataStore";
import {
  clearDeletedMessages,
  recordDeletedMessages,
} from "../storage/tombstones";
import {
  enqueueSave,
  getChannelQueueBackoffMs,
  IndexRetryExhaustedError,
} from "../storage/indexQueue";
import { buildUploadCaption } from "../storage/channelFileParser";
import { streamTeleFileRangeToLocalPath } from "../telegram/downloader";
import {
  clearNativeUploadCheckpoint,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  loadNativeUploadCheckpoint,
  uploadFileNative,
} from "../telegram/nativeBackend";
import { canonicalChannelId } from "../telegram/peerId";
import { resolveNativeChannelRef } from "../telegram/rpcClient";
import { getActiveNativeCredentials } from "../telegram/sessionState";
import { isHashedUploadResult } from "../telegram/uploadMeta";
import { cloneTelegramFileMessages } from "../upload/dedupeCheck";
import { getMimeFromExtension } from "../upload/uploadManager";
import {
  clearUploadCheckpoint,
  loadUploadCheckpoint,
} from "../upload/uploadCheckpoints";
import {
  createWebdavHandler,
  DEFAULT_METADATA_COMMIT_DEADLINE_MS,
  type WebdavHandler,
  type WebdavHandlerDeps,
} from "./handler";
import { webdavLocks } from "./locks";

async function resolveChannelId(): Promise<string | null> {
  const phone = useAuthStore.getState().phoneNumber;
  if (phone) {
    const perAccount = await getSecret(channelIdKey(phone));
    if (perAccount) return canonicalChannelId(perAccount);
  }
  const fallback = await getSecret(VAULT_KEY_CHANNEL_ID);
  return fallback ? canonicalChannelId(fallback) : null;
}

function newId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
    return cryptoApi.randomUUID();
  }
  return `webdav_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

/** Hard local safety cap on WebDAV PUTs (mirrors `MAX_PUT_BODY_BYTES` in `webdav.rs`). */
export const MAX_WEBDAV_PUT_BYTES = 100 * 1024 * 1024 * 1024;

/** Real app wiring for the WebDAV bridge (telegram, catalog, index queue). */
export function createDefaultWebdavDeps(): WebdavHandlerDeps {
  return {
    now: () => Date.now(),
    newId,
    getFiles: () => useFileStore.getState().files,
    setFiles: (files: TeleFile[]) => useFileStore.getState().setFiles(files),
    isAuthenticated: () => useAuthStore.getState().isAuthenticated,
    isIndexReady: () => useFileStore.getState().indexLoadState === "ready",
    isBootstrapComplete: () => useFileStore.getState().bootstrapComplete,
    getChannelId: resolveChannelId,
    saveIndex: (channelId, files) => enqueueSave(channelId, files),
    saveIndexBackground: (channelId, files) => enqueueSave(channelId, files),
    warn: (message) => {
      logger.warn(`[webdav] ${message}`);
      toast.warning(message);
    },
    isDeferredError: (err) => err instanceof IndexRetryExhaustedError,
    uploadFile: async (args) => {
      if (
        getMtprotoBackendMode() === "rust" &&
        typeof args.sourcePath === "string"
      ) {
        if (!(await isNativeMtprotoAvailable())) {
          throw new Error(
            "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
          );
        }
        const creds = getActiveNativeCredentials();
        if (!creds) {
          throw new Error("Native Rust session credentials are unavailable for WebDAV upload.");
        }
        const nativeChannel = await resolveNativeChannelRef(creds, args.channelId);
        if (args.encryptionKey && !args.encryptionSaltB64) {
          throw new Error(
            "Encryption master salt unavailable for WebDAV upload."
          );
        }
        let e2eeKeyB64: string | undefined;
        if (args.encryptionKey) {
          e2eeKeyB64 = await exportEncryptionKeyB64(args.encryptionKey);
        }
        const isEnc = Boolean(e2eeKeyB64);
        const nativeRes = await uploadFileNative(creds, {
          transferId: `webdav:${args.checkpointKey ?? newId()}`,
          channel: nativeChannel,
          folderPath: args.folderPath,
          filePath: args.sourcePath,
          fileName: isEnc ? (args.anonymizedFileName ?? `${newId()}.tde`) : args.name,
          mimeType: isEnc ? "application/octet-stream" : getMimeFromExtension(args.name),
          caption: isEnc
            ? ""
            : buildUploadCaption({
                folderPath: args.folderPath,
                fileName: args.name,
                seg: 0,
                totalSegs: 1,
              }),
          isPremium: Boolean(useAuthStore.getState().isPremium),
          ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
          sourceKey: args.checkpointKey,
          ...(args.checkpointKey ? { checkpointKey: args.checkpointKey } : {}),
          maxFloodWaitSeconds: 30,
        });
        const orderedSegs = [...nativeRes.segments].sort((a, b) => a.index - b.index);
        const firstSeg = orderedSegs[0];
        if (nativeRes.encrypted && !args.encryptionSaltB64) {
          throw new Error("Encrypted WebDAV upload completed without a master salt.");
        }
        return {
          message: { id: firstSeg?.messageId ?? 0 },
          hash: nativeRes.plainSha256Hex,
          ...(orderedSegs.length > 1
            ? {
                segments: orderedSegs.map((s) => ({
                  messageId: s.messageId,
                  size: s.size,
                })),
              }
            : {}),
          ...(nativeRes.encrypted && args.encryptionSaltB64
            ? {
                enc: {
                  v: 1 as const,
                  s: args.encryptionSaltB64,
                  plainSize: nativeRes.plainSize,
                },
              }
            : {}),
        };
      }
      if (getMtprotoBackendMode() === "rust") {
        throw new Error("Pure-Rust WebDAV uploads require a local file path.");
      }

      const { uploadFileToTelegram } = await import("../telegram/uploader");
      const result = await uploadFileToTelegram(
        args.channelId,
        args.name,
        args.size,
        args.sourcePath,
        args.folderPath,
        undefined,
        args.onRetry,
        true,
        null,
        {
          checkpointKey: args.checkpointKey,
          allowMultiSegment: true,
          encryptionKey: args.encryptionKey,
          encryptionSaltB64: args.encryptionSaltB64,
          anonymizedFileName: args.anonymizedFileName,
          floodWaitAbortSeconds: args.floodWaitAbortSeconds,
        }
      );
      if (isHashedUploadResult(result)) {
        return {
          message: result.message,
          hash: result.hash,
          segments: result.segments,
          enc: result.enc,
        };
      }
      return { message: result };
    },
    cloneFile: async (channelId, existing, destinationFolder, fileName) => {
      const cloned = await cloneTelegramFileMessages(
        channelId,
        existing,
        destinationFolder,
        fileName
      );
      return { message: cloned.message, segments: cloned.segments };
    },
    deleteMessages: async (channelId, ids) => {
      await Promise.allSettled(
        ids.map((id) =>
          deleteTelegramMessage(channelId, id).catch((err) => {
            logger.warn(`[webdav] Failed to delete Telegram message ${id}:`, err?.message ?? err);
          })
        )
      );
    },
    downloadRange: async (channelId, file, start, end, targetPath, encryptionKey) => {
      const encState = useEncryptionStore.getState();
      const resolvedKey =
        file.enc?.v === 1 && file.enc.s
          ? encState.keysBySalt[file.enc.s] ??
            (encState.config?.saltB64 === file.enc.s ? encState.masterKey : null) ??
            encryptionKey
          : encryptionKey ?? encState.masterKey;
      try {
        return await streamTeleFileRangeToLocalPath(
          channelId,
          file,
          start,
          end,
          targetPath,
          { encryptionKey: resolvedKey }
        );
      } catch (err: any) {
        const msg = String(err?.message ?? err ?? "");
        if (
          file.enc?.v === 1 &&
          (err?.name === "OperationError" || /decrypt|tde1|key mismatch|operationerror/i.test(msg))
        ) {
          void useEncryptionStore.getState().evictDerivedKey(file.enc.s);
        }
        throw err;
      }
    },
    encryption: () => {
      const state = useEncryptionStore.getState();
      return {
        configured:
          state.configured && (state.config?.mode ?? "passphrase") === "passphrase",
        encryptNewUploads:
          state.encryptNewUploads && (state.config?.mode ?? "passphrase") === "passphrase",
        masterKey: state.masterKey,
        saltB64: state.config?.saltB64 ?? null,
        keysBySalt: state.keysBySalt,
      };
    },
    checkpoint: {
      load: (key) => {
        const checkpoint = loadUploadCheckpoint(key);
        return checkpoint
          ? { completedSegments: checkpoint.completedSegments as TeleFileSegment[] | undefined }
          : null;
      },
      loadAsync: async (key) => {
        if (getMtprotoBackendMode() === "rust") {
          const nativeCp = await loadNativeUploadCheckpoint(key).catch(() => null);
          if (nativeCp) {
            return {
              completedSegments: nativeCp.completedSegments.map((s) => ({
                messageId: s.messageId,
                size: s.size,
              })),
            };
          }
        }
        const checkpoint = loadUploadCheckpoint(key);
        return checkpoint
          ? { completedSegments: checkpoint.completedSegments as TeleFileSegment[] | undefined }
          : null;
      },
      clear: (key) => clearUploadCheckpoint(key),
      clearAsync: async (key) => {
        clearUploadCheckpoint(key);
        if (getMtprotoBackendMode() === "rust") {
          await clearNativeUploadCheckpoint(key).catch(() => {});
        }
      },
    },
    mimeForName: getMimeFromExtension,
    prepareWrite: async () => {},
    getIndexBackoffMs: (channelId) => getChannelQueueBackoffMs(channelId),
    metadataCommitDeadlineMs: DEFAULT_METADATA_COMMIT_DEADLINE_MS,
    floodWaitAbortSeconds: 30,

    describeConflict: () => null,
    validateSize: async (size) => {
      if (size <= 0) {
        return { ok: false, message: "Telegram cannot store empty files" };
      }
      // Multi-segment uploads split at the Telegram single-file cap, so the
      // only hard ceiling here is a local safety limit against filling the
      // temp volume. Real Telegram limits surface as 507 via the uploader.
      if (size > MAX_WEBDAV_PUT_BYTES) {
        return { ok: false, message: "File exceeds the 100 GiB WebDAV upload limit" };
      }
      return { ok: true };
    },
    reconstructMissingFolders: (files, channelId) =>
      reconstructMissingFolders(files, channelId),
    recordDeletedMessages,
    clearDeletedMessages,
    ...(isDiskCacheSupported()
      ? {
          getCacheScope: (channelId) => {
            const auth = useAuthStore.getState();
            return buildCacheScope(
              auth.activeAccountId ?? auth.phoneNumber,
              channelId
            );
          },
          cache: {
            getGeneration: () => invoke<number>("cache_get_generation"),
            lookupRange: (args) =>
              invoke<number | null>("cache_lookup_range", {
                scope: args.scope,
                path: args.path,
                etag: args.etag,
                fileSize: args.fileSize,
                start: args.start,
                end: args.end,
                outputPath: args.outputPath,
              }),
            storeFromRange: (args) =>
              invoke<void>("cache_store_range", {
                scope: args.scope,
                path: args.path,
                etag: args.etag,
                fileSize: args.fileSize,
                start: args.start,
                end: args.end,
                sourcePath: args.sourcePath,
                ...(args.expectedGeneration !== undefined
                  ? { expectedGeneration: args.expectedGeneration }
                  : {}),
              }),
            invalidate: (path, scope) =>
              invoke<void>("cache_invalidate_path", { scope, path }),
          },
        }
      : {}),
    locks: webdavLocks,
    log: (message) => logger.warn(`[webdav] ${message}`),
  };
}

let singleton: WebdavHandler | null = null;

export function getWebdavHandler(): WebdavHandler {
  if (!singleton) singleton = createWebdavHandler(createDefaultWebdavDeps());
  return singleton;
}

/** Exposed for tests. */
export function resetWebdavHandlerForTests(): void {
  singleton = null;
  webdavLocks.clear();
}
