import { beforeEach, describe, expect, it, vi } from "vitest";
import { makeTeleFile } from "../backup/__tests__/helpers";
import { useFileStore } from "../../stores/fileStore";
import {
  enqueueSave,
  getIndexQueue,
  mergeConcurrentIndexChanges,
  resetQueuesForTests,
} from "../storage/indexQueue";
import { serializeChunk, packChunks, parseIndexMessage } from "../storage/indexFormat";
import { hasIndexRevisionChanged, loadIndexIncremental } from "../storage/metadataStore";
import { writePendingMarker, readPendingMarker, clearPendingMarker } from "../storage/pendingIndex";
import type { TeleFile } from "../types";

const h = vi.hoisted(() => ({
  messages: new Map<number, any>(),
  getMessagesCalls: [] as any[],
  edits: [] as Array<{ id: number; text: string }>,
  sends: [] as Array<{ id: number; text: string }>,
  deletes: [] as number[][],
  nextId: 2000,
  client: null as any,
}));

vi.mock("../telegram/client", () => ({
  getClient: () => h.client,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
}));

const CHANNEL = "-100424242";

function installMockClient() {
  h.messages.clear();
  h.getMessagesCalls = [];
  h.edits = [];
  h.sends = [];
  h.deletes = [];
  h.nextId = 2000;
  h.client = {
    getInputEntity: vi.fn(async () => ({ id: 424242 })),
    getEntity: vi.fn(async () => ({ id: 424242 })),
    getMessages: vi.fn(async (_peer: any, params: any) => {
      h.getMessagesCalls.push(params);
      if (Array.isArray(params?.ids)) {
        return params.ids
          .map((id: number) => h.messages.get(id))
          .filter(Boolean);
      }
      if (params?.filter) {
        return Array.from(h.messages.values()).filter((m) =>
          String(m?.text ?? "").includes("teledrive_index")
        );
      }
      if (params?.search) {
        return Array.from(h.messages.values()).filter((m) =>
          String(m?.text ?? "").includes(params.search)
        );
      }
      if (params?.minId != null) {
        return Array.from(h.messages.values()).filter((m) => m.id > params.minId);
      }
      return Array.from(h.messages.values());
    }),
    sendMessage: vi.fn(async (_peer: any, { message }: { message: string }) => {
      const id = h.nextId++;
      h.messages.set(id, { id, text: message });
      h.sends.push({ id, text: message });
      return { id };
    }),
    editMessage: vi.fn(async (_peer: any, { message, text }: { message: number; text: string }) => {
      h.messages.set(message, { id: message, text });
      h.edits.push({ id: message, text });
      return {};
    }),
    deleteMessages: vi.fn(async (_peer: any, ids: number[]) => {
      h.deletes.push([...ids]);
      for (const id of ids) h.messages.delete(id);
      return [];
    }),
    invoke: vi.fn(async () => undefined),
  };
}

function seedEpoch(files: TeleFile[], savedAt: number, startId = 100) {
  const { chunks } = packChunks(files);
  const ids = chunks.map((_, idx) => startId + idx);
  const texts = chunks.map((chunk, idx) =>
    serializeChunk({
      teledrive_index: true,
      version: 3,
      chunkIndex: idx,
      totalChunks: chunks.length,
      savedAt,
      ...(idx === 0 ? { chunkMsgIds: ids.slice(1) } : {}),
      files: chunk,
    })
  );
  const parsed = texts.map((text, idx) => parseIndexMessage({ id: ids[idx], text })!);
  ids.forEach((id, idx) => h.messages.set(id, { id, text: texts[idx] }));
  return { ids, texts, parsed };
}

beforeEach(() => {
  resetQueuesForTests();
  clearPendingMarker(CHANNEL);
  installMockClient();
  useFileStore.setState({
    files: [],
    indexLoadState: "ready",
    indexLoadError: null,
    indexQueueState: "idle",
    indexQueueError: null,
    indexQueueRetryInSec: 0,
    bootstrapComplete: true,
    lastIndexMsgId: 0,
  });
});

