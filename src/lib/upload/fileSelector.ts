import {
  addFilesToUploadQueue,
  enqueueNativePathsForUpload,
} from "./uploadManager";
import {
  isAndroidLazyPickerAvailable,
  pickAndroidFilesLazy,
} from "./androidLazyFile";
import {
  isIosLazyPickerAvailable,
  pickIosPhotosLazy,
} from "./iosLazyPhoto";
import { getPlatform } from "@/lib/platform";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import { logger } from "@/lib/logger";

/**
 * Triggers the standard HTML browser file picker and enqueues selected files for upload.
 * Appends the hidden input to document.body so WebKit/WKWebView and Chromium browsers
 * treat it as a trusted, connected DOM element without dismissing it prematurely.
 */
export async function triggerFilePicker(): Promise<void> {
  if (isTauriRuntime() && getPlatform() === "desktop") {
    try {
      const { open: tauriOpenDialog } = await import("@tauri-apps/plugin-dialog");
      const selected = await tauriOpenDialog({
        directory: false,
        multiple: true,
      });
      if (!selected) {
        return;
      }
      const paths = (Array.isArray(selected) ? selected : [selected]).filter(
        (p): p is string => typeof p === "string" && p.trim().length > 0
      );
      if (paths.length > 0) {
        await enqueueNativePathsForUpload(paths);
      }
      return;
    } catch (err) {
      logger.warn("[fileSelector] Native file dialog failed, falling back to HTML input:", err);
    }
  }

  if (isTauriRuntime() && getPlatform() === "android" && isAndroidLazyPickerAvailable()) {
    try {
      const picked = await pickAndroidFilesLazy();
      if (picked.length > 0) {
        addFilesToUploadQueue(picked);
      }
      return;
    } catch (err) {
      logger.warn("[fileSelector] Android lazy picker failed, falling back to HTML input:", err);
    }
  }

  return new Promise<void>((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;
    input.style.position = "fixed";
    input.style.top = "-9999px";
    input.style.left = "-9999px";
    input.style.opacity = "0";
    input.style.pointerEvents = "none";
    document.body.appendChild(input);

    let resolved = false;
    const cleanup = () => {
      if (!resolved) {
        resolved = true;
        if (input.parentNode) {
          input.parentNode.removeChild(input);
        }
        resolve();
      }
    };

    input.onchange = (e) => {
      const files = (e.target as HTMLInputElement).files;
      if (files && files.length > 0) {
        addFilesToUploadQueue(Array.from(files));
      }
      cleanup();
    };

    input.oncancel = () => {
      cleanup();
    };

    input.click();
  });
}

/**
 * Opens the native iOS PHPickerViewController (no upfront staging freeze, no
 * permission prompt required) and enqueues lightweight handles for lazy upload.
 */
export async function triggerPhotoPicker(): Promise<void> {
  if (isIosLazyPickerAvailable()) {
    try {
      const picked = await pickIosPhotosLazy();
      if (picked.length > 0) {
        addFilesToUploadQueue(picked);
      }
      return;
    } catch (err) {
      logger.warn("[fileSelector] iOS lazy PHPicker failed, falling back to HTML input:", err);
    }
  }

  return new Promise<void>((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.accept = "image/*,video/*";
    input.multiple = true;
    input.style.position = "fixed";
    input.style.top = "-9999px";
    input.style.left = "-9999px";
    input.style.opacity = "0";
    input.style.pointerEvents = "none";
    document.body.appendChild(input);

    let resolved = false;
    const cleanup = () => {
      if (!resolved) {
        resolved = true;
        if (input.parentNode) {
          input.parentNode.removeChild(input);
        }
        resolve();
      }
    };

    input.onchange = (e) => {
      const files = (e.target as HTMLInputElement).files;
      if (files && files.length > 0) {
        addFilesToUploadQueue(Array.from(files));
      }
      cleanup();
    };

    input.oncancel = () => {
      cleanup();
    };

    input.click();
  });
}

/**
 * Triggers the standard HTML browser directory picker and enqueues selected files for upload.
 * Recursively selects all files inside chosen folders.
 */
export async function triggerFolderPicker(): Promise<void> {
  if (isTauriRuntime() && getPlatform() === "desktop") {
    try {
      const { open: tauriOpenDialog } = await import("@tauri-apps/plugin-dialog");
      const selected = await tauriOpenDialog({
        directory: true,
        multiple: true,
      });
      if (!selected) {
        return;
      }
      const paths = (Array.isArray(selected) ? selected : [selected]).filter(
        (p): p is string => typeof p === "string" && p.trim().length > 0
      );
      if (paths.length > 0) {
        await enqueueNativePathsForUpload(paths);
      }
      return;
    } catch (err) {
      logger.warn("[fileSelector] Native folder dialog failed, falling back to HTML input:", err);
    }
  }

  return new Promise<void>((resolve) => {
    const input = document.createElement("input");
    input.type = "file";
    input.multiple = true;

    // Set folder select attributes for WebKit/Blink browsers
    input.setAttribute("webkitdirectory", "");
    input.setAttribute("directory", "");
    input.style.position = "fixed";
    input.style.top = "-9999px";
    input.style.left = "-9999px";
    input.style.opacity = "0";
    input.style.pointerEvents = "none";
    document.body.appendChild(input);

    let resolved = false;
    const cleanup = () => {
      if (!resolved) {
        resolved = true;
        if (input.parentNode) {
          input.parentNode.removeChild(input);
        }
        resolve();
      }
    };

    input.onchange = (e) => {
      const files = (e.target as HTMLInputElement).files;
      if (files && files.length > 0) {
        addFilesToUploadQueue(Array.from(files));
      }
      cleanup();
    };

    input.oncancel = () => {
      cleanup();
    };

    input.click();
  });
}
