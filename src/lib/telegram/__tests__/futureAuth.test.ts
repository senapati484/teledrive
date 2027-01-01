import { beforeEach, describe, expect, it, vi } from "vitest";

const store = new Map<string, string>();

vi.mock("../../secure/vault", () => ({
  getSecret: vi.fn(async (key: string) => store.get(key) || null),
  saveSecret: vi.fn(async (key: string, value: string) => {
    store.set(key, value);
  }),
}));

import {
  saveFutureAuthToken,
  loadLogoutTokens,
  clearFutureAuthTokens,
  VAULT_KEY_FUTURE_AUTH_TOKENS,
} from "../futureAuth";

const encoder = new TextEncoder();
const decoder = new TextDecoder();

describe("futureAuth", () => {
  beforeEach(async () => {
    store.clear();
  });

  it("saves and loads future auth tokens as Uint8Arrays", async () => {
    await saveFutureAuthToken(encoder.encode("test-token-bytes"));

    const tokens = await loadLogoutTokens();
    expect(tokens.length).toBe(1);
    expect(tokens[0]).toBeInstanceOf(Uint8Array);
    expect(decoder.decode(tokens[0])).toBe("test-token-bytes");
  });

  it("deduplicates identical tokens and caps at 5", async () => {
    for (let i = 0; i < 7; i++) {
      await saveFutureAuthToken(encoder.encode(`token-${i}`));
    }
    // Duplicate token-6
    await saveFutureAuthToken(encoder.encode("token-6"));

    const tokens = await loadLogoutTokens();
    expect(tokens.length).toBe(5);
    // Most recent is first
    expect(decoder.decode(tokens[0])).toBe("token-6");
  });

  it("handles raw Uint8Array and Buffer-like JSON inputs", async () => {
    const bytes = new Uint8Array([1, 2, 3, 4, 5]);
    await saveFutureAuthToken(bytes);
    await saveFutureAuthToken({ type: "Buffer", data: [9, 8, 7] });

    const tokens = await loadLogoutTokens();
    expect(tokens.length).toBe(2);
    expect(Array.from(tokens[0])).toEqual([9, 8, 7]);
    expect(Array.from(tokens[1])).toEqual([1, 2, 3, 4, 5]);
  });

  it("clears tokens when requested", async () => {
    await saveFutureAuthToken("YWJj");
    let tokens = await loadLogoutTokens();
    expect(tokens.length).toBe(1);

    await clearFutureAuthTokens();
    tokens = await loadLogoutTokens();
    expect(tokens.length).toBe(0);
    expect(store.get(VAULT_KEY_FUTURE_AUTH_TOKENS)).toBe("[]");
  });
});
