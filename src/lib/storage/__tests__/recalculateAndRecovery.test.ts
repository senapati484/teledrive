import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TeleFile } from "../../types";
import { useFileStore } from "../../../stores/fileStore";
import { useRecoveryStore } from "../../../stores/recoveryStore";

const h = vi.hoisted(() => ({
  client: null as any,
}));

vi.mock("../../telegram/client", () => ({
  getClient: () => h.client,
  ensureConnected: vi.fn(async () => {}),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
}));

vi.mock("../offlineStorage", () => ({
  syncOfflineStatusWithDisk: async (files: TeleFile[]) => files,
}));

import {
  buildUploadCaption,
  extractChannelMediaFiles,
} from "../channelFileParser";
import { serializeChunk } from "../indexFormat";
import {
  enqueueSave,
  getUncommittedIndexState,
  resetQueuesForTests,
  setCommitImplForTests,
} from "../indexQueue";
import {
  findMostRecentCoherentEpoch,
  loadIndexOutcome,
  parseIndexMessages,
} from "../metadataStore";
import { recalculateChannelStorage } from "../recalculateStorage";
import { mergeIndexFromRecovery, scanIndexHistory } from "../recovery";
import {
  getDeletedMessageIds,
  recordDeletedMessages,
  resetDeletedMessagesForTests,
} from "../tombstones";

const CHANNEL = "-100999888";
const GB = 1024 * 1024 * 1024;

class MemoryStorage {
  private map = new Map<string, string>();
  getItem(key: string) {
    return this.map.get(key) ?? null;
  }
  setItem(key: string, value: string) {
    this.map.set(key, String(value));
  }
  removeItem(key: string) {
    this.map.delete(key);
  }
  clear() {
    this.map.clear();
  }
}

class FakeChannelClient {
  messages: any[] = [];
  failOnceBySearchOrFilter = new Set<string>();
  disableSearch = false;

  async getInputEntity() {
    return { channelId: 999888 };
  }

  async getMessages(_peer: any, opts: any = {}) {
    if (opts.ids) {
      const ids = new Set<number>(opts.ids.map(Number));
      return this.messages.filter((m) => ids.has(Number(m.id)));
    }
    if (opts.search) {
      if (this.disableSearch) return [];
      if (this.failOnceBySearchOrFilter.has("search")) {
        this.failOnceBySearchOrFilter.delete("search");
        throw new Error("Timeout of 10000ms exceeded for search");
      }
      const query = String(opts.search);
      const offset = Number(opts.offsetId ?? 0);
      return [...this.messages]
        .filter((m) => {
          const txt = String(m.text ?? m.message ?? "");
          return txt.includes(query) && (!offset || Number(m.id) < offset);
        })
        .sort((a, b) => Number(b.id) - Number(a.id))
        .slice(0, opts.limit ?? 100);
    }

    const filterName = opts.filter?.className ?? opts.filter?._ ?? "";
    if (filterName.includes("Pinned")) {
      return [...this.messages].filter((m) => m.pinned);
    }
    if (filterName.includes("Document")) {
      if (this.failOnceBySearchOrFilter.has("doc")) {
        this.failOnceBySearchOrFilter.delete("doc");
        throw new Error("network reset");
      }
      const offset = Number(opts.offsetId ?? 0);
      return [...this.messages]
        .filter(
          (m) =>
            m.media?.document &&
            !m.isNonDocMedia &&
            (!offset || Number(m.id) < offset)
        )
        .sort((a, b) => Number(b.id) - Number(a.id))
        .slice(0, opts.limit ?? 100);
    }

    const offset = Number(opts.offsetId ?? 0);
    return [...this.messages]
      .filter((m) => !offset || Number(m.id) < offset)
      .sort((a, b) => Number(b.id) - Number(a.id))
      .slice(0, opts.limit ?? 100);
  }
}

function makeTeleFile(id: string, overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id,
    name: `${id}.bin`,
    size: 1 * GB,
    mime: "application/octet-stream",
    folderPath: "/",
    messageId: 100,
    channelId: CHANNEL,
    uploadedAt: 1_700_000_000_000,
    starred: false,
    trashed: false,
    ...overrides,
  };
}

