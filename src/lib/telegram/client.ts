import { Api, TelegramClient } from "telegram";
import { ConnectionTCPObfuscated, MTProtoSender } from "telegram/network";
import { LAYER } from "telegram/tl/AllTLObjects";
import { logger } from "@/lib/logger";
import { StringSession } from "telegram/sessions";
import { getPlatform } from "../platform";
import { withTimeout } from "../storage/metadataStore";
import { APP_VERSION } from "./config";
import {
  DEFAULT_PROXY_SETTINGS,
  discoverTelegramRoute,
  getProxySettings,
  isProxySupported,
  normalizeMtproxySecretForGramJs,
  normalizeStringSessionTransport,
  resolveTelegramDcEndpoint,
  subscribeProxySettings,
  validateProxySettings,
  type ProxySettings,
} from "./proxy";
import { createTauriProxySocketClass } from "./proxySocket";

let clientInstance: TelegramClient | null = null;
let isConnectedStatus = false;
let activeApiId: number | null = null;
let activeApiHash: string | null = null;
let activeSessionString: string | null = null;
let activeRoute: ProxySettings | null = null;
let activeRouteSignature: string | null = null;
/** Remembers the last working native route in this session so subsequent connects avoid probing delay. */
let sessionPreferredRoute: ProxySettings | null | undefined = undefined;
const clientTeardownListeners = new Set<() => void>();

function resolveDeviceModel(): string {
  const platform = getPlatform();
  return platform === "android"
    ? "TeleDrive Android"
    : platform === "ios"
    ? "TeleDrive iOS"
    : "TeleDrive Desktop";
}

function notifyClientTeardown(): void {
  for (const listener of clientTeardownListeners) {
    try {
      listener();
    } catch {
      /* ignore teardown listener errors */
    }
  }
}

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

subscribeProxySettings(() => {
  sessionPreferredRoute = undefined;
});

function routeSignature(route: ProxySettings | null): string {
  return route ? JSON.stringify(route) : "wss-direct";
}

async function resolveInitialRoute(): Promise<ProxySettings | null> {
  if (!isProxySupported()) {
    return null;
  }
  if (sessionPreferredRoute !== undefined) {
    return sessionPreferredRoute;
  }
  try {
    const settings = await getProxySettings();
    if (!settings.enabled) {
      return null;
    }
    const validationError = validateProxySettings(settings);
    if (validationError) {
      logger.warn("Ignoring invalid enabled proxy settings:", validationError);
      return null;
    }
    return settings;
  } catch (err) {
    logger.warn("Failed to load proxy settings; using direct connection:", err);
    return null;
  }
}

/**
 * Instantiates and connects a `TelegramClient` over either standard WSS (`route === null`)
 * or a native Rust socket route (`Direct` raw MTProto TCP, `MTProxy`, `SOCKS5`, or `HTTP`).
 */
async function connectWithRoute(
  apiId: number,
  apiHash: string,
  sessionString: string,
  route: ProxySettings | null,
  fastAttempt: boolean = false
): Promise<TelegramClient> {
  const stringSession = new StringSession(sessionString);
  const useNativeTcp = route !== null;
  normalizeStringSessionTransport(stringSession, useNativeTcp);

  const deviceModel = resolveDeviceModel();

  const clientParams: Record<string, any> = {
    connectionRetries: useNativeTcp || fastAttempt ? 2 : 5,
    retryDelay: useNativeTcp || fastAttempt ? 500 : 1000,
    // Disable GramJS's silent 60s FLOOD_WAIT sleep so every rate limit surfaces
    // immediately to TeleDrive's cooldown gate, WebDAV abort handling, and UI.
    floodSleepThreshold: 0,
    useWSS: !useNativeTcp,
    deviceModel,
    systemVersion: "1.0.0",
    appVersion: APP_VERSION,
    langCode: "en",
    systemLangCode: "en",
  };

  if (route) {
    clientParams.networkSocket = createTauriProxySocketClass(route);
    if (route.proxyType === "mtproxy") {
      clientParams.proxy = {
        ip: route.host,
        port: route.port,
        secret: normalizeMtproxySecretForGramJs(route.secret),
        MTProxy: true,
      };
    } else {
      clientParams.connection = ConnectionTCPObfuscated;
    }
  }

  const client = new TelegramClient(stringSession, apiId, apiHash, clientParams);

  if (useNativeTcp) {
    // Route DC lookups and exported upload/download DCs to raw IPv4 endpoints over TCP
    (client as any).getDC = async (dcId: number) => {
      if (!(client as any)._config) {
        try {
          (client as any)._config = await client.invoke(new Api.help.GetConfig());
        } catch {
          // Fall back to canonical production DC map when initial config is unavailable
        }
      }
      return resolveTelegramDcEndpoint(
        dcId,
        (client as any)._config?.dcOptions,
        Boolean((client as any)._useIPV6)
      );
    };
  }

  client.setLogLevel("warn" as any);

  try {
    await client.connect();
  } catch (err) {
    await destroyGramJsClient(client);
    throw err;
  }

  return client;
}

