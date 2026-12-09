import { afterEach, describe, expect, it, vi } from "vitest";
import {
  isBackgroundKeepAliveActive,
  startBackgroundKeepAlive,
  stopBackgroundKeepAlive,
} from "../backgroundKeepAlive";

describe("backgroundKeepAlive", () => {
  afterEach(() => {
    stopBackgroundKeepAlive();
    vi.unstubAllGlobals();
  });

  it("acquires a Web Lock and starts a Dedicated Worker heartbeat, then cleans up cleanly", async () => {
    let releaseCallbackCalled = false;
    const lockRequestSpy = vi.fn((_name: string, cb: () => Promise<void>) => {
      const p = cb().then(() => {
        releaseCallbackCalled = true;
      });
      return p;
    });

    const postMessageSpy = vi.fn();
    const terminateSpy = vi.fn();
    class FakeWorker {
      onmessage: ((ev: any) => void) | null = null;
      postMessage = postMessageSpy;
      terminate = terminateSpy;
    }

    const createObjectURL = vi.fn(() => "blob:teledrive-keepalive");
    const revokeObjectURL = vi.fn();

    vi.stubGlobal("navigator", { locks: { request: lockRequestSpy } });
    vi.stubGlobal("Worker", FakeWorker);
    vi.stubGlobal("Blob", class FakeBlob {});
    vi.stubGlobal("URL", { createObjectURL, revokeObjectURL });

    expect(isBackgroundKeepAliveActive()).toBe(false);
    startBackgroundKeepAlive();
    expect(isBackgroundKeepAliveActive()).toBe(true);

    expect(lockRequestSpy).toHaveBeenCalledTimes(1);
    expect(createObjectURL).toHaveBeenCalledTimes(1);
    expect(postMessageSpy).toHaveBeenCalledWith("start");

    // Repeated start calls remain idempotent
    startBackgroundKeepAlive();
    expect(lockRequestSpy).toHaveBeenCalledTimes(1);

    stopBackgroundKeepAlive();
    expect(isBackgroundKeepAliveActive()).toBe(false);
    expect(postMessageSpy).toHaveBeenCalledWith("stop");
    expect(terminateSpy).toHaveBeenCalledTimes(1);
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:teledrive-keepalive");

    await Promise.resolve();
    expect(releaseCallbackCalled).toBe(true);
  });

  it("degrades safely when Web Locks or Worker APIs are unavailable", () => {
    vi.stubGlobal("navigator", {});
    vi.stubGlobal("Worker", undefined);

    expect(() => startBackgroundKeepAlive()).not.toThrow();
    expect(isBackgroundKeepAliveActive()).toBe(true);
    expect(() => stopBackgroundKeepAlive()).not.toThrow();
    expect(isBackgroundKeepAliveActive()).toBe(false);
  });
});