function compressedIndexMsg(
  id: number,
  chunkIndex: number,
  totalChunks: number,
  files: TeleFile[],
  options: { savedAt?: number; chunkMsgIds?: number[]; pinned?: boolean } = {}
) {
  return {
    id,
    pinned: options.pinned ?? false,
    date: 1700000000 + id,
    editDate: 1700000000 + id,
    text: serializeChunk({
      teledrive_index: true,
      version: 3,
      chunkIndex,
      totalChunks,
      savedAt: options.savedAt ?? 1_700_000_000_000,
      ...(options.chunkMsgIds ? { chunkMsgIds: options.chunkMsgIds } : {}),
      files,
    }),
  };
}

function uploadedDocMsg(
  id: number,
  fileName: string,
  size: number,
  caption: string,
  extra: { isNonDocMedia?: boolean } = {}
) {
  return {
    id,
    date: 1700000000 + id,
    message: caption,
    isNonDocMedia: extra.isNonDocMedia ?? false,
    media: {
      document: {
        mimeType: "application/octet-stream",
        size,
        attributes: [{ className: "DocumentAttributeFilename", fileName }],
      },
    },
  };
}

beforeEach(() => {
  (globalThis as any).localStorage = new MemoryStorage();
  resetQueuesForTests();
  resetDeletedMessagesForTests();
  h.client = new FakeChannelClient();
  useRecoveryStore.setState({ open: false, channelId: null, count: 0 });
  useFileStore.setState({
    files: [],
    uploadQueue: [],
    indexLoadState: "ready",
    indexLoadError: null,
    indexQueueState: "idle",
    indexQueueError: null,
    indexQueueRetryInSec: 0,
    bootstrapComplete: true,
    lastIndexMsgId: 0,
  });
});

afterEach(() => {
  vi.useRealTimers();
  resetQueuesForTests();
  resetDeletedMessagesForTests();
  delete (globalThis as any).localStorage;
});

describe("multi-segment caption & channelFileParser", () => {
  it("always emits <=1024-char captions even for deeply nested paths", () => {
    const deepPath = "/" + Array.from({ length: 40 }, (_, i) => `folder_${i}_${"x".repeat(25)}`).join("/");
    const c0 = buildUploadCaption({
      folderPath: deepPath,
      fileName: "MyGameArchive.iso",
      seg: 0,
      totalSegs: 3,
    });
    const c1 = buildUploadCaption({
      folderPath: deepPath,
      fileName: "MyGameArchive.iso",
      seg: 1,
      totalSegs: 3,
    });
    expect(c0.length).toBeLessThanOrEqual(1024);
    expect(c1.length).toBeLessThanOrEqual(1024);
    expect(c0.startsWith("teledrive_file:")).toBe(true);
    expect(c1.startsWith("teledrive_file_part:")).toBe(true);

    const assembled = extractChannelMediaFiles(
      [
        uploadedDocMsg(1, "MyGameArchive.iso.part001", 1.9 * GB, c0),
        uploadedDocMsg(2, "MyGameArchive.iso.part002", 1.9 * GB, c1),
        uploadedDocMsg(
          3,
          "MyGameArchive.iso.part003",
          1.2 * GB,
          buildUploadCaption({
            folderPath: deepPath,
            fileName: "MyGameArchive.iso",
            seg: 2,
            totalSegs: 3,
          })
        ),
      ],
      CHANNEL
    );
    expect(assembled).toHaveLength(1);
    expect(assembled[0]).toMatchObject({
      name: "MyGameArchive.iso",
      size: 5 * GB,
      messageId: 1,
    });
    expect(assembled[0].segments).toHaveLength(3);
  });
});

describe("sendAllNew trailing commit chunk epoch discovery", () => {
  it("assembles a manifest-omitted COW epoch emitted in [1..N-1, 0] order", () => {
    const f0 = makeTeleFile("f0", { messageId: 1 });
    const f1 = makeTeleFile("f1", { messageId: 2 });
    const f2 = makeTeleFile("f2", { messageId: 3 });

    const msgs = [
      // Interrupted older COW write
      compressedIndexMsg(5, 1, 3, [f1], { savedAt: 1000 }),
      // Completed COW write: chunks 1, 2, then chunk 0
      compressedIndexMsg(10, 1, 3, [f1], { savedAt: 2000 }),
      compressedIndexMsg(11, 2, 3, [f2], { savedAt: 2000 }),
      compressedIndexMsg(12, 0, 3, [f0], { savedAt: 2000 }),
    ];

    const parsed = parseIndexMessages(msgs);
    const epoch = findMostRecentCoherentEpoch(parsed);
    expect(epoch).not.toBeNull();
    expect(epoch!.map((c) => c.chunkIndex)).toEqual([0, 1, 2]);
    expect(epoch!.map((c) => c.msgId)).toEqual([12, 10, 11]);
  });
});

