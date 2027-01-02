import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { logger } from "@/lib/logger";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import { exportEncryptionKeyB64, useEncryptionStore } from "@/lib/secure/e2ee";
import { channelIdKey, getSecret, VAULT_KEY_CHANNEL_ID } from "@/lib/secure/vault";
import { enqueueSave } from "@/lib/storage/indexQueue";
import { reconstructMissingFolders } from "@/lib/storage/metadataStore";
import { buildUploadCaption } from "@/lib/storage/channelFileParser";
import { streamFileToLocalPath } from "@/lib/telegram/downloader";
import {
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  uploadFileNative,
} from "@/lib/telegram/nativeBackend";
import { canonicalChannelId } from "@/lib/telegram/peerId";
import { resolveNativeChannelRef } from "@/lib/telegram/rpcClient";
import { getActiveNativeCredentials } from "@/lib/telegram/sessionState";
import { isHashedUploadResult } from "@/lib/telegram/uploadMeta";
import { getMimeFromExtension } from "@/lib/upload/uploadManager";
import type { TeleFile } from "@/lib/types";
import {
  commitSyncTempFile,
  EchoSuppressionRegistry,
  ensureSyncFolder,
  ensureSyncSubdir,
  isSyncFolderSupported,
  loadSyncFolderConfig,
  normalizeRelativeSyncPath,
  removeSyncTempFile,
  trashSyncFile,
} from "./syncFolder";
import {
  buildSyncPlan,
  remoteFilesByRelPath,
  shouldHashLocalFile,
  splitRelativePath,
  type LocalSyncFile,
  type SyncManifest,
} from "./syncFolderPlanner";

const MANIFEST_PREFIX = "teledrive-sync-manifest-v1:";
const ECHO_TTL_MS = 10_000;

interface RustDirEntry {
  abs_path: string;
  rel_path: string;
  is_dir: boolean;
  size: number;
  mtime_ms: number;
}

interface RustWalkOutput {
  entries: RustDirEntry[];
  roots?: { path: string; status: string }[];
  errors?: { path: string; code: string }[];
  complete: boolean;
  cancelled: boolean;
}

export interface SyncFolderRuntimeState {
  syncing: boolean;
  watching: boolean;
  currentFile: string | null;
  lastSyncAt: number | null;
  lastError: string | null;
  uploadedCount: number;
  downloadedCount: number;
  trashedCount: number;
  conflictCount: number;
  skippedDeletes: number;
  setState: (partial: Partial<Omit<SyncFolderRuntimeState, "setState">>) => void;
}

export const useSyncFolderStore = create<SyncFolderRuntimeState>((set) => ({
  syncing: false,
  watching: false,
  currentFile: null,
  lastSyncAt: null,
  lastError: null,
  uploadedCount: 0,
  downloadedCount: 0,
  trashedCount: 0,
  conflictCount: 0,
  skippedDeletes: 0,
  setState: (partial) => set(partial),
}));

const echoRegistry = new EchoSuppressionRegistry(ECHO_TTL_MS);

let activeRun: Promise<void> | null = null;
let rescanRequested = false;

function manifestKey(channelId: string, rootPath: string): string {
  const normRoot = rootPath.replace(/\\/g, "/").replace(/\/+$/, "");
  return `${MANIFEST_PREFIX}${channelId}:${normRoot}`;
}

export function loadSyncManifest(channelId: string, rootPath: string): SyncManifest {
  try {
    const raw = localStorage.getItem(manifestKey(channelId, rootPath));
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? (parsed as SyncManifest) : {};
  } catch {
    return {};
  }
}

export function saveSyncManifest(channelId: string, rootPath: string, manifest: SyncManifest): void {
  try {
    localStorage.setItem(manifestKey(channelId, rootPath), JSON.stringify(manifest));
  } catch {
    // Quota failures shouldn't crash active transfers.
  }
}

async function resolveChannelId(): Promise<string | null> {
  const phone = useAuthStore.getState().phoneNumber;
  if (phone) {
    const perAccount = await getSecret(channelIdKey(phone));
    if (perAccount) return canonicalChannelId(perAccount);
  }
  const legacy = await getSecret(VAULT_KEY_CHANNEL_ID);
  return legacy ? canonicalChannelId(legacy) : null;
}

