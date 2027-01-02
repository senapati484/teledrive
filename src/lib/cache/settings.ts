import { invoke } from "@tauri-apps/api/core";
import { isMobilePlatform } from "../platform";
import { isTauriRuntime } from "../runtime/bridge";
import { canonicalChannelId } from "../telegram/peerId";

export interface DiskCacheSettings {
  enabled: boolean;
  maxSizeMb: number;
  cacheDir: string;
}

export interface DiskCacheStats {
  usedBytes: number;
  fileCount: number;
  previewUsedBytes: number;
  previewFileCount: number;
  cacheDir: string;
}

const UNSUPPORTED_SETTINGS: DiskCacheSettings = {
  enabled: false,
  maxSizeMb: 1024,
  cacheDir: "",
};

const UNSUPPORTED_STATS: DiskCacheStats = {
  usedBytes: 0,
  fileCount: 0,
  previewUsedBytes: 0,
  previewFileCount: 0,
  cacheDir: "",
};

export function isDiskCacheSupported(): boolean {
  return isTauriRuntime() && !isMobilePlatform();
}

export function buildCacheScope(
  accountId?: string | null,
  channelId?: string | null
): string {
  const acct = (accountId ?? "").trim();
  const rawChan = (channelId ?? "").trim();
  const chan = rawChan && rawChan !== "0" ? canonicalChannelId(rawChan) : "";
  if (!acct || !chan) return "";
  return `${acct}::${chan}`;
}

export async function getCacheSettings(): Promise<DiskCacheSettings> {
  if (!isDiskCacheSupported()) return { ...UNSUPPORTED_SETTINGS };
  return invoke<DiskCacheSettings>("get_cache_settings");
}

export async function setCacheSettings(
  settings: DiskCacheSettings
): Promise<DiskCacheSettings> {
  if (!isDiskCacheSupported()) return { ...UNSUPPORTED_SETTINGS };
  return invoke<DiskCacheSettings>("set_cache_settings", { settings });
}

export async function clearDiskCache(): Promise<DiskCacheStats> {
  if (!isDiskCacheSupported()) return { ...UNSUPPORTED_STATS };
  return invoke<DiskCacheStats>("clear_cache");
}

export async function getCacheStats(): Promise<DiskCacheStats> {
  if (!isDiskCacheSupported()) return { ...UNSUPPORTED_STATS };
  return invoke<DiskCacheStats>("get_cache_stats");
}
