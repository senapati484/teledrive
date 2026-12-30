import { normalizeFolderPath } from "../files/pathUtils";
import { fullPathOf, isFolderEntry, visibleDriveEntries } from "../webdav/catalog";
import type { TeleFile } from "../types";
import {
  buildConflictFilename,
  isIgnoredSyncEntry,
  type EchoSuppressionRegistry,
  type SyncFolderDirection,
} from "./syncFolder";

export interface LocalSyncFile {
  absPath: string;
  relPath: string;
  size: number;
  mtimeMs: number;
  hash?: string;
}

export interface SyncManifestEntry {
  relPath: string;
  size: number;
  mtimeMs: number;
  hash?: string;
  remoteId: string;
  remoteMessageId: number;
  /** Tracks a conflict copy already downloaded for a given remote messageId to avoid infinite re-download loops. */
  conflictDownloadedMsgId?: number;
  syncedAt: number;
}

export type SyncManifest = Record<string, SyncManifestEntry>;

export interface PlannedUpload {
  relPath: string;
  localFile: LocalSyncFile;
  folderPath: string;
  fileName: string;
  reason: "new-local" | "modified-local";
  replacesRemoteId?: string;
}

export interface PlannedDownload {
  relPath: string;
  targetRelPath: string;
  remoteFile: TeleFile;
  reason: "new-remote" | "modified-remote" | "conflict-remote-copy";
}

export interface PlannedConflict {
  relPath: string;
  conflictRelPath: string;
  localFile: LocalSyncFile;
  remoteFile: TeleFile;
}

export interface PlannedTrashRemote {
  relPath: string;
  remoteFile: TeleFile;
}

export interface PlannedTrashLocal {
  relPath: string;
  localFile: LocalSyncFile;
}

export interface SyncPlan {
  uploads: PlannedUpload[];
  downloads: PlannedDownload[];
  adopted: { relPath: string; localFile: LocalSyncFile; remoteFile: TeleFile }[];
  conflicts: PlannedConflict[];
  trashRemote: PlannedTrashRemote[];
  trashLocal: PlannedTrashLocal[];
  skippedDeletes: number;
}

/**
 * Returns true when a local file shares the same byte size as its manifest
 * entry (with drifted mtime) or an unmanifested remote file carrying a hash,
 * so SHA-256 verification resolves same-size edits and avoids false uploads.
 */
export function shouldHashLocalFile(
  local: LocalSyncFile,
  prior: SyncManifestEntry | undefined,
  remote: TeleFile | undefined
): boolean {
  if (local.hash) return false;
  if (prior && local.size === prior.size && Boolean(prior.hash)) {
    return Math.abs(local.mtimeMs - prior.mtimeMs) > 1000;
  }
  if (!prior && remote && local.size === remote.size && Boolean(remote.hash)) {
    return true;
  }
  return false;
}

export function splitRelativePath(relPath: string): { folderPath: string; fileName: string } {
  const clean = relPath.replace(/\\/g, "/").replace(/^\/+|\/+$/g, "");
  const lastSlash = clean.lastIndexOf("/");
  if (lastSlash === -1) {
    return { folderPath: "/", fileName: clean };
  }
  const dir = clean.slice(0, lastSlash);
  const fileName = clean.slice(lastSlash + 1);
  return { folderPath: normalizeFolderPath(`/${dir}`), fileName };
}

export function joinRelativePath(folderPath: string, fileName: string): string {
  const { folderPath: normalizedDir } = splitRelativePath(
    folderPath === "/" ? fileName : `${folderPath}/${fileName}`
  );
  return normalizedDir === "/" ? fileName : `${normalizedDir.slice(1)}/${fileName}`;
}

export function remoteFilesByRelPath(files: TeleFile[]): Map<string, TeleFile> {
  const map = new Map<string, TeleFile>();
  for (const entry of visibleDriveEntries(files)) {
    if (isFolderEntry(entry)) continue;
    const rel = fullPathOf(entry).replace(/^\/+/, "");
    if (!rel || isIgnoredSyncEntry(rel)) continue;

    const existing = map.get(rel);
    if (!existing || (entry.uploadedAt || 0) >= (existing.uploadedAt || 0)) {
      map.set(rel, entry);
    }
  }
  return map;
}

function hasLocalChanged(local: LocalSyncFile, entry: SyncManifestEntry): boolean {
  if (local.size !== entry.size) return true;
  if (local.hash && entry.hash) return local.hash !== entry.hash;
  // Allow sub-second filesystem mtime rounding across FAT/APFS/NTFS.
  return Math.abs(local.mtimeMs - entry.mtimeMs) > 1000;
}

function hasRemoteChanged(remote: TeleFile, entry: SyncManifestEntry): boolean {
  if (remote.id !== entry.remoteId) return true;
  if (remote.messageId !== entry.remoteMessageId) return true;
  if (remote.hash && entry.hash && remote.hash !== entry.hash) return true;
  if (remote.size !== entry.size) return true;
  return false;
}

function sameContentHint(local: LocalSyncFile, remote: TeleFile): boolean {
  if (local.size !== remote.size) return false;
  if (local.hash && remote.hash) return local.hash === remote.hash;
  return true;
}

function buildConflictRelPath(relPath: string, now: Date): string {
  const { folderPath, fileName } = splitRelativePath(relPath);
  const conflictName = buildConflictFilename(fileName, now);
  return folderPath === "/" ? conflictName : `${folderPath.slice(1)}/${conflictName}`;
}

