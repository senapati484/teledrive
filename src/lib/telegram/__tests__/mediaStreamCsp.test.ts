import { describe, expect, it } from "vitest";
import { findRepoRoot, readRepoFile } from "../../__tests__/repoRoot";

const root = findRepoRoot(import.meta.url);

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
      readRepoFile(root, "src-tauri/tauri.conf.json")
    ) as { app?: { security?: { csp?: string; devCsp?: string } } };

    for (const csp of [config.app?.security?.csp, config.app?.security?.devCsp]) {
      const connectSrc = connectSrcDirective(csp ?? "");
      expect(connectSrc).toContain("ipc:");
      expect(connectSrc).toContain("http://ipc.localhost");
    }
  });
});
