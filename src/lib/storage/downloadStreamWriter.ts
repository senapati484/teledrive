import { invoke } from "@tauri-apps/api/core";
import { logger } from "@/lib/logger";

const textEncoder = new TextEncoder();
let rawChunkIpcUnsupported = false;

/** Resets cached raw binary IPC capability detection (intended for tests). */
export function resetRawChunkIpcForTests(): void {
  rawChunkIpcUnsupported = false;
}

function isContentUri(path: string): boolean {
  return path.startsWith("content://");
}

function isRawIpcTransportUnsupportedError(err: unknown): boolean {
  const msg = String(err instanceof Error ? err.message : err ?? "").toLowerCase();
  return (
    msg.includes("unexpected invoke body") ||
    msg.includes("expected raw binary payload") ||
    msg.includes("unknown command") ||
    msg.includes("not found") ||
    msg.includes("not allowed")
  );
}

/** Encodes bytes to RFC 4648 base64 with maximum performance and no call stack overflow. */
export function uint8ToBase64(bytes: Uint8Array): string {
  if (bytes.byteLength === 0) return "";
  if (typeof Buffer !== "undefined") {
    return Buffer.from(bytes.buffer, bytes.byteOffset, bytes.byteLength).toString("base64");
  }
  const SLICE = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += SLICE) {
    binary += String.fromCharCode(...bytes.subarray(i, i + SLICE));
  }
  return btoa(binary);
}

async function writeChunkBase64(
  targetPath: string,
  chunk: Uint8Array,
  append: boolean
): Promise<void> {
  await invoke("write_file_chunk", {
    path: targetPath,
    dataB64: uint8ToBase64(chunk),
    append,
    done: false,
    sync: false,
  });
}

/**
 * Writes one download chunk without keeping the whole file in memory.
 * Local paths use raw binary Tauri IPC (`write_file_chunk_raw`) with automatic
 * single-shot fallback to base64 if a WebView host rejects raw binary bodies;
 * Android SAF `content://` URIs stream directly via base64 through the native FD pool.
 */
export async function writeDownloadChunk(
  targetPath: string,
  chunk: Uint8Array,
  append: boolean
): Promise<void> {
  if (isContentUri(targetPath) || rawChunkIpcUnsupported) {
    await writeChunkBase64(targetPath, chunk, append);
    return;
  }

  try {
    await invoke("write_file_chunk_raw", chunk, {
      headers: {
        "x-file-path-b64": uint8ToBase64(textEncoder.encode(targetPath)),
        "x-append": append ? "1" : "0",
      },
    });
  } catch (err) {
    if (isRawIpcTransportUnsupportedError(err)) {
      rawChunkIpcUnsupported = true;
      await writeChunkBase64(targetPath, chunk, append);
      return;
    }
    throw err;
  }
}

/** Commits the temp file or flushes/closes the open Android SAF file descriptor. */
export async function finalizeDownloadFile(targetPath: string): Promise<void> {
  await invoke("write_file_chunk", {
    path: targetPath,
    data: [],
    append: true,
    done: true,
    sync: true,
  });
}

/** Drops partial data so a cancelled/failed download leaves no file behind. */
export async function discardDownloadFile(targetPath: string): Promise<void> {
  try {
    await invoke("write_file_chunk", {
      path: targetPath,
      data: [],
      append: true,
      discard: true,
    });
  } catch (err) {
    logger.warn(
      "[downloadStreamWriter] Failed to discard partial download:",
      err
    );
  }
}
