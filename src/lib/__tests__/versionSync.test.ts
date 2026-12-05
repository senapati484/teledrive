import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { APP_VERSION } from "@/lib/telegram/config";

function isRepoRoot(dir: string): boolean {
  return (
    fs.existsSync(path.join(dir, "package.json")) &&
    fs.existsSync(path.join(dir, "src-tauri", "tauri.conf.json"))
  );
}

function findRepoRoot(startDir: string): string {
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

const ROOT_DIR = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));

function readRepoFile(relativePath: string): string {
  return fs
    .readFileSync(path.join(ROOT_DIR, ...relativePath.split("/")), "utf8")
    .replace(/\r\n/g, "\n");
}

function matchSingle(content: string, pattern: RegExp, label: string): string {
  const match = content.match(pattern);
  if (!match?.[1]) {
    throw new Error(`Could not extract ${label}`);
  }
  return match[1];
}

describe("application version synchronization", () => {
  it("keeps all app manifests, lockfiles, native configs, and fallback strings aligned", () => {
    expect(APP_VERSION).toMatch(/^\d+\.\d+\.\d+$/);

    const pkg = JSON.parse(readRepoFile("package.json")) as { version: string };
    const pkgLock = JSON.parse(readRepoFile("package-lock.json")) as {
      version: string;
      packages: Record<string, { version?: string }>;
    };
    const tauriConf = JSON.parse(readRepoFile("src-tauri/tauri.conf.json")) as { version: string };
    const cargoToml = readRepoFile("src-tauri/Cargo.toml");
    const cargoLock = readRepoFile("src-tauri/Cargo.lock");
    const projectYml = readRepoFile("src-tauri/gen/apple/project.yml");
    const iosPlist = readRepoFile("src-tauri/gen/apple/teledrive_iOS/Info.plist");

    expect(pkg.version).toBe(APP_VERSION);
    expect(pkgLock.version).toBe(APP_VERSION);
    expect(pkgLock.packages[""]?.version).toBe(APP_VERSION);
    expect(tauriConf.version).toBe(APP_VERSION);

    const cargoPackageVersion = matchSingle(
      cargoToml,
      /\[package\][\s\S]*?name\s*=\s*"teledrive"\s*\nversion\s*=\s*"([^"]+)"/,
      "Cargo.toml package version"
    );
    expect(cargoPackageVersion).toBe(APP_VERSION);

    const cargoLockVersion = matchSingle(
      cargoLock,
      /\[\[package\]\]\s*\nname\s*=\s*"teledrive"\s*\nversion\s*=\s*"([^"]+)"/,
      "Cargo.lock teledrive version"
    );
    expect(cargoLockVersion).toBe(APP_VERSION);

    const ymlShortVersion = matchSingle(
      projectYml,
      /CFBundleShortVersionString:\s*([0-9]+\.[0-9]+\.[0-9]+)/,
      "project.yml CFBundleShortVersionString"
    );
    const ymlBuildVersion = matchSingle(
      projectYml,
      /CFBundleVersion:\s*"([^"]+)"/,
      "project.yml CFBundleVersion"
    );
    expect(ymlShortVersion).toBe(APP_VERSION);
    expect(ymlBuildVersion).toBe(APP_VERSION);

    const plistShortVersion = matchSingle(
      iosPlist,
      /<key>CFBundleShortVersionString<\/key>\s*<string>([^<]+)<\/string>/,
      "Info.plist CFBundleShortVersionString"
    );
    const plistBuildVersion = matchSingle(
      iosPlist,
      /<key>CFBundleVersion<\/key>\s*<string>([^<]+)<\/string>/,
      "Info.plist CFBundleVersion"
    );
    expect(plistShortVersion).toBe(APP_VERSION);
    expect(plistBuildVersion).toBe(APP_VERSION);
  });

  it("keeps installer fallbacks, issue templates, and localized What's New subtitles aligned", () => {
    expect(readRepoFile("install.sh")).toContain(`VERSION="${APP_VERSION}"`);
    expect(readRepoFile("release-dist/README.txt")).toContain(`Version ${APP_VERSION}`);
    expect(readRepoFile("release-dist/build_dmg.sh")).toContain(`|| echo "${APP_VERSION}"`);
    expect(readRepoFile(".github/ISSUE_TEMPLATE/bug_report.yml")).toContain(`placeholder: v${APP_VERSION}`);
    expect(readRepoFile(".github/ISSUE_TEMPLATE/question.yml")).toContain(`placeholder: v${APP_VERSION}`);

    const localesDir = path.join(ROOT_DIR, "src", "i18n", "locales");
    const locales = fs
      .readdirSync(localesDir, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => entry.name);

    expect(locales.length).toBeGreaterThan(0);
    for (const locale of locales) {
      const support = JSON.parse(
        fs.readFileSync(path.join(localesDir, locale, "support.json"), "utf8")
      ) as { whatsNew?: { subtitle?: string } };
      expect(support.whatsNew?.subtitle).toContain(`v${APP_VERSION}`);
    }
  });
});