/**
 * Computes a safe, non-destructive sync plan comparing local files, remote
 * TeleDrive catalog entries, and the last-synced manifest.
 *
 * Safety guarantees:
 * - Never emits destructive deletes for previously-synced items missing on one side.
 * - Never overwrites a locally modified file when the remote also changed;
 *   keeps the local file untouched and downloads the remote copy with a
 *   deterministic conflict suffix in two-way mode.
 * - Honors `echoRegistry` so files just written by this engine never bounce back
 *   as redundant uploads.
 */
export function buildSyncPlan(params: {
  localFiles: LocalSyncFile[];
  remoteFiles: TeleFile[];
  manifest: SyncManifest;
  direction: SyncFolderDirection;
  syncDeletes?: boolean;
  echoRegistry?: EchoSuppressionRegistry;
  now?: Date;
}): SyncPlan {
  const { localFiles, remoteFiles, manifest, direction, echoRegistry } = params;
  const syncDeletes = Boolean(params.syncDeletes);
  const now = params.now ?? new Date();
  const nowMs = now.getTime();

  const localMap = new Map<string, LocalSyncFile>();
  for (const file of localFiles) {
    if (file.size <= 0) continue; // Telegram MTProto cannot store 0-byte files.
    const rel = file.relPath.replace(/\\/g, "/").replace(/^\/+/, "");
    if (!rel || isIgnoredSyncEntry(rel)) continue;
    localMap.set(rel, { ...file, relPath: rel });
  }

  const remoteMap = remoteFilesByRelPath(remoteFiles);
  const allPaths = new Set<string>([
    ...localMap.keys(),
    ...remoteMap.keys(),
    ...Object.keys(manifest),
  ]);

  const plan: SyncPlan = {
    uploads: [],
    downloads: [],
    adopted: [],
    conflicts: [],
    trashRemote: [],
    trashLocal: [],
    skippedDeletes: 0,
  };

  for (const relPath of Array.from(allPaths).sort((a, b) => a.localeCompare(b))) {
    const local = localMap.get(relPath);
    const remote = remoteMap.get(relPath);
    const prior = manifest[relPath];

    if (local && echoRegistry?.shouldSuppress(relPath, local.size, nowMs)) {
      continue;
    }

    // Both sides present
    if (local && remote) {
      if (!prior) {
        if (sameContentHint(local, remote)) {
          plan.adopted.push({ relPath, localFile: local, remoteFile: remote });
        } else {
          const conflictRelPath = buildConflictRelPath(relPath, now);
          plan.conflicts.push({
            relPath,
            conflictRelPath,
            localFile: local,
            remoteFile: remote,
          });
          if (direction === "two-way") {
            plan.downloads.push({
              relPath,
              targetRelPath: conflictRelPath,
              remoteFile: remote,
              reason: "conflict-remote-copy",
            });
          }
        }
        continue;
      }

      const localDirty = hasLocalChanged(local, prior);
      const remoteDirty = hasRemoteChanged(remote, prior);

      if (!localDirty && !remoteDirty) continue;

      if (localDirty && remoteDirty) {
        const conflictRelPath = buildConflictRelPath(relPath, now);
        plan.conflicts.push({
          relPath,
          conflictRelPath,
          localFile: local,
          remoteFile: remote,
        });
        if (
          direction === "two-way" &&
          prior.conflictDownloadedMsgId !== remote.messageId
        ) {
          plan.downloads.push({
            relPath,
            targetRelPath: conflictRelPath,
            remoteFile: remote,
            reason: "conflict-remote-copy",
          });
        }
        continue;
      }

      if (localDirty) {
        const { folderPath, fileName } = splitRelativePath(relPath);
        plan.uploads.push({
          relPath,
          localFile: local,
          folderPath,
          fileName,
          reason: "modified-local",
          replacesRemoteId: remote.id,
        });
        continue;
      }

      if (remoteDirty && direction === "two-way") {
        plan.downloads.push({
          relPath,
          targetRelPath: relPath,
          remoteFile: remote,
          reason: "modified-remote",
        });
      }
      continue;
    }

    // Local only
    if (local && !remote) {
      if (prior) {
        if (syncDeletes && direction === "two-way" && !hasLocalChanged(local, prior)) {
          plan.trashLocal.push({ relPath, localFile: local });
        } else {
          // Never auto-trash a locally modified file or when opt-in trash sync is off.
          plan.skippedDeletes += 1;
        }
        continue;
      }
      const { folderPath, fileName } = splitRelativePath(relPath);
      plan.uploads.push({
        relPath,
        localFile: local,
        folderPath,
        fileName,
        reason: "new-local",
      });
      continue;
    }

    // Remote only
    if (!local && remote) {
      if (prior) {
        if (syncDeletes && !hasRemoteChanged(remote, prior)) {
          plan.trashRemote.push({ relPath, remoteFile: remote });
        } else {
          // Never auto-trash a remotely edited file or when opt-in trash sync is off.
          plan.skippedDeletes += 1;
        }
        continue;
      }
      if (direction === "two-way") {
        plan.downloads.push({
          relPath,
          targetRelPath: relPath,
          remoteFile: remote,
          reason: "new-remote",
        });
      }
    }
  }

  return plan;
}