describe("Recalculate Storage durability", () => {
  it("never drops uncommitted queued files (8GB local vs 3GB remote) and saves full state", async () => {
    vi.useFakeTimers();
    const fake = h.client as FakeChannelClient;
    const oldFile = makeTeleFile("old_3gb", {
      name: "Existing3GB.bin",
      size: 3 * GB,
      messageId: 10,
      folderPath: "/Library",
    });
    const newGame5Gb = makeTeleFile("game_5gb", {
      name: "CyberGame.iso",
      size: 5 * GB,
      messageId: 20,
      folderPath: "/Games",
    });

    // Remote Telegram index only contains the older 3 GB file
    fake.messages = [
      compressedIndexMsg(50, 0, 1, [oldFile], { savedAt: 1000, chunkMsgIds: [], pinned: true }),
      uploadedDocMsg(10, "Existing3GB.bin", 3 * GB, 'teledrive_file:{"folder":"/Library"}'),
      uploadedDocMsg(20, "CyberGame.iso", 5 * GB, 'teledrive_file:{"folder":"/Games"}'),
    ];

    // Queue is stuck/retrying with the 8 GB state due to a transient failure
    let shouldFail = true;
    const committed: TeleFile[][] = [];
    setCommitImplForTests(CHANNEL, async (state) => {
      if (shouldFail) throw new Error("network timeout");
      committed.push(state);
    });

    const full8Gb = [oldFile, newGame5Gb];
    useFileStore.setState({ files: full8Gb });
    const pendingSave = enqueueSave(CHANNEL, full8Gb);
    await vi.advanceTimersByTimeAsync(0);

    // Trigger Recalculate Storage while the 8 GB save is retrying
    const res = await recalculateChannelStorage(CHANNEL);
    expect(res.status).toBe("ready");
    expect(res.preservedCount).toBeGreaterThanOrEqual(1);

    const activeBytes = res.files
      .filter((f) => f.mime !== "inode/directory")
      .reduce((sum, f) => sum + f.size, 0);
    expect(activeBytes).toBe(8 * GB);
    expect(getUncommittedIndexState(CHANNEL)?.some((f) => f.id === "game_5gb")).toBe(true);

    // healAndSave inside loadIndexOutcome must NOT have wiped the queued 8GB state
    shouldFail = false;
    await vi.advanceTimersByTimeAsync(2_000);
    await pendingSave;
    const lastCommitted = committed[committed.length - 1];
    expect(lastCommitted).toBeDefined();
    expect(lastCommitted.some((f) => f.id === "game_5gb")).toBe(true);
  });

  it("preserves live message-backed local files missing from stale remote index and drops deleted ones", async () => {
    const fake = h.client as FakeChannelClient;
    const remoteFile = makeTeleFile("remote_3gb", {
      size: 3 * GB,
      messageId: 10,
    });
    const liveLocalMissingFromRemote = makeTeleFile("local_5gb", {
      name: "LiveGame.iso",
      size: 5 * GB,
      messageId: 20,
    });
    const deletedOnOtherDevice = makeTeleFile("deleted_elsewhere", {
      name: "Deleted.zip",
      size: 1 * GB,
      messageId: 30,
    });

    fake.messages = [
      compressedIndexMsg(50, 0, 1, [remoteFile], { savedAt: 1000, chunkMsgIds: [], pinned: true }),
      uploadedDocMsg(10, "remote.bin", 3 * GB, 'teledrive_file:{"folder":"/"}'),
      uploadedDocMsg(20, "LiveGame.iso", 5 * GB, 'teledrive_file:{"folder":"/"}'),
      // Message 30 is gone from Telegram
    ];

    useFileStore.setState({
      files: [remoteFile, liveLocalMissingFromRemote, deletedOnOtherDevice],
    });
    const saved: TeleFile[][] = [];
    setCommitImplForTests(CHANNEL, async (state) => {
      saved.push(state);
    });

    const res = await recalculateChannelStorage(CHANNEL);
    expect(res.status).toBe("ready");
    expect(res.files.map((f) => f.id).sort()).toEqual(["local_5gb", "remote_3gb"]);
    expect(saved[saved.length - 1]?.map((f) => f.id).sort()).toEqual([
      "local_5gb",
      "remote_3gb",
    ]);
  });

  it("auto-recovers new multi-segment uploads past remote high-water during recalculate", async () => {
    const fake = h.client as FakeChannelClient;
    const base = makeTeleFile("base_3gb", { size: 3 * GB, messageId: 10 });

    fake.messages = [
      compressedIndexMsg(50, 0, 1, [base], { savedAt: 1000, chunkMsgIds: [], pinned: true }),
      uploadedDocMsg(10, "base.bin", 3 * GB, 'teledrive_file:{"folder":"/"}'),
      // 3-segment 5 GB file uploaded after index chunk 50
      uploadedDocMsg(
        60,
        "EldenRing.iso.part001",
        2 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "EldenRing.iso", seg: 0, totalSegs: 3 })
      ),
      uploadedDocMsg(
        61,
        "EldenRing.iso.part002",
        2 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "EldenRing.iso", seg: 1, totalSegs: 3 })
      ),
      uploadedDocMsg(
        62,
        "EldenRing.iso.part003",
        1 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "EldenRing.iso", seg: 2, totalSegs: 3 })
      ),
    ];

    useFileStore.setState({ files: [base] });
    setCommitImplForTests(CHANNEL, async () => {});

    const res = await recalculateChannelStorage(CHANNEL);
    expect(res.status).toBe("ready");
    expect(res.orphanRecoveredCount).toBe(1);
    const restoredGame = res.files.find((f) => f.name === "EldenRing.iso");
    expect(restoredGame).toBeDefined();
    expect(restoredGame?.size).toBe(5 * GB);
    expect(restoredGame?.segments).toHaveLength(3);
  });

  it("allows healAndSave when loadIndexOutcome runs with an empty queue", async () => {
    const fake = h.client as FakeChannelClient;
    const nested = makeTeleFile("nested", { messageId: 10, folderPath: "/A/B" });
    fake.messages = [
      compressedIndexMsg(50, 0, 1, [nested], { savedAt: 1000, chunkMsgIds: [], pinned: true }),
    ];
    const saved: TeleFile[][] = [];
    setCommitImplForTests(CHANNEL, async (state) => {
      saved.push(state);
    });

    const outcome = await loadIndexOutcome(CHANNEL);
    expect(outcome.status).toBe("ready");
    await vi.waitFor(() => {
      expect(saved.length).toBeGreaterThanOrEqual(1);
    });
  });
});

