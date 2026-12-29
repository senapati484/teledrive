import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

function findRepoRoot(startDir: string): string {
  for (const seed of [startDir, process.cwd()]) {
    let dir = path.resolve(seed);
    while (dir) {
      if (fs.existsSync(path.join(dir, "src-tauri", "tauri.conf.json"))) {
        return dir;
      }
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  }
  return process.cwd();
}

const ROOT_DIR = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));

function connectSrcDirective(csp: string): string {
  const directive = csp
    .split(";")
    .map((part) => part.trim())
    .find((part) => part.startsWith("connect-src "));
  return directive ?? "";
}

describe("loopback media stream Tauri IPC CSP", () => {
  it("allows Tauri's raw ipc: protocol in both production and development CSPs", () => {
    const config = JSON.parse(
      fs.readFileSync(path.join(ROOT_DIR, "src-tauri", "tauri.conf.json"), "utf8")
    ) as { app?: { security?: { csp?: string; devCsp?: string } } };

    for (const csp of [config.app?.security?.csp, config.app?.security?.devCsp]) {
      const connectSrc = connectSrcDirective(csp ?? "");
      expect(connectSrc).toContain("ipc:");
      expect(connectSrc).toContain("http://ipc.localhost");
    }
  });
});