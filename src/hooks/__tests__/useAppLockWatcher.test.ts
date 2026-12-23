import { describe, expect, it } from "vitest";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import {
  PRIVACY_SHIELD_CLASS,
  WINDOW_HIDDEN_CLASS,
  shouldEnablePrivacyShield,
} from "../useAppLockWatcher";

function findRepoRoot(startDir: string): string {
  let dir = startDir;
  while (dir && !fs.existsSync(path.join(dir, "src", "index.css"))) {
    const parent = path.dirname(dir);
    if (parent === dir) return process.cwd();
    dir = parent;
  }
  return dir;
}

const ROOT_DIR = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));

describe("privacy shield and background GPU guards (#248)", () => {
  it("enables the privacy shield only when App Lock is enabled and shield option is on", () => {
    expect(shouldEnablePrivacyShield(false, true)).toBe(false);
    expect(shouldEnablePrivacyShield(false, false)).toBe(false);
    expect(shouldEnablePrivacyShield(true, false)).toBe(false);
    expect(shouldEnablePrivacyShield(true, true)).toBe(true);
  });

  it("uses an opaque privacy shield overlay instead of full-viewport CSS blur", () => {
    const css = fs.readFileSync(path.join(ROOT_DIR, "src/index.css"), "utf8");
    expect(css).toContain(`html.${PRIVACY_SHIELD_CLASS} body`);
    expect(css).toContain(`html.${PRIVACY_SHIELD_CLASS}::after`);
    expect(css).not.toMatch(/teledrive-privacy-shield[\s\S]{0,200}filter:\s*blur\(/);
  });

  it("pauses CSS animations and transitions when hidden in tray or shielded", () => {
    const css = fs.readFileSync(path.join(ROOT_DIR, "src/index.css"), "utf8");
    expect(css).toContain(`html.${WINDOW_HIDDEN_CLASS} *`);
    expect(css).toContain("animation-play-state: paused !important;");
    expect(css).toContain("transition: none !important;");
  });

  it("avoids full-viewport backdrop-blur behind the opaque LockScreen", () => {
    const lockSrc = fs.readFileSync(
      path.join(ROOT_DIR, "src/components/auth/LockScreen.tsx"),
      "utf8"
    );
    expect(lockSrc).not.toContain("backdrop-blur-3xl");
  });

  it("emits window visibility events from desktop tray hide/show/minimize handlers", () => {
    const libRs = fs.readFileSync(
      path.join(ROOT_DIR, "src-tauri/src/lib.rs"),
      "utf8"
    );
    expect(libRs).toContain('handle.emit("teledrive://window-visibility", false)');
    expect(libRs).toContain('window.emit("teledrive://window-visibility", true)');
  });
});
