import { describe, it, expect, vi } from "vitest";
import {
  buildManualProxyCandidate,
  applyTestedProxySettings,
  formatProxyBadgeLabel,
  PROXY_TYPE_DEFAULT_PORTS,
} from "../proxyFormUtils";
import { DEFAULT_PROXY_SETTINGS, type ProxySettings } from "@/lib/telegram/proxy";

describe("Proxy UI form helpers (#196)", () => {
  const hex16 = "0123456789abcdef0123456789abcdef";

  it("builds and validates manual MTProxy, SOCKS5, and HTTP candidates", () => {
    expect(PROXY_TYPE_DEFAULT_PORTS.mtproxy).toBe(443);
    expect(PROXY_TYPE_DEFAULT_PORTS.socks5).toBe(1080);
    expect(PROXY_TYPE_DEFAULT_PORTS.http).toBe(8080);

    const candidate = buildManualProxyCandidate({
      proxyType: "mtproxy",
      host: "  1.2.3.4 ",
      port: "8443",
      secret: `dd${hex16}`,
      username: "",
      password: "",
    });
    expect(candidate).toEqual({
      enabled: true,
      proxyType: "mtproxy",
      host: "1.2.3.4",
      port: 8443,
      secret: `dd${hex16}`,
      username: "",
      password: "",
    });

    expect(() =>
      buildManualProxyCandidate({
        proxyType: "mtproxy",
        host: "1.2.3.4",
        port: "70000",
        secret: hex16,
        username: "",
        password: "",
      })
    ).toThrow(/port/i);
  });

  it("refuses to overwrite saved proxy when test fails unless forceSave is set", async () => {
    const candidate: ProxySettings = {
      ...DEFAULT_PROXY_SETTINGS,
      enabled: true,
      proxyType: "mtproxy",
      host: "bad.proxy.local",
      port: 443,
      secret: hex16,
    };

    const testFn = vi.fn(async () => ({
      ok: false,
      latencyMs: 0,
      message: "Timed out connecting to proxy",
    }));
    const saveFn = vi.fn(async (cfg: ProxySettings) => cfg);
    const reconnectFn = vi.fn(async () => true);

    const failed = await applyTestedProxySettings(candidate, {
      testFn,
      saveFn,
      reconnectFn,
    });
    expect(failed.ok).toBe(false);
    expect(saveFn).not.toHaveBeenCalled();
    expect(reconnectFn).not.toHaveBeenCalled();

    const forced = await applyTestedProxySettings(candidate, {
      testFn,
      saveFn,
      reconnectFn,
      forceSave: true,
    });
    expect(forced.ok).toBe(true);
    expect(saveFn).toHaveBeenCalledWith(candidate);
    expect(reconnectFn).toHaveBeenCalledTimes(1);
  });

  it("saves, reconnects, and formats status label when test succeeds", async () => {
    const candidate: ProxySettings = {
      ...DEFAULT_PROXY_SETTINGS,
      enabled: true,
      proxyType: "mtproxy",
      host: "10.0.0.5",
      port: 443,
      secret: hex16,
    };
    const testFn = vi.fn(async () => ({ ok: true, latencyMs: 64, message: "OK" }));
    const saveFn = vi.fn(async (cfg: ProxySettings) => cfg);
    const reconnectFn = vi.fn(async () => true);

    const res = await applyTestedProxySettings(candidate, {
      testFn,
      saveFn,
      reconnectFn,
    });
    expect(res).toMatchObject({ ok: true, latencyMs: 64, saved: candidate });
    expect(saveFn).toHaveBeenCalledWith(candidate);
    expect(reconnectFn).toHaveBeenCalledTimes(1);
    expect(formatProxyBadgeLabel(candidate)).toBe("MTProto · 10.0.0.5:443");
    expect(formatProxyBadgeLabel(DEFAULT_PROXY_SETTINGS)).toBe("Direct");
  });
});
