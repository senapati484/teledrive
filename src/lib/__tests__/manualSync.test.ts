import { beforeEach, describe, expect, it, vi } from "vitest";
import { makeTeleFile } from "../backup/__tests__/helpers";
import { useAuthStore } from "../../stores/authStore";
import { useBackupProgressStore } from "../../stores/backupProgressStore";
import { useFileStore } from "../../stores/fileStore";
import type { TeleFile } from "../types";

const h = vi.hoisted(() => ({
  clientPresent: true,
  clientConnected: true,
  restoreResult: true,
  restoreCalls: 0,
  ensureConnectedCalls: 0,
  storedChannelId: undefined as string | undefined,
  ensuredChannelId: "-100999888" as string | undefined,
  ensureChannelCalls: 0,
  bootstrapCalls: 0,
  bootstrapImpl: async () => "-100999888",
  outcome: { status: "ready" as const, files: [] as TeleFile[], savedAt: 10 },
  outcomeCalls: 0,
  pendingDebounce: false,
  uncommittedWork: false,
  pendingMarker: null as any,
  knownMeta: { ids: [100], texts: ["t"], savedAt: [10] } as {
    ids: number[];
    texts: string[];
    savedAt: number[];
  } | null,
}));

vi.mock("../telegram/client", () => ({
  getActiveNativeCredentials: () => null,
  getClient: () => {
    if (!h.clientPresent) throw new Error("TelegramClient not initialized");
    return { connected: h.clientConnected };
  },
  ensureConnected: async () => {
    h.ensureConnectedCalls++;
    if (h.restoreResult && h.clientPresent) {
      // Simulate successful reconnect only when clientConnected is already true
      // or explicitly toggled by the test.
    }
    return { connected: h.clientConnected };
  },
}));

vi.mock("../telegram/restoreSession", () => ({
  restoreSession: async () => {
    h.restoreCalls++;
    if (h.restoreResult) {
      h.clientPresent = true;
      h.clientConnected = true;
    }
    return h.restoreResult;
  },
}));

vi.mock("../telegram/channelManager", () => ({
  getStorageChannelId: async () => h.storedChannelId,
  ensureStorageChannel: async () => {
    h.ensureChannelCalls++;
    return h.ensuredChannelId;
  },
}));

vi.mock("../telegram/bootstrap", () => ({
  bootstrapTeleDrive: async () => {
    h.bootstrapCalls++;
    return h.bootstrapImpl();
  },
}));

vi.mock("../storage/metadataStore", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../storage/metadataStore")>();
  return {
    ...actual,
    loadIndexOutcome: async () => {
      h.outcomeCalls++;
      return h.outcome;
    },
  };
});

vi.mock("../upload/uploadManager", () => ({
  hasPendingUploadIndexSave: () => h.pendingDebounce,
}));

vi.mock("../storage/indexQueue", () => ({
  hasUncommittedIndexWork: () => h.uncommittedWork,
  getIndexQueue: () => ({
    getKnownIndexMeta: () => h.knownMeta,
  }),
}));

vi.mock("../storage/pendingIndex", () => ({
  readPendingMarker: () => h.pendingMarker,
}));

const { runManualSync } = await import("../sync/manualSync");
const { stopRemoteSync, setRemoteSyncInterval } = await import("../sync/remoteSync");

const CHANNEL = "-100123456";

