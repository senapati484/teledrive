import { loadUploadCheckpoint } from "./uploadCheckpoints";
import type { UploadItem } from "@/lib/types";
import type { BackupProgressState } from "@/stores/backupProgressStore";

export const TRANSFER_JOURNAL_STORAGE_KEY = "teledrive_transfer_journal_v1";
const JOURNAL_TTL_MS = 7 * 24 * 60 * 60 * 1000;
const MAX_JOURNAL_ENTRIES = 80;

export type TransferJournalStatus =
  | "pending"
  | "uploading"
  | "paused"
  | "interrupted"
  | "done"
  | "error"
  | "cancelled";

export interface TransferJournalEntry {
  id: string;
  kind: "upload" | "backup";
  name: string;
  size: number;
  type: string;
  folderPath: string;
  progress: number;
  uploadedBytes?: number;
  totalFiles?: number;
  completedFiles?: number;
  status: TransferJournalStatus;
  error?: string;
  /** Native file path (Android/Desktop) when available so 1-tap resume can re-queue. */
  sourcePath?: string;
  checkpointKey?: string;
  /** True when a valid partial upload checkpoint exists in localStorage. */
  hasCheckpoint?: boolean;
  updatedAt: number;
}

const memoryFallback = new Map<string, TransferJournalEntry>();

function readRaw(): Record<string, TransferJournalEntry> {
  if (typeof localStorage === "undefined") {
    return Object.fromEntries(memoryFallback.entries());
  }
  try {
    const raw = localStorage.getItem(TRANSFER_JOURNAL_STORAGE_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === "object" ? parsed : {};
  } catch {
    return {};
  }
}

function writeRaw(map: Record<string, TransferJournalEntry>): void {
  const now = Date.now();
  const kept = Object.entries(map)
    .filter(([, entry]) => entry && entry.id && now - (entry.updatedAt || 0) < JOURNAL_TTL_MS)
    .sort(([, a], [, b]) => (b.updatedAt || 0) - (a.updatedAt || 0))
    .slice(0, MAX_JOURNAL_ENTRIES);

  const trimmed = Object.fromEntries(kept);
  if (typeof localStorage === "undefined") {
    memoryFallback.clear();
    for (const [k, v] of kept) memoryFallback.set(k, v);
    return;
  }
  try {
    localStorage.setItem(TRANSFER_JOURNAL_STORAGE_KEY, JSON.stringify(trimmed));
  } catch {
    // Ignore storage quota issues so transfers never fail on journal write.
  }
}

function hasLiveCheckpoint(checkpointKey?: string): boolean {
  if (!checkpointKey) return false;
  try {
    return loadUploadCheckpoint(checkpointKey) !== null;
  } catch {
    return false;
  }
}

/**
 * Returns persisted transfer journal entries sorted newest-first, annotating
 * each entry with whether a partial part-level checkpoint is still valid.
 */
export function getTransferJournal(): TransferJournalEntry[] {
  const all = readRaw();
  return Object.values(all)
    .sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0))
    .map((entry) => ({
      ...entry,
      hasCheckpoint:
        entry.status === "interrupted" || entry.status === "paused" || entry.status === "error"
          ? hasLiveCheckpoint(entry.checkpointKey)
          : false,
    }));
}

/**
 * Marks any entries left in `uploading`, `pending`, or active backup state
 * from a previous terminated process as `interrupted` so the user can see
 * exactly what stopped mid-way after an Android kill or crash.
 */
export function hydrateTransferJournal(): TransferJournalEntry[] {
  const all = readRaw();
  let changed = false;
  const now = Date.now();

  for (const [id, entry] of Object.entries(all)) {
    if (entry.status === "uploading" || entry.status === "pending") {
      all[id] = {
        ...entry,
        status: "interrupted",
        error:
          entry.error ||
          "Interrupted when the app stopped or ran out of memory.",
        updatedAt: entry.updatedAt || now,
      };
      changed = true;
    }
  }

  if (changed) {
    writeRaw(all);
  }
  return getTransferJournal();
}