function newFileId(): string {
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.randomUUID === "function") {
    return cryptoApi.randomUUID();
  }
  return `sync_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 10)}`;
}

function joinOsPath(root: string, relPath: string): string {
  const sep = root.includes("\\") && !root.includes("/") ? "\\" : "/";
  const cleanRoot = root.replace(/[\\/]+$/, "");
  const cleanRel = relPath.replace(/[\\/]+/g, sep).replace(/^[\\/]+/, "");
  return `${cleanRoot}${sep}${cleanRel}`;
}

function isReadyToSync(): boolean {
  if (!isSyncFolderSupported()) return false;
  const auth = useAuthStore.getState();
  const files = useFileStore.getState();
  return auth.isAuthenticated && files.bootstrapComplete && files.indexLoadState === "ready";
}

async function walkLocalSyncRoot(rootPath: string): Promise<LocalSyncFile[]> {
  const output = await invoke<RustWalkOutput>("read_dir_recursive", {
    path: rootPath,
    runId: `sync-walk-${Date.now()}`,
  });
  const badRoot = (output.roots ?? []).some(
    (r) => r.status !== "ok" && r.status !== "empty"
  );
  if (
    !output.complete ||
    output.cancelled ||
    badRoot ||
    (output.errors?.length ?? 0) > 0
  ) {
    throw new Error(
      "Sync folder scan was incomplete or unreadable; skipping sync pass to protect your files."
    );
  }
  const files: LocalSyncFile[] = [];
  for (const entry of output.entries ?? []) {
    if (entry.is_dir) continue;
    files.push({
      absPath: entry.abs_path,
      relPath: entry.rel_path.replace(/\\/g, "/"),
      size: entry.size,
      mtimeMs: entry.mtime_ms,
    });
  }
  return files;
}

