/**
 * Device backup runner — the orchestrator that does the actual work.
 *
 * Pipeline (driven by `runBackup({triggeredBy})`):
 *   1. Acquire the module-level Promise-chain mutex (Tier 1 — T3.1). Auto-
 *      tick + manual click serialize; the second caller waits.
 *   2. Read the user's source-folder config from the licenseStore.
 *   3. Walk each source folder via the Rust `read_dir_recursive` command.
 *   4. Diff the fresh walk against the local manifest (mtime + size).
 *      If the manifest was corrupt, refuse to upload (Tier 1 — T3.2).
 *   5. Upload changed/new files via the existing `uploadFileToTelegram`,
 *      one at a time. After each successful upload:
 *        a. Persist the manifest (so a crash mid-run doesn't lose progress).
 *        b. Build a TeleFile and write it to the fileStore (Tier 1 — T1.1).
 *        c. enqueueSave the optimistic files array through the shared
 *           IndexQueue (same coalescing/serialization as regular uploads).
 *   6. Post the audit row to the backend at `/api/backup/log` with the
 *      run summary (filesUploaded / filesSkipped / filesFailed / status).
 *
 * Why this isn't a single Tauri command
 * -------------------------------------
 * The work is mostly JS-side because it touches existing pieces:
 * uploadFileToTelegram, fileStore, the index-queue, logEvent. Putting it
 * in Rust would mean re-implementing all of those. Keeping it JS-side is
 * the right level for now.
 *
 * Concurrency / cancellation
 * --------------------------
 * Two layers:
 *   - The Promise-chain mutex (T3.1) serializes concurrent `runBackup`
 *     invocations so they cannot race on file uploads.
 *   - The AbortSignal exposed via `useBackupRunner` lets the user cancel
 *     cleanly between uploads. Aborting mid-upload lets the current
 *     upload finish (can't safely kill a Telegram upload mid-stream)
 *     and then bails.
 */

import { invoke } from "@tauri-apps/api/core";
import { logger } from "@/lib/logger";
import { isHashedUploadResult } from "../telegram/uploadMeta";
import { useFileStore } from "@/stores/fileStore";
import { useLicenseStore } from "@/stores/licenseStore";
import { useAuthStore } from "@/stores/authStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import { getActiveNativeCredentials } from "../telegram/sessionState";
import {
  cancelNativeUpload,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listenNativeUploadProgress,
  listenNativeUploadRetry,
  uploadFileNative,
} from "../telegram/nativeBackend";
import { resolveNativeChannelRef, rpcGetMessages } from "../telegram/rpcClient";
import { buildUploadCaption } from "../storage/channelFileParser";
import { exportEncryptionKeyB64, useEncryptionStore } from "../secure/e2ee";
import { getSecret, VAULT_KEY_CHANNEL_ID, channelIdKey } from "../secure/vault";
import { logEvent } from "../events";
import {
  appendManifestEntry,
  backupPathKey,
  diffAgainstManifest,
  emptyManifest,
  ensureManifest,
  guessMimeFromName,
  isManifestCorrupt,
  KEEP_VERSIONS,
  saveManifest,
  updateEntryStats,
  type BackupManifestV2,
  type ManifestEntryV2,
  type ManifestVersion,
  type BackupRunSummary,
} from "./manifest";
import {
  DEFAULT_BACKUP_RULES,
  matchesBackupFileFilter,
} from "./sourceFolders";
import {
  isDeviceCharging,
  isDeviceOnUnmeteredNetwork,
} from "@/lib/runtime/androidBackground";
import { sanitizeFolderSegment, walkSourceFolders, type WalkResult } from "./walker";
import { detectOS, getDeviceName } from "../secure/deviceInfo";
import { acquireWakeLock, releaseWakeLock } from "@/lib/runtime/wakeLock";
import { logVaultState } from "@/lib/runtime/bridge";
import { isHardError, parseFloodWaitSeconds } from "../telegram/rateLimit";
import { isIndexReady, waitForIndexReady } from "../telegram/indexReadiness";
import { folderIdForPath, reconstructMissingFolders } from "../storage/metadataStore";
import { isChannelQueueRateLimited } from "../storage/indexQueue";
import { flushBackupIndexSave, queueBackupIndexSave } from "./indexSave";
import { deleteMessages } from "./telegramOps";
import { isWebRuntime } from "../runtime/bridge";
import { getPlatform, isMobilePlatform } from "@/lib/platform";
import { hasAndroidBackupStoragePermission } from "./androidStorage";
import type { TeleFile } from "../types";
import { buildUploadCheckpointKey } from "../upload/uploadCheckpoints";
import i18n from "@/i18n";

/**
 * Breather between batches. After every BACKUP_BATCH_SIZE successful
 * uploads, the runner pauses for BACKUP_BREATHER_MS to let Telegram's
 * per-second flood counter reset. Without this, a 218-file backup
 * hits FLOOD_WAIT on the ~17th file (the user has been seeing this
 * exact pattern). The values are tuned for Telegram's published rate
 * window (a few seconds wide). 3 files / 2s gives a comfortable margin
 * for SaveFilePart + SaveBigFilePart + sendFile RPC triplets.
 */
const BACKUP_BATCH_SIZE = 3;
/**
 * A FLOOD_WAIT that outlasts the uploader's own retries pauses the whole run
 * until Telegram's deadline, then retries the same file. Moving on would only
 * hit the same limit on every remaining file. After this many pauses in a row
 * without a successful upload, the run stops.
 */
const MAX_FLOOD_PAUSES = 3;
const BACKUP_BREATHER_MS = 2_000;

/**
 * Hard cap on the channel-side folderPath string. Telegram documents
 * cap the caption at 1024 chars; the `teledrive_file:${JSON.stringify(
 * {folder})}:` wrapper adds ~30 chars on top of the path, so we cap
 * the path at 900 to leave headroom. A path this long means the
 * source tree is deeply nested (50+ levels) — almost always a
 * missing exclude (e.g. user picked a folder that includes
 * node_modules or .git). The runner surfaces the cap violation as a
 * per-file error so the rest of the run continues; the user sees the
 * specific file path in the overlay's error and can either add an
 * exclude or shorten the source tree.
 */
const FOLDER_PATH_MAX_LENGTH = 900;

/**
 * Files above this size are never read locally just to compare a hash.
 * A touch on a 2 GiB+ file uploads on mtime/size change instead. Callers
 * can override this with `RunBackupOptions.hashSizeCapBytes`.
 */
export const DEFAULT_HASH_SIZE_CAP_BYTES = 2 * 1024 * 1024 * 1024;

async function hashLocalFile(absPath: string): Promise<string> {
  return invoke<string>("hash_file", { path: absPath });
}

/**
 * Sleep that can be cancelled by an AbortSignal. Used by the
 * per-batch breather so a user-initiated cancel doesn't wait up
 * to BACKUP_BREATHER_MS for the breather to finish.
 */
function interruptibleSleep(ms: number, signal?: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve();
    const onAbort = () => {
      clearTimeout(t);
      resolve();
    };
    const t = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}



/**
 * Lightweight extension → MIME lookup. Imported from `./manifest` (the
 * canonical home — same map backs the cold-start manifest-merge path in
 * bootstrap, so live uploads and reconciled entries always agree).
 */

