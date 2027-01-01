/**
 * Build-time stub substituted for `telegram`, `telegram/*`, `buffer`,
 * `node:buffer`, and legacy GramJS wrapper modules inside Tauri native builds
 * (`vite.config.ts` when `TAURI_ENV_PLATFORM` or `TAURI_STRIP_GRAMJS=1` is set).
 *
 * Pure-Rust (`grammers`, TL Layer 233) is the sole MTProto engine in Tauri
 * desktop/mobile binaries; web builds continue bundling real GramJS unchanged.
 */

export {
  clearNativeSessionCredentials,
  getActiveNativeCredentials,
  isTlLayerMismatchError,
  registerClientTeardownListener,
  setNativeSessionCredentials,
} from "./sessionState";
export { isHashedUploadResult } from "./uploadMeta";

export const DEFAULT_DOWNLOAD_CHUNK_SIZE = 512 * 1024;
export const DEFAULT_DOWNLOAD_CONCURRENCY = 4;
export const MAX_DOWNLOAD_CONCURRENCY = 6;
export const LAYER = 0;

function strippedError(): Error {
  return new Error(
    "GramJS is stripped from native Tauri builds; Pure-Rust MTProto is required."
  );
}

function fail(..._args: unknown[]): never {
  throw strippedError();
}

async function failAsync(..._args: unknown[]): Promise<never> {
  throw strippedError();
}

// `buffer` / `node:buffer`
export const Buffer = {
  from: fail,
  alloc: fail,
  allocUnsafe: fail,
  concat: fail,
  isBuffer: (_value?: unknown): _value is Uint8Array => false,
};

// `telegram`, `telegram/*`
export const Api: Record<string, unknown> = {};
export const errors: Record<string, unknown> = {};
export const utils: Record<string, unknown> = {};

export class TelegramClient {
  constructor() {
    fail();
  }
}

export class ConnectionTCPObfuscated {
  constructor() {
    fail();
  }
}

export class MTProtoSender {
  constructor() {
    fail();
  }
}

export class StringSession {
  constructor() {
    fail();
  }
}

export class Raw {
  constructor() {
    fail();
  }
}

export const computeCheck = failAsync;

// `./client`
export const initClient = failAsync;
export const createUploadWorkerSender = failAsync;
export const reconnectActiveClient = failAsync;
export const getClient = fail;
export const ensureConnected = failAsync;
export const disconnectClient = async (): Promise<void> => undefined;
export const resetClient = (): void => undefined;
export const isClientConnected = (): boolean => false;
export const reassertGramJsLayer = async (): Promise<boolean> => false;

// `./uploader`, `./qr-helper`, `./srp-helper`, `./pipelinedDownload`
export const uploadFileToTelegram = failAsync;
export const detectAccountIsPremium = async (): Promise<boolean | null> => null;
export const resetCachedPremiumStatus = (): void => undefined;
export const startQrLogin = fail;
export const toBuffer = fail;
export const safeComputeCheck = failAsync;
export async function* iteratePipelinedDownloadParts(): AsyncGenerator<never, void, unknown> {
  throw strippedError();
}
