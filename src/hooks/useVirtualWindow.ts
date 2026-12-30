import { useEffect, useRef, useState } from "react";

export interface VirtualRange {
  start: number;
  end: number; // exclusive
  topSpacer: number;
  bottomSpacer: number;
}

const DEFAULT_VIEWPORT_HEIGHT = 900;

/**
 * Pure helper computing the visible `[start, end)` window for uniform-height rows.
 */
export function computeFixedRange(
  scrollTop: number,
  viewportHeight: number,
  totalCount: number,
  rowHeight: number,
  overscan = 6
): VirtualRange {
  if (totalCount <= 0 || rowHeight <= 0) {
    return { start: 0, end: 0, topSpacer: 0, bottomSpacer: 0 };
  }
  const effectiveHeight = viewportHeight > 0 ? viewportHeight : DEFAULT_VIEWPORT_HEIGHT;
  const safeScrollTop = Math.max(0, scrollTop);
  const firstVisible = Math.floor(safeScrollTop / rowHeight);
  const visibleCount = Math.ceil(effectiveHeight / rowHeight);

  const start = Math.max(0, firstVisible - overscan);
  const end = Math.min(totalCount, firstVisible + visibleCount + overscan);
  const topSpacer = start * rowHeight;
  const bottomSpacer = Math.max(0, (totalCount - end) * rowHeight);
  return { start, end, topSpacer, bottomSpacer };
}

/**
 * Pure O(log N) binary-search windowing for variable-height rows given cumulative
 * `offsets[i]` (top Y of row `i`) and `heights[i]`.
 */
export function computeOffsetRange(
  scrollTop: number,
  viewportHeight: number,
  offsets: readonly number[],
  heights: readonly number[],
  totalHeight: number,
  overscan = 4
): VirtualRange {
  const count = offsets.length;
  if (count === 0) {
    return { start: 0, end: 0, topSpacer: 0, bottomSpacer: 0 };
  }
  const effectiveHeight = viewportHeight > 0 ? viewportHeight : DEFAULT_VIEWPORT_HEIGHT;
  const safeTop = Math.max(0, scrollTop);
  const bottomY = safeTop + effectiveHeight;

  // Binary search first row whose bottom edge exceeds `safeTop`.
  let lo = 0;
  let hi = count - 1;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (offsets[mid] + heights[mid] < safeTop) {
      lo = mid + 1;
    } else {
      hi = mid;
    }
  }
  const firstVisible = lo;

  let lastVisible = firstVisible;
  while (lastVisible < count - 1 && offsets[lastVisible + 1] < bottomY) {
    lastVisible++;
  }

  const start = Math.max(0, firstVisible - overscan);
  const end = Math.min(count, lastVisible + 1 + overscan);
  const topSpacer = offsets[start] ?? 0;
  const renderedBottom =
    end > 0 ? (offsets[end - 1] ?? 0) + (heights[end - 1] ?? 0) : 0;
  const bottomSpacer = Math.max(0, totalHeight - renderedBottom);
  return { start, end, topSpacer, bottomSpacer };
}

/**
 * Mirrors CSS `repeat(auto-fill, minmax(minColumnWidth, 1fr))` column math.
 */
export function computeGridColumns(
  containerWidth: number,
  minColumnWidth: number,
  gap: number
): number {
  if (!Number.isFinite(containerWidth) || containerWidth <= 0) return 2;
  return Math.max(1, Math.floor((containerWidth + gap) / (minColumnWidth + gap)));
}

function findScrollAncestor(el: HTMLElement | null): HTMLElement | null {
  let node = el?.parentElement ?? null;
  while (node) {
    const style = window.getComputedStyle(node);
    if (/(auto|scroll)/.test(style.overflowY)) {
      return node;
    }
    node = node.parentElement;
  }
  return null;
}

export interface VirtualScrollState {
  scrollTop: number;
  viewportHeight: number;
  width: number;
}

/**
 * Tracks scrollTop (relative to `contentRef`), viewport height, and container
 * width via `rAF`-throttled passive scroll + `ResizeObserver`.
 * When `useAncestorScroller` is true, attaches to the nearest scrollable parent.
 */
export function useVirtualScrollState(
  ref: React.RefObject<HTMLElement | null>,
  options?: { useAncestorScroller?: boolean; active?: boolean }
): VirtualScrollState {
  const useAncestor = Boolean(options?.useAncestorScroller);
  const active = options?.active ?? true;
  const [state, setState] = useState<VirtualScrollState>({
    scrollTop: 0,
    viewportHeight:
      typeof window !== "undefined" ? window.innerHeight || DEFAULT_VIEWPORT_HEIGHT : DEFAULT_VIEWPORT_HEIGHT,
    width: 0,
  });
  const rafRef = useRef<number | null>(null);

  useEffect(() => {
    if (!active) return;
    const contentEl = ref.current;
    if (!contentEl || typeof window === "undefined") return;

    const ancestor = useAncestor ? findScrollAncestor(contentEl) : null;
    const scrollers = Array.from(
      new Set([contentEl, ancestor].filter((el): el is HTMLElement => Boolean(el)))
    );

    const measure = () => {
      rafRef.current = null;
      const width = contentEl.clientWidth;
      const selfScrolls = contentEl.scrollHeight > contentEl.clientHeight + 2;
      const activeScroller =
        useAncestor && !selfScrolls && ancestor ? ancestor : contentEl;
      const viewportHeight =
        activeScroller.clientHeight || window.innerHeight || DEFAULT_VIEWPORT_HEIGHT;
      let scrollTop = activeScroller.scrollTop;
      if (activeScroller !== contentEl) {
        const scrollerRect = activeScroller.getBoundingClientRect();
        const contentRect = contentEl.getBoundingClientRect();
        scrollTop = Math.max(0, scrollerRect.top - contentRect.top);
      }
      setState((prev) =>
        prev.scrollTop === scrollTop &&
        prev.viewportHeight === viewportHeight &&
        prev.width === width
          ? prev
          : { scrollTop, viewportHeight, width }
      );
    };

    const scheduleMeasure = () => {
      if (rafRef.current !== null) return;
      rafRef.current = window.requestAnimationFrame(measure);
    };

    measure();
    for (const s of scrollers) {
      s.addEventListener("scroll", scheduleMeasure, { passive: true });
    }
    window.addEventListener("resize", scheduleMeasure, { passive: true });

    let ro: ResizeObserver | null = null;
    if (typeof ResizeObserver !== "undefined") {
      ro = new ResizeObserver(scheduleMeasure);
      for (const s of scrollers) ro.observe(s);
    }

    return () => {
      for (const s of scrollers) {
        s.removeEventListener("scroll", scheduleMeasure);
      }
      window.removeEventListener("resize", scheduleMeasure);
      ro?.disconnect();
      if (rafRef.current !== null) {
        window.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [ref, useAncestor, active]);

  return state;
}
