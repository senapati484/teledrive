import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const h = vi.hoisted(() => ({
  invoke: vi.fn(),
  isWeb: false,
  isPureRust: true,
  isNativeAvail: true,
  runNativeSmokeTest: vi.fn(),
  setRuntimeGramJsFallback: vi.fn(),
  initClient: vi.fn(),
  isUserAuthorized: vi.fn(),
  clearNativeSessionCredentials: vi.fn(),
  setNativeSessionCredentials: vi.fn(),
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => h.invoke(...args),
}));

vi.mock("@/lib/runtime/bridge", () => ({
  isWebRuntime: () => h.isWeb,
  isTauriRuntime: () => !h.isWeb,
  logVaultState: vi.fn(async () => {}),
}));

vi.mock("@/lib/telegram/nativeBackend", () => ({
  isPureRustBootEnabled: () => h.isPureRust,
  isNativeMtprotoAvailable: async () => h.isNativeAvail,
  runNativeSmokeTest: (...args: unknown[]) => h.runNativeSmokeTest(...args),
  setRuntimeGramJsFallback: (...args: unknown[]) => h.setRuntimeGramJsFallback(...args),
}));

vi.mock("@/lib/telegram/sessionState", () => ({
  clearNativeSessionCredentials: () => h.clearNativeSessionCredentials(),
  setNativeSessionCredentials: (...args: unknown[]) => h.setNativeSessionCredentials(...args),
}));

vi.mock("@/lib/telegram/proxy", () => ({
  DEFAULT_PROXY_SETTINGS: { enabled: false, proxyType: "direct", host: "", port: 443, secret: "", username: "", password: "" },
  getProxySettings: async () => ({ enabled: false, proxyType: "direct", host: "", port: 443, secret: "", username: "", password: "" }),
}));

vi.mock("@/lib/secure/vault", () => ({
  getSecret: vi.fn(async () => null),
  VAULT_KEY_API_ID: "api_id",
  VAULT_KEY_API_HASH: "api_hash",
}));

vi.mock("@/lib/telegram/accounts", () => ({
  canonicalAccountId: (phone: string, uid: string | null, fallback: string | null) =>
    phone || (uid ? `uid:${uid}` : fallback || "default"),
  listSavedAccounts: async () => ({
    activeAccountId: "+1",
    accounts: [{ id: "+1", phone: "+1", session: "1AAA", lastUsedAt: 1 }],
  }),
  removeSavedAccountRecord: vi.fn(async () => ({ activeAccountId: null, accounts: [] })),
  saveAccountRecord: vi.fn(async () => ({ activeAccountId: "+1", accounts: [] })),
  syncActiveAccountProfile: vi.fn(async () => {}),
}));

vi.mock("@/lib/telegram/client", () => ({
  initClient: (...args: unknown[]) => h.initClient(...args),
  getClient: () => ({
    isUserAuthorized: () => h.isUserAuthorized(),
  }),
}));

import {
  cancelInFlightRestore,
  isTransientRestoreError,
  restoreSession,
} from "../restoreSession";
import { useAuthStore } from "@/stores/authStore";

describe("restoreSession", () => {
  beforeEach(() => {
    h.invoke.mockReset();
    h.runNativeSmokeTest.mockReset();
    h.setRuntimeGramJsFallback.mockReset();
    h.initClient.mockReset();
    h.isUserAuthorized.mockReset();
    h.clearNativeSessionCredentials.mockReset();
    h.setNativeSessionCredentials.mockReset();
    h.isWeb = false;
    h.isPureRust = true;
    h.isNativeAvail = true;
    vi.stubGlobal("localStorage", {
      getItem: () => null,
      setItem: () => {},
      removeItem: () => {},
    });
    useAuthStore.getState().logout({ preserveCache: true });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("treats 'timed out' and 'timeout' as transient errors without wiping sessions", () => {
    expect(isTransientRestoreError("Native MTProto request timed out after 30s")).toBe(true);
    expect(isTransientRestoreError("Socket timeout")).toBe(true);
    expect(isTransientRestoreError("FLOOD_WAIT_12")).toBe(true);
    expect(isTransientRestoreError("AUTH_KEY_UNREGISTERED")).toBe(false);
  });

  it("preserves the saved session on a 'timed out' smoke test error", async () => {
    h.invoke.mockImplementation(async (cmd: string) => {
      if (cmd === "load_session") {
        return { session: "1AAA", phone: "+1", activeAccountId: "+1" };
      }
      return null;
    });
    h.runNativeSmokeTest.mockRejectedValueOnce(new Error("connect timed out"));

    const ok = await restoreSession();
    expect(ok).toBe(false);
    expect(h.invoke).not.toHaveBeenCalledWith("clear_session");
  });

  it("coalesces concurrent restoreSession calls into a single flight", async () => {
    let resolveSmoke!: (v: unknown) => void;
    h.invoke.mockResolvedValue({ session: "1AAA", phone: "+1", activeAccountId: "+1" });
    h.runNativeSmokeTest.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveSmoke = resolve;
      })
    );

    const p1 = restoreSession();
    const p2 = restoreSession();
    await new Promise((r) => setTimeout(r, 0));
    resolveSmoke({ ok: true, userId: 42, dcId: 2, route: "direct", isPremium: false });

    const [r1, r2] = await Promise.all([p1, p2]);
    expect(r1).toBe(true);
    expect(r2).toBe(true);
    expect(h.runNativeSmokeTest).toHaveBeenCalledTimes(1);
    expect(h.setRuntimeGramJsFallback).toHaveBeenCalledWith(false);
  });

  it("cancels an in-flight restore when logout/switch invalidates the epoch", async () => {
    let resolveSmoke!: (v: unknown) => void;
    h.invoke.mockResolvedValue({ session: "1AAA", phone: "+1", activeAccountId: "+1" });
    h.runNativeSmokeTest.mockReturnValueOnce(
      new Promise((resolve) => {
        resolveSmoke = resolve;
      })
    );

    const pending = restoreSession();
    await new Promise((r) => setTimeout(r, 0));
    cancelInFlightRestore();
    resolveSmoke({ ok: true, userId: 42, dcId: 2, route: "direct", isPremium: false });

    const result = await pending;
    expect(result).toBe(false);
    expect(h.setNativeSessionCredentials).not.toHaveBeenCalled();
    expect(useAuthStore.getState().isAuthenticated).toBe(false);
  });

  it("activates GramJS fallback mode when native-mtproto is unavailable", async () => {
    h.isNativeAvail = false;
    h.invoke.mockResolvedValue({ session: "1AAA", phone: "+1", activeAccountId: "+1" });
    h.initClient.mockResolvedValueOnce(undefined);
    h.isUserAuthorized.mockResolvedValueOnce(true);

    const ok = await restoreSession();
    expect(ok).toBe(true);
    expect(h.setRuntimeGramJsFallback).toHaveBeenCalledWith(true);
    expect(h.initClient).toHaveBeenCalledTimes(1);
  });
});
