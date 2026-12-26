import { invoke } from "@tauri-apps/api/core";
import { appLocalDataDir, join } from "@tauri-apps/api/path";
import { toast } from "sonner";
import i18n from "@/i18n";
import { logger } from "@/lib/logger";
import { getPlatform } from "@/lib/platform";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import { getOfflineFilePath, isCachedOffline } from "@/lib/storage/offlineStorage";
import type { TeleFile } from "@/lib/types";

const DIRECTORY_MIMES = new Set(["inode/directory", "application/x-directory"]);
const preparingIds = new Set<string>();

export type NativeDragOutOutcome =
  | "started"
  | "preparing"
  | "unsupported"
  | "empty"
  | "error";

export function isNativeDragOutSupported(): boolean {
  return isTauriRuntime() && getPlatform() === "desktop";
}

export function sanitizeDragOutFilename(rawName: string): string {
  const safe = rawName.replace(/[/\\?%*:|"<>]/g, "_").trim();
  return safe || "file";
}

/**
 * Checks whether a TeleFile is already cached locally (in `preview_cache` or
 * `offline_files`). When cached, stages a hard-link/copy under its clean
 * original filename and returns that path. Returns `null` if not cached yet.
 */
export async function resolveStagedLocalPathForDrag(
  file: TeleFile
): Promise<string | null> {
  if (DIRECTORY_MIMES.has(file.mime)) return null;

  const safeName = sanitizeDragOutFilename(file.name);
  const expectedPlainSize = file.enc?.plainSize ?? file.size;
  let sourcePath: string | null = await invoke<string | null>("check_preview_cache", {
    fileName: `${file.id}_${safeName}`,
    expectedSize: expectedPlainSize > 0 ? expectedPlainSize : null,
  }).catch(() => null);

  if (!sourcePath && (await isCachedOffline(file.id))) {
    sourcePath = await getOfflineFilePath(file.id).catch(() => null);
  }

  if (!sourcePath) return null;

  return invoke<string>("stage_file_for_drag", {
    sourcePath,
    fileName: safeName,
    fileId: file.id,
  });
}

async function prepareFileInPreviewCache(file: TeleFile): Promise<string | null> {
  if (preparingIds.has(file.id)) return null;
  preparingIds.add(file.id);

  const safeName = sanitizeDragOutFilename(file.name);
  const toastId = toast.loading(
    i18n.t("files:browser.dragOut.preparing", {
      name: file.name,
      defaultValue: `Preparing "${file.name}" for drag-out…`,
    })
  );

  try {
    const cacheDir = await appLocalDataDir();
    const targetPath = await join(cacheDir, "preview_cache", `${file.id}_${safeName}`);
    const { streamFileToLocalPath } = await import("@/lib/telegram/downloader");
    await streamFileToLocalPath(
      file.channelId,
      file.messageId,
      targetPath,
      undefined,
      undefined,
      file.size,
      {
        segments: file.segments,
        enc: file.enc,
        plainSize: file.enc?.plainSize ?? file.size,
      }
    );

    const staged = await invoke<string>("stage_file_for_drag", {
      sourcePath: targetPath,
      fileName: safeName,
      fileId: file.id,
    });

    toast.success(
      i18n.t("files:browser.dragOut.ready", {
        name: file.name,
        defaultValue: `"${file.name}" is ready — drag it out again to drop onto your desktop.`,
      }),
      { id: toastId }
    );
    return staged;
  } catch (err) {
    logger.warn("[nativeDragOut] Failed to prepare file for drag-out:", err);
    toast.error(
      i18n.t("files:browser.dragOut.failed", {
        name: file.name,
        defaultValue: `Could not prepare "${file.name}" for drag-out.`,
      }),
      { id: toastId }
    );
    return null;
  } finally {
    preparingIds.delete(file.id);
  }
}

/**
 * Initiates a native OS drag-out session for already-cached files, or stages
 * uncached files into `preview_cache` in the background so the next drag
 * drops directly onto Finder, Explorer, or Linux file managers.
 */
export async function triggerNativeDragOut(
  rawFiles: readonly TeleFile[]
): Promise<NativeDragOutOutcome> {
  if (!isNativeDragOutSupported()) return "unsupported";

  const files = rawFiles.filter((f) => !DIRECTORY_MIMES.has(f.mime));
  if (files.length === 0) return "empty";

  try {
    const resolved = await Promise.all(
      files.map(async (file) => ({
        file,
        stagedPath: await resolveStagedLocalPathForDrag(file).catch(() => null),
      }))
    );

    const missing = resolved.filter((r) => !r.stagedPath).map((r) => r.file);
    if (missing.length > 0) {
      for (const file of missing) {
        void prepareFileInPreviewCache(file);
      }
      return "preparing";
    }

    const paths = resolved
      .map((r) => r.stagedPath)
      .filter((p): p is string => Boolean(p));
    if (paths.length === 0) return "empty";

    await invoke("start_native_file_drag", { paths });
    return "started";
  } catch (err) {
    logger.warn("[nativeDragOut] Native drag-out failed:", err);
    toast.error(
      i18n.t("files:browser.dragOut.failed", {
        name: files[0].name,
        defaultValue: `Could not drag "${files[0].name}" out of the window.`,
      })
    );
    return "error";
  }
}
