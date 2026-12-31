/**
 * Zero-dependency session state & teardown registries shared between pure-Rust
 * MTProto (`nativeBackend.ts`) and optional lazy-loaded GramJS (`client.ts`).
 *
 * Keeping this module free of `"telegram"` imports lets cold-boot routes and
 * pure-Rust sessions avoid downloading or parsing GramJS (~873 KB) entirely.
 */

import type { ProxySettings } from "./proxy";
import { DEFAULT_PROXY_SETTINGS } from "./proxy";

export interface ActiveNativeCredentials {
  apiId: number;
  sessionString: string;
  proxySettings: ProxySettings;
}

const clientTeardownListeners = new Set<() => void>();
const premiumCacheResetListeners = new Set<() => void>();
const nativeCredentialsChangeListeners = new Set<() => void>();

let nativeOverrideCredentials: ActiveNativeCredentials | null = null;
let gramJsCredentialsProvider: (() => ActiveNativeCredentials | null) | null = null;

/**
 * Registers a callback invoked whenever the primary Telegram client is torn
 * down (logout, account switch, reset, or route reconnect).
 */
export function registerClientTeardownListener(listener: () => void): () => void {
  clientTeardownListeners.add(listener);
  return () => {
    clientTeardownListeners.delete(listener);
  };
}

export function notifyClientTeardown(): void {
  for (const listener of clientTeardownListeners) {
    try {
      listener();
    } catch {
      /* ignore teardown listener errors */
    }
  }
}

export function registerPremiumCacheResetListener(listener: () => void): () => void {
  premiumCacheResetListeners.add(listener);
  return () => {
    premiumCacheResetListeners.delete(listener);
  };
}

export function resetCachedPremiumStatus(): void {
  for (const listener of premiumCacheResetListeners) {
    try {
      listener();
    } catch {
      /* ignore cache reset errors */
    }
  }
}

export function registerGramJsCredentialsProvider(
  provider: (() => ActiveNativeCredentials | null) | null
): void {
  gramJsCredentialsProvider = provider;
}

/**
 * Registers active credentials for a pure-Rust MTProto session so callers can
 * use `getActiveNativeCredentials()` without ever constructing a GramJS client.
 */
export function registerNativeCredentialsChangeListener(
  listener: () => void
): () => void {
  nativeCredentialsChangeListeners.add(listener);
  return () => {
    nativeCredentialsChangeListeners.delete(listener);
  };
}

function notifyNativeCredentialsChanged(): void {
  for (const listener of nativeCredentialsChangeListeners) {
    try {
      listener();
    } catch {
      /* ignore credentials listener errors */
    }
  }
}

export function setNativeSessionCredentials(creds: {
  apiId: number;
  sessionString: string;
  proxySettings?: ProxySettings;
}): void {
  nativeOverrideCredentials = {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings ?? {
      ...DEFAULT_PROXY_SETTINGS,
      enabled: false,
      proxyType: "direct",
    },
  };
  notifyNativeCredentialsChanged();
}

export function clearNativeSessionCredentials(): void {
  nativeOverrideCredentials = null;
  notifyNativeCredentialsChanged();
}

/**
 * Updates the proxy settings on an active pure-Rust session so the next native
 * RPC/transfer reconnects `MtprotoRuntime` through the new route without reload.
 */
export function updateNativeSessionProxySettings(
  proxySettings: ProxySettings
): void {
  if (!nativeOverrideCredentials) return;
  nativeOverrideCredentials = {
    ...nativeOverrideCredentials,
    proxySettings,
  };
  notifyNativeCredentialsChanged();
}

/**
 * Returns live credentials for the native Rust MTProto backend without
 * re-authenticating or forcing GramJS to load when pure-Rust mode is active.
 */
export function getActiveNativeCredentials(): ActiveNativeCredentials | null {
  if (nativeOverrideCredentials) return nativeOverrideCredentials;
  return gramJsCredentialsProvider ? gramJsCredentialsProvider() : null;
}

/**
 * Detects GramJS TL schema mismatch errors (e.g. `message#7600b9d3` / Constructor
 * ID 1979759059 from Layer 233 received by Layer 198 GramJS).
 */
export function isTlLayerMismatchError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err ?? "");
  return (
    msg.includes("Could not find a matching Constructor ID") ||
    msg.includes("1979759059")
  );
}
