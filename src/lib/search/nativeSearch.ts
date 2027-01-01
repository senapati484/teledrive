import { invoke } from "@tauri-apps/api/core";
import { isTauriRuntime } from "../runtime/bridge";
import type { TeleFile } from "../types";
import type { SearchFilters } from "./searchEngine";

let lastSyncedFilesRef: readonly TeleFile[] | null = null;
let syncPromise: Promise<boolean> | null = null;

/**
 * Releases the Rust in-memory trigram index (used on account switch and OS
 * low-memory pressure so stale or idle index RAM returns to the allocator).
 */
export function clearNativeSearchIndex(): Promise<boolean> {
  lastSyncedFilesRef = null;
  syncPromise = null;
  if (!isTauriRuntime()) return Promise.resolve(false);
  return invoke<number>("search_index_sync", { entries: [] })
    .then(() => true)
    .catch(() => false);
}

/**
 * Mirrors compact metadata to the Rust in-memory trigram index when running in
 * Tauri. Coalesces duplicate calls for the same `files` array reference.
 */
export function syncNativeSearchIndex(files: readonly TeleFile[]): Promise<boolean> {
  if (!isTauriRuntime()) return Promise.resolve(false);
  if (lastSyncedFilesRef === files) {
    return syncPromise ?? Promise.resolve(true);
  }
  const snapshot = files;
  lastSyncedFilesRef = snapshot;
  const entries = snapshot.map((f) => ({
    id: f.id,
    name: f.name,
    folderPath: f.folderPath,
    mime: f.mime,
    size: Number(f.size) || 0,
    uploadedAt: Number(f.uploadedAt) || 0,
    lastOpenedAt: Number(f.lastOpenedAt) || 0,
    trashed: Boolean(f.trashed),
  }));
  const p = invoke<number>("search_index_sync", { entries })
    .then(() => true)
    .catch(() => {
      if (lastSyncedFilesRef === snapshot) lastSyncedFilesRef = null;
      return false;
    });
  syncPromise = p;
  return p;
}

/**
 * Queries the Rust native trigram index and maps ranked IDs back to `TeleFile`
 * references. Returns `null` when unavailable (web mode or error) so callers
 * can fall back seamlessly to JS `fuzzySearch`.
 */
export async function queryNativeSearchIndex(
  files: readonly TeleFile[],
  query: string,
  options?: {
    filters?: SearchFilters;
    includeTrashed?: boolean;
    limit?: number;
  }
): Promise<TeleFile[] | null> {
  if (!isTauriRuntime()) return null;
  const trimmed = query.trim();
  if (!trimmed) return [];

  const ready = await syncNativeSearchIndex(files);
  if (!ready) return null;

  try {
    const ids = await invoke<string[]>("search_index_query", {
      query: trimmed,
      dateRange: options?.filters?.dateRange ?? null,
      sizeRange: options?.filters?.sizeRange ?? null,
      includeTrashed: options?.includeTrashed ?? false,
      nowMs: Date.now(),
      limit: options?.limit ?? 50,
    });
    if (ids.length === 0) return [];
    const byId = new Map<string, TeleFile>();
    for (let i = 0; i < files.length; i++) {
      byId.set(files[i].id, files[i]);
    }
    const out: TeleFile[] = [];
    for (const id of ids) {
      const f = byId.get(id);
      if (f) out.push(f);
    }
    return out;
  } catch {
    return null;
  }
}
