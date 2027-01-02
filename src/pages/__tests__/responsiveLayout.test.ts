import { describe, expect, it, vi, beforeEach } from "vitest";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";

const platformState = vi.hoisted(() => ({
  mobileOS: true,
  width: 1024,
  height: 768,
}));

vi.mock("@/lib/platform", () => ({
  getPlatform: () => (platformState.mobileOS ? "ios" : "desktop"),
  isMobilePlatform: () => platformState.mobileOS,
  isTouchDevice: () => platformState.mobileOS,
  initPlatform: vi.fn(),
}));

vi.mock("@/lib/runtime/desktopStartup", () => ({
  isDesktopStartupSupported: () => false,
}));

vi.mock("@/lib/telegram/proxy", () => ({
  isProxySupported: () => true,
}));
vi.mock("@/lib/webdav/settings", () => ({
  isWebdavSupported: () => false,
}));
vi.mock("@/lib/cache/settings", () => ({
  isDiskCacheSupported: () => false,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, fallback?: string) => (typeof fallback === "string" ? fallback : key),
    i18n: { language: "en", resolvedLanguage: "en", changeLanguage: vi.fn() },
  }),
  Trans: ({ i18nKey }: { i18nKey: string }) => i18nKey,
  initReactI18next: { type: "3rdParty", init: vi.fn() },
}));

vi.mock("@/components/settings/TelegramAccountSection", () => ({
  default: () => React.createElement("div", { "data-testid": "settings-panel-account" }, "AccountPanel"),
}));
vi.mock("@/components/settings/GeneralSection", () => ({ default: () => null }));
vi.mock("@/components/settings/NetworkSection", () => ({ default: () => null }));
vi.mock("@/components/settings/WebdavSection", () => ({ default: () => null }));
vi.mock("@/components/settings/CacheSection", () => ({ default: () => null }));
vi.mock("@/components/settings/AppearanceSection", () => ({ default: () => null }));
vi.mock("@/components/settings/LanguageSection", () => ({ default: () => null }));
vi.mock("@/components/settings/StorageSection", () => ({ default: () => null }));
vi.mock("@/components/settings/BackupSection", () => ({ default: () => null }));
vi.mock("@/components/settings/SecuritySection", () => ({ default: () => null }));
vi.mock("@/components/settings/AboutSection", () => ({ default: () => null }));
vi.mock("@/components/settings/RecoveryDialog", () => ({ default: () => null }));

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

function stubViewport(width: number, height: number, mobileOS: boolean) {
  platformState.width = width;
  platformState.height = height;
  platformState.mobileOS = mobileOS;
  vi.stubGlobal("window", {
    innerWidth: width,
    innerHeight: height,
    navigator: {
      userAgent: mobileOS ? "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X)" : "Mozilla/5.0 (Macintosh)",
      maxTouchPoints: mobileOS ? 5 : 0,
    },
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  });
}