async function destroyGramJsClient(client: TelegramClient): Promise<void> {
  const anyClient = client as any;
  // GramJS stores exported senders & release timers in Maps, yet its built-in
  // `disconnect()` iterates them with `Object.values()`, which returns `[]`.
  const releaseTimeouts = anyClient._exportedSenderReleaseTimeouts;
  if (releaseTimeouts && typeof releaseTimeouts.values === "function") {
    for (const timer of releaseTimeouts.values()) {
      clearTimeout(timer);
    }
    releaseTimeouts.clear?.();
  }
  const exportedSenders = anyClient._exportedSenderPromises;
  if (exportedSenders && typeof exportedSenders.values === "function") {
    const pending = Array.from(exportedSenders.values());
    exportedSenders.clear?.();
    for (const p of pending) {
      try {
        const sender = (await p) as { disconnect?: () => Promise<void> } | null;
        await sender?.disconnect?.();
      } catch {
        /* ignore */
      }
    }
  }
  try {
    if (typeof anyClient.destroy === "function") {
      await anyClient.destroy();
    } else {
      await client.disconnect();
    }
  } catch {
    /* ignore */
  }
}

export async function initClient(
  apiId: number,
  apiHash: string,
  sessionString: string = "",
  forceNew: boolean = false
): Promise<void> {
  const initialRoute = await resolveInitialRoute();
  const initialSig = routeSignature(initialRoute);

  // If already instantiated with the SAME credentials, session, route, and no force-new requested, reuse or reconnect
  if (
    !forceNew &&
    clientInstance &&
    activeApiId === apiId &&
    activeApiHash === apiHash &&
    activeSessionString === sessionString &&
    activeRouteSignature === initialSig
  ) {
    if (!clientInstance.connected) {
      try {
        await clientInstance.connect();
        isConnectedStatus = true;
      } catch (err) {
        logger.warn("Reconnection failed, creating fresh client with automatic fallback:", err);
      }
    }
    if (isConnectedStatus && clientInstance?.connected) {
      return;
    }
  }

  // Tear down any existing client
  if (clientInstance) {
    const oldClient = clientInstance;
    notifyClientTeardown();
    clientInstance = null;
    isConnectedStatus = false;
    activeApiId = null;
    activeApiHash = null;
    activeSessionString = null;
    activeRoute = null;
    activeRouteSignature = null;
    await destroyGramJsClient(oldClient);
  }

  const nativeFallbackAvailable = isProxySupported();
  let connectedClient: TelegramClient | null = null;
  let usedRoute: ProxySettings | null = initialRoute;
  let primaryError: unknown;

  try {
    connectedClient = await connectWithRoute(
      apiId,
      apiHash,
      sessionString,
      initialRoute,
      nativeFallbackAvailable
    );
  } catch (err) {
    primaryError = err;
    if (!nativeFallbackAvailable) {
      throw err;
    }

    logger.warn(
      `Primary Telegram transport (${initialSig}) failed; probing fallback routes automatically:`,
      err
    );

    // 1. Discover any reachable native route in Rust (saved proxy -> Direct TCP -> OS SOCKS5 -> OS HTTP)
    const discovered = await discoverTelegramRoute();
    if (discovered && routeSignature(discovered) !== initialSig) {
      try {
        connectedClient = await connectWithRoute(apiId, apiHash, sessionString, discovered, true);
        usedRoute = discovered;
        logger.info(`Connected seamlessly via fallback route: ${discovered.proxyType}`);
      } catch (fallbackErr) {
        logger.warn(`Discovered fallback route (${discovered.proxyType}) failed to connect:`, fallbackErr);
      }
    }

    // 2. If primary wasn't WSS direct (e.g. cached proxy went offline on a new Wi-Fi), also try WSS direct
    if (!connectedClient && initialRoute !== null) {
      try {
        connectedClient = await connectWithRoute(apiId, apiHash, sessionString, null, true);
        usedRoute = null;
        logger.info("Connected seamlessly via direct WSS fallback.");
      } catch (wssErr) {
        logger.warn("Direct WSS fallback also failed:", wssErr);
      }
    }

    if (!connectedClient) {
      // Clear stale cached route so next attempt starts fresh, then surface error to caller/restoreSession
      sessionPreferredRoute = undefined;
      throw primaryError;
    }
  }

  if (nativeFallbackAvailable) {
    sessionPreferredRoute = usedRoute;
  }

  clientInstance = connectedClient;
  isConnectedStatus = true;
  activeApiId = apiId;
  activeApiHash = apiHash;
  activeSessionString = sessionString;
  activeRoute = usedRoute;
  activeRouteSignature = routeSignature(usedRoute);
}

