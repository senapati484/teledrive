/**
 * Telegram "future auth tokens".
 *
 * auth.authorization / auth.loggedOut may contain a future_auth_token. Passing
 * these back in CodeSettings.logoutTokens lets Telegram skip the login code for
 * an account that recently logged out on this client. This reduces code
 * requests (and therefore PHONE_NUMBER_FLOOD / FLOOD_WAIT lockouts).
 *
 * Implemented with pure `Uint8Array` + `btoa`/`atob` so Tauri native builds
 * require zero `buffer` Node polyfill.
 */

import { logger } from "@/lib/logger";
import { getSecret, saveSecret } from "../secure/vault";

export const VAULT_KEY_FUTURE_AUTH_TOKENS = "telegram_future_auth_tokens_v1";
const MAX_TOKENS = 5;

/** Serialises the read-modify-write so concurrent saves don't drop tokens. */
let writeQueue: Promise<void> = Promise.resolve();

function enqueueWrite(task: () => Promise<void>): Promise<void> {
  const run = writeQueue.then(task, task);
  writeQueue = run.catch(() => undefined);
  return run;
}

function bytesToBase64(bytes: Uint8Array): string {
  const chunkSize = 0x8000;
  let binary = "";
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const slice = bytes.subarray(i, Math.min(i + chunkSize, bytes.length));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function base64ToBytes(b64: string): Uint8Array {
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function toBase64(token: unknown): string | null {
  if (!token) return null;
  try {
    if (typeof token === "string") return token;
    if (token instanceof Uint8Array) {
      return bytesToBase64(token);
    }
    if (ArrayBuffer.isView(token)) {
      return bytesToBase64(
        new Uint8Array(token.buffer, token.byteOffset, token.byteLength)
      );
    }
    if (token instanceof ArrayBuffer) {
      return bytesToBase64(new Uint8Array(token));
    }
    if (Array.isArray(token)) {
      return bytesToBase64(Uint8Array.from(token));
    }
    if (
      typeof token === "object" &&
      (token as { type?: unknown }).type === "Buffer" &&
      Array.isArray((token as { data?: unknown }).data)
    ) {
      return bytesToBase64(
        Uint8Array.from((token as { data: number[] }).data)
      );
    }
    return null;
  } catch {
    return null;
  }
}

async function readTokens(): Promise<string[]> {
  try {
    const raw = await getSecret(VAULT_KEY_FUTURE_AUTH_TOKENS);
    if (!raw) return [];
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((t): t is string => typeof t === "string" && t.length > 0);
  } catch (err) {
    logger.warn("[futureAuth] Could not read future auth tokens:", err);
    return [];
  }
}

/**
 * Stores a token emitted by auth.signIn / auth.checkPassword / QR login or
 * auth.logOut. Duplicates are removed and the list is capped.
 */
export function saveFutureAuthToken(token: unknown): Promise<void> {
  const encoded = toBase64(token);
  if (!encoded) return Promise.resolve();
  return enqueueWrite(async () => {
    try {
      const existing = await readTokens();
      const next = [encoded, ...existing.filter((t) => t !== encoded)].slice(
        0,
        MAX_TOKENS
      );
      await saveSecret(VAULT_KEY_FUTURE_AUTH_TOKENS, JSON.stringify(next));
    } catch (err) {
      logger.warn("[futureAuth] Could not save future auth token:", err);
    }
  });
}

/** Loads tokens as `Uint8Array[]` (zero `Buffer` polyfill required). */
export async function loadLogoutTokens(): Promise<Uint8Array[]> {
  const tokens = await readTokens();
  const result: Uint8Array[] = [];
  for (const t of tokens) {
    try {
      const bytes = base64ToBytes(t);
      if (bytes.length > 0) result.push(bytes);
    } catch {
      // Skip malformed tokens.
    }
  }
  return result;
}

export function clearFutureAuthTokens(): Promise<void> {
  return enqueueWrite(async () => {
    try {
      await saveSecret(VAULT_KEY_FUTURE_AUTH_TOKENS, "[]");
    } catch {
      // Ignore.
    }
  });
}