async function executeSyncPass(): Promise<void> {
  const config = loadSyncFolderConfig();
  if (!config.enabled || !config.folderPath) return;
  if (!isReadyToSync()) return;

  const channelId = await resolveChannelId();
  if (!channelId) return;

  const store = useSyncFolderStore.getState();
  store.setState({ syncing: true, lastError: null, currentFile: null });

  let uploaded = 0;
  let downloaded = 0;
  let trashed = 0;
  let conflicts = 0;
  let skippedDeletes = 0;
  let firstError: string | null = null;

  try {
    const canonicalRoot = await ensureSyncFolder(config.folderPath);
    const localFiles = await walkLocalSyncRoot(canonicalRoot);
    const remoteFiles = useFileStore.getState().files;
    const manifest = loadSyncManifest(channelId, canonicalRoot);
    echoRegistry.prune();

    // Compute SHA-256 only for same-size candidates (drifted mtime or unmanifested remote hash).
    const remoteMap = remoteFilesByRelPath(remoteFiles);
    for (const file of localFiles) {
      const prior = manifest[file.relPath];
      const remote = remoteMap.get(file.relPath);
      if (shouldHashLocalFile(file, prior, remote)) {
        try {
          file.hash = await invoke<string>("hash_file", { path: file.absPath });
        } catch (err) {
          logger.debug(`[sync-folder] Could not hash ${file.relPath}:`, err);
        }
      }
    }

    const plan = buildSyncPlan({
      localFiles,
      remoteFiles,
      manifest,
      direction: config.direction,
      syncDeletes: Boolean(config.syncDeletes),
      echoRegistry,
    });

    conflicts = plan.conflicts.length;
    skippedDeletes = plan.skippedDeletes;

    // 1. Adopt matching unmanifested files (avoids re-uploading existing files).
    if (plan.adopted.length > 0) {
      const now = Date.now();
      for (const item of plan.adopted) {
        manifest[item.relPath] = {
          relPath: item.relPath,
          size: item.localFile.size,
          mtimeMs: item.localFile.mtimeMs,
          hash: item.remoteFile.hash ?? item.localFile.hash,
          remoteId: item.remoteFile.id,
          remoteMessageId: item.remoteFile.messageId,
          syncedAt: now,
        };
      }
      saveSyncManifest(channelId, canonicalRoot, manifest);
    }

    // 2. Upload new/modified local files sequentially (gentle on Telegram FLOOD_WAIT).
    if (plan.uploads.length > 0) {
      const encState = useEncryptionStore.getState();
      const shouldEncrypt = Boolean(
        encState.configured &&
          encState.encryptNewUploads &&
          (encState.config?.mode ?? "passphrase") === "passphrase"
      );
      if (shouldEncrypt && !encState.masterKey) {
        throw new Error(
          "Encryption vault is locked — unlock TeleDrive before syncing new files."
        );
      }
      let dirtyIndex = false;
      let manifestDirty = false;

      for (const upload of plan.uploads) {
        if (!loadSyncFolderConfig().enabled || !isReadyToSync()) break;
        const activeNow = await resolveChannelId();
        if (activeNow !== channelId) break;
        store.setState({ currentFile: upload.fileName });
        try {
          let message: any;
          let hash: string | undefined;
          let segments: TeleFile["segments"] | undefined;
          let enc: TeleFile["enc"] | undefined;
          const uploadFileId = upload.replacesRemoteId ?? newFileId();

          if (getMtprotoBackendMode() === "rust") {
            if (!(await isNativeMtprotoAvailable())) {
              throw new Error(
                "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
              );
            }
            const creds = getActiveNativeCredentials();
            if (!creds) {
              throw new Error("Native Rust session unavailable for sync upload.");
            }
            const nativeChannel = await resolveNativeChannelRef(creds, channelId);
            const e2eeSaltB64 = shouldEncrypt ? (encState.config?.saltB64 ?? null) : null;
            if (shouldEncrypt && (!encState.masterKey || !e2eeSaltB64)) {
              throw new Error(
                "Encryption key or master salt unavailable for sync upload."
              );
            }
            let e2eeKeyB64: string | undefined;
            if (shouldEncrypt && encState.masterKey) {
              e2eeKeyB64 = await exportEncryptionKeyB64(encState.masterKey);
            }
            const nativeRes = await uploadFileNative(creds, {
              transferId: `sync:${Date.now()}:${upload.fileName}`,
              channel: nativeChannel,
              folderPath: upload.folderPath,
              filePath: upload.localFile.absPath,
              fileName: shouldEncrypt && e2eeKeyB64 ? `${uploadFileId}.tde` : upload.fileName,
              mimeType: shouldEncrypt && e2eeKeyB64 ? "application/octet-stream" : getMimeFromExtension(upload.fileName),
              caption:
                shouldEncrypt && e2eeKeyB64
                  ? ""
                  : buildUploadCaption({
                      folderPath: upload.folderPath,
                      fileName: upload.fileName,
                      seg: 0,
                      totalSegs: 1,
                    }),
              isPremium: Boolean(useAuthStore.getState().isPremium),
              ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
              maxFloodWaitSeconds: 30,
            });
            const orderedSegs = [...nativeRes.segments].sort((a, b) => a.index - b.index);
            message = { id: orderedSegs[0]?.messageId ?? 0 };
            hash = nativeRes.plainSha256Hex;
            segments =
              orderedSegs.length > 1
                ? orderedSegs.map((s) => ({
                    messageId: s.messageId,
                    size: s.size,
                  }))
                : undefined;
            if (nativeRes.encrypted && !e2eeSaltB64) {
              throw new Error("Encrypted sync upload completed without a master salt.");
            }
            enc =
              nativeRes.encrypted && e2eeSaltB64
                ? {
                    v: 1,
                    s: e2eeSaltB64,
                    plainSize: nativeRes.plainSize,
                  }
                : undefined;
          } else {
            const { uploadFileToTelegram } = await import("@/lib/telegram/uploader");
            const result = await uploadFileToTelegram(
              channelId,
              upload.fileName,
              upload.localFile.size,
              upload.localFile.absPath,
              upload.folderPath,
              undefined,
              undefined,
              true,
              null,
              {
                allowMultiSegment: true,
                encryptionKey: shouldEncrypt ? encState.masterKey : null,
                encryptionSaltB64: shouldEncrypt ? encState.config?.saltB64 ?? null : null,
                floodWaitAbortSeconds: 30,
              }
            );
            message = isHashedUploadResult(result) ? result.message : result;
            hash = (isHashedUploadResult(result) ? result.hash : undefined) ?? undefined;
            segments = isHashedUploadResult(result) ? result.segments : undefined;
            enc = isHashedUploadResult(result) ? result.enc : undefined;
          }

          // Re-verify active account/channel after async upload before mutating store.
          if ((await resolveChannelId()) !== channelId || !isReadyToSync()) break;

          const now = Date.now();

          const currentFiles = [...useFileStore.getState().files];
          const existing = upload.replacesRemoteId
            ? currentFiles.find((f) => f.id === upload.replacesRemoteId)
            : undefined;
          const newEntry: TeleFile = {
            id: existing?.id ?? uploadFileId,
            name: upload.fileName,
            size: upload.localFile.size,
            mime: getMimeFromExtension(upload.fileName),
            folderPath: upload.folderPath,
            messageId: message.id,
            channelId,
            uploadedAt: now,
            starred: existing?.starred ?? false,
            trashed: false,
            ...(hash ? { hash } : {}),
            ...(segments ? { segments } : {}),
            ...(enc ? { enc } : {}),
          };

          const mergedFiles = existing
            ? currentFiles.map((f) => (f.id === existing.id ? newEntry : f))
            : [...currentFiles, newEntry];
          const { healedFiles } = reconstructMissingFolders(mergedFiles, channelId);
          useFileStore.getState().setFiles(healedFiles);

          manifest[upload.relPath] = {
            relPath: upload.relPath,
            size: upload.localFile.size,
            mtimeMs: upload.localFile.mtimeMs,
            hash,
            remoteId: newEntry.id,
            remoteMessageId: newEntry.messageId,
            syncedAt: now,
          };
          manifestDirty = true;
          dirtyIndex = true;
          uploaded += 1;
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          logger.warn(`[sync-folder] Upload failed for ${upload.relPath}: ${msg}`);
          firstError ??= `Upload failed (${upload.fileName}): ${msg}`;
        }
      }
      if (manifestDirty) {
        saveSyncManifest(channelId, canonicalRoot, manifest);
        manifestDirty = false;
      }

      if (dirtyIndex && isReadyToSync() && (await resolveChannelId()) === channelId) {
        await enqueueSave(channelId, useFileStore.getState().files);
      }
    }

    // 3. Download new/modified remote files (and conflict copies) atomically via *.teledrive-tmp.
    if (plan.downloads.length > 0) {
      const encState = useEncryptionStore.getState();
      let manifestDirty = false;
      for (const download of plan.downloads) {
        if (!loadSyncFolderConfig().enabled || !isReadyToSync()) break;
        const { folderPath, fileName } = splitRelativePath(download.targetRelPath);
        store.setState({ currentFile: fileName });

        const tempRel = `${download.targetRelPath}.teledrive-tmp`;
        const tempAbs = joinOsPath(canonicalRoot, tempRel);
        if (
          !normalizeRelativeSyncPath(canonicalRoot, tempAbs) ||
          !normalizeRelativeSyncPath(canonicalRoot, joinOsPath(canonicalRoot, download.targetRelPath))
        ) {
          logger.warn("[SyncFolder] Skipping unsafe remote sync path:", download.targetRelPath);
          continue;
        }
        try {
          if (folderPath !== "/") {
            await ensureSyncSubdir(canonicalRoot, folderPath.slice(1));
          }
          await removeSyncTempFile(canonicalRoot, tempRel).catch(() => {});

          const encSalt = download.remoteFile.enc?.s;
          const resolvedKey = encSalt
            ? encState.keysBySalt?.[encSalt] ??
              (encState.config?.saltB64 === encSalt ? encState.masterKey : undefined) ??
              undefined
            : encState.masterKey || undefined;
          await streamFileToLocalPath(
            channelId,
            download.remoteFile.messageId,
            tempAbs,
            undefined,
            undefined,
            download.remoteFile.size,
            {
              segments: download.remoteFile.segments,
              enc: download.remoteFile.enc,
              encryptionKey: resolvedKey,
            }
          );

          // Register echo suppression BEFORE atomic rename so the watcher ignores our write.
          echoRegistry.markWritten(download.targetRelPath, download.remoteFile.size);
          await commitSyncTempFile(canonicalRoot, tempRel, download.targetRelPath);

          if (download.reason === "conflict-remote-copy") {
            const prior = manifest[download.relPath];
            if (prior) {
              manifest[download.relPath] = {
                ...prior,
                conflictDownloadedMsgId: download.remoteFile.messageId,
              };
              manifestDirty = true;
            }
          } else {
            const now = Date.now();
            manifest[download.relPath] = {
              relPath: download.relPath,
              size: download.remoteFile.size,
              mtimeMs: now,
              hash: download.remoteFile.hash,
              remoteId: download.remoteFile.id,
              remoteMessageId: download.remoteFile.messageId,
              syncedAt: now,
            };
            manifestDirty = true;
          }
          downloaded += 1;
        } catch (err) {
          await removeSyncTempFile(canonicalRoot, tempRel).catch(() => {});
          const msg = err instanceof Error ? err.message : String(err);
          logger.warn(`[sync-folder] Download failed for ${download.targetRelPath}: ${msg}`);
          firstError ??= `Download failed (${fileName}): ${msg}`;
        }
      }
      if (manifestDirty) {
        saveSyncManifest(channelId, canonicalRoot, manifest);
        manifestDirty = false;
      }
    }

    // 4. Opt-in recoverable deletions (TeleDrive Trash / `.teledrive-trash/<date>`).
    if (
      plan.trashRemote.length > 0 &&
      loadSyncFolderConfig().enabled &&
      loadSyncFolderConfig().syncDeletes &&
      isReadyToSync() &&
      (await resolveChannelId()) === channelId
    ) {
      const idsToTrash = new Set(plan.trashRemote.map((t) => t.remoteFile.id));
      const updatedFiles = useFileStore.getState().files.map((f) =>
        idsToTrash.has(f.id) ? { ...f, trashed: true } : f
      );
      useFileStore.getState().setFiles(updatedFiles);
      await enqueueSave(channelId, updatedFiles);
      for (const item of plan.trashRemote) {
        delete manifest[item.relPath];
        trashed += 1;
      }
      saveSyncManifest(channelId, canonicalRoot, manifest);
    }

    if (plan.trashLocal.length > 0 && loadSyncFolderConfig().syncDeletes) {
      const nowDate = new Date();
      const bucket = `${nowDate.getUTCFullYear()}-${String(nowDate.getUTCMonth() + 1).padStart(2, "0")}-${String(nowDate.getUTCDate()).padStart(2, "0")}`;
      for (const item of plan.trashLocal) {
        try {
          echoRegistry.markWritten(item.relPath, item.localFile.size);
          await trashSyncFile(canonicalRoot, item.relPath, bucket);
          delete manifest[item.relPath];
          trashed += 1;
        } catch (err) {
          const msg = err instanceof Error ? err.message : String(err);
          logger.warn(`[sync-folder] Could not move ${item.relPath} to local trash: ${msg}`);
          firstError ??= `Trash failed (${item.relPath}): ${msg}`;
        }
      }
      saveSyncManifest(channelId, canonicalRoot, manifest);
    }

    const freshStore = useSyncFolderStore.getState();
    freshStore.setState({
      lastSyncAt: Date.now(),
      lastError: firstError,
      uploadedCount: freshStore.uploadedCount + uploaded,
      downloadedCount: freshStore.downloadedCount + downloaded,
      trashedCount: freshStore.trashedCount + trashed,
      conflictCount: conflicts,
      skippedDeletes,
    });
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    logger.warn("[sync-folder] Sync pass failed:", msg);
    store.setState({ lastError: msg });
  } finally {
    store.setState({ syncing: false, currentFile: null });
  }
}

/**
 * Triggers a serialized sync pass. Concurrent calls coalesce into one follow-up
 * pass so bursty OS watcher events never run overlapping uploads/downloads.
 */
export function requestSyncFolderPass(): Promise<void> {
  if (!isSyncFolderSupported()) return Promise.resolve();
  if (activeRun) {
    rescanRequested = true;
    return activeRun;
  }
  activeRun = (async () => {
    try {
      do {
        rescanRequested = false;
        await executeSyncPass();
      } while (rescanRequested);
    } finally {
      activeRun = null;
    }
  })();
  return activeRun;
}
