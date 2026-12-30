import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";

export type GalleryColumns = 1 | 2 | 3 | 4;

export const DEFAULT_GALLERY_COLUMNS: GalleryColumns = 3;
export const GALLERY_COLUMNS_OPTIONS: readonly GalleryColumns[] = [1, 2, 3, 4];

const STORAGE_KEY = "teledrive-gallery-columns";
const PINCH_IN_THRESHOLD = 1.24; // Fingers spread apart → fewer, larger columns
const PINCH_OUT_THRESHOLD = 0.78; // Fingers pinched together → more, smaller columns
const WHEEL_THRESHOLD = 65; // Trackpad pinch (ctrl+wheel) accumulated deltaY

export function clampGalleryColumns(value: number): GalleryColumns {
  if (value <= 1) return 1;
  if (value === 2) return 2;
  if (value === 3) return 3;
  return 4;
}

/**
 * Pure helper computing the next column tier from a pinch ratio.
 * Returns `null` when inside the hysteresis deadzone.
 */
export function resolvePinchColumnStep(
  current: GalleryColumns,
  scaleRatio: number
): GalleryColumns | null {
  if (!Number.isFinite(scaleRatio) || scaleRatio <= 0) return null;
  if (scaleRatio >= PINCH_IN_THRESHOLD && current > 1) {
    return clampGalleryColumns(current - 1);
  }
  if (scaleRatio <= PINCH_OUT_THRESHOLD && current < 4) {
    return clampGalleryColumns(current + 1);
  }
  return null;
}

function readPersistedColumns(): GalleryColumns {
  try {
    const raw = window.localStorage.getItem(STORAGE_KEY);
    if (!raw) return DEFAULT_GALLERY_COLUMNS;
    const n = Number(raw);
    if (n === 1 || n === 2 || n === 3 || n === 4) return n;
  } catch {
    // Ignore storage errors (private mode / SSR)
  }
  return DEFAULT_GALLERY_COLUMNS;
}

function persistColumns(cols: GalleryColumns) {
  try {
    window.localStorage.setItem(STORAGE_KEY, String(cols));
  } catch {
    // Ignore storage errors
  }
}

function findScrollContainer(el: HTMLElement | null): HTMLElement | null {
  let node = el?.parentElement ?? null;
  while (node) {
    const style = window.getComputedStyle(node);
    if (/(auto|scroll)/.test(style.overflowY) && node.scrollHeight > node.clientHeight) {
      return node;
    }
    node = node.parentElement;
  }
  return document.scrollingElement as HTMLElement | null;
}

function getTouchDistance(t1: Touch, t2: Touch): number {
  return Math.hypot(t2.clientX - t1.clientX, t2.clientY - t1.clientY);
}

/**
 * Enables native-feeling pinch-to-zoom (touch) and trackpad pinch (ctrl/cmd + wheel)
 * column density switching (`1 ↔ 2 ↔ 3 ↔ 4`) on the Gallery grid, with focal
 * scroll anchoring, subtle live rubber-band scale feedback, and localStorage persistence.
 */
