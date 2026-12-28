import { normalizeFolderPath } from "../files/pathUtils";
import { logger } from "../logger";
import { isTauriRuntime } from "../runtime/bridge";
import { useEncryptionStore } from "../secure/e2ee";
import { channelIdKey, getSecret, VAULT_KEY_CHANNEL_ID } from "../secure/vault";
import { getMtprotoBackendMode, isNativeMtprotoAvailable } from "../telegram/nativeBackend";
import { canonicalChannelId } from "../telegram/peerId";
import { resolveNativeChannelRef } from "../telegram/rpcClient";
import {
  getActiveNativeCredentials,
  registerClientTeardownListener,
  registerNativeCredentialsChangeListener,
} from "../telegram/sessionState";
import type { TeleFile } from "../types";
import { useAppLockStore } from "../../stores/appLockStore";
import { useAuthStore } from "../../stores/authStore";
import { useFileStore } from "../../stores/fileStore";

interface NativeCatalogSegmentPayload {
  messageId: number;
  size: number;
}

interface NativeCatalogFilePayload {
  id: string;
  name: string;
  folderPath: string;
  mime: string;
  size: number;
  plainSize: number;
  uploadedAt: number;
  messageId: number;
  hash?: string;
  segments: NativeCatalogSegmentPayload[];
  encrypted: boolean;
  encSalt?: string;
  trashed: boolean;
  archived: boolean;
}

interface NativeCatalogSnapshotPayload {
  accountId?: string;
  apiId: number;
  sessionString: string;
  proxySettings: NonNullable<ReturnType<typeof getActiveNativeCredentials>>["proxySettings"];
  channelId: string;
  accessHash: string;
  e2eeKeyB64: string | null;
  keysBySalt: Record<string, string>;
  files: NativeCatalogFilePayload[];
}

const DEBOUNCE_MS = 150;

let syncActive = false;
let wasSynced = false;
let syncSeq = 0;
let ipcChain: Promise<void> = Promise.resolve();
let debounceTimer: ReturnType<typeof setTimeout> | null = null;
let stopSubscriptions: (() => void) | null = null;

let lastPushedSignature: string | null = null;
let lastFilesRef: TeleFile[] | null = null;
let lastKeysBySaltRef: Record<string, CryptoKey> | null = null;
let cachedMasterKeyRef: CryptoKey | null = null;
const exportedKeyCache = new WeakMap<CryptoKey, string>();

function enqueueIpc(task: () => Promise<void>): Promise<void> {
  const next = ipcChain.then(task, task);
  ipcChain = next.catch(() => {});
  return next;
}

function serializeFile(file: TeleFile): NativeCatalogFilePayload {
  const name = String(file.name ?? "").trim().replace(/^\/+|\/+$/g, "").normalize("NFC");
  const folderPath = normalizeFolderPath(file.folderPath);
  const size = Number.isFinite(file.size) && file.size > 0 ? Math.trunc(file.size) : 0;
  const plainSize =
    file.enc?.plainSize && Number.isFinite(file.enc.plainSize) && file.enc.plainSize > 0
      ? Math.trunc(file.enc.plainSize)
      : size;
  const uploadedAt =
    Number.isFinite(file.uploadedAt) && file.uploadedAt > 0 ? Math.trunc(file.uploadedAt) : 0;
  const messageId =
    Number.isFinite(file.messageId) && file.messageId > 0 ? Math.trunc(file.messageId) : 0;
  const segments: NativeCatalogSegmentPayload[] = Array.isArray(file.segments)
    ? file.segments
        .filter((s) => Number.isFinite(s?.messageId) && s.messageId > 0)
        .map((s) => ({
          messageId: Math.trunc(s.messageId),
          size: Number.isFinite(s.size) && s.size > 0 ? Math.trunc(s.size) : 0,
        }))
    : [];

  return {
    id: file.id,
    name,
    folderPath,
    mime: file.mime || "application/octet-stream",
    size,
    plainSize,
    uploadedAt,
    messageId,
    ...(file.hash ? { hash: file.hash } : {}),
    segments,
    encrypted: Boolean(file.enc),
    ...(file.enc?.v === 1 && file.enc.s ? { encSalt: file.enc.s } : {}),
    trashed: Boolean(file.trashed),
    archived: Boolean(file.archived),
  };
}

