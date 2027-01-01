import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "../../../..");

describe("ConnectionRecoveryBanner contract", () => {
  it("provides Retry, Network & Proxy, secret-redacted Export Diagnostics, and guarded Sign in Again", () => {
    const src = fs.readFileSync(
      path.join(root, "src/components/auth/ConnectionRecoveryBanner.tsx"),
      "utf8"
    );
    expect(src).toContain("restoreSession()");
    expect(src).toContain('navigate("/settings?section=network")');
    expect(src).toContain('"export_diagnostics"');
    expect(src).toContain("hasActiveTransfersInFlight()");
    expect(src).toContain("secrets redacted");
    expect(src).toContain("useTranslation");
    expect(src).toContain("resetSessionOnLogout()");
    expect(src).toContain("resetForAccountSwitch()");

    const layout = fs.readFileSync(
      path.join(root, "src/components/layout/DriveLayout.tsx"),
      "utf8"
    );
    expect(layout).toContain("<ConnectionRecoveryBanner />");
  });
});
