import { invoke } from "@tauri-apps/api/core";
import { getPlatform } from "@/lib/platform";
import { isTauriRuntime } from "@/lib/runtime/bridge";

export interface IosLazyPhotoHandle {
  iosLazyId: string;
  name: string;
  /** `-1` until `prepareIosLazyPhoto()` lazily resolves exact byte size. */
  size: number;
  type: string;
}

export interface IosPreparedLazyPhoto {
  path: string;
  size: number;
  name: string;
  mime: string;
}

interface RawIosPickedPhoto {
  id: string;
  name: string;
  mime: string;
}

export function isIosLazyPickerAvailable(): boolean {
  return isTauriRuntime() && getPlatform() === "ios";
}

export function isIosLazyUploadSource(
  value: unknown
): value is IosLazyPhotoHandle {
  return (
    typeof value === "object" &&
    value !== null &&
    "iosLazyId" in value &&
    typeof (value as { iosLazyId?: unknown }).iosLazyId === "string" &&
    (value as { iosLazyId: string }).iosLazyId.length > 0
  );
}

/**
 * Opens the native iOS PHPickerViewController and dismisses immediately on Done,
 * returning lightweight handle IDs with zero upfront copying or HEIC transcoding.
 */
export async function pickIosPhotosLazy(): Promise<IosLazyPhotoHandle[]> {
  if (!isIosLazyPickerAvailable()) return [];
  const raw = await invoke<RawIosPickedPhoto[]>("ios_pick_photos_lazy");
  if (!Array.isArray(raw)) return [];
  return raw
    .filter((entry) => typeof entry?.id === "string" && entry.id.length > 0)
    .map((entry) => ({
      iosLazyId: entry.id,
      name: entry.name || "media",
      size: -1,
      type: entry.mime || "application/octet-stream",
    }));
}

/**
 * Lazily stages a single selected photo into an APFS-cloned temp file right
 * before its upload slot begins streaming via `read_file_chunk`.
 */
export async function prepareIosLazyPhoto(
  id: string
): Promise<IosPreparedLazyPhoto> {
  return await invoke<IosPreparedLazyPhoto>("ios_prepare_lazy_photo", { id });
}

/**
 * Releases the NSItemProvider reference and deletes the staged temp file.
 * Call only on upload completion or cancellation — NOT on pause/error.
 */
export function releaseIosLazyPhoto(id: string): void {
  if (!id || !isIosLazyPickerAvailable()) return;
  void invoke("ios_release_lazy_photo", { id }).catch(() => {});
}