/**
 * Module-level Promise-chain mutex (Tier 1 — T3.1).
 *
 * Serializes `runBackup` calls so concurrent invocations (e.g. auto-tick
 * firing while the user clicked "Run now") don't double-upload the same
 * files. Same shape as `metadataStore.ts` Mutex; kept inline to avoid a
 * cross-module import. The second caller WAITS in the queue rather than
 * being dropped — better than silently dropping a manual run.
 */
class BackupMutex {
  private promise: Promise<void> = Promise.resolve();

  async acquire(): Promise<() => void> {
    let release: () => void;
    const nextPromise = new Promise<void>((resolve) => {
      release = resolve;
    });
    const currentPromise = this.promise;
    this.promise = currentPromise.then(() => nextPromise);
    await currentPromise;
    return release!;
  }
}

const backupMutex = new BackupMutex();

/** What triggered this run. */
export type BackupTrigger = "manual" | "auto";

/** Result of one backup run. */
export interface BackupRunResult {
  triggeredBy: BackupTrigger;
  /** Folder structure root used (e.g. "/TeleDrive Backups/MacBook Pro"). */
  deviceRoot: string;
  /** Total files considered (walked from disk). */
  totalFound: number;
  /** Files actually uploaded this run. */
  filesUploaded: number;
  /** Files skipped because unchanged since last backup. */
  filesSkipped: number;
  /** Files that failed to upload. */
  filesFailed: number;
  /** Local files deleted from disk after backup (auto-delete option). */
  filesDeleted: number;
  /** Source folders that didn't exist on disk anymore. */
  missingFolders: string[];
  /** Audit-row id, if backend POST succeeded. */
  auditJobId: string | null;
  /** Aggregate status. */
  status: BackupRunSummary["status"];
  /** First error message, if any. */
  error: string | null;
  /** Wall-clock duration in ms. */
  durationMs: number;
  /** Unix-ms timestamp when the run finished. */
  finishedAt: number;
}

/** Options for one run. */
export interface RunBackupOptions {
  triggeredBy: BackupTrigger;
  /** Allow the caller to abort the run (e.g. user clicked Cancel). */
  signal?: AbortSignal;
  /** Notified after each successful file upload. */
  onProgress?: (info: { uploaded: number; total: number; currentFile: string }) => void;
  /** Skip local hashing above this size. Defaults to 2 GiB. */
  hashSizeCapBytes?: number;
  changedPaths?: ReadonlySet<string>;
}

/**
 * Resolve the Telegram channel id from the local vault (the same path
 * uploadManager uses). Mirrors that helper inline to avoid a circular
 * import — both modules are loaded on app boot.
 */
async function resolveChannelId(): Promise<string | null> {
  try {
    const phoneNumber = useAuthStore.getState().phoneNumber;
    if (phoneNumber) {
      return await getSecret(channelIdKey(phoneNumber));
    }
    return await getSecret(VAULT_KEY_CHANNEL_ID);
  } catch {
    return null;
  }
}

/**
 * Compute the per-device folder namespace.
 *   /TeleDrive Backups/<sanitized-device-name>/
 *
 * Sanitization (sanitizeFolderSegment) strips Windows-illegal characters
 * and trims to 64 chars. Falls back to "device" if the result is empty
 * (defensive — should never happen given getDeviceName's behavior).
 */
export function buildDeviceFolder(): string {
  const os = detectOS();
  const name = getDeviceName();
  const segment = sanitizeFolderSegment(`${name} (${os})`);
  return `/TeleDrive Backups/${segment}`;
}

/**
 * Run a backup. Wraps the inner body in a module-level Promise-chain mutex
 * (Tier 1 — T3.1) so concurrent callers serialize. Auto-tick + manual click
 * cannot race; the second caller waits in the queue rather than being dropped.
 *
 * After each successful upload (Tier 1 — T1.1), the runner writes the new
 * TeleFile to the in-memory file store AND routes an `enqueueSave` through
 * the shared IndexQueue — exactly the optimistic-merge pattern
 * uploadManager.ts:216-272 uses for regular uploads. Files appear in the
 * file browser IMMEDIATELY (no cold-start dance), and concurrent index
 * writes (backup + user rename) coalesce via the queue's pending slot.
 *
 * If the manifest was corrupt on the last `loadManifest` (sentinel set),
 * the runner short-circuits with `status: "failed"` instead of doing a
 * full re-upload that the dedup helpers can't reason about.
 */
export async function runBackup(opts: RunBackupOptions): Promise<BackupRunResult> {
  const release = await backupMutex.acquire();
  await acquireWakeLock();
  try {
    return await runBackupInner(opts);
  } finally {
    await releaseWakeLock();
    release();
  }
}

