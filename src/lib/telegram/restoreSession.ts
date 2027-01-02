import {
  clearNativeSessionCredentials,
  setNativeSessionCredentials,
} from "./sessionState";
import {
  isNativeMtprotoAvailable,
  isPureRustBootEnabled,
  runNativeSmokeTest,
  setRuntimeGramJsFallback,
} from "./nativeBackend";
import { DEFAULT_PROXY_SETTINGS, getProxySettings } from "./proxy";
import { logger } from "@/lib/logger";
import { useAuthStore } from "../../stores/authStore";
import {
  getSecret,
  VAULT_KEY_API_ID,
  VAULT_KEY_API_HASH,
} from "../secure/vault";
import { invoke } from "@tauri-apps/api/core";
import { DEFAULT_API_ID, DEFAULT_API_HASH } from "./config";
import { logVaultState, isWebRuntime } from "../runtime/bridge";
import {
  canonicalAccountId,
  listSavedAccounts,
  removeSavedAccountRecord,
  saveAccountRecord,
  syncActiveAccountProfile,
} from "./accounts";

/**
 * Attempts to restore a previously saved Telegram session.
 *
 * Session token is stored via a dedicated Rust command (save_session) which
 * writes a simple JSON file in the app data dir. This is reliable and survives
 * dev-server restarts without any Stronghold overhead.
 *
 * Credentials (API ID / API Hash) are still read from the Stronghold vault so
 * users who configure custom credentials retain that preference.
 */
export function isTransientRestoreError(message: string): boolean {
  const errorMsg = (message || "").toLowerCase();
  return (
    /time\s*out|timed\s*out/i.test(errorMsg) ||
    errorMsg.includes("network") ||
    errorMsg.includes("fetch") ||
    errorMsg.includes("connect") ||
    errorMsg.includes("disconnect") ||
    errorMsg.includes("socket") ||
    errorMsg.includes("dns") ||
    errorMsg.includes("resolve") ||
    errorMsg.includes("etimedout") ||
    errorMsg.includes("enotfound") ||
    errorMsg.includes("econnrefused") ||
    errorMsg.includes("econnreset") ||
    errorMsg.includes("handshake") ||
    errorMsg.includes("proxy") ||
    errorMsg.includes("unreachable") ||
    errorMsg.includes("socks") ||
    errorMsg.includes("tls") ||
    errorMsg.includes("flood_wait") ||
    errorMsg.includes("rate limit") ||
    errorMsg.includes("built without native-mtproto")
  );
}

let inFlightRestore: Promise<boolean> | null = null;
let restoreEpoch = 0;

/** Invalidates any in-flight `restoreSession()` after logout or account switch. */
export function cancelInFlightRestore(): void {
  restoreEpoch += 1;
}

export async function restoreSession(): Promise<boolean> {
  if (inFlightRestore) return inFlightRestore;
  const run = restoreSessionInner(++restoreEpoch);
  inFlightRestore = run;
  try {
    return await run;
  } finally {
    if (inFlightRestore === run) inFlightRestore = null;
  }
}

