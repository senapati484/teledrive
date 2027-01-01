import { describe, expect, it } from "vitest";
import { findRepoRoot, readRepoFile } from "../../../lib/__tests__/repoRoot";

const root = findRepoRoot(import.meta.url);

describe("ConnectionRecoveryBanner contract", () => {
  it("provides Retry, Network & Proxy, secret-redacted Export Diagnostics, and guarded Sign in Again", () => {
    const src = readRepoFile(
      root,
      "src/components/auth/ConnectionRecoveryBanner.tsx"
    );
    expect(src).toContain("restoreSession()");
    expect(src).toContain('navigate("/settings?section=network")');
    expect(src).toContain('"export_diagnostics"');
    expect(src).toContain("hasActiveTransfersInFlight()");
    expect(src).toContain("secrets redacted");
    expect(src).toContain("useTranslation");
    expect(src).toContain("resetSessionOnLogout()");
    expect(src).toContain("resetForAccountSwitch()");

    const layout = readRepoFile(root, "src/components/layout/DriveLayout.tsx");
    expect(layout).toContain("<ConnectionRecoveryBanner />");
  });
});
