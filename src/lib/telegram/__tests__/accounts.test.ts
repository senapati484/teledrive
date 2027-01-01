import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  canonicalAccountId,
  extractAccountProfile,
  formatAccountInitials,
  formatAccountLabel,
  listSavedAccounts,
  removeSavedAccountRecord,
  saveAccountRecord,
  switchToAccount,
} from "../accounts";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import { useTransferStore } from "@/stores/transferStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";

const h = vi.hoisted(() => ({
  isWeb: true,
  initClient: vi.fn(async () => {}),
  disconnectClient: vi.fn(async () => {}),
  isUserAuthorized: vi.fn(async () => true),
  getMe: vi.fn(async () => ({
    id: 202,
    phone: "14155550102",
    firstName: "Premium",
    lastName: "User",
    username: "prem_user",
    premium: true,
  })),
  bootstrapTeleDrive: vi.fn(async () => "-100999"),
  getStorageChannelId: vi.fn(async () => "-100999"),
  flushAllQueues: vi.fn(async () => []),
  stopRemoteSync: vi.fn(),
  stopIndexRetries: vi.fn(),
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isWebRuntime: () => h.isWeb,
  isTauriRuntime: () => !h.isWeb,
}));

vi.mock("@/lib/telegram/client", () => ({
  initClient: h.initClient,
  disconnectClient: h.disconnectClient,
  clearNativeSessionCredentials: vi.fn(),
  setNativeSessionCredentials: vi.fn(),
  getActiveNativeCredentials: vi.fn(() => null),
  getClient: () => ({
    connected: true,
    isUserAuthorized: h.isUserAuthorized,
    getMe: h.getMe,
  }),
}));

vi.mock("@/lib/telegram/bootstrap", () => ({
  bootstrapTeleDrive: h.bootstrapTeleDrive,
  stopIndexRetries: h.stopIndexRetries,
}));

vi.mock("@/lib/telegram/channelManager", () => ({
  getStorageChannelId: h.getStorageChannelId,
  setCustomStorageChannel: vi.fn(async () => "-100999"),
}));

vi.mock("@/lib/sync/remoteSync", () => ({
  stopRemoteSync: h.stopRemoteSync,
}));

vi.mock("@/lib/storage/indexQueue", () => ({
  flushAllQueues: h.flushAllQueues,
}));

function installMemoryLocalStorage() {
  const map = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (k: string) => map.get(k) ?? null,
    setItem: (k: string, v: string) => {
      map.set(k, String(v));
    },
    removeItem: (k: string) => {
      map.delete(k);
    },
    clear: () => {
      map.clear();
    },
  });
}

describe("multi-account management", () => {
  beforeEach(() => {
    h.isWeb = true;
    h.initClient.mockClear();
    h.disconnectClient.mockClear();
    h.isUserAuthorized.mockReset().mockResolvedValue(true);
    h.bootstrapTeleDrive.mockClear();
    h.flushAllQueues.mockClear();
    h.stopRemoteSync.mockClear();
    h.stopIndexRetries.mockClear();
    installMemoryLocalStorage();
    useAuthStore.getState().logout({ preserveCache: true });
    useFileStore.getState().resetForAccountSwitch();
    useFileStore.setState({ uploadQueue: [] });
    useTransferStore.setState({ downloads: [] });
    useBackupProgressStore.setState({ active: false });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("canonicalizes ids, extracts profile metadata, and formats labels cleanly", () => {
    expect(canonicalAccountId(" +919876543210 ")).toBe("+919876543210");
    expect(canonicalAccountId("", "12345")).toBe("uid:12345");

    const extracted = extractAccountProfile({
      id: 42,
      phone: "14155550199",
      firstName: "Ada",
      lastName: "Lovelace",
      username: "@adal",
      premium: true,
    });
    expect(extracted).toEqual({
      phone: "+14155550199",
      displayName: "Ada Lovelace",
      username: "adal",
      userId: "42",
      isPremium: true,
    });
    expect(formatAccountLabel({ id: "+1", ...extracted })).toBe(
      "Ada Lovelace",
    );
    expect(formatAccountInitials(extracted)).toBe("AL");
    expect(formatAccountInitials({ phone: "+918653420095" })).toBe("95");
    expect(formatAccountInitials({ username: "sayan", phone: "" })).toBe("SA");
    expect(formatAccountInitials({ phone: "" })).toBe("TD");
  });

  it("saves multiple accounts and switches cleanly without calling LogOut", async () => {
    await saveAccountRecord({
      phone: "+911111111111",
      session: "session-regular",
      displayName: "Regular User",
      isPremium: false,
    });
    await saveAccountRecord({
      phone: "+14155550102",
      session: "session-premium",
      displayName: "Premium User",
      username: "prem_user",
      isPremium: true,
    });

    // Switch back to regular account, then to premium account
    useAuthStore
      .getState()
      .setSession("session-regular", "+911111111111", {
        accountId: "+911111111111",
        isPremium: false,
      });

    const switched = await switchToAccount("+14155550102");
    expect(switched.phone).toBe("+14155550102");
    expect(switched.isPremium).toBe(true);
    expect(h.flushAllQueues).toHaveBeenCalledTimes(1);
    expect(h.stopRemoteSync).toHaveBeenCalledTimes(1);
    expect(h.disconnectClient).toHaveBeenCalledTimes(1);
    expect(h.bootstrapTeleDrive).toHaveBeenCalledWith(undefined, "+14155550102");
    expect(useAuthStore.getState().phoneNumber).toBe("+14155550102");
    expect(useAuthStore.getState().isPremium).toBe(true);

    const list = await listSavedAccounts();
    expect(list.activeAccountId).toBe("+14155550102");
    expect(list.accounts).toHaveLength(2);

    const afterRemove = await removeSavedAccountRecord("+911111111111");
    expect(afterRemove.accounts).toHaveLength(1);
    expect(afterRemove.accounts[0].id).toBe("+14155550102");
  });

  it("refuses switching while uploads or downloads are active", async () => {
    await saveAccountRecord({
      phone: "+14155550102",
      session: "session-premium",
      isPremium: true,
    });
    useFileStore.setState({
      uploadQueue: [
        {
          id: "u1",
          name: "big.zip",
          size: 1024,
          progress: 25,
          status: "uploading",
        },
      ],
    });

    await expect(switchToAccount("+14155550102")).rejects.toThrow(
      /active uploads/i,
    );
  });
});
