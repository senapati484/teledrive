import { beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn();
const listenMock = vi.fn();

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: (...args: unknown[]) => listenMock(...args),
}));

import {
  downloadPrefixNative,
  getMtprotoBackendMode,
  HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH,
  isNativeMtprotoAvailable,
  isPureRustBootEnabled,
  setMtprotoBackendMode,
  setPureRustBootEnabled,
} from "../nativeBackend";

describe("nativeBackend", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    listenMock.mockReset();
  });

  it("defaults safely to gramjs when localStorage is unavailable", () => {
    expect(getMtprotoBackendMode()).toBe("gramjs");
    setMtprotoBackendMode("rust"); // no-op without localStorage
    expect(getMtprotoBackendMode()).toBe("gramjs");
  });

  it("blocks unsafe hybrid rust mode while GramJS shares the auth_key", () => {
    const store = new Map<string, string>([["teledrive_mtproto_backend", "rust"]]);
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });

    expect(HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH).toBe(true);
    expect(getMtprotoBackendMode()).toBe("gramjs");
    expect(store.has("teledrive_mtproto_backend")).toBe(false);

    setMtprotoBackendMode("rust");
    expect(store.has("teledrive_mtproto_backend")).toBe(false);
    vi.unstubAllGlobals();
  });

  it("defaults to pure-Rust inside Tauri and allows explicit GramJS rollback (web stays GramJS)", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });

    // Outside Tauri (browser-only web builds), stay on GramJS.
    expect(isPureRustBootEnabled()).toBe(false);
    expect(getMtprotoBackendMode()).toBe("gramjs");

    // Inside Tauri, default to pure-Rust (Layer 233) with zero opt-in needed.
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    expect(isPureRustBootEnabled()).toBe(true);
    expect(getMtprotoBackendMode()).toBe("rust");

    // Explicit rollback persists "gramjs" so reload switches cleanly back.
    setPureRustBootEnabled(false);
    expect(isPureRustBootEnabled()).toBe(false);
    expect(getMtprotoBackendMode()).toBe("gramjs");
    expect(store.get("teledrive_mtproto_engine")).toBe("gramjs");

    // Re-enabling persists "pure-rust".
    setPureRustBootEnabled(true);
    expect(isPureRustBootEnabled()).toBe(true);
    expect(getMtprotoBackendMode()).toBe("rust");
    expect(store.get("teledrive_mtproto_engine")).toBe("pure-rust");

    // In stripped Tauri builds, a stale "gramjs" preference cannot trap boot on stubs.
    setPureRustBootEnabled(false);
    vi.stubGlobal("__TAURI_GRAMJS_STRIPPED__", true);
    expect(isPureRustBootEnabled()).toBe(true);
    expect(getMtprotoBackendMode()).toBe("rust");
    vi.unstubAllGlobals();
  });

  it("probes availability safely outside Tauri and converts binary responses", async () => {
    expect(await isNativeMtprotoAvailable()).toBe(false);
    expect(invokeMock).not.toHaveBeenCalled();

    const sample = new Uint8Array([1, 2, 3, 4]);
    invokeMock.mockResolvedValueOnce(sample.buffer);
    const out = await downloadPrefixNative(
      {
        apiId: 123,
        sessionString: "1AAA",
        proxySettings: {
          enabled: false,
          proxyType: "direct",
          host: "",
          port: 443,
          secret: "",
          username: "",
          password: "",
        },
      },
      { channel: { channelId: 1, accessHash: 2 }, messageIds: [9], plainSize: 4 },
      4
    );
    expect(Array.from(out)).toEqual([1, 2, 3, 4]);
    expect(invokeMock).toHaveBeenCalledWith("mtproto_download_prefix", expect.any(Object));
  });
});