async function restoreSessionInner(epoch: number): Promise<boolean> {
  const isStale = () => epoch !== restoreEpoch;
  let activeAccountId: string | null = null;
  logger.log("restoreSession: Starting session restoration...");
  try {
    // ── 1. Load the session token from the file-backed store ──────────────────
    let sessionString: string | null = null;
    let phoneNumber: string = "";
    let storedApiId: number | null = null;
    let storedApiHash: string | null = null;

    try {
      const accountState = await listSavedAccounts();
      const activeAcc =
        accountState.accounts.find((a) => a.id === accountState.activeAccountId) ??
        accountState.accounts[0] ??
        null;
      if (activeAcc) {
        sessionString = activeAcc.session;
        phoneNumber = activeAcc.phone;
        activeAccountId = activeAcc.id;
        storedApiId = activeAcc.apiId ?? null;
        storedApiHash = activeAcc.apiHash ?? null;
      } else if (!isWebRuntime()) {
        const stored = await invoke<{
          session: string | null;
          phone: string | null;
          activeAccountId?: string | null;
        }>("load_session");
        sessionString = stored?.session ?? null;
        phoneNumber = stored?.phone ?? "";
        activeAccountId = stored?.activeAccountId ?? null;
      }
      const maskedPhone = phoneNumber ? phoneNumber.slice(0, 4) + "****" + phoneNumber.slice(-4) : "empty";
      await logVaultState(
        `RESTORE_LAUNCH: hasSession=${!!sessionString} sessionLen=${sessionString?.length ?? 0} phone=${maskedPhone}`
      );
    } catch (loadErr: any) {
      await logVaultState(
        `RESTORE_LOAD_ERR: ${loadErr?.message ?? JSON.stringify(loadErr)}`
      );
      // If we can't load, fall through and return false
      return false;
    }

    if (!sessionString) {
      await logVaultState("RESTORE_DONE: No session stored.");
      return false;
    }

    // ── 2. Resolve API credentials (account -> vault -> built-in defaults) ─
    let apiId   = storedApiId && storedApiId > 0 ? storedApiId : DEFAULT_API_ID;
    let apiHash = storedApiHash?.trim() ? storedApiHash : DEFAULT_API_HASH;
    try {
      if (!storedApiId) {
        const storedApiIdStr = await getSecret(VAULT_KEY_API_ID);
        const parsed = storedApiIdStr ? parseInt(storedApiIdStr, 10) : NaN;
        if (!isNaN(parsed) && parsed > 0) apiId = parsed;
      }
      if (!storedApiHash) {
        const storedApiHashVal = await getSecret(VAULT_KEY_API_HASH);
        if (storedApiHashVal) apiHash = storedApiHashVal;
      }
    } catch {
      // Vault unavailable — built-in defaults already set above
    }

    // Set credentials in Zustand store
    useAuthStore.getState().setCredentials(apiId, apiHash);

    // ── 3. Re-initialise the Telegram engine and verify the session ───────────
    let explicitEngine: string | null = null;
    if (typeof localStorage !== "undefined") {
      try {
        explicitEngine = localStorage.getItem("teledrive_mtproto_engine");
      } catch {
        explicitEngine = null;
      }
    }
    const wantPureRust = isPureRustBootEnabled();
    const nativeAvailable = wantPureRust ? await isNativeMtprotoAvailable() : false;
    const isStrippedBuild =
      typeof __TAURI_GRAMJS_STRIPPED__ !== "undefined" && __TAURI_GRAMJS_STRIPPED__;
    if (isStale()) return false;
    if (wantPureRust && !nativeAvailable) {
      if (isStrippedBuild || explicitEngine === "pure-rust") {
        throw new Error(
          "Temporary network/IPC error probing native MTProto engine; please retry."
        );
      }
      setRuntimeGramJsFallback(true);
      logger.warn(
        "[restoreSession] Binary was built without native-mtproto; falling back to legacy GramJS. Launch with `npm run tauri:dev` (Pure-Rust `native-mtproto` is enabled by default)."
      );
    }
    if (wantPureRust && nativeAvailable) {
      setRuntimeGramJsFallback(false);
      const proxySettings = await getProxySettings().catch(() => ({
        ...DEFAULT_PROXY_SETTINGS,
        enabled: false,
        proxyType: "direct" as const,
      }));
      if (isStale()) return false;
      const smoke = await runNativeSmokeTest({
        apiId,
        sessionString,
        proxySettings,
      });
      if (isStale()) return false;
      if (!smoke.ok) {
        throw new Error("AUTH_KEY_UNREGISTERED");
      }
      setNativeSessionCredentials({ apiId, sessionString, proxySettings });
      const id = canonicalAccountId(phoneNumber, String(smoke.userId), activeAccountId);
      const displayName = smoke.displayName?.trim() || undefined;
      useAuthStore.getState().setSession(sessionString, phoneNumber, {
        accountId: id,
        ...(displayName ? { displayName } : {}),
        username: smoke.username ?? null,
        isPremium: smoke.isPremium,
      });
      await saveAccountRecord({
        id,
        phone: phoneNumber,
        session: sessionString,
        ...(displayName ? { displayName } : {}),
        username: smoke.username ?? undefined,
        userId: String(smoke.userId),
        isPremium: smoke.isPremium,
        apiId,
        apiHash,
      }).catch(() => {});
      await logVaultState(`RESTORE_SUCCESS_NATIVE_RUST: dc=${smoke.dcId} route=${smoke.route}`);
      return true;
    }

    clearNativeSessionCredentials();
    const { initClient, getClient } = await import("./client");
    if (isStale()) return false;
    await initClient(apiId, apiHash, sessionString);
    if (isStale()) return false;
    const client = getClient();

    const isAuthorized = await client.isUserAuthorized();
    if (isStale()) return false;
    await logVaultState(`RESTORE_AUTH_CHECK: isAuthorized=${isAuthorized}`);

    if (isAuthorized) {
      const id = canonicalAccountId(phoneNumber, null, activeAccountId);
      useAuthStore.getState().setSession(sessionString, phoneNumber, { accountId: id });
      await saveAccountRecord({
        id,
        phone: phoneNumber,
        session: sessionString,
        apiId,
        apiHash,
      }).catch(() => {});
      void syncActiveAccountProfile(phoneNumber);
      await logVaultState("RESTORE_SUCCESS: Session restored successfully.");
      return true;
    } else {
      // Stale session for this account — remove it cleanly and preserve any other saved accounts
      if (activeAccountId) {
        await removeSavedAccountRecord(activeAccountId).catch(() => {});
      } else {
        await invoke("clear_session").catch(() => {});
      }
      useAuthStore.getState().logout();
      await logVaultState("RESTORE_FAIL: Session not authorized. Cleared.");
      return false;
    }
  } catch (error: any) {
    const errorStr = `RESTORE_EXC: ${error?.message ?? "no_msg"}\nStack: ${error?.stack ?? "no_stack"}`;
    await logVaultState(errorStr);
    
    if (isStale()) return false;
    const isNetworkError = isTransientRestoreError(error?.message || "");

    if (!isNetworkError) {
      logger.warn("restoreSession: Authentication failure or invalid credentials, clearing session...", error);
      const currentActiveId = useAuthStore.getState().activeAccountId ?? activeAccountId;
      if (currentActiveId) {
        await removeSavedAccountRecord(currentActiveId).catch(() => {});
      } else {
        await invoke("clear_session").catch(() => {});
      }
      useAuthStore.getState().logout();
    } else {
      useAuthStore
        .getState()
        .setLastRestoreError(error?.message || "Unable to reach Telegram servers.");
      logger.warn("restoreSession: Network connection failure during restoration (offline launch?), keeping session active:", error);
    }
    return false;
  }
}
