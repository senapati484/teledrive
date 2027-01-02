import { invoke } from "@tauri-apps/api/core";
import { logger } from "@/lib/logger";
import { isWebRuntime } from "@/lib/runtime/bridge";
import {
  deleteSecret,
  getSecret,
  saveSecret,
  VAULT_KEY_API_HASH,
  VAULT_KEY_API_ID,
  VAULT_KEY_PHONE,
  VAULT_KEY_SESSION,
} from "@/lib/secure/vault";
import { DEFAULT_API_HASH, DEFAULT_API_ID } from "@/lib/telegram/config";
import {
  clearNativeSessionCredentials,
  getActiveNativeCredentials,
  resetCachedPremiumStatus,
  setNativeSessionCredentials,
} from "@/lib/telegram/sessionState";
import {
  isNativeMtprotoAvailable,
  isPureRustBootEnabled,
  runNativeSmokeTest,
} from "@/lib/telegram/nativeBackend";
import { DEFAULT_PROXY_SETTINGS, getProxySettings } from "@/lib/telegram/proxy";
import {
  getStorageChannelId,
  setCustomStorageChannel,
} from "@/lib/telegram/channelManager";
import { bootstrapTeleDrive, stopIndexRetries } from "@/lib/telegram/bootstrap";
import { logoutTelegram } from "@/lib/telegram/logout";
import { cancelInFlightRestore } from "@/lib/telegram/restoreSession";
import { clearThumbnailMemoryCache } from "@/lib/files/thumbnails";
import { stopRemoteSync } from "@/lib/sync/remoteSync";
import { flushAllQueues } from "@/lib/storage/indexQueue";
import {
  clearCachedFilesSnapshot,
  getActiveCacheChannelId,
  loadCachedFilesSnapshot,
  setActiveCacheChannelId,
} from "@/lib/storage/localIndexCache";
import { useEncryptionStore } from "@/lib/secure/e2ee";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import { useTransferStore } from "@/stores/transferStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";

export interface SavedTelegramAccount {
  id: string;
  phone: string;
  session: string;
  displayName?: string;
  username?: string;
  userId?: string;
  isPremium?: boolean;
  apiId?: number;
  apiHash?: string;
  lastUsedAt: number;
}

export interface SavedAccountsSnapshot {
  activeAccountId: string | null;
  accounts: SavedTelegramAccount[];
}

const WEB_ACCOUNTS_KEY = "teledrive_accounts_v1";

export function canonicalAccountId(
  phone?: string | null,
  userId?: string | null,
  fallbackId?: string | null,
): string {
  const cleanPhone = (phone ?? "").trim();
  if (cleanPhone) return cleanPhone;
  const cleanUid = (userId ?? "").trim();
  if (cleanUid) return `uid:${cleanUid}`;
  const cleanFallback = (fallbackId ?? "").trim();
  if (cleanFallback) return cleanFallback;
  return "default";
}

export function extractAccountProfile(
  me: any,
  fallbackPhone = "",
): {
  phone: string;
  displayName?: string;
  username?: string;
  userId?: string;
  isPremium: boolean;
} {
  const first = typeof me?.firstName === "string" ? me.firstName.trim() : "";
  const last = typeof me?.lastName === "string" ? me.lastName.trim() : "";
  const fullName = [first, last].filter(Boolean).join(" ").trim();
  const rawPhone =
    typeof me?.phone === "string" && me.phone.trim() ? me.phone.trim() : "";
  const formattedPhone = rawPhone
    ? rawPhone.startsWith("+")
      ? rawPhone
      : `+${rawPhone}`
    : fallbackPhone.trim();
  const username =
    typeof me?.username === "string" && me.username.trim()
      ? me.username.trim().replace(/^@+/, "")
      : undefined;
  const userId =
    me?.id !== undefined && me?.id !== null ? String(me.id) : undefined;

  return {
    phone: formattedPhone,
    ...(fullName ? { displayName: fullName } : {}),
    ...(username ? { username } : {}),
    ...(userId ? { userId } : {}),
    isPremium: Boolean(me?.premium),
  };
}

export function formatAccountLabel(account: {
  id: string;
  displayName?: string | null;
  username?: string | null;
  phone?: string | null;
}): string {
  if (account.displayName?.trim()) return account.displayName.trim();
  if (account.username?.trim()) return `@${account.username.trim()}`;
  if (account.phone?.trim()) return account.phone.trim();
  return account.id;
}

/**
 * Extracts 1-2 uppercase avatar initials from display name, username, or trailing phone digits.
 */
