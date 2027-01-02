/**
 * Logs the current Telegram session out while preserving the server-issued
 * future auth token. Keeping that token lets the same account sign back in
 * without another SMS/app code (Telegram may ask only for the 2FA password).
 */

import { logger } from "@/lib/logger";
import { clearRpcPeerCache, rpcLogOut } from "./rpcClient";
import { saveFutureAuthToken } from "./futureAuth";
import { clearPendingLogin } from "./loginStorage";
import {
  clearNativeSessionCredentials,
  resetCachedPremiumStatus,
} from "./sessionState";
import { clearThumbnailMemoryCache } from "../files/thumbnails";
import { useEncryptionStore } from "../secure/e2ee";
import {
  getMtprotoBackendMode,
  shutdownNativeRuntime,
} from "./nativeBackend";
import { cancelInFlightRestore } from "./restoreSession";

const LOGOUT_TIMEOUT_MS = 6000;

function withTimeout<T>(promise: Promise<T>, ms: number): Promise<T | null> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(null), ms);
    promise
      .then((value) => {
        clearTimeout(timer);
        resolve(value);
      })
      .catch(() => {
        clearTimeout(timer);
        resolve(null);
      });
  });
}

export async function logoutTelegram(): Promise<void> {
  cancelInFlightRestore();
  try {
    const futureAuthToken = await withTimeout(rpcLogOut(), LOGOUT_TIMEOUT_MS);
    if (futureAuthToken) {
      await saveFutureAuthToken(futureAuthToken);
    }
  } catch (err) {
    logger.warn("[logout] auth.logOut failed (non-fatal):", err);
  } finally {
    resetCachedPremiumStatus();
    clearThumbnailMemoryCache();
    clearRpcPeerCache();
    useEncryptionStore.getState().resetSessionOnLogout();
    await import("../webdav/nativeCatalogSync")
      .then((m) => m.clearNativeWebdavCatalog())
      .catch(() => {});
    await import("../cache/settings")
      .then((m) => m.clearDiskCache())
      .catch(() => {});
    await import("../runtime/bridge")
      .then(async ({ isTauriRuntime }) => {
        if (!isTauriRuntime()) return;
        const { invoke } = await import("@tauri-apps/api/core");
        await invoke("clear_preview_cache_all");
      })
      .catch(() => {});
    await clearPendingLogin();
    if (getMtprotoBackendMode() === "rust") {
      clearNativeSessionCredentials();
      await shutdownNativeRuntime().catch(() => {});
    } else {
      const { disconnectClient } = await import("./client");
      await disconnectClient();
    }
  }
}
