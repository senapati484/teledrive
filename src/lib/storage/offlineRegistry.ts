import { canonicalChannelId } from "../telegram/peerId";

const STORAGE_PREFIX = "teledrive_offline_ids:";

function storageKey(channelId: string): string {
  return `${STORAGE_PREFIX}${canonicalChannelId(channelId)}`;
}

/**
 * Returns the set of file IDs explicitly marked available offline on THIS
 * device for the given storage channel. Never synced to Telegram.
 */
export function getLocalOfflineIds(channelId?: string | null): Set<string> {
  if (!channelId || typeof localStorage === "undefined") return new Set();
  try {
    const raw = localStorage.getItem(storageKey(channelId));
    if (!raw) return new Set();
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return new Set();
    return new Set(parsed.filter((id): id is string => typeof id === "string" && id.length > 0));
  } catch {
    return new Set();
  }
}

export function setLocalOfflineIds(channelId: string, ids: Iterable<string>): void {
  if (!channelId || typeof localStorage === "undefined") return;
  try {
    const list = [...new Set(ids)].filter((id) => typeof id === "string" && id.length > 0);
    const key = storageKey(channelId);
    if (list.length === 0) {
      localStorage.removeItem(key);
    } else {
      localStorage.setItem(key, JSON.stringify(list));
    }
  } catch {
    // Ignore localStorage quota or restricted environments.
  }
}

export function setFileOfflineLocal(
  channelId: string,
  fileId: string,
  offline: boolean,
): void {
  if (!channelId || !fileId) return;
  const ids = getLocalOfflineIds(channelId);
  if (offline) {
    ids.add(fileId);
  } else {
    ids.delete(fileId);
  }
  setLocalOfflineIds(channelId, ids);
}
