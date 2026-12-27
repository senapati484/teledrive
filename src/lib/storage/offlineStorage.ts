import { appLocalDataDir, join } from "@tauri-apps/api/path";
import { logger } from "@/lib/logger";
import { readFile, remove, mkdir, exists } from "@tauri-apps/plugin-fs";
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
  await streamFileToLocalPath(channelId, messageId, localPath, onProgress, undefined, 0, options);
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
  return await Promise.all(
    files.map(async (file) => {
      // Folders/directories cannot be cached offline
      if (file.mime === "inode/directory" || file.mime === "application/x-directory") {
        return file;
      }
      
      const cached = await isCachedOffline(file.id);
      const localWanted =
        Boolean(file.offline) ||
        Boolean(file.channelId && getLocalOfflineIds(file.channelId).has(file.id));
      if (cached) {
        if (file.channelId) {
          setFileOfflineLocal(file.channelId, file.id, true);
        }
        if (!file.offline) {
          return { ...file, offline: true };
        }
      } else {
        if (localWanted) {
          // It's marked offline locally but missing from disk. If online, trigger background caching.
          if (typeof navigator !== "undefined" && navigator.onLine && file.channelId && file.messageId && file.messageId !== 0) {
            logger.log(`[offlineStorage] Background syncing missing offline file: ${file.name}`);
            cacheFileOffline(file.channelId, file.messageId, file.id).catch((err) => {
              logger.warn(`[offlineStorage] Background sync failed for ${file.name}:`, err);
            });
          }
          if (!file.offline) {
            return { ...file, offline: true };
          }
        }
      }
      return file;
    })
  );
}
