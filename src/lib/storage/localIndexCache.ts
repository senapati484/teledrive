import type { TeleFile } from "../types";
import { logger } from "@/lib/logger";
import { normalizeFolderPath } from "../utils";
import { canonicalChannelId, channelKeyVariants } from "../telegram/peerId";

export const LEGACY_CACHE_KEY = "teledrive_cached_files";
export const CACHE_HINT_KEY = "teledrive_has_cached_index";
export const ACTIVE_CACHE_CHANNEL_KEY = "teledrive_active_cache_channel";
const IDB_NAME = "teledrive_cache_v1";
const IDB_STORE = "snapshots";
const IDB_KEY = "files_snapshot";
const SMALL_SYNC_CAP = 1500;

let activeCacheChannelId: string | null = null;

function normalizeChannelScope(channelId?: string | null): string | null {
  const trimmed = typeof channelId === "string" ? channelId.trim() : "";
  return trimmed.length > 0 ? canonicalChannelId(trimmed) : null;
}

export function getActiveCacheChannelId(): string | null {
  if (activeCacheChannelId) return activeCacheChannelId;
  if (typeof localStorage === "undefined") return null;
  try {
    const saved = localStorage.getItem(ACTIVE_CACHE_CHANNEL_KEY);
    return normalizeChannelScope(saved);
  } catch {
    return null;
  }
}

export function setActiveCacheChannelId(channelId: string | null): void {
  activeCacheChannelId = normalizeChannelScope(channelId);
  if (typeof localStorage === "undefined") return;
  try {
    if (activeCacheChannelId) {
      localStorage.setItem(ACTIVE_CACHE_CHANNEL_KEY, activeCacheChannelId);
    } else {
      localStorage.removeItem(ACTIVE_CACHE_CHANNEL_KEY);
    }
  } catch {
    // Ignore localStorage restrictions
  }
}

function resolveScope(channelId?: string | null): string | null {
  return channelId === undefined
    ? activeCacheChannelId
    : normalizeChannelScope(channelId);
}

function cacheKeysFor(channelId?: string | null): {
  scope: string | null;
  idbKey: string;
  hintKey: string;
  legacyKey: string;
} {
  const scope = resolveScope(channelId);
  if (!scope) {
    return {
      scope: null,
      idbKey: IDB_KEY,
      hintKey: CACHE_HINT_KEY,
      legacyKey: LEGACY_CACHE_KEY,
    };
  }
  return {
    scope,
    idbKey: `${IDB_KEY}:${scope}`,
    hintKey: `${CACHE_HINT_KEY}:${scope}`,
    legacyKey: `${LEGACY_CACHE_KEY}:${scope}`,
  };
}

function hasIndexedDb(): boolean {
  return (
    typeof globalThis !== "undefined" &&
    typeof (globalThis as { indexedDB?: IDBFactory }).indexedDB?.open === "function"
  );
}

function setHintSafe(hasFiles: boolean, hintKey: string): void {
  if (typeof localStorage === "undefined") return;
  try {
    if (hasFiles) {
      localStorage.setItem(hintKey, "1");
    } else {
      localStorage.removeItem(hintKey);
    }
  } catch {
    // Ignore restricted/full localStorage when writing the 1-byte hint.
  }
}

function normalizeEntries(entries: unknown): TeleFile[] {
  if (!Array.isArray(entries)) return [];
  return entries.map((f: any) => ({
    ...f,
    folderPath: normalizeFolderPath(f?.folderPath),
  }));
}

function readLegacyLocalStorage(legacyKey: string): TeleFile[] | null {
  if (typeof localStorage === "undefined") return null;
  try {
    const raw = localStorage.getItem(legacyKey);
    if (!raw) return null;
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? normalizeEntries(parsed) : null;
  } catch {
    return null;
  }
}

let cachedIndexDbPromise: Promise<IDBDatabase> | null = null;

function openIndexDb(): Promise<IDBDatabase> {
  if (cachedIndexDbPromise) return cachedIndexDbPromise;
  const factory = (globalThis as { indexedDB: IDBFactory }).indexedDB;
  cachedIndexDbPromise = new Promise<IDBDatabase>((resolve, reject) => {
    const req = factory.open(IDB_NAME, 1);
    req.onupgradeneeded = () => {
      const database = req.result;
      if (!database.objectStoreNames.contains(IDB_STORE)) {
        database.createObjectStore(IDB_STORE);
      }
    };
    req.onsuccess = () => {
      const db = req.result;
      const reset = () => {
        cachedIndexDbPromise = null;
      };
      db.onversionchange = () => {
        try {
          db.close();
        } catch {
          // ignore
        }
        reset();
      };
      db.onclose = reset;
      resolve(db);
    };
    req.onerror = () => {
      cachedIndexDbPromise = null;
      reject(req.error ?? new Error("IndexedDB open failed"));
    };
  });
  return cachedIndexDbPromise;
}

async function withIdbStore<T>(
  mode: IDBTransactionMode,
  op: (store: IDBObjectStore) => IDBRequest<T>
): Promise<T> {
  const db = await openIndexDb();
  return await new Promise<T>((resolve, reject) => {
    const tx = db.transaction(IDB_STORE, mode);
    const store = tx.objectStore(IDB_STORE);
    const req = op(store);
    let settledValue: T;
    let hasResult = false;
    req.onsuccess = () => {
      settledValue = req.result;
      hasResult = true;
      if (mode === "readonly") resolve(settledValue);
    };
    req.onerror = () =>
      reject(req.error ?? new Error("IndexedDB request failed"));
    tx.oncomplete = () => {
      if (mode !== "readonly") {
        resolve(hasResult ? settledValue : (undefined as T));
      }
    };
    tx.onerror = () =>
      reject(tx.error ?? new Error("IndexedDB transaction failed"));
  });
}