describe("Restore Missing Files deep scan & multi-segment recovery", () => {
  it("walks unfiltered history for compressed epochs + multi-segment media even when pinned index exists and search fails", async () => {
    const fake = h.client as FakeChannelClient;
    fake.disableSearch = true; // Search misses gzipped index / fails
    const currentFile = makeTeleFile("cur_3gb", {
      name: "Current3GB.bin",
      size: 3 * GB,
      messageId: 10,
    });
    const oldCompressedEpochFile = makeTeleFile("from_gz_epoch", {
      name: "VaultDoc.pdf",
      size: 512 * 1024 * 1024,
      messageId: 15,
      folderPath: "/Archive",
    });

    fake.messages = [
      // Pinned current index (parsed.size >= 1!)
      compressedIndexMsg(500, 0, 1, [currentFile], { savedAt: 2000, chunkMsgIds: [], pinned: true }),
      // Unpinned older gzipped index epoch in history
      compressedIndexMsg(300, 0, 1, [oldCompressedEpochFile], { savedAt: 1000, chunkMsgIds: [] }),
      // Non-document video upload hidden from InputMessagesFilterDocument
      uploadedDocMsg(200, "Clip.mp4", 1 * GB, 'teledrive_file:{"folder":"/Videos"}', {
        isNonDocMedia: true,
      }),
      // Multi-segment 4 GB game file split across 2 parts
      uploadedDocMsg(
        210,
        "Game.zip.part001",
        2 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "Game.zip", seg: 0, totalSegs: 2 })
      ),
      uploadedDocMsg(
        211,
        "Game.zip.part002",
        2 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "Game.zip", seg: 1, totalSegs: 2 })
      ),
    ];

    useFileStore.setState({ files: [currentFile] });
    const report = await scanIndexHistory(CHANNEL);

    expect(report.cancelled).toBe(false);
    const names = report.recoverable.map((r) => r.file.name).sort();
    expect(names).toEqual(["Clip.mp4", "Game.zip", "VaultDoc.pdf"]);

    const game = report.recoverable.find((r) => r.file.name === "Game.zip")!.file;
    expect(game.size).toBe(4 * GB);
    expect(game.segments).toEqual([
      { messageId: 210, size: 2 * GB },
      { messageId: 211, size: 2 * GB },
    ]);
  });

  it("upgrades an already-indexed broken .part001 placeholder to the full multi-segment file", async () => {
    const fake = h.client as FakeChannelClient;
    const partialPlaceholder = makeTeleFile("recovered_210", {
      name: "Game.zip.part001",
      size: 2 * GB,
      messageId: 210,
      folderPath: "/Games",
    });

    fake.messages = [
      uploadedDocMsg(
        210,
        "Game.zip.part001",
        2 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "Game.zip", seg: 0, totalSegs: 2 })
      ),
      uploadedDocMsg(
        211,
        "Game.zip.part002",
        3 * GB,
        buildUploadCaption({ folderPath: "/Games", fileName: "Game.zip", seg: 1, totalSegs: 2 })
      ),
    ];

    useFileStore.setState({ files: [partialPlaceholder] });
    setCommitImplForTests(CHANNEL, async () => {});

    const report = await scanIndexHistory(CHANNEL);
    expect(report.recoverable.map((r) => r.file.name)).toContain("Game.zip");

    const upgraded = report.recoverable.find((r) => r.file.name === "Game.zip")!.file;
    const mergeRes = await mergeIndexFromRecovery(CHANNEL, [upgraded], {
      trustedMessageIds: new Set([210, 211]),
    });

    expect(mergeRes.restored).toBe(1);
    const stored = useFileStore.getState().files.find((f) => f.messageId === 210);
    expect(stored?.name).toBe("Game.zip");
    expect(stored?.size).toBe(5 * GB);
    expect(stored?.segments).toHaveLength(2);
  });

  it("surfaces tombstoned channel files under deletedRecoverable and clears only chosen tombstones on restore", async () => {
    const fake = h.client as FakeChannelClient;
    fake.messages = [
      uploadedDocMsg(401, "KeptDeleted.bin", 2 * GB, 'teledrive_file:{"folder":"/"}'),
      uploadedDocMsg(402, "RestoreMe.bin", 3 * GB, 'teledrive_file:{"folder":"/"}'),
    ];
    recordDeletedMessages(CHANNEL, [401, 402]);
    setCommitImplForTests(CHANNEL, async () => {});

    const report = await scanIndexHistory(CHANNEL);
    expect(report.recoverable).toEqual([]);
    expect(report.deletedRecoverable?.map((e) => e.file.name).sort()).toEqual([
      "KeptDeleted.bin",
      "RestoreMe.bin",
    ]);

    const toRestore = report.deletedRecoverable!.find((e) => e.file.messageId === 402)!.file;
    const res = await mergeIndexFromRecovery(CHANNEL, [toRestore], {
      trustedMessageIds: new Set([402]),
      clearTombstoneIds: [402],
    });
    expect(res.restored).toBe(1);
    expect(getDeletedMessageIds(CHANNEL).has(402)).toBe(false);
    expect(getDeletedMessageIds(CHANNEL).has(401)).toBe(true);
  });

  it("retries transient document scan errors instead of silently truncating recovery", async () => {
    vi.useFakeTimers();
    const fake = h.client as FakeChannelClient;
    fake.disableSearch = true;
    fake.failOnceBySearchOrFilter.add("doc");
    fake.messages = [
      uploadedDocMsg(700, "SurvivedTransient.bin", 1 * GB, 'teledrive_file:{"folder":"/"}'),
    ];

    const scanPromise = scanIndexHistory(CHANNEL);
    await vi.advanceTimersByTimeAsync(5_000);
    const report = await scanPromise;

    expect(report.recoverable.map((r) => r.file.name)).toContain("SurvivedTransient.bin");
  });
});
