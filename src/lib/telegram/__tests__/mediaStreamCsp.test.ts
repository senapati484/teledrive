import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");

function connectSrcDirective(csp: string): string {
  return (
    csp
      .split(";")
      .map((part) => part.trim())
      .find((part) => part.startsWith("connect-src ")) ?? ""
  );
}

describe("loopback media stream Tauri IPC CSP", () => {
  it("allows Tauri raw ipc: protocol in both production and development CSPs", () => {
    const config = JSON.parse(
      fs.readFileSync(path.join(root, "src-tauri/tauri.conf.json"), "utf8")
    ) as { app?: { security?: { csp?: string; devCsp?: string } } };

    for (const csp of [config.app?.security?.csp, config.app?.security?.devCsp]) {
      const connectSrc = connectSrcDirective(csp ?? "");
      expect(connectSrc).toContain("ipc:");
      expect(connectSrc).toContain("http://ipc.localhost");
    }
  });
});