export function usePinchGridZoom(
  containerRef: React.RefObject<HTMLElement | null>,
  isActive = true
) {
  const [columns, setColumnsState] = useState<GalleryColumns>(() =>
    typeof window !== "undefined" ? readPersistedColumns() : DEFAULT_GALLERY_COLUMNS
  );
  const [indicatorVisible, setIndicatorVisible] = useState(false);
  const [isSettling, setIsSettling] = useState(false);

  const columnsRef = useRef<GalleryColumns>(columns);
  columnsRef.current = columns;

  const anchorRef = useRef<{ id: string; top: number; scroller: HTMLElement | null } | null>(null);
  const indicatorTimerRef = useRef<number | null>(null);
  const settleTimerRef = useRef<number | null>(null);
  const wheelAccumRef = useRef(0);
  const wheelResetTimerRef = useRef<number | null>(null);
  const wheelCooldownRef = useRef(0);

  const captureAnchor = useCallback(
    (clientY?: number) => {
      const container = containerRef.current;
      if (!container) return;
      const scroller = findScrollContainer(container);
      const scrollerRect = scroller?.getBoundingClientRect();
      const targetY =
        typeof clientY === "number"
          ? clientY
          : scrollerRect
            ? scrollerRect.top + scrollerRect.height * 0.35
            : window.innerHeight * 0.35;

      const items = container.querySelectorAll<HTMLElement>("[data-gallery-item]");
      let best: { id: string; top: number; dist: number } | null = null;
      for (let i = 0; i < items.length; i++) {
        const el = items[i];
        const rect = el.getBoundingClientRect();
        if (rect.bottom < 0) continue;
        if (rect.top > window.innerHeight && best) break;
        const id = el.dataset.galleryItem;
        if (!id) continue;
        const center = rect.top + rect.height / 2;
        const dist = Math.abs(center - targetY);
        if (!best || dist < best.dist) {
          best = { id, top: rect.top, dist };
        }
      }
      anchorRef.current = best ? { id: best.id, top: best.top, scroller } : null;
    },
    [containerRef]
  );

  // Restore scroll anchor immediately after React commits the new column count
  useLayoutEffect(() => {
    const anchor = anchorRef.current;
    if (!anchor) return;
    anchorRef.current = null;
    const container = containerRef.current;
    if (!container || !anchor.scroller) return;
    const selector = `[data-gallery-item="${CSS.escape(anchor.id)}"]`;
    const el = container.querySelector<HTMLElement>(selector);
    if (!el) return;
    const nextTop = el.getBoundingClientRect().top;
    const delta = nextTop - anchor.top;
    if (Math.abs(delta) > 1) {
      anchor.scroller.scrollTop += delta;
    }
  }, [columns, containerRef]);

  const flashIndicator = useCallback(() => {
    setIndicatorVisible(true);
    if (indicatorTimerRef.current !== null) {
      window.clearTimeout(indicatorTimerRef.current);
    }
    indicatorTimerRef.current = window.setTimeout(() => {
      indicatorTimerRef.current = null;
      setIndicatorVisible(false);
    }, 950);
  }, []);

  const setColumns = useCallback(
    (next: GalleryColumns, options?: { anchorY?: number; showIndicator?: boolean; haptic?: boolean }) => {
      const clamped = clampGalleryColumns(next);
      if (clamped === columnsRef.current) {
        if (options?.showIndicator) flashIndicator();
        return;
      }
      captureAnchor(options?.anchorY);
      columnsRef.current = clamped;
      persistColumns(clamped);
      setColumnsState(clamped);
      setIsSettling(true);
      if (settleTimerRef.current !== null) window.clearTimeout(settleTimerRef.current);
      settleTimerRef.current = window.setTimeout(() => {
        settleTimerRef.current = null;
        setIsSettling(false);
      }, 240);
      if (options?.haptic && typeof navigator !== "undefined" && typeof navigator.vibrate === "function") {
        try {
          navigator.vibrate(8);
        } catch {
          // Ignore unsupported vibrate
        }
      }
      if (options?.showIndicator !== false) {
        flashIndicator();
      }
    },
    [captureAnchor, flashIndicator]
  );

  useEffect(() => {
    if (!isActive) return;
    const el = containerRef.current;
    if (!el) return;

    let pinchActive = false;
    let initialDist = 0;

    const resetTransform = () => {
      el.style.transform = "";
      el.style.willChange = "";
    };

    const onTouchStart = (e: TouchEvent) => {
      if (e.touches.length === 2) {
        pinchActive = true;
        initialDist = getTouchDistance(e.touches[0], e.touches[1]);
        el.style.willChange = "transform";
      }
    };

    const onTouchMove = (e: TouchEvent) => {
      if (!pinchActive || e.touches.length !== 2 || initialDist <= 0) return;
      // Prevent whole-viewport browser pinch zoom while actively pinching the gallery grid
      if (e.cancelable) e.preventDefault();

      const dist = getTouchDistance(e.touches[0], e.touches[1]);
      const ratio = dist / initialDist;
      const midpointY = (e.touches[0].clientY + e.touches[1].clientY) / 2;

      const step = resolvePinchColumnStep(columnsRef.current, ratio);
      if (step !== null) {
        setColumns(step, { anchorY: midpointY, showIndicator: true, haptic: true });
        initialDist = dist;
        el.style.transform = "";
        return;
      }

      // Soft rubber-band scale mutated directly on DOM to avoid 60fps grid re-renders
      const clampedScale = Math.max(0.9, Math.min(1.12, 1 + (ratio - 1) * 0.35));
      el.style.transform = `scale(${clampedScale})`;
    };

    const endPinch = () => {
      if (!pinchActive) return;
      pinchActive = false;
      initialDist = 0;
      resetTransform();
    };

    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      if (e.cancelable) e.preventDefault();

      const now = Date.now();
      if (now < wheelCooldownRef.current) return;

      wheelAccumRef.current += e.deltaY;
      if (wheelResetTimerRef.current !== null) {
        window.clearTimeout(wheelResetTimerRef.current);
      }
      wheelResetTimerRef.current = window.setTimeout(() => {
        wheelAccumRef.current = 0;
      }, 180);

      if (Math.abs(wheelAccumRef.current) >= WHEEL_THRESHOLD) {
        // Negative deltaY = trackpad spread (zoom in -> fewer columns)
        const dir = wheelAccumRef.current < 0 ? -1 : 1;
        wheelAccumRef.current = 0;
        wheelCooldownRef.current = now + 260;
        const next = clampGalleryColumns(columnsRef.current + dir);
        setColumns(next, { anchorY: e.clientY, showIndicator: true });
      }
    };

    el.addEventListener("touchstart", onTouchStart, { passive: true });
    el.addEventListener("touchmove", onTouchMove, { passive: false });
    el.addEventListener("touchend", endPinch, { passive: true });
    el.addEventListener("touchcancel", endPinch, { passive: true });
    el.addEventListener("wheel", onWheel, { passive: false });

    return () => {
      el.removeEventListener("touchstart", onTouchStart);
      el.removeEventListener("touchmove", onTouchMove);
      el.removeEventListener("touchend", endPinch);
      el.removeEventListener("touchcancel", endPinch);
      el.removeEventListener("wheel", onWheel);
      resetTransform();
      if (indicatorTimerRef.current !== null) window.clearTimeout(indicatorTimerRef.current);
      if (settleTimerRef.current !== null) window.clearTimeout(settleTimerRef.current);
      if (wheelResetTimerRef.current !== null) window.clearTimeout(wheelResetTimerRef.current);
    };
  }, [containerRef, setColumns, isActive]);

  return {
    columns,
    setColumns,
    indicatorVisible,
    isSettling,
  };
}