async function resolveChannelId(): Promise<string | null> {
  const phone = useAuthStore.getState().phoneNumber;
  if (phone) {
    const perAccount = await getSecret(channelIdKey(phone));
    if (perAccount) return canonicalChannelId(perAccount);
  }
  const fallback = await getSecret(VAULT_KEY_CHANNEL_ID);
  return fallback ? canonicalChannelId(fallback) : null;
}

async function exportCryptoKeyCached(key: CryptoKey | null): Promise<string | null> {
  if (!key) return null;
  const cached = exportedKeyCache.get(key);
  if (cached) return cached;
  if (typeof crypto === "undefined" || !crypto.subtle) {
    return null;
  }
  try {
    const raw = new Uint8Array(await crypto.subtle.exportKey("raw", key));
    let bin = "";
    for (let i = 0; i < raw.length; i++) bin += String.fromCharCode(raw[i]);
    const b64 = btoa(bin);
    exportedKeyCache.set(key, b64);
    return b64;
  } catch {
    return null;
  }
}

async function exportKeysBySalt(
  keysBySalt: Record<string, CryptoKey>
): Promise<Record<string, string>> {
  const out: Record<string, string> = {};
  for (const [salt, key] of Object.entries(keysBySalt)) {
    const b64 = await exportCryptoKeyCached(key);
    if (salt && b64) out[salt] = b64;
  }
  return out;
}

export async function clearNativeWebdavCatalog(): Promise<void> {
  syncSeq += 1;
  if (debounceTimer) {
    clearTimeout(debounceTimer);
    debounceTimer = null;
  }
  lastPushedSignature = null;
  lastFilesRef = null;
  lastKeysBySaltRef = null;
  cachedMasterKeyRef = null;
  wasSynced = false;
  if (!isTauriRuntime()) return;
  await enqueueIpc(async () => {
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("webdav_clear_catalog");
    } catch (err) {
      logger.warn("[webdav] Failed to clear native catalog:", err);
    }
  });
}

async function pushSnapshotNow(force = false): Promise<void> {
  if (!isTauriRuntime()) return;
  const auth = useAuthStore.getState();
  const fileState = useFileStore.getState();
  const encState = useEncryptionStore.getState();

  const eligible =
    syncActive &&
    getMtprotoBackendMode() === "rust" &&
    auth.isAuthenticated &&
    !useAppLockStore.getState().isLocked &&
    fileState.indexLoadState === "ready" &&
    fileState.bootstrapComplete;

  if (!eligible) {
    if (wasSynced) await clearNativeWebdavCatalog();
    return;
  }

  const creds = getActiveNativeCredentials();
  if (!creds) {
    if (wasSynced) await clearNativeWebdavCatalog();
    return;
  }

  const seq = ++syncSeq;
  try {
    if (!(await isNativeMtprotoAvailable())) {
      if (seq === syncSeq && wasSynced) await clearNativeWebdavCatalog();
      return;
    }
    const channelId = await resolveChannelId();
    if (!channelId || seq !== syncSeq) {
      if (!channelId && seq === syncSeq && wasSynced) await clearNativeWebdavCatalog();
      return;
    }

    const accountId = (auth.activeAccountId ?? auth.phoneNumber ?? "").trim();
    const proxyKey = JSON.stringify(creds.proxySettings);
    const sig = `${accountId}|${creds.apiId}|${creds.sessionString}|${proxyKey}|${channelId}|${encState.masterKey ? "k" : "n"}|${Object.keys(encState.keysBySalt).sort().join(",")}`;
    if (
      !force &&
      wasSynced &&
      lastPushedSignature === sig &&
      lastFilesRef === fileState.files &&
      cachedMasterKeyRef === encState.masterKey &&
      lastKeysBySaltRef === encState.keysBySalt
    ) {
      return;
    }

    const [channelRef, e2eeKeyB64, keysBySalt] = await Promise.all([
      resolveNativeChannelRef(creds, channelId),
      exportCryptoKeyCached(encState.masterKey),
      exportKeysBySalt(encState.keysBySalt),
    ]);
    if (seq !== syncSeq) return;

    const latestFiles = useFileStore.getState().files;
    const snapshot: NativeCatalogSnapshotPayload = {
      ...(accountId ? { accountId } : {}),
      apiId: creds.apiId,
      sessionString: creds.sessionString,
      proxySettings: creds.proxySettings,
      channelId: String(channelRef.channelId),
      accessHash: String(channelRef.accessHash),
      e2eeKeyB64,
      keysBySalt,
      files: latestFiles.map(serializeFile),
    };

    const { invoke } = await import("@tauri-apps/api/core");
    if (seq !== syncSeq) return;
    await enqueueIpc(async () => {
      if (seq !== syncSeq) return;
      await invoke("webdav_sync_catalog", { snapshot });
      if (seq === syncSeq) {
        wasSynced = true;
        lastPushedSignature = sig;
        lastFilesRef = latestFiles;
        cachedMasterKeyRef = encState.masterKey;
        lastKeysBySaltRef = encState.keysBySalt;
      }
    });
  } catch (err) {
    logger.warn("[webdav] Failed to sync native catalog (falling back to bridge):", err);
    if (seq === syncSeq && wasSynced) {
      await clearNativeWebdavCatalog();
    }
  }
}