export function syncUploadsToJournal(uploads: UploadItem[]): void {
  if (uploads.length === 0) return;
  const all = readRaw();
  const now = Date.now();
  let changed = false;

  for (const item of uploads) {
    const prev = all[item.id];
    const fileObj = item.file as ({ path?: string; type?: string } | undefined);
    const sourcePath =
      typeof fileObj?.path === "string" && fileObj.path.length > 0
        ? fileObj.path
        : prev?.sourcePath;
    const itemType =
      typeof fileObj?.type === "string" && fileObj.type.length > 0
        ? fileObj.type
        : prev?.type || "application/octet-stream";
    const checkpointKey = item.checkpointKey ?? prev?.checkpointKey;
    const next: TransferJournalEntry = {
      id: item.id,
      kind: "upload",
      name: item.name,
      size: item.size || 0,
      type: itemType,
      folderPath: item.folderPath || "/",
      progress: Math.max(0, Math.min(100, Math.round(item.progress || 0))),
      ...(typeof item.uploadedBytes === "number" ? { uploadedBytes: item.uploadedBytes } : {}),
      status: item.status,
      ...(item.error ? { error: item.error } : {}),
      ...(sourcePath ? { sourcePath } : {}),
      ...(checkpointKey ? { checkpointKey } : {}),
      updatedAt: now,
    };

    if (
      !prev ||
      prev.status !== next.status ||
      Math.abs((prev.progress || 0) - next.progress) >= 2 ||
      prev.error !== next.error ||
      prev.sourcePath !== next.sourcePath ||
      prev.checkpointKey !== next.checkpointKey
    ) {
      all[item.id] = next;
      changed = true;
    }
  }

  if (changed) {
    writeRaw(all);
  }
}

export function syncBackupToJournal(
  backup: Pick<
    BackupProgressState,
    | "active"
    | "status"
    | "startedAt"
    | "finishedAt"
    | "uploaded"
    | "total"
    | "currentFile"
    | "error"
    | "lastResult"
    | "transfer"
  >,
): void {
  if (!backup.active && backup.status === "idle") return;
  const all = readRaw();
  const id = `backup:${backup.startedAt ?? backup.finishedAt ?? "latest"}`;
  const prev = all[id];
  const mappedStatus: TransferJournalStatus = backup.active
    ? "uploading"
    : backup.status === "done"
      ? backup.lastResult?.status === "partial"
        ? "error"
        : "done"
      : backup.status === "cancelled"
        ? "cancelled"
        : "error";

  const progress =
    backup.active && backup.transfer && backup.transfer.total > 0
      ? Math.max(0, Math.min(100, Math.round((backup.transfer.sent / backup.transfer.total) * 100)))
      : backup.total > 0
        ? Math.max(0, Math.min(100, Math.round((backup.uploaded / backup.total) * 100)))
        : mappedStatus === "done"
          ? 100
          : 0;

  const fileLabel = backup.currentFile
    ? backup.currentFile.split(/[\\/]/).pop() || backup.currentFile
    : "Device backup";

  const next: TransferJournalEntry = {
    id,
    kind: "backup",
    name:
      backup.total > 0
        ? `Device backup (${backup.uploaded}/${backup.total})`
        : fileLabel,
    size: 0,
    type: "backup",
    folderPath: "/TeleDrive Backups",
    progress,
    totalFiles: backup.total,
    completedFiles: backup.uploaded,
    status: mappedStatus,
    ...(backup.error
      ? { error: backup.error }
      : mappedStatus === "error" && backup.lastResult?.filesFailed
        ? { error: `${backup.lastResult.filesFailed} file(s) failed` }
        : {}),
    updatedAt: Date.now(),
  };

  if (
    !prev ||
    prev.status !== next.status ||
    prev.completedFiles !== next.completedFiles ||
    Math.abs((prev.progress || 0) - next.progress) >= 2 ||
    prev.error !== next.error
  ) {
    all[id] = next;
    writeRaw(all);
  }
}

export function removeJournalEntry(id: string): void {
  const all = readRaw();
  if (!(id in all)) return;
  delete all[id];
  writeRaw(all);
}

export function clearFinishedJournalEntries(): void {
  const all = readRaw();
  let changed = false;
  for (const [id, entry] of Object.entries(all)) {
    if (
      entry.status === "done" ||
      entry.status === "error" ||
      entry.status === "cancelled" ||
      entry.status === "interrupted"
    ) {
      delete all[id];
      changed = true;
    }
  }
  if (changed) writeRaw(all);
}

export function resetTransferJournalForTests(): void {
  memoryFallback.clear();
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.removeItem(TRANSFER_JOURNAL_STORAGE_KEY);
    } catch {
      /* ignore */
    }
  }
}
