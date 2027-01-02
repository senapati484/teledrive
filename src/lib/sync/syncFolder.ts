import { invoke } from "@tauri-apps/api/core";
import { isMobilePlatform } from "../platform";
import { isTauriRuntime } from "../runtime/bridge";

export type SyncFolderDirection = "two-way" | "upload-only";

export interface SyncFolderConfig {
  enabled: boolean;
  folderPath: string;
  direction: SyncFolderDirection;
  /** Opt-in: propagate deletions to TeleDrive Trash / `.teledrive-trash` instead of skipping. */
  syncDeletes?: boolean;
}

export interface SyncFolderStatus {
  watching: boolean;
  path: string | null;
}

export const SYNC_FOLDER_STORAGE_KEY = "teledrive-sync-folder-config";
export const SYNC_FOLDER_CHANGE_EVENT = "teledrive://sync-folder-change";

const DEFAULT_CONFIG: SyncFolderConfig = {
  enabled: false,
  folderPath: "",
  direction: "two-way",
  syncDeletes: false,
};

const IGNORED_BASENAMES = new Set([".ds_store", "thumbs.db", "desktop.ini"]);
const IGNORED_SUFFIXES = [".tmp", ".part", ".crdownload", ".teledrive-tmp"];
const IGNORED_DIRS = new Set([".git", ".teledrive-cache", ".teledrive-trash"]);

export function isSyncFolderSupported(): boolean {
  return isTauriRuntime() && !isMobilePlatform();
}

export function loadSyncFolderConfig(): SyncFolderConfig {
  try {
    const raw = localStorage.getItem(SYNC_FOLDER_STORAGE_KEY);
    if (!raw) return { ...DEFAULT_CONFIG };
    const parsed = JSON.parse(raw) as Partial<SyncFolderConfig>;
    return {
      enabled: Boolean(parsed.enabled),
      folderPath: typeof parsed.folderPath === "string" ? parsed.folderPath : "",
      direction: parsed.direction === "upload-only" ? "upload-only" : "two-way",
      syncDeletes: Boolean(parsed.syncDeletes),
    };
  } catch {
    return { ...DEFAULT_CONFIG };
  }
}

export function saveSyncFolderConfig(config: SyncFolderConfig): void {
  try {
    localStorage.setItem(SYNC_FOLDER_STORAGE_KEY, JSON.stringify(config));
  } catch {
    // Storage quota or privacy mode can reject writes; in-memory state still updates.
  }
  if (typeof window !== "undefined") {
    window.dispatchEvent(new CustomEvent<SyncFolderConfig>("teledrive:sync-folder-config", { detail: config }));
  }
}

/**
 * Normalizes a filesystem path into a safe forward-slash relative path inside
 * `root`. Returns `null` if `fullPath` is outside `root` (including sibling
 * prefix collisions like `/TeleDrive2/...`), equal to `root`, or contains `..`.
 */
