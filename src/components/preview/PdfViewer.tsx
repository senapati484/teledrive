/**
 * PdfViewer.tsx
 * Production-quality, crash-safe PDF viewer for TeleDrive (Tauri).
 *
 * Features:
 *  • Continuous multi-page scroll layout (like Adobe / Chrome PDF viewer)
 *  • High-DPI canvas rendering (devicePixelRatio aware)
 *  • Zoom in / out / fit-width / fit-page / custom % input
 *  • Scroll-wheel zoom (Ctrl+Wheel)
 *  • Keyboard navigation: ArrowUp/Down, PageUp/Down, Home/End, Ctrl+= / Ctrl+-
 *  • Clickable page number input (jump to any page)
 *  • Rotation (90° CW)
 *  • Print via hidden iframe blob
 *  • "Open in System Viewer" button
 *  • Full error recovery: PDF.js missing, corrupted file, rendering failures
 *  • Memory-safe: destroys old PDFDocumentProxy on unmount / data change
 */

import {
  useEffect,
  useRef,
  useState,
  useCallback,
  useMemo,
  memo,
} from "react";
import { logger } from "@/lib/logger";
import { loadPdfJs } from "@/lib/files/pdfjsLoader";
import { useTranslation } from "react-i18next";
import {
  ArrowClockwise as RotateCw,
  ArrowSquareOut as ExternalLink,
  ArrowsOut as Maximize2,
  CaretLeft as ChevronLeft,
  CaretRight as ChevronRight,
  CircleNotch as Loader2,
  FileText,
  Minus,
  Plus,
  Printer,
  WarningCircle as AlertCircle,
} from "@phosphor-icons/react";

// ─── Types ────────────────────────────────────────────────────────────────────

interface Props {
  data?: Uint8Array | null;
  url?: string | null;
  fileName: string;
  onOpenSystemApp?: () => void;
}

interface PageEntry {
  pageNum: number;
  width: number;   // CSS pixels at scale=1, rotation=0
  height: number;  // CSS pixels at scale=1, rotation=0
}

// ─── Utility: clamp ───────────────────────────────────────────────────────────

function clamp(v: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, v));
}

const DEFAULT_PAGE_WIDTH = 595;  // A4 pt fallback
const DEFAULT_PAGE_HEIGHT = 842;

export function buildSeededPageEntries(
  numPages: number,
  seedWidth = DEFAULT_PAGE_WIDTH,
  seedHeight = DEFAULT_PAGE_HEIGHT
): PageEntry[] {
  const safeCount = Math.max(0, Math.floor(numPages));
  const w = Number.isFinite(seedWidth) && seedWidth > 0 ? seedWidth : DEFAULT_PAGE_WIDTH;
  const h = Number.isFinite(seedHeight) && seedHeight > 0 ? seedHeight : DEFAULT_PAGE_HEIGHT;
  return Array.from({ length: safeCount }, (_, i) => ({
    pageNum: i + 1,
    width: w,
    height: h,
  }));
}

export function patchMeasuredPageEntry(
  entries: PageEntry[],
  pageNum: number,
  width: number,
  height: number
): PageEntry[] {
  const idx = pageNum - 1;
  if (idx < 0 || idx >= entries.length) return entries;
  if (!Number.isFinite(width) || !Number.isFinite(height) || width <= 0 || height <= 0) {
    return entries;
  }
  const cur = entries[idx];
  if (Math.abs(cur.width - width) <= 1 && Math.abs(cur.height - height) <= 1) {
    return entries;
  }
  const next = entries.slice();
  next[idx] = { pageNum, width, height };
  return next;
}

// ─── SinglePageCanvas — renders one PDF page in an IntersectionObserver ──────

interface PageCanvasProps {
  pdfDoc: any;
  pageNum: number;
  scale: number;
  rotation: number;
  onPageMeasured?: (pageNum: number, width: number, height: number) => void;
}

