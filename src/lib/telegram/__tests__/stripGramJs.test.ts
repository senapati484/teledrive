import { describe, expect, it } from "vitest";
import { findRepoRoot, readRepoFile } from "../../__tests__/repoRoot";
import { Buffer as StubBuffer, getClient, uploadFileToTelegram } from "../gramjsStub";

const root = findRepoRoot(import.meta.url);

describe("Step 3 GramJS stripping contracts", () => {
  it("futureAuth.ts does not import the Node buffer package", () => {
    const src = readRepoFile(root, "src/lib/telegram/futureAuth.ts");
    expect(src).not.toMatch(/from\s+["'](?:node:)?buffer["']/);
    expect(src).not.toContain("Buffer.from");
  });

  it("vite.config.ts conditionally strips GramJS and nodePolyfills for Tauri builds", () => {
    const viteCfg = readRepoFile(root, "vite.config.ts");
    expect(viteCfg).toContain("process.env.TAURI_ENV_PLATFORM");
    expect(viteCfg).toContain("stripGramJsForTauri");
    expect(viteCfg).toContain("isTauriBuild");
  });

  it("gates reassertGramJsLayer behind non-rust backend mode", () => {
    const indexQueue = readRepoFile(root, "src/lib/storage/indexQueue.ts");
    expect(indexQueue).toContain('getMtprotoBackendMode() !== "rust"');

    const thumbnails = readRepoFile(root, "src/lib/files/thumbnails.ts");
    expect(thumbnails).toContain('getMtprotoBackendMode() !== "rust"');
  });

  it("gramjsStub throws clearly if invoked at runtime", async () => {
    expect(() => getClient()).toThrow(/stripped from native Tauri builds/i);
    expect(() => StubBuffer.from("abc")).toThrow(/stripped from native Tauri builds/i);
    await expect(uploadFileToTelegram()).rejects.toThrow(
      /stripped from native Tauri builds/i
    );
  });
});
