import { beforeEach, describe, expect, it, vi } from "vitest";
import { getIndexQueue, resetQueuesForTests } from "../storage/indexQueue";
import { hasIndexRevisionChanged, loadIndexIncremental } from "../storage/metadataStore";

const h = vi.hoisted(() => ({
  messages: [] as any[],
  client: {
    getInputEntity: vi.fn(async () => ({ id: 1 })),
    getMessages: vi.fn(async () => h.messages),
    getEntity: vi.fn(async () => ({ id: 1 })),
  },
}));

vi.mock("../telegram/client", () => ({ getClient: () => h.client }));

const CHANNEL = "chan_revision";

beforeEach(() => {
  resetQueuesForTests();
  h.messages = [];
  h.client.getInputEntity.mockClear();
  h.client.getMessages.mockClear();
});

describe("index revision detection", () => {
  it("returns false for an unchanged in-place chunk", async () => {
    getIndexQueue(CHANNEL).setKnownIndex([100], ["chunk-text"]);
    h.messages = [{ id: 100, text: "chunk-text" }];

    await expect(hasIndexRevisionChanged(CHANNEL)).resolves.toBe(false);
  });

  it("detects an edited chunk", async () => {
    getIndexQueue(CHANNEL).setKnownIndex([100], ["old-text"]);
    h.messages = [{ id: 100, text: "new-text" }];

    await expect(hasIndexRevisionChanged(CHANNEL)).resolves.toBe(true);
  });

  it("detects a deleted/replaced chunk", async () => {
    getIndexQueue(CHANNEL).setKnownIndex([100], ["chunk-text"]);
    h.messages = [];

    await expect(hasIndexRevisionChanged(CHANNEL)).resolves.toBe(true);
  });
});

describe("incremental index cursor safety", () => {
  it("does not advance cursor past an incomplete teledrive_index chunk", async () => {
    h.messages = [
      {
        id: 205,
        text: 'teledrive_index_v2:{"version":2,"chunkIndex":1,"totalChunks":2,"savedAt":1000,"files":[]}',
      },
      { id: 206, text: "regular upload caption" },
    ];

    const res = await loadIndexIncremental(CHANNEL, 200);
    expect(res.files).toEqual([]);
    expect(res.highestMsgId).toBe(200);
  });

  it("advances cursor when no index chunk is present in the slice", async () => {
    h.messages = [{ id: 210, text: "teledrive_file:photo.png" }];

    const res = await loadIndexIncremental(CHANNEL, 200);
    expect(res.files).toEqual([]);
    expect(res.highestMsgId).toBe(210);
  });
});
