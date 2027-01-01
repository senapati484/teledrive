import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");
const read = (rel: string) => fs.readFileSync(path.join(root, rel), "utf8");

describe("Phase 3 remediation contracts", () => {
  it("resets stale nativeResults in SearchBar and routes FileBrowser search via nativeSearch", () => {
    const searchBar = read("src/components/layout/SearchBar.tsx");
    expect(searchBar).toMatch(/setNativeResults\(null\);[\s\S]*queryNativeSearchIndex/);
    expect(searchBar).toMatch(/if \(cancelled\) return;\s*setNativeResults\(res\);/);

    const fileBrowser = read("src/components/files/FileBrowser.tsx");
    expect(fileBrowser).toContain("queryNativeSearchIndex(dedupedActiveFiles, searchQuery");
    expect(fileBrowser).toContain("nativeSearchResults !== null");
  });

  it("computes overall backup progress across uploaded files plus active file fraction", () => {
    const overlay = read("src/components/backup/BackupProgressOverlay.tsx");
    expect(overlay).toContain("(uploaded + fileFraction) / total");
  });

  it("guards LockScreen forgot-reset against active transfers in flight", () => {
    const lockScreen = read("src/components/auth/LockScreen.tsx");
    expect(lockScreen).toContain("hasActiveTransfersInFlight()");
  });

  it("configures Android network security config permitting cleartext strictly on loopback", () => {
    const manifest = read("src-tauri/gen/android/app/src/main/AndroidManifest.xml");
    expect(manifest).toContain('android:networkSecurityConfig="@xml/network_security_config"');

    const nsc = read("src-tauri/gen/android/app/src/main/res/xml/network_security_config.xml");
    expect(nsc).toContain('<base-config cleartextTrafficPermitted="false" />');
    expect(nsc).toContain("<domain includeSubdomains=\"false\">127.0.0.1</domain>");
    expect(nsc).toContain("<domain includeSubdomains=\"false\">localhost</domain>");
  });

  it("generates upload thumbnails after staging AndroidLazyUploadSource and reports ZIP SAF copy progress", () => {
    const uploadMgr = read("src/lib/upload/uploadManager.ts");
    expect(uploadMgr).toMatch(/effectiveFilePath = stagePath;[\s\S]*runBoundedUploadThumbnail/);

    const zipDl = read("src/lib/telegram/zipDownloader.ts");
    expect(zipDl).toMatch(/copyLocalFileToContentUri\([\s\S]*copyPct/);
  });

  it("retries transient errors during native QR login polling", () => {
    const authPage = read("src/pages/AuthPage.tsx");
    expect(authPage).toContain("isTransientQrErr");
  });
});
