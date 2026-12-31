import {
  saveProxySettings,
  testProxyConnection,
  validateProxySettings,
  type ProxySettings,
  type ProxyType,
  type TestProxyResult,
} from "@/lib/telegram/proxy";
import { getMtprotoBackendMode } from "@/lib/telegram/nativeBackend";
import { updateNativeSessionProxySettings } from "@/lib/telegram/sessionState";

async function reconnectGramJsIfActive(): Promise<boolean> {
  if (getMtprotoBackendMode() === "rust") return false;
  const { reconnectActiveClient } = await import("@/lib/telegram/client");
  return reconnectActiveClient();
}

export type SelectableProxyType = Exclude<ProxyType, "direct">;

export const PROXY_TYPE_DEFAULT_PORTS: Record<SelectableProxyType, number> = {
  mtproxy: 443,
  socks5: 1080,
  http: 8080,
};

export interface ManualProxyFormValues {
  proxyType: SelectableProxyType;
  host: string;
  port: string;
  secret: string;
  username: string;
  password: string;
}

export function formValuesFromSettings(settings: ProxySettings): ManualProxyFormValues {
  const proxyType: SelectableProxyType =
    settings.proxyType === "socks5" || settings.proxyType === "http"
      ? settings.proxyType
      : "mtproxy";
  return {
    proxyType,
    host: settings.host || "",
    port: String(settings.port || PROXY_TYPE_DEFAULT_PORTS[proxyType]),
    secret: settings.secret || "",
    username: settings.username || "",
    password: settings.password || "",
  };
}

export function buildManualProxyCandidate(values: ManualProxyFormValues): ProxySettings {
  const rawPort = values.port.trim();
  const parsedPort = rawPort ? Number(rawPort) : PROXY_TYPE_DEFAULT_PORTS[values.proxyType];
  const candidate: ProxySettings = {
    enabled: true,
    proxyType: values.proxyType,
    host: values.host.trim(),
    port: parsedPort,
    secret: values.proxyType === "mtproxy" ? values.secret.trim() : "",
    username: values.proxyType === "mtproxy" ? "" : values.username,
    password: values.proxyType === "mtproxy" ? "" : values.password,
  };
  const err = validateProxySettings(candidate);
  if (err) {
    throw new Error(err);
  }
  return candidate;
}

export function formatProxyBadgeLabel(settings: ProxySettings | null | undefined): string {
  if (!settings || !settings.enabled) return "Direct";
  const proto =
    settings.proxyType === "mtproxy"
      ? "MTProto"
      : settings.proxyType === "socks5"
      ? "SOCKS5"
      : settings.proxyType === "http"
      ? "HTTP"
      : "Direct";
  if (!settings.host) return proto;
  return `${proto} · ${settings.host}:${settings.port}`;
}

export interface ApplyProxyDeps {
  testFn?: (settings: ProxySettings) => Promise<TestProxyResult>;
  saveFn?: (settings: ProxySettings) => Promise<ProxySettings>;
  reconnectFn?: () => Promise<boolean>;
  forceSave?: boolean;
}

export type ApplyProxyOutcome =
  | { ok: true; latencyMs: number; saved: ProxySettings }
  | { ok: false; message: string; candidate: ProxySettings };

/**
 * Tests candidate proxy settings before saving unless `forceSave` is explicitly set.
 * Never overwrites working configuration when connectivity verification fails.
 */
export async function applyTestedProxySettings(
  candidate: ProxySettings,
  deps: ApplyProxyDeps = {}
): Promise<ApplyProxyOutcome> {
  const testFn = deps.testFn ?? testProxyConnection;
  const saveFn = deps.saveFn ?? saveProxySettings;
  const reconnectFn = deps.reconnectFn ?? reconnectGramJsIfActive;

  let latencyMs = 0;
  if (!deps.forceSave) {
    const result = await testFn(candidate);
    if (!result.ok) {
      return {
        ok: false,
        message: result.message || "Proxy connection test failed.",
        candidate,
      };
    }
    latencyMs = result.latencyMs;
  }

  const saved = await saveFn(candidate);
  updateNativeSessionProxySettings(saved);
  await reconnectFn().catch(() => false);
  return { ok: true, latencyMs, saved };
}
