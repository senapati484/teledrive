import type { TeleFile } from "@/lib/types";
import { getFileCategory, isBackupItem } from "./fileHelpersSafe";

export type StorageSegmentKey = "videos" | "photos" | "documents" | "audio" | "other";

export interface StorageSegment {
  key: StorageSegmentKey;
  labelKey: string;
  fallbackLabel: string;
  bytes: number;
  count: number;
  percent: number;
  barWidthPercent: number;
  /** Light / dark bar & legend dot colors (desaturated in dark mode for AMOLED comfort). */
  colorClass: string;
  dotClass: string;
  targetPath: string;
}

export interface StorageBreakdown {
  totalBytes: number;
  totalFiles: number;
  segments: StorageSegment[];
}

export function isFolderFile(file: TeleFile): boolean {
  return (
    file.mime === "inode/directory" ||
    file.mime === "application/x-directory"
  );
}

export function normalizeVirtualFolder(path: string | undefined): string {
  if (!path || path === "/") return "/";
  const trimmed = path.replace(/\/+$/, "");
  return trimmed.startsWith("/") ? trimmed : `/${trimmed}`;
}

export function getFullFolderPath(folder: TeleFile): string {
  const parent = normalizeVirtualFolder(folder.folderPath);
  return parent === "/" ? `/${folder.name}` : `${parent}/${folder.name}`;
}

export function isGalleryMedia(file: TeleFile): boolean {
  if (isFolderFile(file) || file.trashed || file.archived) return false;
  const category = getFileCategory(file.name, file.mime);
  return category === "Images" || category === "Videos";
}

export function isGalleryPhoto(file: TeleFile): boolean {
  if (isFolderFile(file) || file.trashed || file.archived) return false;
  return getFileCategory(file.name, file.mime) === "Images";
}

export function isGalleryVideo(file: TeleFile): boolean {
  if (isFolderFile(file) || file.trashed || file.archived) return false;
  return getFileCategory(file.name, file.mime) === "Videos";
}

/**
 * Single-pass O(n) storage breakdown across non-trashed files.
 * Folders are excluded from file counts and byte totals.
 */
export function computeStorageBreakdown(files: TeleFile[]): StorageBreakdown {
  const buckets: Record<StorageSegmentKey, { bytes: number; count: number }> = {
    videos: { bytes: 0, count: 0 },
    photos: { bytes: 0, count: 0 },
    documents: { bytes: 0, count: 0 },
    audio: { bytes: 0, count: 0 },
    other: { bytes: 0, count: 0 },
  };

  let totalBytes = 0;
  let totalFiles = 0;

  for (let i = 0; i < files.length; i++) {
    const file = files[i];
    if (file.trashed || isFolderFile(file)) continue;
    const size = Math.max(0, Number(file.enc?.plainSize ?? file.size) || 0);
    totalBytes += size;
    totalFiles += 1;

    const category = getFileCategory(file.name, file.mime);
    if (category === "Videos") {
      buckets.videos.bytes += size;
      buckets.videos.count += 1;
    } else if (category === "Images") {
      buckets.photos.bytes += size;
      buckets.photos.count += 1;
    } else if (category === "Documents") {
      buckets.documents.bytes += size;
      buckets.documents.count += 1;
    } else if (category === "Audio") {
      buckets.audio.bytes += size;
      buckets.audio.count += 1;
    } else {
      buckets.other.bytes += size;
      buckets.other.count += 1;
    }
  }

  const meta: Array<{
    key: StorageSegmentKey;
    labelKey: string;
    fallbackLabel: string;
    colorClass: string;
    dotClass: string;
    targetPath: string;
  }> = [
    {
      key: "photos",
      labelKey: "home.storage.photos",
      fallbackLabel: "Photos",
      colorClass: "bg-[#0b57d0] dark:bg-[#a8c7fa]",
      dotClass: "bg-[#0b57d0] dark:bg-[#a8c7fa]",
      targetPath: "/drive/gallery?tab=photos",
    },
    {
      key: "videos",
      labelKey: "home.storage.videos",
      fallbackLabel: "Videos",
      colorClass: "bg-[#a142f4] dark:bg-[#d7aefb]",
      dotClass: "bg-[#a142f4] dark:bg-[#d7aefb]",
      targetPath: "/drive/gallery?tab=videos",
    },
    {
      key: "documents",
      labelKey: "home.storage.documents",
      fallbackLabel: "Documents",
      colorClass: "bg-[#1e8e3e] dark:bg-[#81c995]",
      dotClass: "bg-[#1e8e3e] dark:bg-[#81c995]",
      targetPath: "/drive/my-drive",
    },
    {
      key: "audio",
      labelKey: "home.storage.audio",
      fallbackLabel: "Audio",
      colorClass: "bg-[#f9ab00] dark:bg-[#fdd663]",
      dotClass: "bg-[#f9ab00] dark:bg-[#fdd663]",
      targetPath: "/drive/my-drive",
    },
    {
      key: "other",
      labelKey: "home.storage.other",
      fallbackLabel: "Other",
      colorClass: "bg-[#444746] dark:bg-[#8e918f]",
      dotClass: "bg-[#444746] dark:bg-[#8e918f]",
      targetPath: "/drive/my-drive",
    },
  ];

  const segments: StorageSegment[] = meta.map((m) => {
    const b = buckets[m.key];
    const ratio = totalBytes > 0 ? (b.bytes / totalBytes) * 100 : 0;
    return {
      ...m,
      bytes: b.bytes,
      count: b.count,
      percent: Math.round(ratio),
      barWidthPercent: ratio,
    };
  });

  return { totalBytes, totalFiles, segments };
}

