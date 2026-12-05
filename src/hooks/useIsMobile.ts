import { useState, useEffect } from "react";
import { isMobilePlatform, isTouchDevice } from "@/lib/platform";

export type ViewportTier = "mobile" | "tablet" | "desktop";

export interface ViewportLayoutState {
  width: number;
  height: number;
  tier: ViewportTier;
  /** Compact mobile chrome (< 768px, aligned with Tailwind's `md` breakpoint). */
  isCompact: boolean;
  /** Very narrow phones (< 360px). */
  isNarrow: boolean;
  /** Tablet widths (768px - 1023px), including iPads and Android tablets. */
  isTablet: boolean;
  /** Standard desktop / laptop / iPad landscape widths (>= 1024px). */
  isDesktop: boolean;
  /** Ultrawide monitors (>= 1536px). */
  isUltrawide: boolean;
  /** Landscape phone or soft-keyboard-constrained viewport height (<= 520px). */
  isShortHeight: boolean;
  /** Touch input hardware/OS (iOS/iPadOS/Android or touch-capable displays). */
  isTouchInput: boolean;
  /** Native mobile OS runtime (Android or iOS/iPadOS). */
  isMobileOS: boolean;
}

export function resolveViewportLayout({
  width,
  height,
  mobilePlatform,
  touchDevice,
}: {
  width: number;
  height: number;
  mobilePlatform: boolean;
  touchDevice: boolean;
}): ViewportLayoutState {
  const safeWidth = Number.isFinite(width) && width > 0 ? width : 1024;
  const safeHeight = Number.isFinite(height) && height > 0 ? height : 768;

  const isCompact = safeWidth < 768;
  const isTablet = safeWidth >= 768 && safeWidth < 1024;
  const isDesktop = safeWidth >= 1024;
  const tier: ViewportTier = isCompact ? "mobile" : isTablet ? "tablet" : "desktop";

  return {
    width: safeWidth,
    height: safeHeight,
    tier,
    isCompact,
    isNarrow: safeWidth < 360,
    isTablet,
    isDesktop,
    isUltrawide: safeWidth >= 1536,
    isShortHeight: safeHeight <= 520,
    isTouchInput: mobilePlatform || touchDevice,
    isMobileOS: mobilePlatform,
  };
}

export function getViewportSnapshot(): ViewportLayoutState {
  if (typeof window === "undefined") {
    return resolveViewportLayout({
      width: 1024,
      height: 768,
      mobilePlatform: false,
      touchDevice: false,
    });
  }

  return resolveViewportLayout({
    width: window.innerWidth,
    height: window.innerHeight,
    mobilePlatform: isMobilePlatform(),
    touchDevice: isTouchDevice(),
  });
}

function sameViewportState(a: ViewportLayoutState, b: ViewportLayoutState): boolean {
  return (
    a.tier === b.tier &&
    a.isCompact === b.isCompact &&
    a.isNarrow === b.isNarrow &&
    a.isTablet === b.isTablet &&
    a.isDesktop === b.isDesktop &&
    a.isUltrawide === b.isUltrawide &&
    a.isShortHeight === b.isShortHeight &&
    a.isTouchInput === b.isTouchInput &&
    a.isMobileOS === b.isMobileOS
  );
}

/**
 * Full responsive viewport + hardware capability hook.
 * Keeps CSS breakpoints (`< 768px`) aligned with layout tier even on iPads/Android tablets.
 */
export function useViewportLayout(): ViewportLayoutState {
  const [viewport, setViewport] = useState<ViewportLayoutState>(getViewportSnapshot);

  useEffect(() => {
    const update = () => {
      const next = getViewportSnapshot();
      setViewport((prev) => (sameViewportState(prev, next) ? prev : next));
    };

    window.addEventListener("resize", update);
    window.addEventListener("orientationchange", update);
    return () => {
      window.removeEventListener("resize", update);
      window.removeEventListener("orientationchange", update);
    };
  }, []);

  return viewport;
}

/**
 * Returns true when running compact mobile layout (< 768px).
 * Note: Tablets (768px+) now use responsive tablet/desktop chrome instead of phone shell.
 */
export function useIsMobile(): boolean {
  return useViewportLayout().isCompact;
}

/**
 * Returns true when touch-friendly affordances should stay active
 * (compact screens, Android/iOS/iPadOS tablets, or touchscreens).
 */
export function useIsTouchInput(): boolean {
  const { isCompact, isTouchInput } = useViewportLayout();
  return isCompact || isTouchInput;
}