export function formatAccountInitials(account: {
  displayName?: string | null;
  username?: string | null;
  phone?: string | null;
}): string {
  const label = account.displayName?.trim() || account.username?.trim();
  if (label) {
    const words = label.split(/\s+/).filter(Boolean);
    if (words.length >= 2) {
      return (words[0][0] + words[1][0]).toUpperCase();
    }
    return label.slice(0, 2).toUpperCase();
  }
  const digits = (account.phone || "").replace(/\D/g, "");
  return digits ? digits.slice(-2) : "TD";
}

function readWebSnapshot(): SavedAccountsSnapshot {
  if (typeof localStorage === "undefined") {
    return { activeAccountId: null, accounts: [] };
  }
  try {
    const raw = localStorage.getItem(WEB_ACCOUNTS_KEY);
    if (!raw) return { activeAccountId: null, accounts: [] };
    const parsed = JSON.parse(raw) as Partial<SavedAccountsSnapshot>;
    const accounts = Array.isArray(parsed.accounts)
      ? parsed.accounts.filter(
          (a): a is SavedTelegramAccount =>
            Boolean(a && typeof a.id === "string" && typeof a.session === "string"),
        )
      : [];
    return {
      activeAccountId:
        typeof parsed.activeAccountId === "string" ? parsed.activeAccountId : null,
      accounts,
    };
  } catch {
    return { activeAccountId: null, accounts: [] };
  }
}

function writeWebSnapshot(snapshot: SavedAccountsSnapshot): void {
  if (typeof localStorage === "undefined") return;
  try {
    localStorage.setItem(WEB_ACCOUNTS_KEY, JSON.stringify(snapshot));
  } catch {
    // ignore storage quota errors
  }
}

function sortAccounts(
  accounts: SavedTelegramAccount[],
  activeAccountId: string | null,
): SavedTelegramAccount[] {
  return [...accounts].sort((a, b) => {
    if (a.id === activeAccountId && b.id !== activeAccountId) return -1;
    if (b.id === activeAccountId && a.id !== activeAccountId) return 1;
    return (b.lastUsedAt || 0) - (a.lastUsedAt || 0);
  });
}

export async function listSavedAccounts(): Promise<SavedAccountsSnapshot> {
  if (isWebRuntime()) {
    const web = readWebSnapshot();
    return {
      activeAccountId: web.activeAccountId,
      accounts: sortAccounts(web.accounts, web.activeAccountId),
    };
  }

  try {
    const res = await invoke<{
      activeAccountId?: string | null;
      accounts?: SavedTelegramAccount[];
    }>("load_accounts");
    const activeId = res?.activeAccountId ?? null;
    const accounts = Array.isArray(res?.accounts) ? res.accounts : [];
    return {
      activeAccountId: activeId,
      accounts: sortAccounts(accounts, activeId),
    };
  } catch (err) {
    logger.warn("[accounts] load_accounts failed, falling back:", err);
    return { activeAccountId: null, accounts: [] };
  }
}

export async function saveAccountRecord(
  input: Omit<SavedTelegramAccount, "id" | "lastUsedAt"> & {
    id?: string;
    lastUsedAt?: number;
  },
): Promise<SavedAccountsSnapshot> {
  const id = canonicalAccountId(input.phone, input.userId, input.id);
  const record: SavedTelegramAccount = {
    ...input,
    id,
    phone: input.phone.trim(),
    isPremium: Boolean(input.isPremium),
    lastUsedAt: input.lastUsedAt ?? Date.now(),
  };

  if (isWebRuntime()) {
    const cur = readWebSnapshot();
    const existingIdx = cur.accounts.findIndex(
      (a) =>
        a.id === id ||
        (record.phone && a.phone.trim() === record.phone) ||
        (record.userId && a.userId === record.userId),
    );
    const merged: SavedTelegramAccount =
      existingIdx >= 0 ? { ...cur.accounts[existingIdx], ...record } : record;
    const accounts =
      existingIdx >= 0
        ? cur.accounts.map((a, idx) => (idx === existingIdx ? merged : a))
        : [...cur.accounts, merged];
    const next = { activeAccountId: id, accounts: sortAccounts(accounts, id) };
    writeWebSnapshot(next);
    return next;
  }

  try {
    const res = await invoke<{
      activeAccountId?: string | null;
      accounts?: SavedTelegramAccount[];
    }>("save_account_session", { account: record });
    await saveSecret(VAULT_KEY_SESSION, record.session).catch(() => {});
    if (record.phone) {
      await saveSecret(VAULT_KEY_PHONE, record.phone).catch(() => {});
    }
    const activeId = res?.activeAccountId ?? id;
    const accounts = Array.isArray(res?.accounts) ? res.accounts : [record];
    return {
      activeAccountId: activeId,
      accounts: sortAccounts(accounts, activeId),
    };
  } catch (err) {
    logger.error("[accounts] save_account_session failed:", err);
    await invoke("save_session", {
      session: record.session,
      phone: record.phone,
    }).catch(() => {});
    return { activeAccountId: id, accounts: [record] };
  }
}