/**
 * Opens an additional standalone MTProtoSender socket authenticated with the
 * active session's authKey (random session_id, `isMainSender: false`, no update
 * loop) so upload chunks can travel over parallel TCP/WSS connections without
 * requiring extra logins or interfering with primary update handling.
 *
 * Returns `null` if the primary client isn't ready or the worker handshake fails,
 * letting callers fall back seamlessly to the primary client.
 */
export async function createUploadWorkerSender(): Promise<MTProtoSender | null> {
  const primary = clientInstance;
  if (!primary || !primary.connected || !activeApiId) {
    return null;
  }

  const primaryAny = primary as any;
  const session = primaryAny.session;
  const authKey = typeof session?.getAuthKey === "function" ? session.getAuthKey() : null;
  if (!authKey || typeof authKey.getKey !== "function" || !authKey.getKey()) {
    return null;
  }

  const dcId: number = session.dcId || 4;
  let ip: string = session.serverAddress;
  let port: number = primaryAny.useWSS ? 443 : 80;
  if (activeRoute && typeof primaryAny.getDC === "function") {
    try {
      const dc = await primaryAny.getDC(dcId);
      if (dc?.ipAddress) ip = dc.ipAddress;
      if (dc?.port) port = dc.port;
    } catch {
      // Fall back to primary session endpoint if getDC fails.
    }
  }
  if (!ip) return null;

  const sender = new MTProtoSender(authKey, {
    logger: primaryAny._log,
    dcId,
    retries: 2,
    delay: 500,
    autoReconnect: false,
    connectTimeout: 10_000,
    reconnectRetries: 0,
    authKeyCallback:
      typeof primaryAny._authKeyCallback === "function"
        ? primaryAny._authKeyCallback.bind(primary)
        : async () => {},
    _exportedSenderPromises: primaryAny._exportedSenderPromises ?? new Map(),
    isMainSender: false,
    client: primary,
    securityChecks: primaryAny._securityChecks ?? true,
  });

  try {
    const connection = new primaryAny._connection({
      ip,
      port,
      dcId,
      loggers: primaryAny._log,
      proxy: primaryAny._proxy,
      socket: primaryAny.networkSocket,
      testServers: primaryAny.testServers,
    });

    const connected = await withTimeout(
      sender.connect(connection, false),
      10_000,
      "uploadWorker.connect"
    );
    if (!connected) {
      await sender.disconnect().catch(() => {});
      return null;
    }

    const initQuery = new Api.InitConnection({
      apiId: activeApiId,
      deviceModel: resolveDeviceModel(),
      systemVersion: "1.0.0",
      appVersion: APP_VERSION,
      langCode: "en",
      systemLangCode: "en",
      langPack: "",
      query: new Api.help.GetConfig(),
    });
    await withTimeout(
      Promise.resolve(sender.send(new Api.InvokeWithLayer({ layer: LAYER, query: initQuery }))),
      10_000,
      "uploadWorker.initLayer"
    );
    return sender;
  } catch (err) {
    logger.warn("[TelegramClient] Could not open extra MTProto upload worker:", err);
    await sender.disconnect().catch(() => {});
    return null;
  }
}

/**
 * Rebuilds and reconnects the active `TelegramClient` in place (e.g. after network/Wi-Fi changes)
 * while preserving the current API credentials and session authKey.
 */
export async function reconnectActiveClient(
  fallbackCredentials?: { apiId: number; apiHash: string; sessionString?: string }
): Promise<boolean> {
  const apiId = activeApiId ?? fallbackCredentials?.apiId ?? null;
  const apiHash = activeApiHash ?? fallbackCredentials?.apiHash ?? null;
  if (!apiId || !apiHash) {
    return false;
  }
  const savedSession =
    (typeof clientInstance?.session?.save === "function"
      ? (clientInstance.session.save() as unknown as string)
      : null) ||
    activeSessionString ||
    fallbackCredentials?.sessionString ||
    "";

  await initClient(apiId, apiHash, savedSession, true);
  return true;
}

