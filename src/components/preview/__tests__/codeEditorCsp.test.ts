import { describe, expect, it } from "vitest";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { getDocumentStyleNonce } from "../CodeEditor";

function findRepoRoot(startDir: string): string {
  for (const seed of [startDir, process.cwd()]) {
    let dir = path.resolve(seed);
    while (dir) {
      if (fs.existsSync(path.join(dir, "src", "index.css"))) {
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

function createFakeDocument({
  metaNonce,
  styleEntries = [],
}: {
  metaNonce?: string;
  styleEntries?: Array<{ nonceProp?: string; nonceAttr?: string | null }>;
}): Document {
  return {
    querySelector: (selector: string) => {
      if (selector === 'meta[property="csp-nonce"]' && metaNonce !== undefined) {
        return { getAttribute: () => metaNonce };
      }
      return null;
    },
    querySelectorAll: () =>
      styleEntries.map((entry) => ({
        nonce: entry.nonceProp ?? "",
        getAttribute: () => entry.nonceAttr ?? null,
      })),
  } as unknown as Document;
}

describe("CodeEditor CSP nonce & structural CSS", () => {
  it("extracts Tauri's runtime style nonce from style.nonce even when getAttribute returns empty", () => {
    const doc = createFakeDocument({
      styleEntries: [{ nonceProp: "8472910421", nonceAttr: "" }],
    });
    expect(getDocumentStyleNonce(doc)).toBe("8472910421");
  });

  it("prefers meta[property=csp-nonce] and falls back cleanly when no nonce exists", () => {
    const metaDoc = createFakeDocument({
      metaNonce: "meta-nonce-123",
      styleEntries: [{ nonceProp: "other" }],
    });
    expect(getDocumentStyleNonce(metaDoc)).toBe("meta-nonce-123");

    const plainDoc = createFakeDocument({
      styleEntries: [{ nonceProp: "", nonceAttr: null }],
    });
    expect(getDocumentStyleNonce(plainDoc)).toBeUndefined();
  });

  it("includes static horizontal .cm-scroller and .cm-gutters rules in src/index.css without gutter padding-top distortion", () => {
    const css = fs.readFileSync(path.join(ROOT_DIR, "src", "index.css"), "utf8");
    expect(css).toContain(".cm-editor .cm-scroller");
    expect(css).toContain("display: flex !important;");
    expect(css).toContain(".cm-editor .cm-gutters");
    expect(css).not.toMatch(/\.cm-editor\s+\.cm-gutters\s*\{[^}]*padding-top:/);
  });
});