export function hasActiveTransfersInFlight(): boolean {
  const fileState = useFileStore.getState();
  const hasUploads = fileState.uploadQueue.some(
    (u) => u.status === "pending" || u.status === "uploading",
  );
  const hasDownloads = useTransferStore
    .getState()
    .downloads.some((d) => d.status === "downloading" || d.status === "saving");
  const hasBackup = useBackupProgressStore.getState().active;
  return hasUploads || hasDownloads || hasBackup;
}

async function resolveApiCredentials(
  account?: Partial<SavedTelegramAccount>,
): Promise<{ apiId: number; apiHash: string }> {
  let apiId =
    typeof account?.apiId === "number" && account.apiId > 0
      ? account.apiId
      : DEFAULT_API_ID;
  let apiHash =
    typeof account?.apiHash === "string" && account.apiHash.trim()
      ? account.apiHash
      : DEFAULT_API_HASH;

  if (!account?.apiId || !account?.apiHash) {
    try {
      const storedId = await getSecret(VAULT_KEY_API_ID);
      const storedHash = await getSecret(VAULT_KEY_API_HASH);
      const parsedId = storedId ? parseInt(storedId, 10) : NaN;
      if (!account?.apiId && Number.isFinite(parsedId) && parsedId > 0) {
        apiId = parsedId;
      }
      if (!account?.apiHash && storedHash) {
        apiHash = storedHash;
      }
    } catch {
      // keep defaults
    }
  }

  return { apiId, apiHash };
}

async function loadAccountProxySettings() {
  return getProxySettings().catch(() => ({
    ...DEFAULT_PROXY_SETTINGS,
    enabled: false,
    proxyType: "direct" as const,
  }));
}

/**
 * Queries the active account profile (`client.getMe()` on GramJS or the native
 * Rust smoke test in pure-Rust mode) best-effort and saves refreshed metadata
 * into both the saved accounts store and useAuthStore.
 */
export async function syncActiveAccountProfile(
  phoneHint?: string | null,
): Promise<SavedTelegramAccount | null> {
  try {
    const auth = useAuthStore.getState();
    const session = auth.sessionString;
    if (!session) return null;

    let profile: ReturnType<typeof extractAccountProfile>;
    if (isPureRustBootEnabled() && (await isNativeMtprotoAvailable())) {
      const creds = getActiveNativeCredentials();
      if (!creds) return null;
      const smoke = await runNativeSmokeTest(creds);
      if (!smoke.ok) return null;
      profile = {
        phone: (phoneHint ?? auth.phoneNumber ?? "").trim(),
        displayName: smoke.displayName?.trim() || undefined,
        username: smoke.username ?? undefined,
        userId: String(smoke.userId),
        isPremium: smoke.isPremium,
      };
    } else {
      const { getClient } = await import("@/lib/telegram/client");
      const client = getClient() as any;
      if (!client?.connected || typeof client.getMe !== "function") return null;
      const me = await client.getMe();
      profile = extractAccountProfile(
        me,
        phoneHint ?? auth.phoneNumber ?? "",
      );
    }

    useAuthStore.getState().setAccountProfile({
      accountId: canonicalAccountId(profile.phone, profile.userId, auth.activeAccountId),
      displayName: profile.displayName ?? null,
      username: profile.username ?? null,
      isPremium: profile.isPremium,
    });

    const snapshot = await saveAccountRecord({
      id: auth.activeAccountId ?? undefined,
      phone: profile.phone,
      session,
      displayName: profile.displayName,
      username: profile.username,
      userId: profile.userId,
      isPremium: profile.isPremium,
      apiId: auth.apiId ?? undefined,
      apiHash: auth.apiHash ?? undefined,
    });
    return (
      snapshot.accounts.find((a) => a.id === snapshot.activeAccountId) ?? null
    );
  } catch (err) {
    logger.debug("[accounts] syncActiveAccountProfile failed:", err);
    return null;
  }
}

