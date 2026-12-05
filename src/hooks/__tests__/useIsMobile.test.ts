import { describe, expect, it, vi } from "vitest";
import * as useIsMobileModule from "../useIsMobile";

describe("Viewport Layout & Input Decoupling", () => {
  it("exports resolveViewportLayout separating layout width tier from touch capability", () => {
    const resolveViewportLayout = (useIsMobileModule as Record<string, unknown>).resolveViewportLayout as
      | ((opts: {
          width: number;
          height: number;
          mobilePlatform: boolean;
          touchDevice: boolean;
        }) => {
          tier: "mobile" | "tablet" | "desktop";
          isCompact: boolean;
          isNarrow: boolean;
          isTablet: boolean;
          isDesktop: boolean;
          isUltrawide: boolean;
          isShortHeight: boolean;
          isTouchInput: boolean;
          isMobileOS: boolean;
        })
      | undefined;

    expect(typeof resolveViewportLayout).toBe("function");

    const narrowPhone = resolveViewportLayout!({
      width: 320,
      height: 568,
      mobilePlatform: true,
      touchDevice: true,
    });
    expect(narrowPhone).toMatchObject({
      tier: "mobile",
      isCompact: true,
      isNarrow: true,
      isTablet: false,
      isDesktop: false,
      isUltrawide: false,
      isShortHeight: false,
      isTouchInput: true,
      isMobileOS: true,
    });

    const landscapePhone = resolveViewportLayout!({
      width: 667,
      height: 375,
      mobilePlatform: true,
      touchDevice: true,
    });
    expect(landscapePhone).toMatchObject({
      tier: "mobile",
      isCompact: true,
      isShortHeight: true,
      isTouchInput: true,
    });

    // iPad / Android tablet at >= 768px MUST NOT be trapped in compact phone shell
    const ipadPortrait = resolveViewportLayout!({
      width: 768,
      height: 1024,
      mobilePlatform: true,
      touchDevice: true,
    });
    expect(ipadPortrait).toMatchObject({
      tier: "tablet",
      isCompact: false,
      isNarrow: false,
      isTablet: true,
      isDesktop: false,
      isTouchInput: true,
      isMobileOS: true,
    });

    const ipadLandscape = resolveViewportLayout!({
      width: 1024,
      height: 768,
      mobilePlatform: true,
      touchDevice: true,
    });
    expect(ipadLandscape).toMatchObject({
      tier: "desktop",
      isCompact: false,
      isTablet: false,
      isDesktop: true,
      isTouchInput: true,
      isMobileOS: true,
    });

    const ultrawide = resolveViewportLayout!({
      width: 1920,
      height: 1080,
      mobilePlatform: false,
      touchDevice: false,
    });
    expect(ultrawide).toMatchObject({
      tier: "desktop",
      isCompact: false,
      isDesktop: true,
      isUltrawide: true,
      isShortHeight: false,
      isTouchInput: false,
      isMobileOS: false,
    });
  });

  it("reads window dimensions dynamically instead of forcing mobile layout on mobile OS tablets", async () => {
    vi.resetModules();
    vi.stubGlobal("window", {
      innerWidth: 1024,
      innerHeight: 768,
      navigator: { userAgent: "Mozilla/5.0 (iPad; CPU OS 17_0 like Mac OS X)", maxTouchPoints: 5 },
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    });

    const mod = await import("../useIsMobile");
    const getSnapshot = (mod as Record<string, unknown>).getViewportSnapshot as
      | (() => { isCompact: boolean; isTouchInput: boolean; tier: string })
      | undefined;

    expect(typeof getSnapshot).toBe("function");
    expect(getSnapshot!()).toMatchObject({
      tier: "desktop",
      isCompact: false,
      isTouchInput: true,
    });

    vi.unstubAllGlobals();
  });
});