async function runBackupInner(opts: RunBackupOptions): Promise<BackupRunResult> {
  const startedAt = Date.now();
  const folders = useLicenseStore.getState().backupFolders ?? { paths: [], excludes: [] };
  const rules = useLicenseStore.getState().backupRules ?? DEFAULT_BACKUP_RULES;

  const baseResult: BackupRunResult = {
    triggeredBy: opts.triggeredBy,
    deviceRoot: buildDeviceFolder(),
    totalFound: 0,
    filesUploaded: 0,
    filesSkipped: 0,
    filesFailed: 0,
    filesDeleted: 0,
    missingFolders: [],
    auditJobId: null,
    status: "failed",
    error: null,
    durationMs: 0,
    finishedAt: 0,
  };

  if (opts.triggeredBy !== "manual") {
    if (rules.wifiOnly && !isDeviceOnUnmeteredNetwork()) {
      return {
        ...baseResult,
        status: "cancelled",
        error: "Skipped automatic backup: waiting for Wi-Fi / unmetered network.",
        durationMs: Date.now() - startedAt,
        finishedAt: Date.now(),
      };
    }
    if (rules.chargingOnly && !(await isDeviceCharging())) {
      return {
        ...baseResult,
        status: "cancelled",
        error: "Skipped automatic backup: waiting for device to charge.",
        durationMs: Date.now() - startedAt,
        finishedAt: Date.now(),
      };
    }
  }

  if (!folders.paths || folders.paths.length === 0) {
    return {
      ...baseResult,
      error: i18n.t("messages:backup.errors.noFolders"),
      status: "failed",
      durationMs: Date.now() - startedAt,
      finishedAt: Date.now(),
    };
  }

  if (getPlatform() === "android" && !hasAndroidBackupStoragePermission()) {
    return {
      ...baseResult,
      missingFolders: [...folders.paths],
      error: i18n.t("messages:backup.errors.androidStoragePermission"),
      status: "failed",
      durationMs: Date.now() - startedAt,
      finishedAt: Date.now(),
    };
  }

  const rootDisplayBasename = buildRootDisplayNames(folders.paths);
  const channelId = await resolveChannelId();
  if (!channelId) {
    return {
      ...baseResult,
      error: i18n.t("messages:backup.errors.channelNotReady"),
      status: "failed",
      durationMs: Date.now() - startedAt,
      finishedAt: Date.now(),
    };
  }

  const usingPureRustSession = getMtprotoBackendMode() === "rust";
  if (!usingPureRustSession) {
    try {
      const { getClient } = await import("../telegram/client");
      const client = getClient();
      if (!client.connected) {
        let timeout: ReturnType<typeof setTimeout> | undefined;
        try {
          await Promise.race([
            client.connect(),
            new Promise<never>((_, reject) => {
              timeout = setTimeout(() => reject(new Error("Telegram connection timed out")), 15_000);
            }),
          ]);
        } finally {
          clearTimeout(timeout);
        }
      }
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      return {
        ...baseResult,
        error: i18n.t("messages:backup.errors.clientUnreachable", { message: msg }),
        status: "failed",
        durationMs: Date.now() - startedAt,
        finishedAt: Date.now(),
      };
    }
  }

  useBackupProgressStore.getState().setWalking();
  const walk = await walkSourceFolders(folders, { signal: opts.signal });
  void logVaultState(`BACKUP_WALK_DONE files=${walk.files.length} complete=${walk.complete}`);
  if (opts.signal?.aborted || walk.cancelled) {
    return {
      ...baseResult,
      totalFound: walk.files.length,
      status: "cancelled",
      error: i18n.t("messages:backup.errors.cancelled"),
      durationMs: Date.now() - startedAt,
      finishedAt: Date.now(),
    };
  }

  useBackupProgressStore.getState().setPhase("comparing");
  const missingFolders = [
    ...new Set(
      walk.roots
        .filter(
          (r) =>
            r.status === "missing" ||
            r.status === "unreadable" ||
            r.status === "truncated",
        )
        .map((r) => r.path),
    ),
  ];
  const walkHealthy =
    walk.complete &&
    !walk.roots.some(
      (r) =>
        r.status === "missing" ||
        r.status === "unreadable" ||
        r.status === "truncated",
    );

  const verifyMessageIds = async (ids: number[]): Promise<Set<number>> => {
    const messages = await rpcGetMessages(channelId, ids);
    const live = new Set<number>();
    for (const message of messages ?? []) {
      const id = Number(message?.id);
      if (Number.isFinite(id) && id > 0) live.add(id);
    }
    return live;
  };

  let manifest: BackupManifestV2 = await ensureManifest(channelId, verifyMessageIds);
  if (isManifestCorrupt(channelId)) {
    return {
      ...baseResult,
      totalFound: walk.files.length,
      missingFolders,
      error: i18n.t("messages:backup.errors.manifestCorrupt"),
      status: "failed",
      durationMs: Date.now() - startedAt,
      finishedAt: Date.now(),
    };
  }
  if (!manifest.deviceName) {
    manifest = {
      ...manifest,
      deviceName: getDeviceName(),
      deviceOs: detectOS(),
    };
  }
  // Keep uploading under the folder this manifest already uses, so renaming
  // the computer does not split the backup into two device folders.
  const deviceRoot = resolveDeviceRoot(manifest);
  if (manifest.deviceRoot !== deviceRoot) manifest = { ...manifest, deviceRoot };

  const hashSizeCap = opts.hashSizeCapBytes ?? DEFAULT_HASH_SIZE_CAP_BYTES;
  const diff = diffAgainstManifest(manifest, walk.files, opts.changedPaths);
  const moveCandidates = new Map<string, typeof diff.missing>();
  if (walkHealthy) {
    for (const item of diff.missing) {
      if (!item.entry.hash || !pickSourceRoot(item.absPath, folders.paths)) continue;
      const key = moveCandidateKey(item.absPath, item.entry.size);
      const matches = moveCandidates.get(key) ?? [];
      matches.push(item);
      moveCandidates.set(key, matches);
    }
  }
  const moves: { from: string; to: string; entry: ManifestEntryV2; file: TeleFile }[] = [];
  const movedPaths = new Set<string>();
  const isUnderDeviceRoot = (folderPath: string | undefined): boolean =>
    Boolean(
      folderPath &&
        (folderPath === deviceRoot || folderPath.startsWith(`${deviceRoot}/`))
    );
  const remoteByMessage = new Map(
    useFileStore.getState().files
      .filter(
        (file) =>
          file.channelId === channelId &&
          !file.trashed &&
          !file.archived &&
          isUnderDeviceRoot(file.folderPath)
      )
      .map((file) => [file.messageId, file]),
  );
  let filesUploaded = 0;
  let filesSkipped = diff.unchanged.length;
  let filesFailed = 0;
  let firstError: string | null =
    !walkHealthy && walk.files.length === 0 ? describeWalkFailure(walk) : null;
  let indexPaused = false;
  let floodPauses = 0;

  const indexReady = await waitForIndexReady(8000);
  if (!indexReady) {
    indexPaused = true;
    firstError ??= i18n.t("messages:indexLoad.changesPaused");
  }

  // Publish verified moves and new directories before starting transfers.
  // A large new file must not hold up a catalog-only operation.
  const movedDestinations = new Set<string>();
  if (indexReady && moveCandidates.size) {
    const possibleMoves = diff.toUpload.filter((file) =>
      matchesBackupFileFilter(file.relPath, rules.fileFilter) &&
      !manifest.entries[file.absPath] && file.size <= hashSizeCap &&
      moveCandidates.has(moveCandidateKey(file.absPath, file.size)));
    for (const [i, file] of possibleMoves.entries()) {
      if (opts.signal?.aborted || !isIndexReady()) break;
      const candidates = moveCandidates.get(moveCandidateKey(file.absPath, file.size))!;
      const available = candidates.filter(({ absPath, entry }) =>
        !movedPaths.has(absPath) && remoteByMessage.has(entry.messageId));
      if (!available.length) continue;
      useBackupProgressStore.getState().setPhase("comparing", i, possibleMoves.length);
      try {
        const hash = await hashLocalFile(file.absPath);
        const matches = available.filter(({ entry }) => entry.hash === hash);
        const match = bestMoveMatch(file.absPath, matches);
        if (!match) continue;
        const target = computeUploadTarget(file, folders.paths, rootDisplayBasename, deviceRoot);
        const remote = remoteByMessage.get(match.entry.messageId)!;
        movedPaths.add(match.absPath);
        movedDestinations.add(file.absPath);
        moves.push({
          from: match.absPath,
          to: file.absPath,
          entry: { ...updateEntryStats(match.entry, file), folderPath: target.folderPath },
          file: { ...remote, name: target.fileName, folderPath: target.folderPath },
        });
        filesSkipped++;
      } catch (err) {
        logger.warn("[backup.runner] Could not verify a moved file:", err);
      }
    }
  }

  let catalogChanged = false;
  if (walkHealthy && !opts.signal?.aborted && isIndexReady() && walk.directories?.length) {
    const stored = useFileStore.getState().files;
    // Drop provisional nested folders left by older scans. The catalog
    // rebuilds folders that contain backed-up files from those file paths.
    const existing = stored.filter((file) => {
      if (file.channelId !== channelId || file.mime !== "inode/directory" || file.messageId !== 0) return true;
      const path = `${file.folderPath}/${file.name}`;
      return !path.startsWith(deviceRoot + "/") ||
        path.slice(deviceRoot.length + 1).split("/").length <= 2 ||
        file.id !== folderIdForPath(path);
    });
    const folderPaths = new Set(existing.filter((file) => file.channelId === channelId &&
      !file.trashed && (file.mime === "inode/directory" || file.mime === "application/x-directory"))
      .map((file) => `${file.folderPath}/${file.name}`));
    const added: TeleFile[] = [];
    for (const dir of walk.directories) {
      try {
        // Publish the root's immediate children promptly. Deeper paths are
        // reconstructed from their moved or uploaded files. Eagerly writing
        // the entire disk tree can flood Telegram before any file is sent.
        const source = pickSourceRoot(dir.absPath, folders.paths);
        if (!source || stripPrefix(dir.absPath, source).replace(/^\/+/g, "").includes("/")) {
          continue;
        }
        const target = computeUploadTarget(
          { ...dir, size: 0, mtimeMs: 0 }, folders.paths, rootDisplayBasename, deviceRoot,
        );
        const path = `${target.folderPath}/${target.fileName}`;
        if (folderPaths.has(path)) continue;
        folderPaths.add(path);
        added.push({
          id: folderIdForPath(path), name: target.fileName, size: 0, mime: "inode/directory",
          folderPath: target.folderPath, channelId, messageId: 0, uploadedAt: Date.now(),
        });
      } catch (error) {
        logger.warn("[backup.runner] Could not represent a local folder:", error);
      }
    }
    if (added.length || existing.length !== stored.length) {
      const { healedFiles } = reconstructMissingFolders([...existing, ...added], channelId);
      const previousIds = new Set(stored.map((file) => file.id));
      if (healedFiles.length !== stored.length || healedFiles.some((file) => !previousIds.has(file.id))) {
        useFileStore.getState().setFiles(healedFiles);
        queueBackupIndexSave(channelId, healedFiles);
        catalogChanged = true;
      }
    }
  }
  if (moves.length && !opts.signal?.aborted && !isIndexReady()) {
    filesSkipped -= moves.length;
    indexPaused = true;
    firstError ??= i18n.t("messages:indexLoad.changesPaused");
  } else if (moves.length && !opts.signal?.aborted) {
    const existing = useFileStore.getState().files;
    const replacements = new Map(moves.map(({ file }) => [file.id, file]));
    const formerAncestors = new Set<string>();
    for (const { from } of moves) {
      let path = manifest.entries[from].folderPath;
      while (path.startsWith(deviceRoot + "/")) {
        formerAncestors.add(path);
        path = path.slice(0, path.lastIndexOf("/"));
      }
    }
    const updated = existing.map((file) => replacements.get(file.id) ?? file);
    const pruned = updated.filter((file) => {
      const path = `${file.folderPath}/${file.name}`;
      return file.channelId !== channelId || !formerAncestors.has(path) ||
        file.mime !== "inode/directory" || file.messageId !== 0 ||
        file.id !== folderIdForPath(path);
    });
    const { healedFiles } = reconstructMissingFolders(pruned, channelId);
    useFileStore.getState().setFiles(healedFiles);
    queueBackupIndexSave(channelId, healedFiles);
    catalogChanged = true;
  }
  if (catalogChanged) {
    useBackupProgressStore.getState().setPhase("saving");
    const saved = await flushBackupIndexSave(channelId);
    if (saved.ok) {
      for (const move of moves) {
        delete manifest.entries[move.from];
        manifest.entries[move.to] = move.entry;
      }
      if (moves.length) {
        manifest.generation = await saveManifest(channelId, manifest);
      }
    } else {
      indexPaused = true;
      filesSkipped -= moves.length;
      filesFailed += moves.length;
      firstError ??= saved.error ?? i18n.t("messages:indexLoad.changesPaused");
    }
  }

  const uploadFiles = diff.toUpload.filter(
    (file) =>
      !movedDestinations.has(file.absPath) &&
      matchesBackupFileFilter(file.relPath, rules.fileFilter),
  );
  // Pre-index non-trashed channel files by byte size once so adoptExistingUpload
  // runs in O(1) lookup instead of scanning the full catalog on every new file.
  const filesBySize = new Map<number, TeleFile[]>();
  for (const existing of useFileStore.getState().files) {
    if (
      existing.channelId !== channelId ||
      existing.trashed ||
      typeof existing.messageId !== "number" ||
      existing.messageId <= 0
    ) {
      continue;
    }
    const bucket = filesBySize.get(existing.size);
    if (bucket) bucket.push(existing);
    else filesBySize.set(existing.size, [existing]);
  }

  const totalToUpload = uploadFiles.length;
  for (let i = 0; indexReady && !indexPaused && i < totalToUpload; i++) {
    if (opts.signal?.aborted) {
      firstError ??= i18n.t("messages:backup.errors.cancelled");
      break;
    }
    if (!isIndexReady()) {
      indexPaused = true;
      firstError ??= i18n.t("messages:indexLoad.changesPaused");
      break;
    }

    const file = uploadFiles[i];
    useBackupProgressStore.getState().setPhase("comparing", i, totalToUpload);
    let target: { fileName: string; folderPath: string };
    try {
      target = computeUploadTarget(
        file,
        folders.paths,
        rootDisplayBasename,
        deviceRoot,
      );
    } catch (err) {
      filesFailed++;
      firstError ??= err instanceof Error ? err.message : String(err);
      continue;
    }

    const prior = manifest.entries[file.absPath];

    if (prior?.hash && file.size <= hashSizeCap) {
      try {
        const localHash = await hashLocalFile(file.absPath);
        if (localHash === prior.hash) {
          const touched = updateEntryStats(prior, {
            mtimeMs: file.mtimeMs,
            size: file.size,
          });
          await appendManifestEntry(
            channelId,
            manifest.generation,
            file.absPath,
            touched,
          );
          // Mutate local manifest map in place (safe under backupMutex) to avoid O(N^2) object spreads.
          manifest.entries[file.absPath] = touched;
          filesSkipped++;
          continue;
        }
      } catch (err) {
        logger.warn(
          `[backup.runner] hash comparison failed for ${target.fileName}; uploading:`,
          err,
        );
      }
    }

    const encState = useEncryptionStore.getState();
    const shouldEncrypt = Boolean(
      encState.configured &&
        encState.encryptNewUploads &&
        (encState.config?.mode ?? "passphrase") === "passphrase"
    );
    if (shouldEncrypt && !encState.masterKey) {
      filesFailed++;
      firstError ??= "Encryption vault is locked — unlock TeleDrive before running backup.";
      continue;
    }

    if (!prior && !shouldEncrypt) {
      const adopted = await adoptExistingUpload(
        channelId,
        target.folderPath,
        target.fileName,
        file,
        hashSizeCap,
        filesBySize,
      );
      if (adopted) {
        try {
          await appendManifestEntry(
            channelId,
            manifest.generation,
            file.absPath,
            adopted,
          );
          manifest.entries[file.absPath] = adopted;
          filesSkipped++;
          continue;
        } catch (err) {
          filesFailed++;
          firstError ??= err instanceof Error ? err.message : String(err);
          continue;
        }
      }
    }

    if (file.size === 0) {
      // Empty files cannot be transferred over Telegram MTProto document uploads.
      // Skip safely to avoid infinite retry loops.
      filesSkipped++;
      continue;
    }

    const hashUpload = file.size <= hashSizeCap;
    try {
      opts.onProgress?.({
        uploaded: i,
        total: totalToUpload,
        currentFile: target.fileName,
      });
      let upload: unknown;
      if (getMtprotoBackendMode() === "rust") {
        if (!(await isNativeMtprotoAvailable())) {
          throw new Error(
            "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
          );
        }
        const creds = getActiveNativeCredentials();
        if (!creds) {
          throw new Error("Native Rust session credentials are unavailable for backup upload.");
        }
        const nativeChannel = await resolveNativeChannelRef(creds, channelId);
        const transferId = `backup:${file.absPath}:${file.mtimeMs}`;
        const unlisten = await listenNativeUploadProgress((p) => {
          if (p.transferId !== transferId) return;
          useBackupProgressStore.getState().setTransfer(p.bytesSent, p.totalBytes);
        });
        const unlistenRetry = await listenNativeUploadRetry((ev) => {
          if (ev.transferId !== transferId) return;
          useBackupProgressStore.getState().setRetry({
            attempt: ev.attempt,
            maxAttempts: ev.maxAttempts,
            waitMs: ev.waitMs,
            floodSeconds: ev.floodSeconds ?? null,
          });
        });
        const onAbort = () => {
          void cancelNativeUpload(transferId).catch(() => {});
        };
        opts.signal?.addEventListener("abort", onAbort, { once: true });
        if (opts.signal?.aborted) {
          opts.signal.removeEventListener("abort", onAbort);
          unlisten();
          unlistenRetry();
          throw new DOMException("Backup aborted", "AbortError");
        }
        try {
          const e2eeSaltB64 = shouldEncrypt ? (encState.config?.saltB64 ?? null) : null;
          if (shouldEncrypt && (!encState.masterKey || !e2eeSaltB64)) {
            throw new Error(
              "Encryption key or master salt is unavailable; refusing to upload unverified ciphertext."
            );
          }
          const e2eeKeyB64 =
            shouldEncrypt && encState.masterKey
              ? await exportEncryptionKeyB64(encState.masterKey)
              : undefined;
          const anonymizedName = shouldEncrypt
            ? `backup_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}.tde`
            : target.fileName;
          const nativeRes = await uploadFileNative(creds, {
            transferId,
            channel: nativeChannel,
            folderPath: target.folderPath,
            filePath: file.absPath,
            fileName: anonymizedName,
            mimeType: shouldEncrypt
              ? "application/octet-stream"
              : guessMimeFromName(target.fileName),
            caption: shouldEncrypt
              ? ""
              : buildUploadCaption({
                  folderPath: target.folderPath,
                  fileName: target.fileName,
                  seg: 0,
                  totalSegs: 1,
                }),
            isPremium: Boolean(useAuthStore.getState().isPremium),
            ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
            sourceKey: transferId,
            checkpointKey: buildUploadCheckpointKey({
              channelId,
              folderPath: target.folderPath,
              name: target.fileName,
              size: file.size,
              sourceKey: `backup:${file.absPath}:${file.mtimeMs}`,
            }),
          });
          const orderedSegs = [...nativeRes.segments].sort((a, b) => a.index - b.index);
          const firstSeg = orderedSegs[0];
          if (nativeRes.encrypted && !e2eeSaltB64) {
            throw new Error("Encrypted upload completed without a master salt.");
          }
          upload = {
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
            ...(nativeRes.encrypted && e2eeSaltB64
              ? {
                  enc: {
                    v: 1 as const,
                    s: e2eeSaltB64,
                    plainSize: nativeRes.plainSize,
                  },
                }
              : {}),
          };
        } finally {
          opts.signal?.removeEventListener("abort", onAbort);
          unlisten();
          unlistenRetry();
        }
      }
      if (!upload) {
        const { uploadFileToTelegram } = await import("../telegram/uploader");
        upload = await uploadFileToTelegram(
          channelId,
          target.fileName,
          file.size,
          file.absPath,
          target.folderPath,
          (sent, total) => useBackupProgressStore.getState().setTransfer(sent, total),
          (e) => {
            useBackupProgressStore.getState().setRetry({
              attempt: e.attempt,
              maxAttempts: e.maxAttempts,
              waitMs: e.waitMs,
              floodSeconds: e.floodSeconds,
            });
          },
          hashUpload,
          undefined,
          {
            signal: opts.signal,
            encryptionKey: shouldEncrypt ? encState.masterKey : null,
            encryptionSaltB64: shouldEncrypt ? (encState.config?.saltB64 ?? null) : null,
            anonymizedFileName: shouldEncrypt
              ? `backup_${Date.now().toString(36)}_${Math.random().toString(36).slice(2, 8)}.tde`
              : undefined,
            checkpointKey: buildUploadCheckpointKey({
              channelId,
              folderPath: target.folderPath,
              name: target.fileName,
              size: file.size,
              sourceKey: `backup:${file.absPath}:${file.mtimeMs}`,
            }),
          },
        );
      }
      const wrapped = isHashedUploadResult(upload) ? upload : null;
      const message = wrapped ? wrapped.message : upload;
      const contentHash = wrapped?.hash ?? null;
      const segments = wrapped?.segments;
      const uploadedEnc = wrapped?.enc;
      const messageId = Number((message as { id?: unknown })?.id);
      if (!Number.isFinite(messageId) || messageId <= 0) {
        throw new Error(
          `upload returned no usable message id: ${JSON.stringify(message).slice(0, 120)}`,
        );
      }

      const { versions, previousMessageIds } = retireVersions(prior, messageId);
      const entry: ManifestEntryV2 = {
        mtimeMs: file.mtimeMs,
        size: file.size,
        messageId,
        folderPath: target.folderPath,
        uploadedAt: new Date().toISOString(),
        ...(contentHash ? { hash: contentHash } : {}),
        ...(segments ? { segments } : {}),
        ...(uploadedEnc ? { enc: uploadedEnc } : {}),
        ...(previousMessageIds.length > 0 ? { previousMessageIds } : {}),
        ...(versions.length > 0 ? { versions } : {}),
      };
      await appendManifestEntry(
        channelId,
        manifest.generation,
        file.absPath,
        entry,
      );
      manifest.lastAttemptAt = Date.now();
      manifest.entries[file.absPath] = entry;

      const newTeleFile: TeleFile = {
        id: `backup_${messageId}`,
        name: target.fileName,
        size: file.size,
        mime: guessMimeFromName(target.fileName),
        folderPath: target.folderPath,
        messageId,
        channelId,
        uploadedAt: Date.now(),
        ...(contentHash ? { hash: contentHash } : {}),
        ...(segments ? { segments } : {}),
        ...(uploadedEnc ? { enc: uploadedEnc } : {}),
        starred: false,
        trashed: false,
      };
      const replacedIds = new Set([
        ...previousMessageIds,
        ...versions.map((v) => v.messageId),
      ]);
      const existingFiles = useFileStore.getState().files;
      const kept = existingFiles.filter(
        (f) =>
          !(replacedIds.has(Number(f.messageId)) && isUnderDeviceRoot(f.folderPath)) &&
          f.id !== newTeleFile.id &&
          !(f.messageId === messageId && f.channelId === channelId),
      );
      const { healedFiles } = reconstructMissingFolders(
        [...kept, newTeleFile],
        channelId,
      );
      useFileStore.getState().setFiles(healedFiles);
      queueBackupIndexSave(channelId, healedFiles);
      const uploadedBucket = filesBySize.get(newTeleFile.size);
      if (uploadedBucket) uploadedBucket.push(newTeleFile);
      else filesBySize.set(newTeleFile.size, [newTeleFile]);

      filesUploaded++;
      floodPauses = 0;
      opts.onProgress?.({
        uploaded: i + 1,
        total: totalToUpload,
        currentFile: target.fileName,
      });

      const queueRateLimited = Boolean(isChannelQueueRateLimited?.(channelId));
      // Do NOT call flushBackupIndexSave() every 5 files mid-run: on multi-chunk
      // libraries (20+ index chunks), synchronous structural commits trigger
      // Telegram FLOOD_WAIT (200-300s) on messages.SendMessage and stall the loop.
      // Every uploaded file is already persisted locally via appendManifestEntry,
      // and queueBackupIndexSave() handles coalesced periodic checkpoints while
      // the final flushBackupIndexSave() commits once at the end of the run.
      if (queueRateLimited && i < totalToUpload - 1) {
        // Telegram rate limit active on the index queue; give it a breather to cool down
        await interruptibleSleep(Math.min(BACKUP_BREATHER_MS * 2, 5_000), opts.signal);
      } else if (
        filesUploaded > 0 &&
        filesUploaded % BACKUP_BATCH_SIZE === 0 &&
        i < totalToUpload - 1
      ) {
        await interruptibleSleep(BACKUP_BREATHER_MS, opts.signal);
      }
    } catch (err) {
      const floodSeconds = parseFloodWaitSeconds(err);
      if (floodSeconds !== null && !opts.signal?.aborted && floodPauses < MAX_FLOOD_PAUSES) {
        floodPauses++;
        const until = Date.now() + (floodSeconds + 2) * 1000;
        logger.warn(
          `[backup.runner] Telegram asked to wait ${floodSeconds}s; pausing the backup until ${new Date(until).toISOString()}`,
        );
        useBackupProgressStore.getState().setWaitingUntil(until);
        await interruptibleSleep(until - Date.now(), opts.signal);
        useBackupProgressStore.getState().setWaitingUntil(null);
        if (!opts.signal?.aborted) {
          i--; // retry the same file
          continue;
        }
      }
      if (opts.signal?.aborted || (err instanceof Error && err.name === "AbortError")) {
        break;
      }
      filesFailed++;
      const msg = err instanceof Error ? err.message : String(err);
      firstError ??= msg;
      logger.warn(
        `[backup.runner] failed to upload ${target.fileName}:`,
        msg,
      );
      opts.onProgress?.({
        uploaded: i + 1,
        total: totalToUpload,
        currentFile: target.fileName,
      });
      if (isHardError(err)) {
        filesFailed += totalToUpload - i - 1;
        firstError ??= i18n.t("messages:backup.errors.sessionExpired");
        break;
      }
      if (floodSeconds !== null && !opts.signal?.aborted) {
        filesFailed += totalToUpload - i - 1;
        firstError = i18n.t("messages:backup.errors.rateLimited", {
          minutes: Math.max(1, Math.ceil(floodSeconds / 60)),
        });
        break;
      }
    }
  }

  const cancelled = Boolean(opts.signal?.aborted);
  if (!cancelled) useBackupProgressStore.getState().setPhase("saving");
  let status: BackupRunResult["status"];
  if (cancelled) status = "cancelled";
  else if (filesUploaded > 0 && filesFailed > 0) status = "partial";
  else if (filesFailed > 0 || indexPaused) status = "failed";
  else if (!walkHealthy) status = walk.files.length === 0 ? "failed" : "partial";
  else status = "success";

  if (walkHealthy && !cancelled) {
    const seen = new Set(walk.files.map((f) => f.absPath));
    for (const [absPath, entry] of Object.entries(manifest.entries)) {
      const missing = !seen.has(absPath);
      if (entry.sourceMissing !== missing) {
        manifest.entries[absPath] = { ...entry, sourceMissing: missing };
      }
    }
  }

  const finishedAt = Date.now();
  const flush = await flushBackupIndexSave(channelId);
  if (!flush.ok && status !== "cancelled") {
    status = filesUploaded > 0 ? "partial" : "failed";
    firstError ??= flush.error ?? i18n.t("messages:indexLoad.changesPaused");
  }
  const lastSuccessAt =
    flush.ok && !indexPaused && (status === "success" || status === "partial")
      ? finishedAt
      : manifest.lastSuccessAt;
  manifest = {
    ...manifest,
    lastAttemptAt: finishedAt,
    lastSuccessAt,
    lastResult: {
      status,
      uploaded: filesUploaded,
      skipped: filesSkipped,
      failed: filesFailed,
      missingRoots: missingFolders,
    },
  };
  try {
    manifest.generation = await saveManifest(channelId, manifest);
  } catch (err) {
    logger.warn("[backup.runner] manifest save failed:", err);
  }

  if (flush.ok && status !== "cancelled") {
    await sweepGarbage(channelId, manifest);
  }

  // Only once the index (the drive's file list) is safely saved to Telegram.
  let filesDeleted = 0;
  if (
    flush.ok &&
    !cancelled &&
    !indexPaused &&
    useLicenseStore.getState().autoDeleteAfterBackup &&
    !isWebRuntime() &&
    !isMobilePlatform()
  ) {
    filesDeleted = await deleteBackedUpFiles(
      channelId,
      folders.paths,
      walk.files.filter((file) => matchesBackupFileFilter(file.relPath, rules.fileFilter)),
      manifest,
      verifyMessageIds,
    );
  }

  if (lastSuccessAt) {
    useFileStore.getState().setLastBackupAt(lastSuccessAt);
  }

  try {
    logEvent({
      type: status === "failed" ? "backup.failed" : "backup.completed",
      payload: {
        uploaded: filesUploaded,
        skipped: filesSkipped,
        failed: filesFailed,
        cancelled: status === "cancelled",
      },
    });
  } catch {
    // logEvent is fire-and-forget.
  }

  return {
    triggeredBy: opts.triggeredBy,
    deviceRoot,
    totalFound: walk.files.length,
    filesUploaded,
    filesSkipped,
    filesFailed,
    filesDeleted,
    missingFolders,
    auditJobId: null,
    status,
    error: firstError,
    durationMs: Date.now() - startedAt,
    finishedAt: Date.now(),
  };
}

