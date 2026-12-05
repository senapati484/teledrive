import { beforeEach, describe, expect, it, vi } from "vitest";

const { invokeMock } = vi.hoisted(() => ({
  invokeMock: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import {
  discardDownloadFile,
  finalizeDownloadFile,
  resetRawChunkIpcForTests,
  uint8ToBase64,
  writeDownloadChunk,
} from "../downloadStreamWriter";

beforeEach(() => {
  resetRawChunkIpcForTests();
  invokeMock.mockReset();
  invokeMock.mockResolvedValue(undefined);
});

describe("uint8ToBase64", () => {
  it("encodes binary slices to base64", () => {
    expect(uint8ToBase64(new Uint8Array([]))).toBe("");
    expect(uint8ToBase64(new Uint8Array([102, 111, 111]))).toBe("Zm9v");
    expect(uint8ToBase64(new Uint8Array([1, 2, 3, 255]))).toBe("AQID/w==");
  });
});

describe("writeDownloadChunk", () => {
  it("streams local chunks through raw binary IPC without JSON array expansion", async () => {
    const chunk = new Uint8Array([1, 2, 3, 4]);
    await writeDownloadChunk("/tmp/file.bin", chunk, false);

    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk_raw", chunk, {
      headers: {
        "x-file-path-b64": "L3RtcC9maWxlLmJpbg==",
        "x-append": "0",
      },
    });
  });

  it("encodes UTF-8 paths safely and falls back once to base64 if raw IPC body is unsupported", async () => {
    const path = "/tmp/café 🎬.mkv";
    const expectedB64 = uint8ToBase64(new TextEncoder().encode(path));
    const chunk1 = new Uint8Array([9, 8]);
    const chunk2 = new Uint8Array([7, 6]);

    invokeMock.mockRejectedValueOnce(new Error("unexpected invoke body"));

    await writeDownloadChunk(path, chunk1, true);
    expect(invokeMock).toHaveBeenNthCalledWith(1, "write_file_chunk_raw", chunk1, {
      headers: {
        "x-file-path-b64": expectedB64,
        "x-append": "1",
      },
    });
    expect(invokeMock).toHaveBeenNthCalledWith(2, "write_file_chunk", {
      path,
      dataB64: "CQg=",
      append: true,
      done: false,
      sync: false,
    });

    // Subsequent local chunk reuses cached fallback without failing on raw IPC again
    invokeMock.mockClear();
    await writeDownloadChunk(path, chunk2, true);
    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path,
      dataB64: "BwY=",
      append: true,
      done: false,
      sync: false,
    });
  });

  it("streams Android SAF content:// URIs through native write_file_chunk with base64", async () => {
    const chunk = new Uint8Array([72, 105]);
    await writeDownloadChunk("content://downloads/1", chunk, true);

    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path: "content://downloads/1",
      dataB64: "SGk=",
      append: true,
      done: false,
      sync: false,
    });
  });
});

describe("finalizeDownloadFile", () => {
  it("commits local temp files and closes Android SAF descriptors", async () => {
    await finalizeDownloadFile("/tmp/file.bin");
    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path: "/tmp/file.bin",
      data: [],
      append: true,
      done: true,
      sync: true,
    });

    invokeMock.mockClear();
    await finalizeDownloadFile("content://downloads/1");
    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path: "content://downloads/1",
      data: [],
      append: true,
      done: true,
      sync: true,
    });
  });
});

describe("discardDownloadFile", () => {
  it("removes the native temp file or resets content URIs", async () => {
    await discardDownloadFile("/tmp/file.bin");
    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path: "/tmp/file.bin",
      data: [],
      append: true,
      discard: true,
    });

    invokeMock.mockClear();
    await discardDownloadFile("content://downloads/1");
    expect(invokeMock).toHaveBeenCalledWith("write_file_chunk", {
      path: "content://downloads/1",
      data: [],
      append: true,
      discard: true,
    });
  });

  it("does not throw when cleanup fails", async () => {
    invokeMock.mockRejectedValueOnce(new Error("boom"));
    await expect(discardDownloadFile("/tmp/file.bin")).resolves.toBeUndefined();
  });
});