const PageCanvas = memo(function PageCanvas({
  pdfDoc,
  pageNum,
  scale,
  rotation,
  onPageMeasured,
}: PageCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const wrapperRef = useRef<HTMLDivElement>(null);
  const renderTaskRef = useRef<any>(null);
  const isVisibleRef = useRef(false);
  const pendingRender = useRef(false);

  const MAX_CANVAS_PIXELS = 16 * 1024 * 1024; // ~64 MB RGBA cap per page

  // Trigger render
  const doRender = useCallback(async () => {
    if (!canvasRef.current || !pdfDoc) return;
    // Cancel any in-progress render
    if (renderTaskRef.current) {
      try { renderTaskRef.current.cancel(); } catch { /* ignore */ }
      renderTaskRef.current = null;
    }

    let page: any = null;
    try {
      page = await pdfDoc.getPage(pageNum);
      if (!isVisibleRef.current) return;
      if (onPageMeasured) {
        const baseVp = page.getViewport({ scale: 1, rotation: 0 });
        onPageMeasured(pageNum, baseVp.width, baseVp.height);
      }
      const baseDpr = Math.min(window.devicePixelRatio || 1, 2);
      const viewport = page.getViewport({ scale, rotation });

      const canvas = canvasRef.current;
      if (!canvas) return;
      const ctx = canvas.getContext("2d", { alpha: false });
      if (!ctx) return;

      const rawPixels = viewport.width * baseDpr * viewport.height * baseDpr;
      const dpr =
        rawPixels > MAX_CANVAS_PIXELS
          ? baseDpr * Math.sqrt(MAX_CANVAS_PIXELS / rawPixels)
          : baseDpr;

      canvas.width = Math.max(1, Math.floor(viewport.width * dpr));
      canvas.height = Math.max(1, Math.floor(viewport.height * dpr));
      canvas.style.width = `${Math.floor(viewport.width)}px`;
      canvas.style.height = `${Math.floor(viewport.height)}px`;

      ctx.save();
      ctx.scale(dpr, dpr);

      const task = page.render({ canvasContext: ctx, viewport });
      renderTaskRef.current = task;
      await task.promise;
      renderTaskRef.current = null;
      ctx.restore();
    } catch (err: any) {
      if (err?.name !== "RenderingCancelledException") {
        logger.warn(`[PdfViewer] Page ${pageNum} render error:`, err?.message ?? err);
      }
    } finally {
      try {
        page?.cleanup?.();
      } catch {
        /* ignore */
      }
    }
  }, [pdfDoc, pageNum, scale, rotation, onPageMeasured]);

  // Use IntersectionObserver so we only render visible pages
  useEffect(() => {
    const wrapper = wrapperRef.current;
    if (!wrapper) return;

    const observer = new IntersectionObserver(
      (entries) => {
        const entry = entries[0];
        if (entry.isIntersecting) {
          isVisibleRef.current = true;
          doRender();
        } else {
          isVisibleRef.current = false;
          pendingRender.current = false;
          // Cancel render and release backing store of off-screen pages to save GPU/RAM
          if (renderTaskRef.current) {
            try { renderTaskRef.current.cancel(); } catch { /* ignore */ }
            renderTaskRef.current = null;
          }
          const canvas = canvasRef.current;
          if (canvas) {
            canvas.width = 0;
            canvas.height = 0;
          }
        }
      },
      { threshold: 0.01, rootMargin: "300px" }
    );
    observer.observe(wrapper);
    return () => observer.disconnect();
  }, [doRender]);

  // Re-render when scale/rotation changes (if visible)
  useEffect(() => {
    if (isVisibleRef.current) {
      doRender();
    } else {
      pendingRender.current = true;
    }
  }, [doRender]);

  // Cleanup on unmount
  useEffect(() => {
    return () => {
      isVisibleRef.current = false;
      if (renderTaskRef.current) {
        try { renderTaskRef.current.cancel(); } catch { /* ignore */ }
        renderTaskRef.current = null;
      }
      const canvas = canvasRef.current;
      if (canvas) {
        canvas.width = 0;
        canvas.height = 0;
      }
    };
  }, []);

  return (
    <div
      ref={wrapperRef}
      className="flex-shrink-0 flex items-center justify-center"
    >
      <canvas
        ref={canvasRef}
        className="shadow-[0_2px_12px_rgba(0,0,0,0.35)] rounded-[2px] bg-white block"
      />
    </div>
  );
});

