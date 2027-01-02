import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import { logger } from "@/lib/logger";
import { isTauriRuntime } from "../runtime/bridge";
import { resolveChannelInputPeer } from "../storage/metadataStore";
import type { TeleFile } from "../types";
import {
  getActiveNativeCredentials,
  registerClientTeardownListener,
} from "./sessionState";
import {
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  registerNativeMediaStream,
} from "./nativeBackend";
import { resolveNativeChannelRef } from "./rpcClient";

export interface RegisteredMediaStream {
  streamId: string;
  url: string;
}

export interface LoopbackMediaStreamHandle {
  streamId: string;
  url: string;
  dispose: () => Promise<void>;
}

interface RangeRequestEvent {
  requestId: string;
  streamId: string;
  start: number;
  end: number;
}

interface RangeCancelEvent {
  requestId: string;
}

interface ActiveStreamMeta {
  file: TeleFile;
  cachedMedia?: any;
  cachedPeer?: any;
}

const MAX_CONCURRENT_REQUESTS_PER_STREAM = 2;
const activeStreams = new Map<string, ActiveStreamMeta>();
const activeRequests = new Map<string, { streamId: string; controller: AbortController }>();
let listenersPromise: Promise<void> | null = null;
let unlistenRequest: UnlistenFn | null = null;
let unlistenCancel: UnlistenFn | null = null;
let teardownRegistered = false;

function abortStreamRequests(streamId: string): void {
  for (const [reqId, entry] of activeRequests.entries()) {
    if (entry.streamId === streamId) {
      entry.controller.abort();
      activeRequests.delete(reqId);
    }
  }
}

function abortAllMediaStreamRequests(): void {
  activeStreams.clear();
  for (const entry of activeRequests.values()) {
    entry.controller.abort();
  }
  activeRequests.clear();
}

/**
 * Returns true when a file can be streamed directly over the local loopback
 * HTTP `206 Partial Content` server without downloading the full file first.
 *
 * Encrypted and multi-segment files stay on the existing disk-cache streaming
 * path so AES-CTR decryption and segment stitching remain exact.
 */
export function canUseLoopbackMediaStream(
  file: Pick<TeleFile, "size" | "messageId" | "enc" | "segments">,
  isTauri = isTauriRuntime(),
  nativeRust = getMtprotoBackendMode() === "rust"
): boolean {
  if (!isTauri) return false;
  if (!Number.isFinite(file.size) || file.size <= 0) return false;
  if (!Number.isFinite(file.messageId) || file.messageId <= 0) return false;
  // Native Rust `stream_plaintext_range` supports both multi-segment and TDE1 E2EE HTTP 206 seeking.
  if (nativeRust) return true;
  if (file.enc) return false;
  if (Array.isArray(file.segments) && file.segments.length > 1) return false;
  return true;
}

async function sendChunk(
  requestId: string,
  bytes: Uint8Array,
  done: boolean
): Promise<void> {
  await invoke("push_media_stream_chunk", bytes, {
    headers: {
      "x-request-id": requestId,
      "x-done": done ? "1" : "0",
    },
  });
}

async function handleRangeRequest(payload: RangeRequestEvent): Promise<void> {
  const { requestId, streamId, start, end } = payload;
  const meta = activeStreams.get(streamId);
  if (!meta) {
    try {
      await invoke("push_media_stream_error", { requestId, message: "Stream closed." });
    } catch {
      // ignore
    }
    return;
  }

  // Cap overlapping range requests per stream so scrubbing cancels superseded fetches.
  let sameStreamCount = 0;
  let oldestReqId: string | null = null;
  for (const [reqId, entry] of activeRequests.entries()) {
    if (entry.streamId === streamId) {
      if (oldestReqId === null) oldestReqId = reqId;
      sameStreamCount++;
    }
  }
  if (sameStreamCount >= MAX_CONCURRENT_REQUESTS_PER_STREAM && oldestReqId) {
    const oldest = activeRequests.get(oldestReqId);
    oldest?.controller.abort();
    activeRequests.delete(oldestReqId);
  }

  const controller = new AbortController();
  activeRequests.set(requestId, { streamId, controller });

  try {
    const [{ getClient }, { iteratePipelinedDownloadParts }] = await Promise.all([
      import("./client"),
      import("./pipelinedDownload"),
    ]);
    const client = getClient();
    if (!meta.cachedPeer || !meta.cachedMedia) {
      const peer = await resolveChannelInputPeer(meta.file.channelId);
      const msgs = await client.getMessages(peer, {
        ids: [meta.file.messageId],
      });
      const msg = Array.isArray(msgs) ? msgs[0] : null;
      if (!msg?.media) {
        throw new Error("Telegram media message not found.");
      }
      meta.cachedPeer = peer;
      meta.cachedMedia = msg.media;
    }

    if (controller.signal.aborted) return;

    for await (const chunk of iteratePipelinedDownloadParts({
      client,
      media: meta.cachedMedia,
      peer: meta.cachedPeer,
      messageId: meta.file.messageId,
      fileSize: meta.file.size,
      startOffset: start,
      endOffset: end,
      concurrency: 3,
      signal: controller.signal,
    })) {
      if (controller.signal.aborted) return;
      const copy =
        chunk.byteOffset === 0 && chunk.byteLength === chunk.buffer.byteLength
          ? chunk
          : chunk.slice();
      await sendChunk(requestId, copy, false);
    }

    if (!controller.signal.aborted) {
      await sendChunk(requestId, new Uint8Array(0), true);
    }
  } catch (err) {
    if (controller.signal.aborted) return;
    const message = err instanceof Error ? err.message : String(err);
    if (
      meta.file.enc?.v === 1 &&
      ((err as any)?.name === "OperationError" ||
        /decrypt|tde1|key mismatch|operationerror/i.test(message))
    ) {
      const { useEncryptionStore } = await import("../secure/e2ee");
      void useEncryptionStore.getState().evictDerivedKey(meta.file.enc.s);
    }
    logger.warn("[mediaStreamBridge] range stream failed:", message);
    try {
      await invoke("push_media_stream_error", { requestId, message });
    } catch {
      // Stream already closed on Rust side.
    }
  } finally {
    if (activeRequests.get(requestId)?.controller === controller) {
      activeRequests.delete(requestId);
    }
  }
}

