import { describe, it, expect, beforeEach, vi } from "vitest";
import { useFileStore } from "../../../stores/fileStore";
import type { TeleFile } from "../../types";
import { serializeChunk } from "../indexFormat";
import { enqueueSave, getIndexQueue, resetQueuesForTests } from "../indexQueue";

const h = vi.hoisted(() => ({
  client: null as any,
}));

vi.mock("../../telegram/client", () => ({
  getClient: () => h.client,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(async () => undefined),
}));

vi.mock("../metadataStore", () => ({
  withTimeout: <T,>(promise: Promise<T>) => promise,
  discoverIndex: vi.fn(async () => ({ status: "incomplete", reason: "not_found" })),
}));

const CHANNEL = "chan_smart_pin";

function file(id: string): TeleFile {
  return {
    id,
    name: `${id}.txt`,
    size: 12,
    mime: "text/plain",
    folderPath: "/",
    messageId: 101,
    channelId: CHANNEL,
    uploadedAt: 1700000000000,
    starred: false,
    trashed: false,
  };
}

describe("smart auto-pin in indexQueue", () => {
  beforeEach(() => {
    resetQueuesForTests();
    useFileStore.setState({
      files: [],
      indexLoadState: "ready",
      indexLoadError: null,
      bootstrapComplete: true,
    });
  });

  it("auto-pins an unpinned live chunk 0 on a no-op save", async () => {
    const ops: Array<{ id: number; unpin: boolean }> = [];
    h.client = {
      getInputEntity: vi.fn(async () => ({ channelId: 1 })),
      getMessages: vi.fn(async () => []),
      invoke: vi.fn(async (req: any) => {
        ops.push({ id: req.id, unpin: Boolean(req.unpin) });
      }),
    };

    const f = file("f1");
    const c0Text = serializeChunk({
      teledrive_index: true,
      version: 3,
      chunkIndex: 0,
      totalChunks: 1,
      savedAt: 1700000000000,
      chunkMsgIds: [],
      files: [f],
    });
    h.client.getMessages = vi.fn(async () => [{ id: 500, text: c0Text }]);
    getIndexQueue(CHANNEL).setKnownIndex([500], [c0Text], undefined, false);

    await enqueueSave(CHANNEL, [f]);
    expect(ops).toEqual([{ id: 500, unpin: false }]);
  });

  it("retries transient pin failure and unpins previous chunk 0 after pinning the new one", async () => {
    const ops: Array<{ id: number; unpin: boolean }> = [];
    let attempts = 0;
    let nextId = 600;
    h.client = {
      getInputEntity: vi.fn(async () => ({ channelId: 1 })),
      sendMessage: vi.fn(async () => ({ id: nextId++ })),
      deleteMessages: vi.fn(async () => []),
      invoke: vi.fn(async (req: any) => {
        ops.push({ id: req.id, unpin: Boolean(req.unpin) });
        if (!req.unpin && attempts === 0) {
          attempts++;
          throw new Error("network blip");
        }
      }),
    };

    const f1 = file("f1");
    await enqueueSave(CHANNEL, [f1]);
    expect(ops).toEqual([
      { id: 600, unpin: false },
      { id: 600, unpin: false },
    ]);
  });

  it("ensureChunk0Pinned pins an unpinned chunk discovered from another device", async () => {
    const ops: Array<{ id: number; unpin: boolean }> = [];
    h.client = {
      getInputEntity: vi.fn(async () => ({ channelId: 1 })),
      invoke: vi.fn(async (req: any) => {
        ops.push({ id: req.id, unpin: Boolean(req.unpin) });
      }),
    };
    const f = file("f2");
    const c0Text = serializeChunk({
      teledrive_index: true,
      version: 3,
      chunkIndex: 0,
      totalChunks: 1,
      savedAt: 1700000000100,
      chunkMsgIds: [],
      files: [f],
    });
    const q = getIndexQueue(CHANNEL);
    q.setKnownIndex([777], [c0Text], undefined, false);

    expect(await q.ensureChunk0Pinned()).toBe(true);
    expect(ops).toEqual([{ id: 777, unpin: false }]);
    // Second call is a no-op once chunk0Pinned flips to true
    expect(await q.ensureChunk0Pinned()).toBe(true);
    expect(ops).toHaveLength(1);
  });
});
