import type { TeleFile } from "../types";
import type { BackupManifestV2 } from "./manifest";
import { backupPathKey } from "./manifest";
import { matchesBackupFileFilter, type BackupFileFilter } from "./sourceFolders";
import type { WalkedFile, WalkRootStatus } from "./walker";

export interface BackupAuditMissingItem {
  absPath: string;
  relPath: string;
  fileName: string;
  size: number;
  rootPath: string;
}

export interface BackupAuditDuplicateItem {
  absPath: string;
  relPath: string;
  fileName: string;
  size: number;
  existingLocation: string;
  matchedBy: "sha256" | "name_size";
}

export interface BackupAuditFolderStats {
  count: number;
  missingCount: number;
  duplicateCount: number;
  bytes: number;
  status: WalkRootStatus["status"];
}

export interface BackupCoverageAudit {
  totalCount: number;
  totalBytes: number;
  backedUpCount: number;
  duplicateCount: number;
  missingCount: number;
  missingBytes: number;
  missing: BackupAuditMissingItem[];
  duplicates: BackupAuditDuplicateItem[];
  removedFromDisk: string[];
  byRoot: Record<string, BackupAuditFolderStats>;
}

function basename(p: string): string {
  const clean = p.replace(/\\/g, "/");
  const idx = clean.lastIndexOf("/");
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

function findMatchingRoot(absPath: string, roots: Array<{ raw: string; key: string }>): string {
  const key = backupPathKey(absPath);
  let best = "";
  let bestLen = -1;
  for (const r of roots) {
    if (
      (key === r.key || key.startsWith(`${r.key}/`) || key.startsWith(`${r.key}\\`)) &&
      r.key.length > bestLen
    ) {
      best = r.raw;
      bestLen = r.key.length;
    }
  }
  return best;
}

/**
 * Compares walked local files against the local manifest AND all live remote
 * files in the Telegram channel to identify:
 *  - already backed-up items
 *  - duplicates already stored in My Drive or another backup (skipped on upload)
 *  - missing / never-backed-up items (exact file list)
 *  - manifest items deleted from local disk
 */
export async function auditBackupCoverage(params: {
  roots: string[];
  rootStatuses: WalkRootStatus[];
  walkedFiles: WalkedFile[];
  remoteFiles: TeleFile[];
  manifest: BackupManifestV2 | null;
  channelId: string | null;
  fileFilter: BackupFileFilter;
  hashFile?: (absPath: string) => Promise<string | null>;
  hashSizeCapBytes?: number;
  signal?: AbortSignal;
}): Promise<BackupCoverageAudit> {
  const {
    roots,
    rootStatuses,
    walkedFiles,
    remoteFiles,
    manifest,
    channelId,
    fileFilter,
    hashFile,
    hashSizeCapBytes = 256 * 1024 * 1024,
    signal,
  } = params;

  const rootKeys = roots.map((raw) => ({ raw, key: backupPathKey(raw) }));
  const byRoot: Record<string, BackupAuditFolderStats> = {};
  for (const rs of rootStatuses) {
    byRoot[rs.path] = {
      count: 0,
      missingCount: 0,
      duplicateCount: 0,
      bytes: 0,
      status: rs.status,
    };
  }

  const activeRemote = remoteFiles.filter(
    (f) =>
      (!channelId || f.channelId === channelId) &&
      !f.trashed &&
      typeof f.messageId === "number" &&
      f.messageId > 0,
  );
  const liveMsgIds = new Set(activeRemote.map((f) => f.messageId));

  // Index remote files by size for O(1) candidate lookup.
  const remoteBySize = new Map<number, TeleFile[]>();
  const remoteByNameSize = new Map<string, TeleFile[]>();
  for (const rf of activeRemote) {
    const sizeList = remoteBySize.get(rf.size) ?? [];
    sizeList.push(rf);
    remoteBySize.set(rf.size, sizeList);

    const nsKey = `${rf.name.toLowerCase()}::${rf.size}`;
    const nsList = remoteByNameSize.get(nsKey) ?? [];
    nsList.push(rf);
    remoteByNameSize.set(nsKey, nsList);
  }

  const manifestEntries = manifest?.entries ?? {};
  const manifestByKey = new Map(
    Object.entries(manifestEntries).map(([absPath, entry]) => [backupPathKey(absPath), entry]),
  );

  let totalCount = 0;
  let totalBytes = 0;
  let backedUpCount = 0;
  let missingBytes = 0;
  const missing: BackupAuditMissingItem[] = [];
  const duplicates: BackupAuditDuplicateItem[] = [];
  const seenLocalKeys = new Set<string>();

  for (const file of walkedFiles) {
    if (signal?.aborted) break;
    seenLocalKeys.add(backupPathKey(file.absPath));
    if (!matchesBackupFileFilter(file.relPath, fileFilter)) continue;

    totalCount++;
    totalBytes += file.size;

    const rootPath = findMatchingRoot(file.absPath, rootKeys);
    const stats =
      byRoot[rootPath] ??
      { count: 0, missingCount: 0, duplicateCount: 0, bytes: 0, status: "ok" as const };
    stats.count++;
    stats.bytes += file.size;

    const fileName = basename(file.absPath);
    const manifestEntry =
      manifestEntries[file.absPath] ?? manifestByKey.get(backupPathKey(file.absPath));

    // 1. Exact manifest hit (and message still alive when remote catalog is loaded).
    if (
      manifestEntry &&
      manifestEntry.size === file.size &&
      (liveMsgIds.size === 0 || liveMsgIds.has(manifestEntry.messageId))
    ) {
      backedUpCount++;
      if (rootPath) byRoot[rootPath] = stats;
      continue;
    }

    // 2. Same filename + size already in Telegram (fast zero-I/O check).
    const sameNameSize = remoteByNameSize.get(`${fileName.toLowerCase()}::${file.size}`) ?? [];
    if (sameNameSize.length > 0 && !hashFile) {
      stats.duplicateCount++;
      duplicates.push({
        absPath: file.absPath,
        relPath: file.relPath,
        fileName,
        size: file.size,
        existingLocation: `${sameNameSize[0].folderPath}/${sameNameSize[0].name}`,
        matchedBy: "name_size",
      });
      if (rootPath) byRoot[rootPath] = stats;
      continue;
    }

    // 3. Verified SHA-256 duplicate lookup across entire Drive (My Drive + Backups).
    const sizeMatches = (remoteBySize.get(file.size) ?? []).filter(
      (rf) => !rf.enc && typeof rf.hash === "string" && rf.hash.length > 0,
    );
    let matchedDuplicate: TeleFile | null = null;
    if (sizeMatches.length > 0 && hashFile && file.size > 0 && file.size <= hashSizeCapBytes) {
      try {
        const localHash = await hashFile(file.absPath);
        if (localHash) {
          matchedDuplicate = sizeMatches.find((rf) => rf.hash === localHash) ?? null;
        }
      } catch {
        // Fall through to missing/name check if local read fails.
      }
    }

    if (matchedDuplicate) {
      stats.duplicateCount++;
      duplicates.push({
        absPath: file.absPath,
        relPath: file.relPath,
        fileName,
        size: file.size,
        existingLocation: `${matchedDuplicate.folderPath}/${matchedDuplicate.name}`,
        matchedBy: "sha256",
      });
    } else if (sameNameSize.length > 0) {
      const olderCandidate = sameNameSize.find((rf) => !rf.hash && rf.uploadedAt >= file.mtimeMs);
      if (olderCandidate) {
        stats.duplicateCount++;
        duplicates.push({
          absPath: file.absPath,
          relPath: file.relPath,
          fileName,
          size: file.size,
          existingLocation: `${olderCandidate.folderPath}/${olderCandidate.name}`,
          matchedBy: "name_size",
        });
      } else {
        stats.missingCount++;
        missingBytes += file.size;
        missing.push({ absPath: file.absPath, relPath: file.relPath, fileName, size: file.size, rootPath });
      }
    } else {
      stats.missingCount++;
      missingBytes += file.size;
      missing.push({ absPath: file.absPath, relPath: file.relPath, fileName, size: file.size, rootPath });
    }

    if (rootPath) byRoot[rootPath] = stats;
  }

  // Entries present in the device manifest whose local source file is no longer on disk.
  const removedFromDisk: string[] = [];
  const allHealthy = rootStatuses.every((r) => r.status === "ok" || r.status === "empty");
  if (allHealthy && manifest) {
    for (const absPath of Object.keys(manifestEntries)) {
      if (!seenLocalKeys.has(backupPathKey(absPath))) {
        removedFromDisk.push(absPath);
      }
    }
  }

  return {
    totalCount,
    totalBytes,
    backedUpCount,
    duplicateCount: duplicates.length,
    missingCount: missing.length,
    missingBytes,
    missing,
    duplicates,
    removedFromDisk,
    byRoot,
  };
}
