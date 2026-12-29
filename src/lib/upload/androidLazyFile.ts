export interface AndroidLazyUploadSource {
  androidLazyId: string;
  name: string;
  size: number;
  type: string;
}

interface RawPickedEntry {
  id?: unknown;
  name?: unknown;
  size?: unknown;
  mime?: unknown;
}

interface AndroidPickerBridge {
  pickFiles: () => boolean;
  readChunk: (id: string, offset: number, length: number) => string;
  releaseFile: (id: string) => void;
}

function getBridge(): AndroidPickerBridge | null {
  if (typeof window === "undefined") return null;
  const bridge = (window as unknown as { TeleDriveAndroidPicker?: AndroidPickerBridge })
    .TeleDriveAndroidPicker;
  if (
    bridge &&
    typeof bridge.pickFiles === "function" &&
    typeof bridge.readChunk === "function" &&
    typeof bridge.releaseFile === "function"
  ) {
    return bridge;
  }
  return null;
}

export function isAndroidLazyPickerAvailable(): boolean {
  return getBridge() !== null;
}

export function isAndroidLazyUploadSource(
  value: unknown
): value is AndroidLazyUploadSource {
  return (
    typeof value === "object" &&
    value !== null &&
    "androidLazyId" in value &&
    typeof (value as { androidLazyId?: unknown }).androidLazyId === "string" &&
    (value as { androidLazyId: string }).androidLazyId.length > 0
  );
}

function decodeBase64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

/**
 * Opens the native Android document/gallery picker and resolves immediately
 * with lightweight URI handle metadata (no upfront file copying).
 */
export function pickAndroidFilesLazy(): Promise<AndroidLazyUploadSource[]> {
  const bridge = getBridge();
  if (!bridge) return Promise.resolve([]);

  return new Promise<AndroidLazyUploadSource[]>((resolve, reject) => {
    const onPicked = (event: Event) => {
      window.removeEventListener("teledrive:android-files-picked", onPicked);
      const detail = (event as CustomEvent<{ files?: RawPickedEntry[] }>).detail;
      const raw = Array.isArray(detail?.files) ? detail.files : [];
      const results: AndroidLazyUploadSource[] = [];
      for (const entry of raw) {
        if (typeof entry?.id !== "string" || !entry.id) continue;
        results.push({
          androidLazyId: entry.id,
          name: typeof entry.name === "string" && entry.name ? entry.name : "file",
          size: typeof entry.size === "number" && Number.isFinite(entry.size) ? entry.size : 0,
          type:
            typeof entry.mime === "string" && entry.mime
              ? entry.mime
              : "application/octet-stream",
        });
      }
      resolve(results);
    };

    window.addEventListener("teledrive:android-files-picked", onPicked);
    try {
      const launched = bridge.pickFiles();
      if (!launched) {
        window.removeEventListener("teledrive:android-files-picked", onPicked);
        resolve([]);
      }
    } catch (err) {
      window.removeEventListener("teledrive:android-files-picked", onPicked);
      reject(err);
    }
  });
}

/**
 * Reads a byte range lazily from a previously picked Android `content://` URI
 * handle via the native ContentResolver bridge without buffering the whole file.
 */
export async function readAndroidLazyChunk(
  id: string,
  offset: number,
  length: number
): Promise<Uint8Array> {
  const bridge = getBridge();
  if (!bridge) {
    throw new Error("Android lazy file picker bridge unavailable.");
  }
  const b64 = bridge.readChunk(id, offset, length);
  if (!b64) {
    throw new Error("Could not read selected file chunk from Android storage.");
  }
  return decodeBase64ToBytes(b64);
}

/**
 * Releases a native Android `content://` URI handle after upload completes or
 * is cancelled. Do NOT call on pause/error so resume/retry still works.
 */
export function releaseAndroidLazyFile(id: string): void {
  try {
    getBridge()?.releaseFile(id);
  } catch {
    // Best-effort cleanup.
  }
}
