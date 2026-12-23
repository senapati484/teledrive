import { describe, expect, it } from "vitest";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

function findRepoRoot(startDir: string): string {
  let dir = startDir;
  while (dir && !fs.existsSync(path.join(dir, "scripts", "patch-telegram.cjs"))) {
    const parent = path.dirname(dir);
    if (parent === dir) return process.cwd();
    dir = parent;
  }
  return dir;
}

const ROOT_DIR = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));

describe("GramJS postinstall patch (#240)", () => {
  it("removes blocking alert() calls from telegram/errors/Common.js", () => {
    const commonPath = path.join(ROOT_DIR, "node_modules/telegram/errors/Common.js");
    if (!fs.existsSync(commonPath)) return;
    const src = fs.readFileSync(commonPath, "utf8");
    expect(src).not.toMatch(/alert\(\s*`Missing MTProto Entity:/);
    expect(src).toContain("[telegram] Missing MTProto Entity for constructor ID");
  });

  it("drops orphan non-file RPC responses without throwing TypeNotFoundError(0)", () => {
    const senderPath = path.join(ROOT_DIR, "node_modules/telegram/network/MTProtoSender.js");
    if (!fs.existsSync(senderPath)) return;
    const src = fs.readFileSync(senderPath, "utf8");
    expect(src).not.toContain("throw new errors_1.TypeNotFoundError(0, Buffer.alloc(0));");
  });
});
