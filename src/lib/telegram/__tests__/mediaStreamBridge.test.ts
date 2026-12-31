import { beforeEach, describe, expect, it, vi } from "vitest";
import { makeTeleFile } from "../../backup/__tests__/helpers";

const h = vi.hoisted(() => ({
  invokeCalls: [] as Array<{ cmd: string; args: any; opts?: any }>,
  handlers: new Map<string, (event: { payload: any }) => void>(),
  chunks: [new Uint8Array([1, 2, 3]), new Uint8Array([4, 5])],
  getMessagesCalls: 0,
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: async (cmd: string, args?: any, opts?: any) => {
    h.invokeCalls.push({ cmd, args, opts });
    if (cmd === "register_media_stream") {
      return {
        streamId: "stream_1",
        url: "http://127.0.0.1:54321/stream/tok/video.mp4",
      };
    }
    return undefined;
  },
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, cb: (event: { payload: any }) => void) => {
    h.handlers.set(name, cb);
    return () => {
      h.handlers.delete(name);
    };
  },
}));

vi.mock("../sessionState", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../sessionState")>();
  return {
    ...actual,
    getActiveNativeCredentials: () => null,
    registerClientTeardownListener: () => () => {},
  };
});

vi.mock("../client", () => ({
  getClient: () => ({
    connected: true,
    getMessages: async () => {
      h.getMessagesCalls++;
      return [{ id: 77, media: { document: { size: 1000 } } }];
    },
  }),
  registerClientTeardownListener: () => () => {},
}));

vi.mock("../../storage/metadataStore", () => ({
  resolveChannelInputPeer: async () => ({ channelId: "999" }),
}));

vi.mock("../pipelinedDownload", () => ({
  iteratePipelinedDownloadParts: async function* () {
    for (const c of h.chunks) yield c;
  },
}));

const {
  canUseLoopbackMediaStream,
  resetMediaStreamListenersForTests,
  startLoopbackMediaStream,
} = await import("../mediaStreamBridge");

describe("mediaStreamBridge", () => {
  beforeEach(() => {
    resetMediaStreamListenersForTests();
    h.invokeCalls = [];
    h.handlers.clear();
    h.getMessagesCalls = 0;
  });

  it("gates loopback streaming to unencrypted single-message Tauri files", () => {
    const plain = makeTeleFile("v1", { size: 1024 * 1024, messageId: 77 });
    expect(canUseLoopbackMediaStream(plain, true)).toBe(true);
    expect(canUseLoopbackMediaStream(plain, false)).toBe(false);
    expect(canUseLoopbackMediaStream({ ...plain, size: 0 }, true)).toBe(false);
    expect(canUseLoopbackMediaStream({ ...plain, enc: { v: 1, s: "abc", plainSize: 100 } }, true)).toBe(false);
    expect(
      canUseLoopbackMediaStream(
        {
          ...plain,
          segments: [
            { messageId: 77, size: 500 },
            { messageId: 78, size: 500 },
          ],
        },
        true
      )
    ).toBe(false);
    // Pure-Rust native engine supports both TDE1 E2EE and multi-segment HTTP 206 seeking.
    expect(
      canUseLoopbackMediaStream({ ...plain, enc: { v: 1, s: "abc", plainSize: 100 } }, true, true)
    ).toBe(true);
    expect(
      canUseLoopbackMediaStream(
        {
          ...plain,
          segments: [
            { messageId: 77, size: 500 },
            { messageId: 78, size: 500 },
          ],
        },
        true,
        true
      )
    ).toBe(true);
  });

  it("registers stream, forwards range chunks with done marker, and unregisters on dispose", async () => {
    const file = makeTeleFile("movie", {
      name: "movie.mp4",
      size: 5,
      messageId: 77,
    });
    const handle = await startLoopbackMediaStream(file, "video/mp4");
    expect(handle.url).toBe("http://127.0.0.1:54321/stream/tok/video.mp4");

    const rangeHandler = h.handlers.get("teledrive-media-range-request");
    expect(rangeHandler).toBeDefined();
    rangeHandler?.({
      payload: { requestId: "req_1", streamId: "stream_1", start: 0, end: 4 },
    });

    await new Promise((r) => setTimeout(r, 20));
    const chunkCalls = h.invokeCalls.filter((c) => c.cmd === "push_media_stream_chunk");
    expect(chunkCalls).toHaveLength(3);
    expect(chunkCalls[0].opts.headers).toEqual({ "x-request-id": "req_1", "x-done": "0" });
    expect(chunkCalls[1].opts.headers).toEqual({ "x-request-id": "req_1", "x-done": "0" });
    expect(chunkCalls[2].opts.headers).toEqual({ "x-request-id": "req_1", "x-done": "1" });
    expect(h.getMessagesCalls).toBe(1);

    await handle.dispose();
    expect(
      h.invokeCalls.some(
        (c) => c.cmd === "unregister_media_stream" && c.args.streamId === "stream_1"
      )
    ).toBe(true);
  });
});