function describeWalkFailure(walk: WalkResult): string | null {
  const firstErr = walk.errors[0];
  const errCode = (firstErr?.code ?? "").toLowerCase();
  if (
    errCode === "permission_denied" ||
    errCode.includes("permission") ||
    errCode.includes("restricted")
  ) {
    return getPlatform() === "android"
      ? i18n.t("messages:backup.errors.androidStoragePermission")
      : i18n.t("messages:backup.errors.permissionDenied", {
          path: firstErr?.path ?? "",
        });
  }
  const badRoot = walk.roots.find(
    (r) =>
      r.status === "missing" ||
      r.status === "unreadable" ||
      r.status === "truncated",
  );
  if (badRoot) {
    return i18n.t("messages:backup.errors.folderUnavailable", {
      path: badRoot.path,
    });
  }
  return null;
}

function moveCandidateKey(path: string, size: number): string {
  const name = backupPathKey(path).split("/").pop();
  return `${size}:${name}`;
}

function bestMoveMatch<T extends { absPath: string }>(path: string, candidates: T[]): T | undefined {
  const segments = backupPathKey(path).split("/").reverse();
  let best: T | undefined;
  let bestScore = 0;
  for (const candidate of candidates) {
    const source = backupPathKey(candidate.absPath).split("/").reverse();
    let score = 0;
    while (score < source.length && source[score] === segments[score]) score++;
    if (score > bestScore) {
      bestScore = score;
      best = candidate;
    } else if (score === bestScore) {
      best = undefined;
    }
  }
  return best;
}