export async function switchToAccount(
  accountId: string,
): Promise<SavedTelegramAccount> {
  if (hasActiveTransfersInFlight()) {
    throw new Error(
      "Wait for active uploads, downloads, or backups to finish before switching accounts.",
    );
  }

  const snapshot = await listSavedAccounts();
  const target = snapshot.accounts.find(
    (a) => a.id === accountId || (a.phone && a.phone.trim() === accountId.trim()),
  );
  if (!target) {
    throw new Error("Selected account could not be found.");
  }

  const prevAuth = useAuthStore.getState();
  const previousAccountId = prevAuth.activeAccountId ?? snapshot.activeAccountId;
  cancelInFlightRestore();

  // Flush any pending remote index saves & cache for the outgoing account
  try {
    await flushAllQueues();
  } catch (err) {
    logger.warn("[accounts] flushAllQueues before switch failed:", err);
  }
  const { clearNativeWebdavCatalog } = await import("../webdav/nativeCatalogSync");
  await clearNativeWebdavCatalog().catch(() => {});
  stopRemoteSync();
  stopIndexRetries();
  useFileStore.getState().flushFileCacheNow();
  resetCachedPremiumStatus();
  clearThumbnailMemoryCache();
  const { clearRpcPeerCache } = await import("./rpcClient");
  clearRpcPeerCache();
  useEncryptionStore.getState().resetSessionOnLogout();
  useFileStore.getState().resetForAccountSwitch();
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

  const isStrippedBuild =
    typeof __TAURI_GRAMJS_STRIPPED__ !== "undefined" && __TAURI_GRAMJS_STRIPPED__;
  const usePureRust = isPureRustBootEnabled() && (await isNativeMtprotoAvailable());
  if (!usePureRust && isStrippedBuild) {
    throw new Error(
      "Native MTProto engine is temporarily unavailable; please retry switching accounts."
    );
  }
  if (!usePureRust) {
    const { disconnectClient } = await import("@/lib/telegram/client");
    await disconnectClient();
  } else {
    clearNativeSessionCredentials();
  }

  try {
    const { apiId, apiHash } = await resolveApiCredentials(target);
    useAuthStore.getState().setCredentials(apiId, apiHash);

    let resolvedProfile: ReturnType<typeof extractAccountProfile> = {
      phone: target.phone,
      displayName: target.displayName,
      username: target.username,
      userId: target.userId,
      isPremium: Boolean(target.isPremium),
    };

    if (usePureRust) {
      const proxySettings = await loadAccountProxySettings();
      const smoke = await runNativeSmokeTest({
        apiId,
        sessionString: target.session,
        proxySettings,
      });
      if (!smoke.ok) {
        throw new Error("Account session has expired. Please sign in again.");
      }
      setNativeSessionCredentials({
        apiId,
        sessionString: target.session,
        proxySettings,
      });
      resolvedProfile = {
        ...resolvedProfile,
        displayName: smoke.displayName?.trim() || resolvedProfile.displayName,
        username: smoke.username ?? resolvedProfile.username,
        userId: String(smoke.userId),
        isPremium: smoke.isPremium,
      };
    } else {
      clearNativeSessionCredentials();
      const { initClient, getClient } = await import("@/lib/telegram/client");
      await initClient(apiId, apiHash, target.session, true);
      const client = getClient();
      const isAuthorized = await client.isUserAuthorized();
      if (!isAuthorized) {
        throw new Error("Account session has expired. Please sign in again.");
      }
      try {
        const me = await (client as any).getMe();
        resolvedProfile = extractAccountProfile(me, target.phone);
      } catch {
        // Keep stored profile if offline/transient
      }
    }

    const activePhone = resolvedProfile.phone || target.phone;
    const saved = await saveAccountRecord({
      id: target.id,
      phone: activePhone,
      session: target.session,
      displayName: resolvedProfile.displayName,
      username: resolvedProfile.username,
      userId: resolvedProfile.userId,
      isPremium: resolvedProfile.isPremium,
      apiId,
      apiHash,
    });
    const activeRecord =
      saved.accounts.find((a) => a.id === saved.activeAccountId) ?? {
        ...target,
        ...resolvedProfile,
      };

    useAuthStore.getState().setSession(target.session, activePhone, {
      accountId: activeRecord.id,
      displayName: activeRecord.displayName ?? null,
      username: activeRecord.username ?? null,
      isPremium: Boolean(activeRecord.isPremium),
    });

    const cachedChannelId = await getStorageChannelId(activePhone);
    if (cachedChannelId) {
      setActiveCacheChannelId(cachedChannelId);
      const cachedFiles = await loadCachedFilesSnapshot(cachedChannelId).catch(
        () => [],
      );
      if (cachedFiles.length > 0) {
        useFileStore.getState().hydrateCachedFiles(cachedFiles);
      }
    }

    await bootstrapTeleDrive(undefined, activePhone);
    return activeRecord;
  } catch (err) {
    logger.error("[accounts] Failed to switch account:", err);
    // Attempt best-effort rollback to previous account if still intact
    if (previousAccountId && previousAccountId !== target.id) {
      const rollback = snapshot.accounts.find((a) => a.id === previousAccountId);
      if (rollback) {
        try {
          const { apiId, apiHash } = await resolveApiCredentials(rollback);
          if (isPureRustBootEnabled() && (await isNativeMtprotoAvailable())) {
            const proxySettings = await loadAccountProxySettings();
            setNativeSessionCredentials({
              apiId,
              sessionString: rollback.session,
              proxySettings,
            });
            const { startNativeRealtimeSync } = await import("./nativeBackend");
            void startNativeRealtimeSync({
              apiId,
              sessionString: rollback.session,
              proxySettings,
            }).catch(() => {});
          } else {
            clearNativeSessionCredentials();
            const { initClient } = await import("@/lib/telegram/client");
            await initClient(apiId, apiHash, rollback.session, true);
          }
          useAuthStore.getState().setCredentials(apiId, apiHash);
          useAuthStore.getState().setSession(rollback.session, rollback.phone, {
            accountId: rollback.id,
            displayName: rollback.displayName ?? null,
            username: rollback.username ?? null,
            isPremium: Boolean(rollback.isPremium),
          });
          await bootstrapTeleDrive(undefined, rollback.phone).catch(() => {});
        } catch {
          // Leave clean state if rollback cannot connect
        }
      }
    }
    throw err;
  }
}