// ─── Main PdfViewer Component ─────────────────────────────────────────────────

export function PdfViewer({ data, url, fileName, onOpenSystemApp }: Props) {
  const { t } = useTranslation("preview");
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);

  // ── PDF state ────────────────────────────────────────────────────────────
  const [pdfDoc, setPdfDoc] = useState<any>(null);
  const [totalPages, setTotalPages] = useState(0);
  const [pages, setPages] = useState<PageEntry[]>([]);
  const [loading, setLoading] = useState(true);
  // Holds a translation key (resolved at render time) rather than the message itself
  const [error, setError] = useState<string | null>(null);
  const pdfDocRef = useRef<any>(null); // for cleanup

  // ── View state ────────────────────────────────────────────────────────────
  const [scale, setScale] = useState(1.25);
  const [rotation, setRotation] = useState(0);
  const [currentPage, setCurrentPage] = useState(1);
  const [pageInputValue, setPageInputValue] = useState("1");
  const [isEditingPage, setIsEditingPage] = useState(false);

  // Track visible page via scroll
  const pageRefs = useRef<(HTMLDivElement | null)[]>([]);

  // ── Load PDF ─────────────────────────────────────────────────────────────
  useEffect(() => {
    let cancelled = false;
    let activeLoadTask: any = null;

    // Destroy old doc
    if (pdfDocRef.current) {
      try { pdfDocRef.current.destroy(); } catch { /* ignore */ }
      pdfDocRef.current = null;
    }
    setPdfDoc(null);
    setTotalPages(0);
    setPages([]);
    setCurrentPage(1);
    setPageInputValue("1");
    setError(null);
    pageRefs.current = [];

    if ((!data || data.length === 0) && !url) {
      setError("pdf.errors.noData");
      setLoading(false);
      return;
    }

    const load = async () => {
      setLoading(true);
      try {
        const pdfjs = await loadPdfJs();
        if (cancelled) return;
        if (!pdfjs) {
          throw new Error(
            "PDF engine is not available. Please reload the application."
          );
        }

        let loadTask: any;
        if (url && (!data || data.length === 0)) {
          loadTask = pdfjs.getDocument({
            url,
            rangeChunkSize: 65536,
            disableRange: false,
            disableStream: false,
            disableAutoFetch: true,
            isEvalSupported: false,
          });
        } else {
          // Copy buffer so PDF.js worker transfer cannot detach caller's Uint8Array
          const src = data!;
          const buf = src.buffer.slice(
            src.byteOffset,
            src.byteOffset + src.byteLength
          );

          loadTask = pdfjs.getDocument({
            data: new Uint8Array(buf),
            disableRange: true,
            disableStream: true,
            disableAutoFetch: true,
            isEvalSupported: false,
          });
        }
        activeLoadTask = loadTask;

        const doc = await loadTask.promise;
        activeLoadTask = null;
        if (cancelled) {
          doc.destroy();
          return;
        }

        pdfDocRef.current = doc;

        // Seed all pages from page 1's dimensions so page 1 renders immediately
        // without issuing numPages upfront range requests on large streamed PDFs.
        const numPages = doc.numPages;
        let seedWidth = DEFAULT_PAGE_WIDTH;
        let seedHeight = DEFAULT_PAGE_HEIGHT;
        if (numPages >= 1) {
          let firstPage: any = null;
          try {
            firstPage = await doc.getPage(1);
            const vp = firstPage.getViewport({ scale: 1, rotation: 0 });
            seedWidth = vp.width;
            seedHeight = vp.height;
          } catch (pageErr) {
            logger.warn("[PdfViewer] Could not get dimensions for page 1:", pageErr);
          } finally {
            try { firstPage?.cleanup?.(); } catch { /* ignore */ }
          }
        }

        if (cancelled) {
          doc.destroy();
          return;
        }

        const pageEntries = buildSeededPageEntries(numPages, seedWidth, seedHeight);
        pageRefs.current = Array.from({ length: numPages }, () => null);
        setPdfDoc(doc);
        setTotalPages(numPages);
        setPages(pageEntries);
        setCurrentPage(1);
        setPageInputValue("1");
      } catch (err: any) {
        if (cancelled) return;
        logger.error("[PdfViewer] Failed to load PDF:", err);
        const msg =
          err?.message?.includes("Invalid PDF")
            ? "pdf.errors.invalid"
            : err?.message?.includes("Password")
            ? "pdf.errors.passwordProtected"
            : err?.message?.includes("engine")
            ? "pdf.errors.engineUnavailable"
            : "pdf.errors.loadFailed";
        setError(msg);
      } finally {
        if (!cancelled) setLoading(false);
      }
    };

    load();

    return () => {
      cancelled = true;
      if (activeLoadTask) {
        try { activeLoadTask.destroy?.(); } catch { /* ignore */ }
        activeLoadTask = null;
      }
    };
  }, [data, url]);

  const handlePageMeasured = useCallback(
    (pageNum: number, width: number, height: number) => {
      setPages((prev) => patchMeasuredPageEntry(prev, pageNum, width, height));
    },
    []
  );

  // Destroy PDF on unmount
  useEffect(() => {
    return () => {
      if (pdfDocRef.current) {
        try { pdfDocRef.current.destroy(); } catch { /* ignore */ }
        pdfDocRef.current = null;
      }
    };
  }, []);


  // ── Scroll-based current page tracking ───────────────────────────────────
  useEffect(() => {
    const container = scrollContainerRef.current;
    if (!container || pages.length === 0) return;

    let rafId: number | null = null;
    const onScroll = () => {
      if (rafId !== null) return;
      rafId = window.requestAnimationFrame(() => {
        rafId = null;
        const containerTop = container.scrollTop;
        const containerCenter = containerTop + container.clientHeight / 2;

        let bestPage = 1;
        let bestDist = Infinity;

        for (let i = 0; i < pageRefs.current.length; i++) {
          const el = pageRefs.current[i];
          if (!el) continue;
          const elCenter = el.offsetTop + el.offsetHeight / 2;
          const dist = Math.abs(elCenter - containerCenter);
          if (dist < bestDist) {
            bestDist = dist;
            bestPage = i + 1;
          }
        }

        setCurrentPage((prev) => {
          if (prev !== bestPage) setPageInputValue(String(bestPage));
          return bestPage;
        });
      });
    };

    container.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      container.removeEventListener("scroll", onScroll);
      if (rafId !== null) window.cancelAnimationFrame(rafId);
    };
  }, [pages]);

  // ── Zoom ─────────────────────────────────────────────────────────────────
  const MIN_SCALE = 0.25;
  const MAX_SCALE = 5.0;
  const ZOOM_STEP = 0.25;

  const zoomIn = useCallback(() => {
    setScale((s) => clamp(Math.round((s + ZOOM_STEP) * 100) / 100, MIN_SCALE, MAX_SCALE));
  }, []);

  const zoomOut = useCallback(() => {
    setScale((s) => clamp(Math.round((s - ZOOM_STEP) * 100) / 100, MIN_SCALE, MAX_SCALE));
  }, []);

  const fitWidth = useCallback(() => {
    const container = scrollContainerRef.current;
    if (!container || pages.length === 0) return;
    const avail = container.clientWidth - 48; // 24px padding each side
    const pageW = pages[0]?.width ?? 595;
    const isRotated = rotation % 180 !== 0;
    const effectiveW = isRotated ? (pages[0]?.height ?? 842) : pageW;
    const ns = clamp(Math.round((avail / effectiveW) * 100) / 100, MIN_SCALE, MAX_SCALE);
    setScale(ns);
  }, [pages, rotation]);

  const fitPage = useCallback(() => {
    const container = scrollContainerRef.current;
    if (!container || pages.length === 0) return;
    const availW = container.clientWidth - 48;
    const availH = container.clientHeight - 48;
    const pageW = pages[0]?.width ?? 595;
    const pageH = pages[0]?.height ?? 842;
    const isRotated = rotation % 180 !== 0;
    const effectiveW = isRotated ? pageH : pageW;
    const effectiveH = isRotated ? pageW : pageH;
    const scaleW = availW / effectiveW;
    const scaleH = availH / effectiveH;
    const ns = clamp(Math.round(Math.min(scaleW, scaleH) * 100) / 100, MIN_SCALE, MAX_SCALE);
    setScale(ns);
  }, [pages, rotation]);

  const rotate = useCallback(() => {
    setRotation((r) => (r + 90) % 360);
  }, []);

  // Ctrl+wheel zoom
  useEffect(() => {
    const container = scrollContainerRef.current;
    if (!container) return;

    const onWheel = (e: WheelEvent) => {
      if (!e.ctrlKey && !e.metaKey) return;
      e.preventDefault();
      const factor = e.deltaY < 0 ? 1.1 : 0.9;
      setScale((s) => {
        const ns = clamp(Math.round(s * factor * 100) / 100, MIN_SCALE, MAX_SCALE);
        return ns;
      });
    };

    container.addEventListener("wheel", onWheel, { passive: false });
    return () => container.removeEventListener("wheel", onWheel);
  }, []);

  // ── Keyboard navigation ───────────────────────────────────────────────────
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      // Don't hijack if user is typing in an input
      if (isEditingPage) return;
      const tag = (e.target as HTMLElement)?.tagName;
      if (tag === "INPUT" || tag === "TEXTAREA") return;

      const container = scrollContainerRef.current;
      if (!container) return;

      const ctrl = e.ctrlKey || e.metaKey;

      if (ctrl && (e.key === "=" || e.key === "+")) {
        e.preventDefault();
        zoomIn();
      } else if (ctrl && e.key === "-") {
        e.preventDefault();
        zoomOut();
      } else if (ctrl && e.key === "0") {
        e.preventDefault();
        setScale(1.0);
      } else if (e.key === "PageDown" || (e.key === "ArrowDown" && !ctrl)) {
        e.preventDefault();
        container.scrollBy({ top: container.clientHeight * 0.85, behavior: "smooth" });
      } else if (e.key === "PageUp" || (e.key === "ArrowUp" && !ctrl)) {
        e.preventDefault();
        container.scrollBy({ top: -container.clientHeight * 0.85, behavior: "smooth" });
      } else if (e.key === "Home" || (e.key === "ArrowUp" && ctrl)) {
        e.preventDefault();
        container.scrollTo({ top: 0, behavior: "smooth" });
      } else if (e.key === "End" || (e.key === "ArrowDown" && ctrl)) {
        e.preventDefault();
        container.scrollTo({ top: container.scrollHeight, behavior: "smooth" });
      }
    };

    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isEditingPage, zoomIn, zoomOut]);

  // ── Page navigation ───────────────────────────────────────────────────────
  const scrollToPage = useCallback((pageNum: number) => {
    const el = pageRefs.current[pageNum - 1];
    if (el) {
      el.scrollIntoView({ behavior: "smooth", block: "start" });
    }
  }, []);

  const prevPage = useCallback(() => {
    const target = clamp(currentPage - 1, 1, totalPages);
    scrollToPage(target);
  }, [currentPage, totalPages, scrollToPage]);

  const nextPage = useCallback(() => {
    const target = clamp(currentPage + 1, 1, totalPages);
    scrollToPage(target);
  }, [currentPage, totalPages, scrollToPage]);

  const handlePageInputCommit = useCallback(() => {
    const num = parseInt(pageInputValue, 10);
    if (!isNaN(num) && num >= 1 && num <= totalPages) {
      scrollToPage(num);
    } else {
      setPageInputValue(String(currentPage));
    }
    setIsEditingPage(false);
  }, [pageInputValue, totalPages, currentPage, scrollToPage]);

  // ── Print ─────────────────────────────────────────────────────────────────
  const printCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      printCleanupRef.current?.();
      printCleanupRef.current = null;
    };
  }, []);

  const handlePrint = useCallback(() => {
    if (!data && !url) return;
    printCleanupRef.current?.();
    printCleanupRef.current = null;
    try {
      let createdBlobUrl = false;
      const printUrl = data
        ? (() => {
            createdBlobUrl = true;
            return URL.createObjectURL(new Blob([data as BlobPart], { type: "application/pdf" }));
          })()
        : url!;
      const iframe = document.createElement("iframe");
      iframe.style.display = "none";
      iframe.src = printUrl;
      let openedExternally = false;
      let cleaned = false;
      let timer: number | null = null;

      const cleanup = (forceRevoke = false) => {
        if (cleaned) return;
        cleaned = true;
        if (timer !== null) {
          window.clearTimeout(timer);
          timer = null;
        }
        iframe.onload = null;
        iframe.onerror = null;
        iframe.remove();
        if (createdBlobUrl && (forceRevoke || !openedExternally)) {
          URL.revokeObjectURL(printUrl);
        }
        if (printCleanupRef.current === cleanup) {
          printCleanupRef.current = null;
        }
      };

      printCleanupRef.current = cleanup;
      timer = window.setTimeout(() => cleanup(false), 30_000);
      iframe.onerror = () => cleanup(false);
      iframe.onload = () => {
        try {
          iframe.contentWindow?.print();
        } catch {
          openedExternally = true;
          window.open(printUrl, "_blank");
        }
        if (timer !== null) window.clearTimeout(timer);
        timer = window.setTimeout(
          () => cleanup(openedExternally),
          openedExternally ? 60_000 : 2_000
        );
      };
      document.body.appendChild(iframe);
    } catch (e) {
      logger.warn("[PdfViewer] Print failed:", e);
    }
  }, [data, url]);

  // ── Computed page dimensions at current scale ─────────────────────────────
  const pageRects = useMemo(() => {
    return pages.map((p) => {
      const isRotated = rotation % 180 !== 0;
      const w = (isRotated ? p.height : p.width) * scale;
      const h = (isRotated ? p.width : p.height) * scale;
      return { w, h };
    });
  }, [pages, scale, rotation]);

  // ── Loading state ─────────────────────────────────────────────────────────
  if (loading) {
    return (
      <div className="w-full h-full flex flex-col items-center justify-center bg-[#000000] text-slate-300 gap-4 select-none">
        <div className="relative">
          <div className="w-14 h-14 rounded-2xl bg-[#111214] border border-white/[0.04] flex items-center justify-center">
            <FileText weight="duotone" className="h-7 w-7 text-red-400" />
          </div>
          <div className="absolute -bottom-1 -right-1 w-5 h-5 rounded-full bg-blue-500 flex items-center justify-center">
            <Loader2 weight="bold" className="h-3 w-3 animate-spin text-white" />
          </div>
        </div>
        <div className="text-center">
          <p className="text-sm font-semibold text-slate-200">{t("pdf.loading")}</p>
          <p className="text-xs text-slate-500 mt-1 max-w-[240px]">
            {fileName || t("pdf.preparing")}
          </p>
        </div>
      </div>
    );
  }

  // ── Error state ────────────────────────────────────────────────────────────
  if (error) {
    return (
      <div className="w-full h-full flex flex-col items-center justify-center bg-[#000000] text-white p-6 text-center select-none">
        <div className="w-16 h-16 rounded-2xl bg-red-500/10 border border-red-500/20 flex items-center justify-center text-red-400 mb-5">
          <AlertCircle weight="duotone" className="h-8 w-8" />
        </div>
        <h3 className="text-base font-semibold mb-2 text-white">{t("pdf.errorTitle")}</h3>
        <p className="text-sm text-slate-400 max-w-md mb-6 leading-relaxed">{t(error)}</p>
        <div className="flex gap-3">
          {onOpenSystemApp && (
            <button
              onClick={onOpenSystemApp}
              className="flex items-center gap-2 px-5 py-2.5 rounded-xl bg-blue-600 hover:bg-blue-500 active:bg-blue-700 text-white font-semibold text-sm transition-colors shadow-lg shadow-blue-600/20 cursor-pointer"
            >
              <ExternalLink weight="duotone" className="h-4 w-4" />
              {t("pdf.openInSystemViewer")}
            </button>
          )}
        </div>
      </div>
    );
  }

  // ── Main render ────────────────────────────────────────────────────────────
  return (
    <div className="relative w-full h-full flex flex-col bg-[#000000] select-none overflow-hidden">
      {/* ── Toolbar ── */}
      <div
        ref={toolbarRef}
        className="flex-none h-11 px-3 bg-[#0a0a0a] border-b border-white/[0.04] flex items-center justify-between z-20 text-slate-200 text-xs gap-2"
      >
        {/* Left: navigation */}
        <div className="flex items-center gap-1.5">
          <button
            onClick={prevPage}
            disabled={currentPage <= 1}
            title={t("pdf.toolbar.previousPage")}
            aria-label={t("pdf.toolbar.previousPage")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] disabled:opacity-30 disabled:cursor-not-allowed transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <ChevronLeft weight="bold" className="h-3.5 w-3.5" />
          </button>

          {/* Page input */}
          <div className="flex items-center gap-1 font-mono">
            {isEditingPage ? (
              <input
                type="number"
                min={1}
                max={totalPages}
                value={pageInputValue}
                onChange={(e) => setPageInputValue(e.target.value)}
                onBlur={handlePageInputCommit}
                onKeyDown={(e) => {
                  if (e.key === "Enter") handlePageInputCommit();
                  if (e.key === "Escape") {
                    setPageInputValue(String(currentPage));
                    setIsEditingPage(false);
                  }
                }}
                aria-label={t("pdf.toolbar.jumpToPage")}
                autoFocus
                className="w-12 text-center bg-black/40 border border-blue-500/60 rounded text-[12px] py-0.5 outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70 text-white [appearance:textfield] [&::-webkit-inner-spin-button]:appearance-none [&::-webkit-outer-spin-button]:appearance-none"
              />
            ) : (
              <button
                onClick={() => {
                  setPageInputValue(String(currentPage));
                  setIsEditingPage(true);
                }}
                title={t("pdf.toolbar.jumpToPage")}
                aria-label={t("pdf.toolbar.jumpToPage")}
                className="px-1.5 py-0.5 rounded text-[12px] bg-[#161719] border border-white/[0.06] hover:border-white/[0.1] hover:bg-[#1f2124] transition-colors cursor-pointer tabular-nums focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
              >
                {currentPage}
              </button>
            )}
            <span className="text-slate-500 text-[11px]">/</span>
            <span className="text-slate-400 text-[12px] tabular-nums">{totalPages}</span>
          </div>

          <button
            onClick={nextPage}
            disabled={currentPage >= totalPages}
            title={t("pdf.toolbar.nextPage")}
            aria-label={t("pdf.toolbar.nextPage")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] disabled:opacity-30 disabled:cursor-not-allowed transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <ChevronRight weight="bold" className="h-3.5 w-3.5" />
          </button>

          {/* Separator */}
          <div className="w-px h-4 bg-white/[0.06] mx-1" />

          {/* Filename badge */}
          {fileName && (
            <div className="hidden lg:flex items-center gap-1.5 text-slate-500 truncate max-w-[180px]">
              <FileText weight="duotone" className="h-3 w-3 text-red-400 flex-shrink-0" />
              <span className="truncate text-[11px]">{fileName}</span>
            </div>
          )}
        </div>

        {/* Center: zoom controls */}
        <div className="flex items-center gap-1">
          <button
            onClick={zoomOut}
            disabled={scale <= MIN_SCALE}
            title={t("pdf.toolbar.zoomOut")}
            aria-label={t("pdf.toolbar.zoomOut")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] disabled:opacity-30 disabled:cursor-not-allowed transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <Minus weight="bold" className="h-3 w-3" />
          </button>

          <button
            onClick={() => setScale(1.0)}
            title={t("pdf.toolbar.resetZoom")}
            aria-label={t("pdf.toolbar.resetZoom")}
            className="px-2 py-0.5 font-mono text-[11px] rounded hover:bg-[#1f2124] transition-colors cursor-pointer min-w-[46px] text-center tabular-nums focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            {Math.round(scale * 100)}%
          </button>

          <button
            onClick={zoomIn}
            disabled={scale >= MAX_SCALE}
            title={t("pdf.toolbar.zoomIn")}
            aria-label={t("pdf.toolbar.zoomIn")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] disabled:opacity-30 disabled:cursor-not-allowed transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <Plus weight="bold" className="h-3 w-3" />
          </button>

          <div className="w-px h-4 bg-white/[0.06] mx-0.5" />

          <button
            onClick={fitWidth}
            title={t("pdf.toolbar.fitWidth")}
            aria-label={t("pdf.toolbar.fitWidth")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <Maximize2 weight="bold" className="h-3 w-3" />
          </button>

          <button
            onClick={fitPage}
            title={t("pdf.toolbar.fitPage")}
            aria-label={t("pdf.toolbar.fitPage")}
            className="px-2 py-0.5 rounded text-[11px] font-semibold hover:bg-[#1f2124] transition-colors cursor-pointer text-slate-400 hover:text-slate-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            {t("pdf.toolbar.fit")}
          </button>

          <button
            onClick={rotate}
            title={t("pdf.toolbar.rotate")}
            aria-label={t("pdf.toolbar.rotate")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <RotateCw weight="bold" className="h-3 w-3" />
          </button>
        </div>

        {/* Right: actions */}
        <div className="flex items-center gap-1.5">
          <button
            onClick={handlePrint}
            title={t("pdf.toolbar.print")}
            aria-label={t("pdf.toolbar.print")}
            className="p-1.5 rounded-md hover:bg-[#1f2124] transition-colors cursor-pointer text-slate-400 hover:text-slate-200 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
          >
            <Printer weight="duotone" className="h-3.5 w-3.5" />
          </button>

          {onOpenSystemApp && (
            <button
              onClick={onOpenSystemApp}
              title={t("pdf.toolbar.openInSystemAppTitle")}
              aria-label={t("pdf.toolbar.openInSystemAppTitle")}
              className="flex items-center gap-1.5 px-2.5 py-1 rounded-lg bg-blue-600/80 hover:bg-blue-600 active:bg-blue-700 text-white font-semibold text-[11px] transition-colors cursor-pointer shadow-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-blue-400/70"
            >
              <ExternalLink weight="duotone" className="h-3 w-3" />
              <span className="hidden sm:inline">{t("pdf.toolbar.systemViewer")}</span>
            </button>
          )}
        </div>
      </div>

      {/* ── Scroll Canvas Area ── */}
      <div
        ref={scrollContainerRef}
        className="flex-1 overflow-auto bg-[#000000]"
        style={{ scrollBehavior: "auto", touchAction: "pinch-zoom" }}
      >
        <div
          className="flex flex-col items-center py-6 gap-4 px-6"
          style={{ minHeight: "100%" }}
        >
          {pdfDoc && pages.map((page, idx) => {
            const rect = pageRects[idx];
            return (
              <div
                key={page.pageNum}
                ref={(el) => { pageRefs.current[idx] = el; }}
                className="flex-shrink-0"
                style={{
                  width: `${Math.round(rect?.w ?? 0)}px`,
                  height: `${Math.round(rect?.h ?? 0)}px`,
                }}
              >
                <PageCanvas
                  pdfDoc={pdfDoc}
                  pageNum={page.pageNum}
                  scale={scale}
                  rotation={rotation}
                  onPageMeasured={handlePageMeasured}
                />
              </div>
            );
          })}

          {/* Empty state (shouldn't happen if no error) */}
          {!pdfDoc && !loading && !error && (
            <div className="text-slate-500 text-sm py-20">{t("pdf.noDocument")}</div>
          )}
        </div>
      </div>
    </div>
  );
}