function computeUploadTarget(
  file: { absPath: string; relPath: string; size: number; mtimeMs: number },
  roots: string[],
  displayNames: Map<string, string>,
  deviceRoot: string,
): { fileName: string; folderPath: string } {
  const sourceRoot = pickSourceRoot(file.absPath, roots);
  if (!sourceRoot) {
    throw new Error(
      `walker produced a file outside every configured source folder ` +
        `(${file.relPath}); refusing to flatten it under the device root.`,
    );
  }
  const relUnderSource = stripPrefix(file.absPath, sourceRoot);
  const sourceBasename = displayNames.get(sourceRoot) ?? "";
  const relClean = relUnderSource.replace(/^\/+/, "");
  const relSegments = relClean.split("/").filter(Boolean);
  const fileName =
    relSegments.pop() ?? file.absPath.split(/[\\/]/).pop() ?? file.absPath;
  const channelFolderSegments = [sourceBasename, ...relSegments].filter(Boolean);
  const folderPath =
    channelFolderSegments.length > 0
      ? `${deviceRoot}/${channelFolderSegments.join("/")}`
      : deviceRoot;
  if (folderPath.length > FOLDER_PATH_MAX_LENGTH) {
    throw new Error(
      `folder path exceeds ${FOLDER_PATH_MAX_LENGTH} chars (source tree too deep); ` +
        `add an exclude pattern or shorten the source tree.`,
    );
  }
  return { fileName, folderPath };
}