export function normalizeRelativeSyncPath(root: string, fullPath: string): string | null {
  const stripVerbatim = (p: string) =>
    p.replace(/^\/\/\?\/UNC\//i, "//").replace(/^\/\/\?\//, "");
  const normRoot = stripVerbatim(root.replace(/\\/g, "/")).replace(/\/+$/, "");
  const normFull = stripVerbatim(fullPath.replace(/\\/g, "/"));
  if (!normRoot || !normFull) return null;

  const isWinRoot = /^[a-zA-Z]:/.test(normRoot);
  const cmpRoot = isWinRoot ? normRoot.toLowerCase() : normRoot;
  const cmpFull = isWinRoot ? normFull.toLowerCase() : normFull;

  if (!cmpFull.startsWith(`${cmpRoot}/`)) return null;

  const relative = normFull.slice(normRoot.length + 1);
  if (!relative) return null;

  const segments = relative.split("/").filter(Boolean);
  if (segments.length === 0) return null;
  if (segments.some((s) => s === "." || s === "..")) return null;

  return segments.join("/");
}

/**
 * Returns true for OS metadata files, partial downloads, and temp staging
 * entries that should never be uploaded into a user's Telegram channel.
 */
export function isIgnoredSyncEntry(relativePath: string): boolean {
  const segments = relativePath.replace(/\\/g, "/").split("/").filter(Boolean);
  if (segments.length === 0) return true;

  for (const seg of segments.slice(0, -1)) {
    if (IGNORED_DIRS.has(seg.toLowerCase())) return true;
  }

  const fileName = segments[segments.length - 1];
  const lower = fileName.toLowerCase();
  if (IGNORED_BASENAMES.has(lower)) return true;
  if (IGNORED_DIRS.has(lower)) return true;
  if (fileName.startsWith("._")) return true;
  return IGNORED_SUFFIXES.some((suffix) => lower.endsWith(suffix));
}

/**
 * Builds a deterministic, collision-safe conflict copy name so simultaneous
 * local and remote edits never silently overwrite each other.
 */
export function buildConflictFilename(fileName: string, now: Date = new Date()): string {
  const yyyy = now.getUTCFullYear();
  const mm = String(now.getUTCMonth() + 1).padStart(2, "0");
  const dd = String(now.getUTCDate()).padStart(2, "0");
  const stamp = `${yyyy}-${mm}-${dd}`;

  const lastDot = fileName.lastIndexOf(".");
  if (lastDot > 0 && lastDot < fileName.length - 1) {
    const base = fileName.slice(0, lastDot);
    const ext = fileName.slice(lastDot);
    return `${base} (conflict ${stamp})${ext}`;
  }
  return `${fileName} (conflict ${stamp})`;
}

/**
 * Tracks recently written local paths (from remote→local sync downloads) so
 * OS filesystem watcher events triggered by our own writes do not bounce back
 * as redundant local→remote uploads.
 */
export class EchoSuppressionRegistry {
  private readonly entries = new Map<string, { expiresAt: number; size?: number }>();
  private readonly ttlMs: number;

  constructor(ttlMs = 5000) {
    this.ttlMs = ttlMs;
  }

  private key(relativePath: string): string {
    return relativePath.replace(/\\/g, "/").replace(/^\/+/, "");
  }

  markWritten(relativePath: string, size?: number, now = Date.now()): void {
    this.entries.set(this.key(relativePath), {
      expiresAt: now + this.ttlMs,
      size,
    });
  }

  shouldSuppress(relativePath: string, size?: number, now = Date.now()): boolean {
    const k = this.key(relativePath);
    const entry = this.entries.get(k);
    if (!entry) return false;
    if (now > entry.expiresAt) {
      this.entries.delete(k);
      return false;
    }
    if (entry.size !== undefined && size !== undefined && entry.size !== size) {
      // File changed again after our write (e.g. user edited it immediately).
      this.entries.delete(k);
      return false;
    }
    return true;
  }

  prune(now = Date.now()): void {
    for (const [k, entry] of this.entries) {
      if (now > entry.expiresAt) {
        this.entries.delete(k);
      }
    }
  }

  clear(): void {
    this.entries.clear();
  }
}

export function getOsFileManagerLabel(): string {
  if (typeof navigator === "undefined") return "File Manager";
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("win")) return "File Explorer";
  if (ua.includes("mac")) return "Finder";
  if (ua.includes("linux")) return "Files";
  return "File Manager";
}

// ============================================================================
// Tauri IPC wrappers (desktop only; safe no-ops on web/mobile)
// ============================================================================

export async function getDefaultSyncFolder(): Promise<string> {
  if (!isSyncFolderSupported()) return "";
  return invoke<string>("get_default_sync_folder");
}

export async function ensureSyncFolder(path: string): Promise<string> {
  if (!isSyncFolderSupported()) return path;
  return invoke<string>("ensure_sync_folder", { path });
}

export async function revealFolderInOs(path: string): Promise<string> {
  if (!isSyncFolderSupported()) {
    throw new Error("Opening folders is only available on desktop.");
  }
  return invoke<string>("reveal_folder_in_os", { path });
}

export async function startSyncFolderWatch(path: string): Promise<SyncFolderStatus> {
  if (!isSyncFolderSupported()) return { watching: false, path: null };
  return invoke<SyncFolderStatus>("start_sync_folder_watch", { path });
}

export async function stopSyncFolderWatch(): Promise<SyncFolderStatus> {
  if (!isSyncFolderSupported()) return { watching: false, path: null };
  return invoke<SyncFolderStatus>("stop_sync_folder_watch");
}

export async function getSyncFolderStatus(): Promise<SyncFolderStatus> {
  if (!isSyncFolderSupported()) return { watching: false, path: null };
  return invoke<SyncFolderStatus>("get_sync_folder_status");
}

export async function ensureSyncSubdir(root: string, relDir: string): Promise<string> {
  if (!isSyncFolderSupported()) return root;
  return invoke<string>("ensure_sync_subdir", { root, relDir });
}

export async function commitSyncTempFile(
  root: string,
  tempRel: string,
  targetRel: string
): Promise<string> {
  if (!isSyncFolderSupported()) return targetRel;
  return invoke<string>("commit_sync_temp_file", { root, tempRel, targetRel });
}

export async function removeSyncTempFile(root: string, tempRel: string): Promise<void> {
  if (!isSyncFolderSupported()) return;
  return invoke<void>("remove_sync_temp_file", { root, tempRel });
}

export async function trashSyncFile(
  root: string,
  relPath: string,
  bucket: string
): Promise<string> {
  if (!isSyncFolderSupported()) return "";
  return invoke<string>("trash_sync_file", { root, relPath, bucket });
}
