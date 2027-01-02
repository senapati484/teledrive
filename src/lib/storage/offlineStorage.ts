import { invoke } from "@tauri-apps/api/core";
import { appLocalDataDir, join } from "@tauri-apps/api/path";
import { logger } from "@/lib/logger";
import { readDir, readFile, remove, mkdir, exists } from "@tauri-apps/plugin-fs";
import { isWebRuntime } from "../runtime/bridge";
import {
  streamFileToLocalPath,
  type DownloadFileOptions,
} from "../telegram/downloader";
import { TeleFile } from "../types";
import { getLocalOfflineIds, setFileOfflineLocal } from "./offlineRegistry";

/**
 * Returns the resolved local filesystem path for a cached offline file.
 */
export async function getOfflineFilePath(fileId: string): Promise<string> {
  if (
    !fileId ||
    fileId.length > 128 ||
    fileId === "." ||
    fileId === ".." ||
    fileId.includes("..") ||
    /[/\\\0\u0001-\u001f\u007f]/.test(fileId)
  ) {
    throw new Error("Invalid offline file identifier.");
  }
  const dataDir = await appLocalDataDir();
  const offlineDir = await join(dataDir, "offline_files");
  
  // Ensure the directory exists
  try {
    const dirExists = await exists(offlineDir);
    if (!dirExists) {
      await mkdir(offlineDir, { recursive: true });
    }
  } catch {
    // If exists checks fail, attempt to make directory anyway
    try {
      await mkdir(offlineDir, { recursive: true });
    } catch {
      // Ignored
    }
  }

  return await join(offlineDir, `offline_${fileId}`);
}

/**
 * Saves a Telegram file's contents to local cache for offline access.
 */
export async function cacheFileOffline(
  channelId: string,
  messageId: number,
  fileId: string,
  onProgress?: (progress: number) => void,
  options?: DownloadFileOptions
): Promise<void> {
  const localPath = await getOfflineFilePath(fileId);
  const expectedSize = options?.plainSize ?? options?.enc?.plainSize ?? 0;
  await streamFileToLocalPath(
    channelId,
    messageId,
    localPath,
    onProgress,
    undefined,
    expectedSize,
    options
  );
}

/**
 * Removes a file's offline local cache.
 */
export async function removeOfflineCache(fileId: string): Promise<void> {
  try {
    const localPath = await getOfflineFilePath(fileId);
    const fileExists = await exists(localPath);
    if (fileExists) {
      await remove(localPath);
    }
  } catch (err) {
    logger.warn(`[offlineStorage] Failed to delete local offline cache for ${fileId}:`, err);
  }
}

/**
 * Reads the cached offline file contents from local storage.
 */
export async function readOfflineCache(fileId: string): Promise<Uint8Array> {
  const localPath = await getOfflineFilePath(fileId);
  return await readFile(localPath);
}

/**
 * Reads only the leading `maxBytes` of a cached offline file via Rust
 * (`read_file_prefix`), avoiding loading giant offline logs/code into RAM.
 */
export async function readOfflineCachePrefix(
  fileId: string,
  maxBytes: number
): Promise<Uint8Array> {
  const localPath = await getOfflineFilePath(fileId);
  const res = await invoke<ArrayBuffer | Uint8Array>("read_file_prefix", {
    path: localPath,
    maxBytes,
  });
  return res instanceof Uint8Array ? res : new Uint8Array(res);
}

/**
 * Check if a file actually exists in the local offline cache.
 */
export async function isCachedOffline(fileId: string): Promise<boolean> {
  try {
    const localPath = await getOfflineFilePath(fileId);
    return await exists(localPath);
  } catch {
    return false;
  }
}

/**
 * Synchronizes the offline metadata flags with the actual files present in the local cache.
 * - If a file is cached on disk, it ensures `offline: true`.
 * - If a file is marked offline but missing from disk, and the client is online, it downloads it in the background.
 */
export async function syncOfflineStatusWithDisk(files: TeleFile[]): Promise<TeleFile[]> {
  if (isWebRuntime()) return files;
  // Resolve offline directory and list existing files in a single IPC pass
  // instead of firing 3-4 parallel FS IPC calls + JSON.parse per file.
  let cachedIdsOnDisk = new Set<string>();
  try {
    const dataDir = await appLocalDataDir();
    const offlineDir = await join(dataDir, "offline_files");
    const dirExists = await exists(offlineDir).catch(() => false);
    if (dirExists) {
      const entries = await readDir(offlineDir);
      for (const entry of entries) {
        if (entry.name && entry.name.startsWith("offline_")) {
          cachedIdsOnDisk.add(entry.name.slice("offline_".length));
        }
      }
    }
  } catch {
    cachedIdsOnDisk = new Set<string>();
  }

  const wantedByChannel = new Map<string, Set<string>>();
  const getWantedSet = (channelId: string): Set<string> => {
    let set = wantedByChannel.get(channelId);
    if (!set) {
      set = getLocalOfflineIds(channelId);
      wantedByChannel.set(channelId, set);
    }
    return set;
  };

  let anyChanged = false;
  const result = files.map((file) => {
    if (file.mime === "inode/directory" || file.mime === "application/x-directory") {
      return file;
    }

    const cached = cachedIdsOnDisk.has(file.id);
    const localWanted =
      Boolean(file.offline) ||
      Boolean(file.channelId && getWantedSet(file.channelId).has(file.id));
    if (cached) {
      if (file.channelId && !getWantedSet(file.channelId).has(file.id)) {
        setFileOfflineLocal(file.channelId, file.id, true);
        getWantedSet(file.channelId).add(file.id);
      }
      if (!file.offline) {
        anyChanged = true;
        return { ...file, offline: true };
      }
    } else if (localWanted) {
      // It's marked offline locally but missing from disk. If online, trigger background caching.
      if (
        typeof navigator !== "undefined" &&
        navigator.onLine &&
        file.channelId &&
        file.messageId &&
        file.messageId !== 0
      ) {
        logger.log(`[offlineStorage] Background syncing missing offline file: ${file.name}`);
        cacheFileOffline(file.channelId, file.messageId, file.id, undefined, {
          segments: file.segments,
          enc: file.enc,
          plainSize: file.enc?.plainSize ?? file.size,
        }).catch((err) => {
          logger.warn(`[offlineStorage] Background sync failed for ${file.name}:`, err);
        });
      }
      if (!file.offline) {
        anyChanged = true;
        return { ...file, offline: true };
      }
    }
    return file;
  });

  return anyChanged ? result : files;
}