/**
 * Link a local file to a copy that is already in the channel instead of
 * uploading it again.
 *
 * Tier 1: exact same location (`folderPath` + `name` + `size`), matching content
 * hash when present or `uploadedAt >= mtimeMs`.
 * Tier 2: cross-drive / cross-device duplicate check — any unencrypted file
 * anywhere in the channel (My Drive or another device backup) with matching
 * `size` AND verified `SHA-256` hash. Prevents duplicates when starting a
 * fresh backup or changing folder paths without risking false positives.
 */
export async function adoptExistingUpload(
  channelId: string,
  folderPath: string,
  fileName: string,
  file: { absPath: string; size: number; mtimeMs: number },
  hashSizeCap: number,
  filesBySize?: Map<number, TeleFile[]>,
): Promise<ManifestEntryV2 | null> {
  const allChannelFiles = filesBySize
    ? (filesBySize.get(file.size) ?? []).filter(
        (f) =>
          f.channelId === channelId &&
          !f.trashed &&
          typeof f.messageId === "number" &&
          f.messageId > 0,
      )
    : useFileStore
        .getState()
        .files.filter(
          (f) =>
            f.channelId === channelId &&
            !f.trashed &&
            typeof f.messageId === "number" &&
            f.messageId > 0,
        );

  const exactCandidates = allChannelFiles
    .filter(
      (f) =>
        f.folderPath === folderPath &&
        f.name === fileName &&
        f.size === file.size,
    )
    .sort((a, b) => b.uploadedAt - a.uploadedAt);

  let localHash: string | null = null;
  let hashAttempted = false;
  const ensureLocalHash = async (): Promise<string | null> => {
    if (hashAttempted) return localHash;
    hashAttempted = true;
    if (file.size <= 0 || file.size > hashSizeCap) return null;
    try {
      localHash = await hashLocalFile(file.absPath);
    } catch (err) {
      logger.warn(`[backup.runner] could not hash ${fileName} for re-linking:`, err);
    }
    return localHash;
  };

  if (exactCandidates.length > 0) {
    if (exactCandidates.some((c) => c.hash)) {
      await ensureLocalHash();
    }
    const match = exactCandidates.find((c) =>
      c.hash && localHash ? c.hash === localHash : c.uploadedAt >= file.mtimeMs,
    );
    if (match) {
      return {
        mtimeMs: file.mtimeMs,
        size: file.size,
        messageId: match.messageId,
        folderPath: match.folderPath,
        uploadedAt: new Date(match.uploadedAt).toISOString(),
        ...(match.hash ? { hash: match.hash } : {}),
        ...(match.segments ? { segments: match.segments } : {}),
      };
    }
  }

  // Tier 2: content SHA-256 deduplication strictly within the device's backup
  // folder so Device Backup never adopts/moves/deletes original My Drive files.
  if (file.size <= 0 || file.size > hashSizeCap) return null;
  const crossCandidates = allChannelFiles
    .filter(
      (f) =>
        !f.enc &&
        f.size === file.size &&
        typeof f.hash === "string" &&
        f.hash.length > 0 &&
        (f.folderPath === folderPath ||
          f.folderPath.startsWith("/TeleDrive Backups/")),
    )
    .sort((a, b) => b.uploadedAt - a.uploadedAt);
  if (crossCandidates.length === 0) return null;

  const computedHash = await ensureLocalHash();
  if (!computedHash) return null;

  const hashMatch = crossCandidates.find((c) => c.hash === computedHash);
  if (!hashMatch) return null;
  return {
    mtimeMs: file.mtimeMs,
    size: file.size,
    messageId: hashMatch.messageId,
    folderPath: hashMatch.folderPath,
    uploadedAt: new Date(hashMatch.uploadedAt).toISOString(),
    hash: computedHash,
    ...(hashMatch.segments ? { segments: hashMatch.segments } : {}),
  };
}