describe("bidirectional multi-device sync", () => {
  it("3-way merge preserves PC additions and Mobile additions/edits/deletes", () => {
    const shared = makeTeleFile("shared", { messageId: 10, channelId: CHANNEL, name: "old.txt" });
    const deletedOnMobile = makeTeleFile("del_mob", { messageId: 11, channelId: CHANNEL });
    const deletedOnPc = makeTeleFile("del_pc", { messageId: 12, channelId: CHANNEL });
    const addedOnPc = makeTeleFile("pc_new", { messageId: 13, channelId: CHANNEL, folderPath: "/TeleDrive Backups/PC/Docs" });
    const addedOnMobile = makeTeleFile("mob_new", { messageId: 14, channelId: CHANNEL, folderPath: "/Mobile" });

    const base = [shared, deletedOnMobile, deletedOnPc];
    const localMobile = [{ ...shared, name: "renamed-on-mobile.txt", starred: true }, deletedOnPc, addedOnMobile];
    const remotePc = [shared, deletedOnMobile, addedOnPc];

    const merged = mergeConcurrentIndexChanges(base, localMobile, remotePc);
    const byId = new Map(merged.map((f) => [f.id, f]));

    expect(byId.get("shared")?.name).toBe("renamed-on-mobile.txt");
    expect(byId.get("shared")?.starred).toBe(true);
    expect(byId.has("pc_new")).toBe(true);
    expect(byId.has("mob_new")).toBe(true);
    expect(byId.has("del_mob")).toBe(false);
    expect(byId.has("del_pc")).toBe(false);
  });

  it("merges concurrent PC upload into Telegram before Mobile commits its edit", async () => {
    const baseFile = makeTeleFile("f1", { messageId: 1, channelId: CHANNEL });
    const pcFile = makeTeleFile("pc_backup", {
      messageId: 2,
      channelId: CHANNEL,
      folderPath: "/TeleDrive Backups/PC (Windows)/Docs",
    });
    const mobileFile = makeTeleFile("mob_upload", {
      messageId: 3,
      channelId: CHANNEL,
      folderPath: "/FromPhone",
    });

    // Mobile starts from epoch 1 ([f1]).
    const epoch1 = seedEpoch([baseFile], 1000, 100);
    getIndexQueue(CHANNEL).setKnownIndex(epoch1.ids, epoch1.texts, epoch1.parsed);

    // PC writes epoch 2 ([f1, pc_backup]) before Mobile's poll runs.
    h.messages.clear();
    seedEpoch([baseFile, pcFile], 2000, 100);

    // Now Mobile uploads mob_upload and saves [f1, mob_upload].
    await enqueueSave(CHANNEL, [baseFile, mobileFile]);

    // Telegram must contain all three entries — PC's backup was NOT wiped!
    const allSavedFiles = Array.from(h.messages.values())
      .map((m) => parseIndexMessage(m))
      .filter(Boolean)
      .flatMap((c) => c!.files);
    const ids = new Set(allSavedFiles.map((f) => f.id));
    expect(ids.has("f1")).toBe(true);
    expect(ids.has("pc_backup")).toBe(true);
    expect(ids.has("mob_upload")).toBe(true);
    expect(useFileStore.getState().files.some((f) => f.id === "pc_backup")).toBe(true);
  });

  it("batches hasIndexRevisionChanged requests by 100 IDs for large indexes", async () => {
    const ids = Array.from({ length: 250 }, (_, i) => i + 1);
    const texts = ids.map((id) => `chunk_${id}`);
    getIndexQueue(CHANNEL).setKnownIndex(ids, texts);
    ids.forEach((id) => h.messages.set(id, { id, text: `chunk_${id}` }));

    await expect(hasIndexRevisionChanged(CHANNEL)).resolves.toBe(false);
    expect(h.getMessagesCalls.length).toBe(3);
    expect(h.getMessagesCalls.map((c) => c.ids.length)).toEqual([100, 100, 50]);
  });

  it("does not advance incremental cursor past a truncated 200-message window", async () => {
    for (let i = 1; i <= 200; i++) {
      h.messages.set(500 + i, { id: 500 + i, text: "teledrive_file:{}" });
    }
    const res = await loadIndexIncremental(CHANNEL, 400);
    expect(res.files).toEqual([]);
    expect(res.highestMsgId).toBe(400);
  });

  it("preserves local offline flag when remote snapshot arrives", async () => {
    const file = makeTeleFile("off1", { messageId: 50, channelId: CHANNEL, offline: true });
    useFileStore.setState({ files: [file] });
    await useFileStore
      .getState()
      .setRemoteSnapshot([{ ...file, offline: false, starred: true }], undefined, CHANNEL);

    const updated = useFileStore.getState().files.find((f) => f.id === "off1");
    expect(updated?.offline).toBe(true);
    expect(updated?.starred).toBe(true);
  });

  it("pending marker roundtrip stays scoped to canonical channel id", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });
    try {
      writePendingMarker({ channelId: "424242", baseSavedAt: 100, at: 123 });
      expect(readPendingMarker(CHANNEL)?.baseSavedAt).toBe(100);
      clearPendingMarker(CHANNEL);
      expect(readPendingMarker(CHANNEL)).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});