beforeEach(() => {
  stopRemoteSync();
  setRemoteSyncInterval(0);
  h.clientPresent = true;
  h.clientConnected = true;
  h.restoreResult = true;
  h.restoreCalls = 0;
  h.ensureConnectedCalls = 0;
  h.storedChannelId = CHANNEL;
  h.ensuredChannelId = "-100999888";
  h.ensureChannelCalls = 0;
  h.bootstrapCalls = 0;
  h.bootstrapImpl = async () => {
    useFileStore.getState().setIndexLoadState("ready", null);
    useFileStore.getState().setBootstrapComplete(true);
    return CHANNEL;
  };
  h.outcome = { status: "ready", files: [], savedAt: 10 };
  h.outcomeCalls = 0;
  h.pendingDebounce = false;
  h.uncommittedWork = false;
  h.pendingMarker = null;
  h.knownMeta = { ids: [100], texts: ["t"], savedAt: [10] };

  useAuthStore.setState({ phoneNumber: "+15551234567", isAuthenticated: true });
  useBackupProgressStore.setState({ active: false, status: "idle" });
  useFileStore.setState({
    files: [],
    uploadQueue: [],
    isSyncing: false,
    indexLoadState: "ready",
    indexLoadError: null,
    bootstrapComplete: true,
    indexQueueState: "idle",
    lastIndexMsgId: 50,
    lastRemoteSyncAt: null,
  });
});