/**
 * "Delete from disk after backup": remove local files whose current content
 * is safely in Telegram. A file qualifies only when
 *   - its manifest entry matches its size and modification time (the copy in
 *     Telegram is this exact content, not an older version),
 *   - that copy is in the drive's file list, and
 *   - Telegram confirms the message still exists, checked right now.
 * The native side re-checks each path is inside a backup folder and still
 * unchanged before deleting it. Any verification error deletes nothing.
 */
async function deleteBackedUpFiles(
  channelId: string,
  roots: string[],
  files: { absPath: string; size: number; mtimeMs: number }[],
  manifest: BackupManifestV2,
  verifyMessageIds: (ids: number[]) => Promise<Set<number>>,
): Promise<number> {
  const indexed = new Map(
    useFileStore
      .getState()
      .files.filter((f) => f.channelId === channelId && !f.trashed)
      .map((f) => [Number(f.messageId), f]),
  );
  const candidates = files.filter((f) => {
    const entry = manifest.entries[f.absPath];
    return (
      entry &&
      f.size > 0 &&
      entry.messageId > 0 &&
      entry.size === f.size &&
      entry.mtimeMs === f.mtimeMs &&
      indexed.has(entry.messageId)
    );
  });
  if (candidates.length === 0) return 0;

  const messageIdsFor = (entry: ManifestEntryV2) => [
    entry.messageId,
    ...(entry.segments ?? indexed.get(entry.messageId)?.segments ?? []).map((part) => part.messageId),
  ];
  const live = new Set<number>();
  try {
    const ids = [...new Set(candidates.flatMap((f) => messageIdsFor(manifest.entries[f.absPath])))];
    for (let i = 0; i < ids.length; i += 100) {
      for (const id of await verifyMessageIds(ids.slice(i, i + 100))) live.add(id);
    }
  } catch (err) {
    logger.warn("[backup.runner] could not confirm copies in Telegram; nothing deleted:", err);
    return 0;
  }
  const confirmed = candidates.filter((f) => messageIdsFor(manifest.entries[f.absPath]).every((id) => live.has(id)));
  if (confirmed.length === 0) return 0;

  try {
    const result = await invoke<{
      deleted: string[];
      skipped: { path: string; reason: string }[];
    }>("delete_backed_up_files", {
      roots,
      files: confirmed.map((f) => ({ path: f.absPath, size: f.size, mtimeMs: f.mtimeMs })),
    });
    if (result.skipped.length > 0) {
      logger.warn(
        `[backup.runner] kept ${result.skipped.length} local file(s):`,
        result.skipped.slice(0, 5),
      );
    }
    logger.info(`[backup.runner] deleted ${result.deleted.length} backed-up file(s) from disk`);
    return result.deleted.length;
  } catch (err) {
    logger.warn("[backup.runner] deleting backed-up files failed:", err);
    return 0;
  }
}