export function getClient(): TelegramClient {
  if (!clientInstance) {
    throw new Error("TelegramClient not initialized. Call initClient first.");
  }
  return clientInstance;
}

/**
 * Ensures the client instance is connected. If the connection was dropped or the network changed,
 * attempts to reconnect — falling back across transports automatically if direct reconnect fails.
 */
export async function ensureConnected(): Promise<TelegramClient> {
  const client = getClient();
  if (!client.connected) {
    try {
      await client.connect();
      isConnectedStatus = true;
    } catch (err) {
      logger.warn("[TelegramClient] Direct reconnection failed, trying route fallback:", err);
      sessionPreferredRoute = undefined;
      try {
        await reconnectActiveClient();
        return getClient();
      } catch (fallbackErr) {
        logger.warn("[TelegramClient] Fallback reconnection attempt failed:", fallbackErr);
      }
    }
  }
  return client;
}

export async function disconnectClient(): Promise<void> {
  notifyClientTeardown();
  const client = clientInstance;
  clientInstance = null;
  isConnectedStatus = false;
  activeApiId = null;
  activeApiHash = null;
  activeSessionString = null;
  activeRoute = null;
  activeRouteSignature = null;
  nativeOverrideCredentials = null;
  if (client) {
    await destroyGramJsClient(client);
  }
}

/** Alias used during logout to ensure the next initClient creates a fresh client */
export function resetClient(): void {
  notifyClientTeardown();
  const client = clientInstance;
  clientInstance = null;
  isConnectedStatus = false;
  activeApiId = null;
  activeApiHash = null;
  activeSessionString = null;
  activeRoute = null;
  activeRouteSignature = null;
  nativeOverrideCredentials = null;
  sessionPreferredRoute = undefined;
  if (client) {
    void destroyGramJsClient(client);
  }
}

export function isClientConnected(): boolean {
  return isConnectedStatus && clientInstance !== null;
}

let lastLayerReassertAt = 0;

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

/**
 * Re-sends `InvokeWithLayer(LAYER)` on the active GramJS connection (throttled
 * to once per 10s) to recover an `auth_key` that was bumped to a newer TL Layer.
 */
export async function reassertGramJsLayer(): Promise<boolean> {
  const now = Date.now();
  if (now - lastLayerReassertAt < 10_000) return false;
  if (!clientInstance || !clientInstance.connected || !activeApiId) return false;
  lastLayerReassertAt = now;
  try {
    const initQuery = new Api.InitConnection({
      apiId: activeApiId,
      deviceModel: resolveDeviceModel(),
      systemVersion: "1.0.0",
      appVersion: APP_VERSION,
      langCode: "en",
      systemLangCode: "en",
      langPack: "",
      query: new Api.help.GetConfig(),
    });
    await withTimeout(
      clientInstance.invoke(new Api.InvokeWithLayer({ layer: LAYER, query: initQuery })),
      10_000,
      "reassertGramJsLayer"
    );
    logger.info(`[TelegramClient] Re-asserted TL LAYER ${LAYER} on active session.`);
    return true;
  } catch (err) {
    logger.warn("[TelegramClient] Failed to re-assert TL layer:", err);
    return false;
  }
}

let nativeOverrideCredentials: {
  apiId: number;
  sessionString: string;
  proxySettings: ProxySettings;
} | null = null;

/**
 * Registers active credentials for a pure-Rust MTProto session so callers can
 * use `getActiveNativeCredentials()` without ever constructing a GramJS client.
 */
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
}

export function clearNativeSessionCredentials(): void {
  nativeOverrideCredentials = null;
}

/**
 * Returns live credentials for the optional native Rust MTProto backend
 * (`src/lib/telegram/nativeBackend.ts`) without re-authenticating.
 */
export function getActiveNativeCredentials(): {
  apiId: number;
  sessionString: string;
  proxySettings: ProxySettings;
} | null {
  if (nativeOverrideCredentials) return nativeOverrideCredentials;
  if (!activeApiId) return null;
  const savedSession =
    (typeof clientInstance?.session?.save === "function"
      ? (clientInstance.session.save() as unknown as string)
      : null) || activeSessionString;
  if (!savedSession) return null;
  return {
    apiId: activeApiId,
    sessionString: savedSession,
    proxySettings: activeRoute ?? {
      ...DEFAULT_PROXY_SETTINGS,
      enabled: false,
      proxyType: "direct",
    },
  };
}