describe("Responsive UI & Display-Size Invariants", () => {
  beforeEach(() => {
    vi.resetModules();
  });

  it("renders SettingsPage split-pane simultaneously on iPad 768x1024 & 1024x768, and drill-down only on 390x844 phones", async () => {
    for (const width of [768, 1024]) {
      vi.resetModules();
      stubViewport(width, width === 768 ? 1024 : 768, true);
      const { default: SettingsPage } = await import("@/pages/SettingsPage");
      const html = renderToStaticMarkup(
        React.createElement(
          MemoryRouter,
          null,
          React.createElement(SettingsPage)
        )
      );

      expect(html).toContain("<aside");
      expect(html).toContain("settings-panel-account");
      expect(html).not.toContain("md:pt-0");
    }

    vi.resetModules();
    stubViewport(390, 844, true);
    const { default: PhoneSettingsPage } = await import("@/pages/SettingsPage");
    const phoneHtml = renderToStaticMarkup(
      React.createElement(
        MemoryRouter,
        null,
        React.createElement(PhoneSettingsPage)
      )
    );

    expect(phoneHtml).toContain("<aside");
    expect(phoneHtml).not.toContain("settings-panel-account");
    vi.unstubAllGlobals();
  });

  it("prevents FAB/Upload/Backup overlay collisions, mobile duplicate toolbar buttons, and cross-section layout drift", () => {
    const fileBrowserSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/files/FileBrowser.tsx"), "utf8");
    const homePageSrc = fs.readFileSync(path.join(ROOT_DIR, "src/pages/HomePage.tsx"), "utf8");
    const galleryPageSrc = fs.readFileSync(path.join(ROOT_DIR, "src/pages/GalleryPage.tsx"), "utf8");
    const uploadPanelSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/upload/UploadProgressPanel.tsx"), "utf8");
    const sonnerSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/ui/sonner.tsx"), "utf8");

    expect(fileBrowserSrc).toContain("hidden md:flex items-center gap-1.5");
    expect(fileBrowserSrc).toContain("px-4 pt-4 pb-6 sm:px-6 sm:py-6");
    expect(homePageSrc).toContain("px-4 pt-4 pb-6 sm:px-6 sm:py-6");
    expect(galleryPageSrc).toContain("px-4 pt-4 pb-6 sm:px-6 sm:py-6");
    expect(homePageSrc).not.toContain("max-w-6xl mx-auto");
    expect(galleryPageSrc).not.toContain("max-w-6xl mx-auto");
    expect(fileBrowserSrc).not.toContain("bg-black/45");
    expect(homePageSrc).not.toContain("bg-black/45");
    expect(fileBrowserSrc).toContain("FilePreviewWell");
    expect(homePageSrc).toContain("FilePreviewWell");
    expect(homePageSrc).toContain("lg:grid-cols-[repeat(auto-fill,minmax(210px,1fr))]");
    expect(homePageSrc).not.toContain("lg:grid-cols-3");
    expect(galleryPageSrc).toContain("VideoCornerBadge");
    expect(galleryPageSrc).toContain("sm:grid-cols-[repeat(auto-fill,minmax(160px,1fr))]");
    expect(fileBrowserSrc).not.toContain("2xl:px-10");
    expect(fileBrowserSrc).not.toContain("-m-0.5");
    expect(fileBrowserSrc).toContain("overflow-y-auto overflow-x-hidden min-h-0");
    expect(fileBrowserSrc).toContain("md:flex-wrap");
    expect(fileBrowserSrc).toContain("md:overflow-x-visible");
    expect(fileBrowserSrc).toContain("no-scrollbar");
    expect(fileBrowserSrc).toContain("grid-cols-1 min-[360px]:grid-cols-2");
    expect(uploadPanelSrc).not.toContain("sm:right-6");
    expect(uploadPanelSrc).not.toContain("right-20");
    expect(fileBrowserSrc).not.toContain("right-[84px]");
    expect(sonnerSrc).toContain("top-center");

    const css = fs.readFileSync(path.join(ROOT_DIR, "src/index.css"), "utf8");
    const mobileNavSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/layout/MobileBottomNav.tsx"), "utf8");
    const driveLayoutSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/layout/DriveLayout.tsx"), "utf8");
    expect(css).toContain("--mobile-dock-clearance");
    expect(mobileNavSrc).toContain("rounded-full");
    expect(mobileNavSrc).toContain("MOBILE_DOCK_SURFACE_CLASS");
    expect(driveLayoutSrc).toContain("<MobileBottomNav action={<NewActionButton isFab />} />");
  });

  it("uses fluid Toast sizing on 320px screens, accessible dark border contrast, and non-blocking viewport zoom", () => {
    const css = fs.readFileSync(path.join(ROOT_DIR, "src/index.css"), "utf8");
    const html = fs.readFileSync(path.join(ROOT_DIR, "index.html"), "utf8");

    expect(html).not.toContain("user-scalable=no");
    expect(html).not.toContain("maximum-scale=1.0");
    expect(css).not.toMatch(/min-width:\s*320px\s*!important/);
    expect(css).toContain("@utility no-scrollbar");
    expect(css).toContain("scrollbar-width: none");
    expect(css).not.toContain("'Geist Mono'");
    expect(css).not.toMatch(/--border:\s*rgba\(255,\s*255,\s*255,\s*0\.04\)/);
  });

  it("makes AuthPage vertically scrollable with a flow header instead of absolute overlap, and gives PinKeypad short-height adaptation", () => {
    const authSrc = fs.readFileSync(path.join(ROOT_DIR, "src/pages/AuthPage.tsx"), "utf8");
    const keypadSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/auth/PinKeypad.tsx"), "utf8");

    expect(authSrc).toContain("overflow-y-auto");
    expect(authSrc).not.toMatch(/className="fixed inset-0 h-\[100dvh\] w-full overflow-hidden/);
    expect(keypadSrc).toMatch(/max-height|max-h/);
  });

  it("adapts FilePreviewModal info drawer on mobile and uses unified --safe-area-bottom across overlays", () => {
    const previewSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/preview/FilePreviewModal.tsx"), "utf8");
    const backupSrc = fs.readFileSync(path.join(ROOT_DIR, "src/components/backup/BackupProgressOverlay.tsx"), "utf8");

    expect(previewSrc).not.toMatch(/className="w-64 border-l flex flex-col shrink-0/);
    expect(previewSrc).toContain("--safe-area-bottom");
    expect(backupSrc).toContain("--safe-area-bottom");
  });
});
