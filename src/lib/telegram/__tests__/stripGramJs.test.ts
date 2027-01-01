import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { Buffer as StubBuffer, getClient, uploadFileToTelegram } from "../gramjsStub";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");

describe("Step 3 GramJS stripping contracts", () => {
  it("futureAuth.ts does not import the Node buffer package", () => {
    const src = fs.readFileSync(
      path.join(root, "src/lib/telegram/futureAuth.ts"),
      "utf8"
    );
    expect(src).not.toMatch(/from\s+["'](?:node:)?buffer["']/);
    expect(src).not.toContain("Buffer.from");
  });

  it("vite.config.ts conditionally strips GramJS and nodePolyfills for Tauri builds", () => {
    const viteCfg = fs.readFileSync(path.join(root, "vite.config.ts"), "utf8");
    expect(viteCfg).toContain("process.env.TAURI_ENV_PLATFORM");
    expect(viteCfg).toContain("stripGramJsForTauri");
    expect(viteCfg).toContain("isTauriBuild");
  });

  it("gates reassertGramJsLayer behind non-rust backend mode", () => {
    const indexQueue = fs.readFileSync(
      path.join(root, "src/lib/storage/indexQueue.ts"),
      "utf8"
    );
    expect(indexQueue).toContain('getMtprotoBackendMode() !== "rust"');

    const thumbnails = fs.readFileSync(
      path.join(root, "src/lib/files/thumbnails.ts"),
      "utf8"
    );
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