function scheduleSync(): void {
  if (!syncActive || !isTauriRuntime()) return;
  if (debounceTimer) clearTimeout(debounceTimer);
  debounceTimer = setTimeout(() => {
    debounceTimer = null;
    void pushSnapshotNow(false);
  }, DEBOUNCE_MS);
}

/** Enables or disables Rust catalog mirroring based on whether WebDAV is running. */
export function setWebdavCatalogSyncActive(active: boolean): void {
  syncActive = active;
  if (!active) {
    void clearNativeWebdavCatalog();
    return;
  }
  void pushSnapshotNow(true);
}

/** Immediately pushes any pending catalog changes (used after WebDAV mutations). */
export async function flushNativeWebdavCatalogSync(): Promise<void> {
  if (!syncActive || !isTauriRuntime()) return;
  if (debounceTimer) {
    clearTimeout(debounceTimer);
    debounceTimer = null;
  }
  await pushSnapshotNow(false);
}

/** Subscribes to file, auth, encryption, and teardown stores while WebDAV bridge is active. */
export function startNativeWebdavCatalogSync(): () => void {
  if (stopSubscriptions) return stopSubscriptions;

  const unsubFiles = useFileStore.subscribe((state, prev) => {
    if (
      state.files !== prev.files ||
      state.indexLoadState !== prev.indexLoadState ||
      state.bootstrapComplete !== prev.bootstrapComplete
    ) {
      if (!state.bootstrapComplete || state.indexLoadState !== "ready") {
        void clearNativeWebdavCatalog();
      } else {
        scheduleSync();
      }
    }
  });

  const unsubAuth = useAuthStore.subscribe((state, prev) => {
    if (!state.isAuthenticated) {
      void clearNativeWebdavCatalog();
      return;
    }
    if (
      state.activeAccountId !== prev.activeAccountId ||
      state.phoneNumber !== prev.phoneNumber ||
      state.sessionString !== prev.sessionString ||
      state.isAuthenticated !== prev.isAuthenticated
    ) {
      void pushSnapshotNow(true);
    }
  });

  const unsubEnc = useEncryptionStore.subscribe((state, prev) => {
    if (state.masterKey !== prev.masterKey || state.keysBySalt !== prev.keysBySalt) {
      void pushSnapshotNow(true);
    }
  });

  const unsubLock = useAppLockStore.subscribe((state, prev) => {
    if (state.isLocked && !prev.isLocked) {
      void clearNativeWebdavCatalog();
    } else if (!state.isLocked && prev.isLocked) {
      void pushSnapshotNow(true);
    }
  });

  const unsubTeardown = registerClientTeardownListener(() => {
    void clearNativeWebdavCatalog();
  });

  const unsubCreds = registerNativeCredentialsChangeListener(() => {
    if (!getActiveNativeCredentials()) {
      void clearNativeWebdavCatalog();
    } else {
      scheduleSync();
    }
  });

  stopSubscriptions = () => {
    unsubFiles();
    unsubAuth();
    unsubEnc();
    unsubLock();
    unsubTeardown();
    unsubCreds();
    stopSubscriptions = null;
    if (debounceTimer) {
      clearTimeout(debounceTimer);
      debounceTimer = null;
    }
    void clearNativeWebdavCatalog();
  };

  return stopSubscriptions;
}

/** Exposed for unit tests. */
export function resetNativeWebdavCatalogSyncForTests(): void {
  stopSubscriptions?.();
  syncActive = false;
  wasSynced = false;
  syncSeq = 0;
  lastPushedSignature = null;
  lastFilesRef = null;
  lastKeysBySaltRef = null;
  cachedMasterKeyRef = null;
  if (debounceTimer) {
    clearTimeout(debounceTimer);
    debounceTimer = null;
  }
}