/**
 * Rebinds the active account to another channel (for example a shared storage
 * channel between a regular and premium account) and re-bootstraps the file list.
 */
export async function switchActiveChannel(
  channelInput: string,
  phoneNumber?: string | null,
): Promise<string> {
  if (hasActiveTransfersInFlight()) {
    throw new Error(
      "Wait for active uploads, downloads, or backups to finish before changing storage channel.",
    );
  }

  const trimmed = channelInput.trim();
  if (!trimmed) {
    throw new Error("Please select or enter a Telegram channel.");
  }

  const resolvedPhone = phoneNumber ?? useAuthStore.getState().phoneNumber ?? "";
  try {
    await flushAllQueues();
  } catch (err) {
    logger.warn("[accounts] flushAllQueues before channel switch failed:", err);
  }

  stopRemoteSync();
  stopIndexRetries();
  const { clearNativeWebdavCatalog } = await import("../webdav/nativeCatalogSync");
  await clearNativeWebdavCatalog().catch(() => {});
  const previousChannel = getActiveCacheChannelId();
  if (previousChannel) {
    void clearCachedFilesSnapshot(previousChannel);
  }
  useEncryptionStore.getState().resetSessionOnLogout();
  useFileStore.getState().resetForAccountSwitch();

  const boundId = await setCustomStorageChannel(resolvedPhone, trimmed);
  const { invalidateUploadChannelCache } = await import("../upload/uploadManager");
  invalidateUploadChannelCache();
  setActiveCacheChannelId(boundId);
  await bootstrapTeleDrive(undefined, resolvedPhone);
  return boundId;
}

export async function removeSavedAccountRecord(
  accountId: string,
): Promise<SavedAccountsSnapshot> {
  if (isWebRuntime()) {
    const cur = readWebSnapshot();
    const accounts = cur.accounts.filter(
      (a) => a.id !== accountId && a.phone.trim() !== accountId.trim(),
    );
    const next: SavedAccountsSnapshot = {
      activeAccountId:
        cur.activeAccountId === accountId ? null : cur.activeAccountId,
      accounts: sortAccounts(accounts, null),
    };
    writeWebSnapshot(next);
    return next;
  }

  const res = await invoke<{
    activeAccountId?: string | null;
    accounts?: SavedTelegramAccount[];
  }>("remove_account_session", { accountId });
  const activeId = res?.activeAccountId ?? null;
  const accounts = Array.isArray(res?.accounts) ? res.accounts : [];
  return {
    activeAccountId: activeId,
    accounts: sortAccounts(accounts, activeId),
  };
}