/**
 * Single-pass O(n) direct child counts keyed by normalized folder path.
 * Excludes trashed and archived items so folder badges reflect visible contents.
 */
export function computeFolderItemCounts(files: TeleFile[]): Map<string, number> {
  const counts = new Map<string, number>();
  for (let i = 0; i < files.length; i++) {
    const file = files[i];
    if (file.trashed || file.archived) continue;
    const parent = normalizeVirtualFolder(file.folderPath);
    counts.set(parent, (counts.get(parent) ?? 0) + 1);
  }
  return counts;
}

export interface MediaDateGroup {
  key: string;
  label: string;
  items: TeleFile[];
}

function startOfDay(date: Date): number {
  return new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime();
}

/**
 * Groups gallery items into Google Photos-style sticky timeline buckets
 * (`Today`, `Yesterday`, `This week`, `<Month Year>`, `Earlier`).
 */
export function groupMediaByDate(
  items: TeleFile[],
  options?: {
    nowMs?: number;
    todayLabel?: string;
    yesterdayLabel?: string;
    thisWeekLabel?: string;
    earlierLabel?: string;
    locale?: string;
  }
): MediaDateGroup[] {
  const now = new Date(options?.nowMs ?? Date.now());
  const todayStart = startOfDay(now);
  const yesterdayStart = todayStart - 86_400_000;
  const weekStart = todayStart - 6 * 86_400_000;
  const monthFormatter = new Intl.DateTimeFormat(options?.locale || undefined, {
    month: "long",
    year: "numeric",
  });

  const sorted = [...items].sort((a, b) => (b.uploadedAt || 0) - (a.uploadedAt || 0));
  const groups: MediaDateGroup[] = [];
  const indexByKey = new Map<string, number>();

  for (let i = 0; i < sorted.length; i++) {
    const item = sorted[i];
    const ts = item.uploadedAt || 0;
    let key: string;
    let label: string;

    if (ts <= 0) {
      key = "earlier";
      label = options?.earlierLabel ?? "Earlier";
    } else if (ts >= todayStart) {
      key = "today";
      label = options?.todayLabel ?? "Today";
    } else if (ts >= yesterdayStart) {
      key = "yesterday";
      label = options?.yesterdayLabel ?? "Yesterday";
    } else if (ts >= weekStart) {
      key = "this-week";
      label = options?.thisWeekLabel ?? "This week";
    } else {
      const d = new Date(ts);
      key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}`;
      label = monthFormatter.format(d);
    }

    const existing = indexByKey.get(key);
    if (existing !== undefined) {
      groups[existing].items.push(item);
    } else {
      indexByKey.set(key, groups.length);
      groups.push({ key, label, items: [item] });
    }
  }

  return groups;
}

export interface GalleryAlbum {
  id: string;
  title: string;
  kind: "smart" | "folder";
  count: number;
  coverFile: TeleFile;
  items: TeleFile[];
  folderPath?: string;
}

/**
 * Builds smart albums (Videos, Favorites, From Telegram, Screenshots) plus
 * folder-based albums from all visible gallery media in a single pass.
 */
export function buildGalleryAlbums(
  files: TeleFile[],
  labels?: {
    videos?: string;
    favorites?: string;
    fromTelegram?: string;
    screenshots?: string;
    rootPhotos?: string;
  }
): GalleryAlbum[] {
  const videos: TeleFile[] = [];
  const favorites: TeleFile[] = [];
  const fromTelegram: TeleFile[] = [];
  const screenshots: TeleFile[] = [];
  const byFolder = new Map<string, TeleFile[]>();

  const media = files
    .filter((f) => isGalleryMedia(f) && !isBackupItem(f))
    .sort((a, b) => (b.uploadedAt || 0) - (a.uploadedAt || 0));

  for (let i = 0; i < media.length; i++) {
    const item = media[i];
    if (isGalleryVideo(item)) videos.push(item);
    if (item.starred) favorites.push(item);
    const folder = normalizeVirtualFolder(item.folderPath);
    if (folder === "/From Telegram" || folder.startsWith("/From Telegram/")) {
      fromTelegram.push(item);
    }
    if (/screenshot|screen shot|snip/i.test(item.name) || /screenshot/i.test(folder)) {
      screenshots.push(item);
    }
    const existing = byFolder.get(folder) ?? [];
    existing.push(item);
    byFolder.set(folder, existing);
  }

  const albums: GalleryAlbum[] = [];

  if (favorites.length > 0) {
    albums.push({
      id: "smart:favorites",
      title: labels?.favorites ?? "Starred",
      kind: "smart",
      count: favorites.length,
      coverFile: favorites[0],
      items: favorites,
    });
  }
  if (videos.length > 0) {
    albums.push({
      id: "smart:videos",
      title: labels?.videos ?? "Videos",
      kind: "smart",
      count: videos.length,
      coverFile: videos[0],
      items: videos,
    });
  }
  if (screenshots.length > 0) {
    albums.push({
      id: "smart:screenshots",
      title: labels?.screenshots ?? "Screenshots",
      kind: "smart",
      count: screenshots.length,
      coverFile: screenshots[0],
      items: screenshots,
    });
  }
  if (fromTelegram.length > 0) {
    albums.push({
      id: "smart:from-telegram",
      title: labels?.fromTelegram ?? "From Telegram",
      kind: "smart",
      count: fromTelegram.length,
      coverFile: fromTelegram[0],
      items: fromTelegram,
    });
  }

  const folderEntries = Array.from(byFolder.entries()).sort((a, b) => b[1].length - a[1].length);
  for (const [folderPath, items] of folderEntries) {
    if (folderPath === "/From Telegram") continue;
    const segments = folderPath.split("/").filter(Boolean);
    const title = segments.length > 0 ? segments[segments.length - 1] : (labels?.rootPhotos ?? "My Drive");
    albums.push({
      id: `folder:${folderPath}`,
      title,
      kind: "folder",
      count: items.length,
      coverFile: items[0],
      items,
      folderPath,
    });
  }

  return albums;
}
