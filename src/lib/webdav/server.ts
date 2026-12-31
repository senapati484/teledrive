import { logger } from "../logger";
import { isTauriRuntime } from "../runtime/bridge";
import {
  flushNativeWebdavCatalogSync,
  setWebdavCatalogSyncActive,
  startNativeWebdavCatalogSync,
} from "./nativeCatalogSync";
import type { WebdavSettingsStatus } from "./settings";
import { normalizeBridgeResponse, parseBridgeRequest } from "./types";

const MUTATING_METHODS = new Set(["PUT", "DELETE", "MKCOL", "MOVE", "COPY"]);

/**
 * Register once per webview. Rust emits one event per HTTP request and waits
 * for `webdav_bridge_response`; every path (including malformed payloads) must
 * send a reply or the client would hang until the Rust timeout.
 */
const EVENT_NAME = "teledrive://webdav-request";

let started = false;
let bridgeGen = 0;
let unlisten: (() => void) | null = null;
let stopCatalogSync: (() => void) | null = null;
let inFlight = 0;

export async function startWebdavBridge(): Promise<void> {
  if (started || !isTauriRuntime()) return;
  started = true;
  const gen = ++bridgeGen;
  try {
    const [{ listen }, { invoke }, { getWebdavHandler }] = await Promise.all([
      import("@tauri-apps/api/event"),
      import("@tauri-apps/api/core"),
      import("./defaultDeps"),
    ]);
    if (gen !== bridgeGen) return;
    const handler = getWebdavHandler();

    const dispose = await listen<unknown>(EVENT_NAME, (event) => {
      if (gen !== bridgeGen) return;
      inFlight += 1;
      void handleEvent(event.payload).finally(() => {
        inFlight -= 1;
      });
    });
    if (gen !== bridgeGen) {
      dispose();
      return;
    }
    unlisten = dispose;
    stopCatalogSync = startNativeWebdavCatalogSync();

    // Only now is it safe for Rust to bind the socket: events emitted before
    // this listener existed would be dropped and the client would hang.
    await invoke<WebdavSettingsStatus>("webdav_bridge_ready")
      .then((status) => {
        if (gen === bridgeGen) {
          setWebdavCatalogSyncActive(Boolean(status?.running));
        }
      })
      .catch((err: unknown) => {
        logger.warn("[webdav] Failed to start the configured server:", err);
      });

    async function handleEvent(raw: unknown): Promise<void> {
      let id: number | null = null;
      try {
        if (raw && typeof raw === "object" && "id" in raw && typeof raw.id === "number") {
          id = raw.id;
        }
        const request = parseBridgeRequest(raw);
        id = request.id;
        const response = await handler.handle(request);
        if (MUTATING_METHODS.has(request.method)) {
          await flushNativeWebdavCatalogSync();
        }
        await invoke("webdav_bridge_response", {
          id: request.id,
          response: normalizeBridgeResponse(response),
        });
      } catch (err) {
        logger.warn("[webdav] Bridge request failed:", err);
        if (id !== null) {
          await invoke("webdav_bridge_response", {
            id,
            response: { status: 500, body: "WebDAV bridge error" },
          }).catch(() => {});
        }
      }
    }
  } catch (err) {
    if (gen === bridgeGen) started = false;
    logger.warn("[webdav] Failed to register the bridge listener:", err);
  }
}

export function stopWebdavBridge(): void {
  bridgeGen += 1;
  unlisten?.();
  unlisten = null;
  stopCatalogSync?.();
  stopCatalogSync = null;
  setWebdavCatalogSyncActive(false);
  started = false;
}

/** Test/telemetry hook; intentionally not surfaced in the UI. */
export function webdavBridgeInFlight(): number {
  return inFlight;
}