/**
 * Signs out a single saved account (revoking its Telegram authorization when active
 * or removable) and either promotes the next remaining account automatically or resets
 * the app to an unauthenticated state when no accounts remain.
 */
export async function signOutAccount(
  accountId: string,
): Promise<{ switchedTo: SavedTelegramAccount | null; remainingCount: number }> {
  const snapshot = await listSavedAccounts();
  const isTargetActive =
    snapshot.activeAccountId === accountId ||
    useAuthStore.getState().activeAccountId === accountId ||
    useAuthStore.getState().phoneNumber === accountId;

  if (!isTargetActive) {
    const next = await removeSavedAccountRecord(accountId);
    return { switchedTo: null, remainingCount: next.accounts.length };
  }

  if (hasActiveTransfersInFlight()) {
    throw new Error(
      "Wait for active uploads, downloads, or backups to finish before signing out.",
    );
  }
  cancelInFlightRestore();

  try {
    await flushAllQueues();
  } catch (err) {
    logger.warn("[accounts] Index flush failed on sign out:", err);
  }

  stopRemoteSync();
  stopIndexRetries();
  await logoutTelegram();

  const remaining = await removeSavedAccountRecord(accountId);

  if (remaining.accounts.length > 0) {
    const nextAcc = remaining.accounts[0];
    try {
      const switched = await switchToAccount(nextAcc.id);
      return { switchedTo: switched, remainingCount: remaining.accounts.length };
    } catch (err) {
      logger.warn("[accounts] Auto-switch after sign out failed:", err);
    }
  }

  await deleteSecret(VAULT_KEY_SESSION).catch(() => {});
  useAuthStore.getState().logout();
  useFileStore.getState().resetForAccountSwitch();
  return { switchedTo: null, remainingCount: 0 };
}

/**
 * Re-establishes the stored active account connection when a user cancels
 * `/auth?addAccount=1` after interrupting the in-memory TelegramClient.
 */
export async function reconnectActiveAccountIfNeeded(): Promise<void> {
  const auth = useAuthStore.getState();
  if (!auth.isAuthenticated || !auth.sessionString) return;

  const isStrippedBuild =
    typeof __TAURI_GRAMJS_STRIPPED__ !== "undefined" && __TAURI_GRAMJS_STRIPPED__;
  const usePureRust = isPureRustBootEnabled() && (await isNativeMtprotoAvailable());
  if (!usePureRust && isStrippedBuild) {
    throw new Error(
      "Native MTProto engine is temporarily unavailable; please retry reconnecting."
    );
  }
  if (usePureRust) {
    const existing = getActiveNativeCredentials();
    if (existing?.sessionString === auth.sessionString) {
      try {
        const smoke = await runNativeSmokeTest(existing);
        if (smoke.ok) return;
      } catch {
        // reconnect below
      }
    }
    const { apiId, apiHash } = await resolveApiCredentials({
      apiId: auth.apiId ?? undefined,
      apiHash: auth.apiHash ?? undefined,
    });
    const proxySettings = await loadAccountProxySettings();
    const smoke = await runNativeSmokeTest({
      apiId,
      sessionString: auth.sessionString,
      proxySettings,
    });
    if (!smoke.ok) return;
    setNativeSessionCredentials({
      apiId,
      sessionString: auth.sessionString,
      proxySettings,
    });
    useAuthStore.getState().setCredentials(apiId, apiHash);
    const { startNativeRealtimeSync } = await import("./nativeBackend");
    void startNativeRealtimeSync({
      apiId,
      sessionString: auth.sessionString,
      proxySettings,
    }).catch(() => {});
    if (auth.phoneNumber) {
      await bootstrapTeleDrive(undefined, auth.phoneNumber).catch(() => {});
    }
    return;
  }

  const { getClient, initClient } = await import("@/lib/telegram/client");
  try {
    const client = getClient();
    if (client?.connected && (await client.isUserAuthorized())) {
      return;
    }
  } catch {
    // reconnect below
  }

  const { apiId, apiHash } = await resolveApiCredentials({
    apiId: auth.apiId ?? undefined,
    apiHash: auth.apiHash ?? undefined,
  });
  clearNativeSessionCredentials();
  await initClient(apiId, apiHash, auth.sessionString, true);
  if (auth.phoneNumber) {
    await bootstrapTeleDrive(undefined, auth.phoneNumber).catch(() => {});
  }
}