/**
 * Turn the previous upload into a kept version. Versions beyond
 * KEEP_VERSIONS move to `previousMessageIds`, which the sweep deletes.
 */
export function retireVersions(
  prior: ManifestEntryV2 | undefined,
  newMessageId: number,
): { versions: ManifestVersion[]; previousMessageIds: number[] } {
  if (!prior) return { versions: [], previousMessageIds: [] };
  const all: ManifestVersion[] = [
    {
      messageId: prior.messageId,
      size: prior.size,
      uploadedAt: prior.uploadedAt,
      ...(prior.hash ? { hash: prior.hash } : {}),
      ...(prior.segments ? { segments: prior.segments } : {}),
      ...(prior.enc ? { enc: prior.enc } : {}),
    },
    ...(prior.versions ?? []),
  ].filter(
    (v, index, list) =>
      v.messageId !== newMessageId &&
      list.findIndex((other) => other.messageId === v.messageId) === index,
  );
  const versions = all.slice(0, KEEP_VERSIONS);
  const kept = new Set(versions.map((v) => v.messageId));
  const previousMessageIds = [
    ...all.slice(KEEP_VERSIONS).flatMap((v) => [v.messageId, ...(v.segments ?? []).map((part) => part.messageId)]),
    ...(prior.previousMessageIds ?? []),
  ].filter(
    (id, index, list) =>
      id !== newMessageId && !kept.has(id) && list.indexOf(id) === index,
  );
  return { versions, previousMessageIds };
}

/**
 * The device folder this manifest uploads into. Older manifests did not
 * record it; their entries already show which folder they used.
 */
export function resolveDeviceRoot(manifest: BackupManifestV2): string {
  if (manifest.deviceRoot) return manifest.deviceRoot;
  for (const entry of Object.values(manifest.entries)) {
    const match = /^(\/TeleDrive Backups\/[^/]+)/.exec(entry.folderPath ?? "");
    if (match) return match[1];
  }
  return buildDeviceFolder();
}

async function sweepGarbage(
  channelId: string,
  manifest: BackupManifestV2,
): Promise<void> {
  const ids = new Set<number>();
  for (const entry of Object.values(manifest.entries)) {
    for (const id of entry.previousMessageIds ?? []) ids.add(id);
  }
  for (const item of manifest.garbage) ids.add(item.messageId);
  if (ids.size === 0) return;

  const referenced = new Set(
    useFileStore
      .getState()
      .files.map((f) => Number(f.messageId))
      .filter((id) => Number.isFinite(id)),
  );
  const deletable = [...ids].filter((id) => !referenced.has(id));
  if (deletable.length > 0) {
    try {
      await deleteMessages(channelId, deletable);
    } catch (err) {
      logger.warn(
        `[backup.runner] old-message cleanup failed (${deletable.length} ids):`,
        err,
      );
      return;
    }
  }

  for (const entry of Object.values(manifest.entries)) {
    if (entry.previousMessageIds) delete entry.previousMessageIds;
  }
  manifest.garbage = [];
  try {
    manifest.generation = await saveManifest(channelId, manifest);
  } catch (err) {
    logger.warn("[backup.runner] manifest save after cleanup failed:", err);
  }
}

/** Find which source-root this absPath belongs to. */
function pickSourceRoot(absPath: string, roots: string[]): string | null {
  const normalized = absPath.replace(/\\/g, "/");
  let best: string | null = null;
  for (const r of roots) {
    const rn = r.replace(/\\/g, "/").replace(/\/$/, "");
    if (normalized === rn || normalized.startsWith(rn + "/")) {
      if (!best || rn.length > best.length) best = rn; // longest match wins
    }
  }
  return best;
}

/**
 * Compute the per-source-root display basename used to build the
 * channel-side folder tree under `/TeleDrive Backups/<device>/<display>/`.
 *
 * Defaults to the basename of the root (the user's chosen source folder),
 * matching the existing "mirror the source's own folder name" convention
 * (see the comment at runBackupInner's per-file folderPath computation).
 *
 * When two configured roots share a basename, the SECOND occurrence (and
 * beyond) is prefixed with the parent directory's basename, e.g.:
 *
 *   /Users/me/Documents       → "Documents"
 *   /Volumes/ext/Documents    → "ext-Documents"
 *
 * The map is keyed on the normalized absolute path, so re-running with
 * the same config produces the same display name (idempotent — no drift
 * between backup runs).
 */
function buildRootDisplayNames(roots: string[]): Map<string, string> {
  const map = new Map<string, string>();
  const seenBasenames = new Map<string, number>();
  for (const r of roots) {
    const rn = r.replace(/\\/g, "/").replace(/\/$/, "");
    const parts = rn.split("/").filter(Boolean);
    const base = parts[parts.length - 1] ?? "";
    const display = sanitizeFolderSegment(base);
    // Two-collision prefix: parent basename + "-" + base. Edge case:
    // the root is "/" or has no parent (rare — user can't actually pick
    // that), so we fall back to "root" as the parent label.
    const parent = parts.length >= 2 ? parts[parts.length - 2] : "root";
    const seen = seenBasenames.get(display) ?? 0;
    seenBasenames.set(display, seen + 1);
    if (seen === 0) {
      map.set(rn, display);
    } else {
      map.set(rn, sanitizeFolderSegment(`${parent}-${base}`));
    }
  }
  return map;
}

/** Strip a directory prefix, return the remainder with leading slash. */
function stripPrefix(absPath: string, prefix: string): string {
  const a = absPath.replace(/\\/g, "/");
  const p = prefix.replace(/\\/g, "/").replace(/\/$/, "");
  if (a === p) return "";
  return a.startsWith(p + "/") ? a.slice(p.length) : a;
}

// Re-export for the React hook.
export { emptyManifest };
export type { BackupManifestV2 as BackupManifest };
