import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

function isRepoRoot(dir: string): boolean {
  return (
    fs.existsSync(path.join(dir, "package.json")) &&
    fs.existsSync(path.join(dir, "src-tauri", "tauri.conf.json"))
  );
}

/**
 * Resolves the repository root portably across macOS, Linux, and Windows
 * (where vite-plugin-node-polyfills can alter path.dirname on file URLs).
 */
export function findRepoRoot(metaUrl: string): string {
  const startDir = fileURLToPath(new URL(".", metaUrl));
  for (const seed of [startDir, process.cwd()]) {
    let dir = path.resolve(seed);
    while (dir) {
      if (isRepoRoot(dir)) return dir;
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  }
  return process.cwd();
}

export function readRepoFile(rootDir: string, relativePath: string): string {
  return fs
    .readFileSync(path.join(rootDir, ...relativePath.split("/")), "utf8")
    .replace(/\r\n/g, "\n");
}
