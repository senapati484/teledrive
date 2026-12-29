import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sha256 } from "@noble/hashes/sha2.js";
import { bytesToHex } from "@noble/hashes/utils.js";
import {
  isAndroidLazyPickerAvailable,
  isAndroidLazyUploadSource,
  pickAndroidFilesLazy,
  readAndroidLazyChunk,
  releaseAndroidLazyFile,
} from "../androidLazyFile";
import { computeUploadSourceSha256 } from "../dedupeCheck";

function toBase64(bytes: Uint8Array): string {
  let bin = "";
  for (let i = 0; i < bytes.length; i++) {
    bin += String.fromCharCode(bytes[i]);
  }
  return btoa(bin);
}

describe("androidLazyFile", () => {
  const originalWindow = (globalThis as any).window;

  beforeEach(() => {
    const target = new EventTarget();
    (globalThis as any).window = target;
  });

  afterEach(() => {
    (globalThis as any).window = originalWindow;
  });

  it("reports unavailable when native Android picker bridge is absent", () => {
    expect(isAndroidLazyPickerAvailable()).toBe(false);
  });

  it("resolves immediately with lightweight handles when Android dispatches picked files", async () => {
    const pickFiles = vi.fn(() => {
      queueMicrotask(() => {
        window.dispatchEvent(
          new CustomEvent("teledrive:android-files-picked", {
            detail: {
              files: [
                { id: "h1", name: "IMG_001.jpg", size: 2_048_000, mime: "image/jpeg" },
                { id: "h2", name: "日本語写真.png", size: 512_000, mime: "image/png" },
              ],
            },
          })
        );
      });
      return true;
    });

    (window as any).TeleDriveAndroidPicker = {
      pickFiles,
      readChunk: vi.fn(() => ""),
      releaseFile: vi.fn(),
    };

    expect(isAndroidLazyPickerAvailable()).toBe(true);
    const picked = await pickAndroidFilesLazy();
    expect(pickFiles).toHaveBeenCalledTimes(1);
    expect(picked).toEqual([
      { androidLazyId: "h1", name: "IMG_001.jpg", size: 2_048_000, type: "image/jpeg" },
      { androidLazyId: "h2", name: "日本語写真.png", size: 512_000, type: "image/png" },
    ]);
    expect(isAndroidLazyUploadSource(picked[0])).toBe(true);
    expect(isAndroidLazyUploadSource({ name: "a.txt", size: 1, path: "/tmp/a", type: "text/plain" })).toBe(false);
  });

  it("streams chunks and computes SHA-256 without buffering the entire file", async () => {
    const data = new Uint8Array(1024 * 1024 + 123);
    for (let i = 0; i < data.length; i++) {
      data[i] = i % 251;
    }

    const readChunk = vi.fn((_id: string, offset: number, length: number) => {
      return toBase64(data.subarray(offset, offset + length));
    });
    const releaseFile = vi.fn();

    (window as any).TeleDriveAndroidPicker = {
      pickFiles: vi.fn(() => true),
      readChunk,
      releaseFile,
    };

    const chunk = await readAndroidLazyChunk("h1", 10, 32);
    expect(chunk).toEqual(data.subarray(10, 42));

    const digest = await computeUploadSourceSha256(
      { androidLazyId: "h1", name: "big.jpg", size: data.length, type: "image/jpeg" },
      data.length
    );
    expect(digest).toBe(bytesToHex(sha256(data)));
    expect(readChunk).toHaveBeenCalledTimes(3); // 1 slice read + 2x <=1 MiB hash chunks

    releaseAndroidLazyFile("h1");
    expect(releaseFile).toHaveBeenCalledWith("h1");
  });
});