describe("runManualSync", () => {
  it("restores a missing Telegram client before syncing", async () => {
    h.clientPresent = false;
    h.clientConnected = false;
    const remote = makeTeleFile("remote-1", {
      messageId: 80,
      channelId: CHANNEL,
      folderPath: "/",
    });
    h.outcome = { status: "ready", files: [remote], savedAt: 11 };

    const result = await runManualSync({ channelId: CHANNEL });

    expect(h.restoreCalls).toBe(1);
    expect(result).toEqual({
      status: "synced",
      fileCount: 1,
      addedOrUpdated: 1,
      removed: 0,
      channelId: CHANNEL,
    });
    expect(useFileStore.getState().files.map((f) => f.id)).toContain("remote-1");
    expect(useFileStore.getState().lastIndexMsgId).toBe(100);
    expect(useFileStore.getState().isSyncing).toBe(false);
  });

  it("throws an actionable error when Telegram cannot be restored", async () => {
    h.clientPresent = false;
    h.clientConnected = false;
    h.restoreResult = false;

    await expect(runManualSync({ channelId: CHANNEL })).rejects.toThrow(
      /Unable to connect to Telegram/i,
    );
    expect(h.outcomeCalls).toBe(0);
  });

  it("throws when the client remains disconnected after ensureConnected", async () => {
    h.clientPresent = true;
    h.clientConnected = false;

    await expect(runManualSync({ channelId: CHANNEL })).rejects.toThrow(
      /disconnected/i,
    );
    expect(h.outcomeCalls).toBe(0);
  });

  it("resolves and canonicalizes channel id when omitted from UI state", async () => {
    h.storedChannelId = undefined;
    h.ensuredChannelId = "999888";
    const remote = makeTeleFile("doc-1", { messageId: 90, channelId: "-100999888" });
    h.outcome = { status: "ready", files: [remote], savedAt: 12 };

    const result = await runManualSync({ channelId: null });

    expect(h.ensureChannelCalls).toBe(1);
    expect(result.channelId).toBe("-100999888");
    expect(result.status).toBe("synced");
  });

  it("bootstraps discovery when index is loading or incomplete", async () => {
    const remote = makeTeleFile("boot-1", { messageId: 95, channelId: CHANNEL });
    useFileStore.setState({ indexLoadState: "incomplete", indexLoadError: "network" });
    h.bootstrapImpl = async () => {
      useFileStore.getState().setFiles([remote]);
      useFileStore.getState().setIndexLoadState("ready", null);
      useFileStore.getState().setBootstrapComplete(true);
      return CHANNEL;
    };

    const result = await runManualSync({ channelId: CHANNEL });

    expect(h.bootstrapCalls).toBe(1);
    expect(result).toEqual({
      status: "synced",
      fileCount: 1,
      addedOrUpdated: 1,
      removed: 0,
      channelId: CHANNEL,
    });
  });

  it("reports incomplete instead of up-to-date when bootstrap cannot load index", async () => {
    useFileStore.setState({ indexLoadState: "incomplete", indexLoadError: "timeout" });
    h.bootstrapImpl = async () => {
      useFileStore.getState().setIndexLoadState("incomplete", "timeout");
      return CHANNEL;
    };

    const result = await runManualSync({ channelId: CHANNEL });

    expect(result).toEqual({
      status: "incomplete",
      reason: "timeout",
      channelId: CHANNEL,
    });
    expect(useFileStore.getState().isSyncing).toBe(false);
  });

  it("reports up-to-date when remote snapshot matches local files identically", async () => {
    const existing = makeTeleFile("same", {
      messageId: 77,
      channelId: CHANNEL,
      folderPath: "/",
    });
    useFileStore.setState({ files: [existing] });
    h.outcome = { status: "ready", files: [{ ...existing }], savedAt: 10 };

    const result = await runManualSync({ channelId: CHANNEL });

    expect(result).toEqual({
      status: "up-to-date",
      fileCount: 1,
      channelId: CHANNEL,
    });
    expect(useFileStore.getState().lastRemoteSyncAt).not.toBeNull();
  });

  it("reports incomplete without clobbering local files when loadIndexOutcome fails", async () => {
    const existing = makeTeleFile("keep", { messageId: 42, channelId: CHANNEL });
    useFileStore.setState({ files: [existing] });
    h.outcome = { status: "incomplete", reason: "network", files: [existing] } as any;

    const result = await runManualSync({ channelId: CHANNEL });

    expect(result).toEqual({
      status: "incomplete",
      reason: "network",
      channelId: CHANNEL,
    });
    expect(useFileStore.getState().files.map((f) => f.id)).toEqual(["keep"]);
  });

  it("defers when uploads, backup, or pending saves are active", async () => {
    useFileStore.setState({
      uploadQueue: [
        { id: "u1", name: "a.bin", size: 10, progress: 50, status: "uploading" },
      ],
    });
    expect(await runManualSync({ channelId: CHANNEL })).toEqual({
      status: "busy",
      reason: "transfers-active",
      channelId: CHANNEL,
    });

    useFileStore.setState({ uploadQueue: [] });
    useBackupProgressStore.setState({ active: true, status: "uploading" });
    expect(await runManualSync({ channelId: CHANNEL })).toEqual({
      status: "busy",
      reason: "backup-active",
      channelId: CHANNEL,
    });

    useBackupProgressStore.setState({ active: false, status: "idle" });
    h.pendingDebounce = true;
    expect(await runManualSync({ channelId: CHANNEL })).toEqual({
      status: "busy",
      reason: "save-pending",
      channelId: CHANNEL,
    });
    expect(h.outcomeCalls).toBe(0);
  });

  it("returns busy and leaves local edits untouched when files change during fetch", async () => {
    const initial = makeTeleFile("initial", {
      messageId: 40,
      channelId: CHANNEL,
      folderPath: "/",
    });
    const localEdit = makeTeleFile("local-new", {
      messageId: 41,
      channelId: CHANNEL,
      folderPath: "/",
    });
    const remote = makeTeleFile("remote-old", {
      messageId: 39,
      channelId: CHANNEL,
      folderPath: "/",
    });
    useFileStore.setState({ files: [initial] });
    const origOutcome = h.outcome;
    // Simulate a local edit landing while loadIndexOutcome is awaiting Telegram
    h.outcome = { status: "ready", files: [remote], savedAt: 10 };
    const origSetSyncing = useFileStore.getState().setSyncing;
    useFileStore.setState({
      setSyncing: (val: boolean) => {
        origSetSyncing(val);
        if (val) {
          useFileStore.setState({ files: [initial, localEdit] });
        }
      },
    });
    try {
      const result = await runManualSync({ channelId: CHANNEL });
      expect(result).toEqual({
        status: "busy",
        reason: "save-pending",
        channelId: CHANNEL,
      });
      expect(useFileStore.getState().files.map((f) => f.id)).toEqual([
        "initial",
        "local-new",
      ]);
      expect(useFileStore.getState().isSyncing).toBe(false);
    } finally {
      useFileStore.setState({ setSyncing: origSetSyncing });
      h.outcome = origOutcome;
    }
  });
});