async function ensureListeners(): Promise<void> {
  if (!teardownRegistered) {
    teardownRegistered = true;
    registerClientTeardownListener(() => {
      abortAllMediaStreamRequests();
    });
  }
  if (listenersPromise) return listenersPromise;
  listenersPromise = (async () => {
    unlistenRequest = await listen<RangeRequestEvent>(
      "teledrive-media-range-request",
      (event) => {
        void handleRangeRequest(event.payload);
      }
    );
    unlistenCancel = await listen<RangeCancelEvent>(
      "teledrive-media-range-cancel",
      (event) => {
        const entry = activeRequests.get(event.payload.requestId);
        if (entry) {
          entry.controller.abort();
          activeRequests.delete(event.payload.requestId);
        }
      }
    );
  })();
  try {
    await listenersPromise;
  } catch (err) {
    listenersPromise = null;
    throw err;
  }
}

export async function startLoopbackMediaStream(
  file: TeleFile,
  mime: string
): Promise<LoopbackMediaStreamHandle> {
  // Zero-JS native Rust loopback HTTP 206 streaming (plain, multi-segment, and TDE1 E2EE).
  if (getMtprotoBackendMode() === "rust") {
    if (!(await isNativeMtprotoAvailable())) {
      throw new Error(
        "Pure-Rust MTProto mode is enabled, but this binary was built without native-mtproto."
      );
    }
    const creds = getActiveNativeCredentials();
    if (!creds) {
      throw new Error("Native Rust session credentials are unavailable for streaming.");
    }
    let e2eeKeyB64: string | undefined;
    if (file.enc && file.enc.v === 1) {
      const { EncryptionError, useEncryptionStore } = await import("../secure/e2ee");
      const encState = useEncryptionStore.getState();
      const key = file.enc.s
        ? encState.keysBySalt[file.enc.s] ??
          (encState.config?.saltB64 === file.enc.s ? encState.masterKey : null)
        : encState.masterKey;
      if (!key) {
        throw new EncryptionError(
          "locked",
          file.enc.s && encState.masterKey
            ? "No unlocked encryption key matches this file's salt; unlock TeleDrive with the matching passphrase."
            : "Encryption key is locked; unlock TeleDrive before streaming encrypted media."
        );
      }
      if (typeof crypto === "undefined" || !crypto.subtle) {
        throw new Error(
          "WebCrypto SubtleCrypto is required to export the active encryption key."
        );
      }
      const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
      let bin = "";
      for (let i = 0; i < raw.length; i++) bin += String.fromCharCode(raw[i]);
      e2eeKeyB64 = btoa(bin);
    }
    const nativeChannel = await resolveNativeChannelRef(creds, file.channelId);
    const reg = await registerNativeMediaStream(
      creds,
      {
        channel: nativeChannel,
        messageIds:
          file.segments && file.segments.length > 0
            ? file.segments.map((s) => Number(s.messageId)).filter((id) => id > 0)
            : [Number(file.messageId)],
        plainSize: file.enc?.plainSize ?? file.size,
        ...(e2eeKeyB64 ? { e2eeKeyB64 } : {}),
      },
      mime,
      file.name
    );
    let disposed = false;
    const dispose = async () => {
      if (disposed) return;
      disposed = true;
      try {
        await invoke("unregister_media_stream", { streamId: reg.streamId });
      } catch {
        // Best-effort cleanup during unmount.
      }
    };
    return { streamId: reg.streamId, url: reg.url, dispose };
  }

  await ensureListeners();
  const reg = await invoke<RegisteredMediaStream>("register_media_stream", {
    totalSize: file.size,
    mime,
    fileName: file.name,
  });

  activeStreams.set(reg.streamId, { file });

  let disposed = false;
  const dispose = async () => {
    if (disposed) return;
    disposed = true;
    activeStreams.delete(reg.streamId);
    abortStreamRequests(reg.streamId);
    try {
      await invoke("unregister_media_stream", { streamId: reg.streamId });
    } catch {
      // Best-effort cleanup during unmount.
    }
  };

  return { streamId: reg.streamId, url: reg.url, dispose };
}

export function resetMediaStreamListenersForTests(): void {
  abortAllMediaStreamRequests();
  unlistenRequest?.();
  unlistenCancel?.();
  unlistenRequest = null;
  unlistenCancel = null;
  listenersPromise = null;
}