/**
 * Synchronous startup hint indicating whether a non-empty local snapshot is
 * expected on disk (IndexedDB or legacy localStorage).
 */
export function hasCachedFilesHint(channelId?: string | null): boolean {
  if (typeof localStorage === "undefined") return false;
  const { scope, hintKey, legacyKey } = cacheKeysFor(channelId);
  try {
    if (localStorage.getItem(hintKey) === "1") return true;
    const legacy = readLegacyLocalStorage(legacyKey);
    if (legacy && legacy.length > 0) return true;
    if (scope) {
      for (const variant of channelKeyVariants(scope)) {
        if (variant === scope) continue;
        if (localStorage.getItem(`${CACHE_HINT_KEY}:${variant}`) === "1") return true;
        const vLegacy = readLegacyLocalStorage(`${LEGACY_CACHE_KEY}:${variant}`);
        if (vLegacy && vLegacy.length > 0) return true;
      }
    }
    return false;
  } catch {
    return false;
  }
}

/**
 * Synchronously mirrors small snapshots to localStorage for immediate boot /
 * crash-pending-marker recovery when quota allows; drops stale large mirrors
 * cleanly if quota is exceeded so IndexedDB remains authoritative.
 */
export function syncSmallCacheFallback(
  files: TeleFile[],
  channelId?: string | null
): void {
  if (typeof localStorage === "undefined") return;
  const { hintKey, legacyKey } = cacheKeysFor(channelId);
  setHintSafe(files.length > 0, hintKey);

  if (hasIndexedDb() && files.length > SMALL_SYNC_CAP) {
    try {
      localStorage.removeItem(legacyKey);
    } catch {
      // Ignore cleanup errors
    }
    return;
  }

  try {
    localStorage.setItem(legacyKey, JSON.stringify(files));
  } catch {
    try {
      localStorage.removeItem(legacyKey);
    } catch {
      // Ignore cleanup errors
    }
  }
}

export async function saveCachedFilesSnapshot(
  files: TeleFile[],
  channelId?: string | null
): Promise<void> {
  const { idbKey } = cacheKeysFor(channelId);
  syncSmallCacheFallback(files, channelId);
  if (!hasIndexedDb()) return;
  try {
    await withIdbStore("readwrite", (store) => store.put(files, idbKey));
  } catch (err) {
    logger.warn("[localIndexCache] Failed to save snapshot to IndexedDB:", err);
  }
}

export async function loadCachedFilesSnapshot(
  channelId?: string | null
): Promise<TeleFile[]> {
  const { scope, idbKey, hintKey, legacyKey } = cacheKeysFor(channelId);
  if (hasIndexedDb()) {
    try {
      const stored = await withIdbStore<unknown>("readonly", (store) =>
        store.get(idbKey)
      );
      if (Array.isArray(stored)) {
        return normalizeEntries(stored);
      }
    } catch (err) {
      logger.warn(
        "[localIndexCache] Failed to load snapshot from IndexedDB:",
        err
      );
    }
  }

  const legacy = readLegacyLocalStorage(legacyKey);
  if (legacy) {
    if (hasIndexedDb()) {
      try {
        await withIdbStore("readwrite", (store) => store.put(legacy, idbKey));
        setHintSafe(legacy.length > 0, hintKey);
        if (typeof localStorage !== "undefined") {
          localStorage.removeItem(legacyKey);
        }
      } catch {
        // Keep legacy copy intact if migration write fails.
      }
    }
    return legacy;
  }

  if (scope) {
    for (const variant of channelKeyVariants(scope)) {
      if (variant === scope) continue;
      if (hasIndexedDb()) {
        try {
          const variantStored = await withIdbStore<unknown>("readonly", (store) =>
            store.get(`${IDB_KEY}:${variant}`)
          );
          if (Array.isArray(variantStored) && variantStored.length > 0) {
            const normalized = normalizeEntries(variantStored);
            await saveCachedFilesSnapshot(normalized, scope).catch(() => {});
            return normalized;
          }
        } catch {
          // Ignore variant IDB read errors
        }
      }
      const legacyVariantKey = `${LEGACY_CACHE_KEY}:${variant}`;
      const variantData = readLegacyLocalStorage(legacyVariantKey);
      if (variantData && variantData.length > 0) {
        await saveCachedFilesSnapshot(variantData, scope).catch(() => {});
        if (typeof localStorage !== "undefined") {
          try {
            localStorage.removeItem(legacyVariantKey);
            localStorage.removeItem(`${CACHE_HINT_KEY}:${variant}`);
          } catch {
            // Ignore cleanup errors
          }
        }
        return variantData;
      }
    }
  }

  return [];
}

export async function clearCachedFilesSnapshot(
  channelId?: string | null
): Promise<void> {
  const { idbKey, hintKey, legacyKey } = cacheKeysFor(channelId);
  if (typeof localStorage !== "undefined") {
    try {
      localStorage.removeItem(hintKey);
      localStorage.removeItem(legacyKey);
    } catch {
      // Ignore localStorage cleanup errors
    }
  }
  if (!hasIndexedDb()) return;
  try {
    await withIdbStore("readwrite", (store) => store.delete(idbKey));
  } catch (err) {
    logger.warn(
      "[localIndexCache] Failed to clear snapshot from IndexedDB:",
      err
    );
  }
}

