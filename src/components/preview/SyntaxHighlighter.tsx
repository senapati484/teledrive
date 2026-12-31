/**
 * SyntaxHighlighter.tsx
 * Read-only syntax-highlighted code view.
 *
 * Theme: One Dark Pro (dark) / GitHub Light (light) — statically bundled in index.css.
 * Layout: sticky line-number gutter + scrollable code block (no table, fewer DOM nodes).
 * Performance: pre-bundled highlight.js, React.memo, useMemo for line count.
 */
import { memo, useEffect, useMemo } from "react";
import { logger } from "@/lib/logger";
import { useTranslation } from "react-i18next";
import hljs from "highlight.js";
import { useDarkMode } from "@/hooks/useDarkMode";
import { detectLangMeta } from "@/lib/files/langMeta";

/**
 * Robust hljs resolver handling ESM default export, CJS export, and Vite bundling.
 */
function getHljs(): typeof hljs {
  if (typeof (hljs as any)?.highlight === "function") {
    return hljs;
  }
  if (typeof (hljs as any)?.default?.highlight === "function") {
    return (hljs as any).default;
  }
  return hljs;
}

// Max lines to highlight; beyond this, show plain text with a notice
const MAX_HIGHLIGHT_LINES = 3000;
const MAX_GUTTER_LINES = 10000;

function countLines(text: string): number {
  let count = 1;
  for (let i = 0; i < text.length; i++) {
    if (text.charCodeAt(i) === 10) count++;
  }
  return count;
}

// ─── Component ─────────────────────────────────────────────────────────────

interface Props {
  code: string;
  fileName: string;
  className?: string;
  wrapLines?: boolean;
  fontSize?: number;
}

export const SyntaxHighlighter = memo(function SyntaxHighlighter({
  code,
  fileName,
  className = "",
  wrapLines = false,
  fontSize = 13,
}: Props) {
  const { t } = useTranslation("preview");
  const isDark = useDarkMode();
  const langInfo = useMemo(() => detectLangMeta(fileName), [fileName]);

  const lineCount = useMemo(() => countLines(code), [code]);
  const isTooLarge = lineCount > MAX_HIGHLIGHT_LINES;
  const lineHeightPx = Math.round(fontSize * 1.62);
  const gutterTextContent = useMemo(() => {
    if (lineCount > MAX_GUTTER_LINES) return "";
    let out = "";
    for (let i = 1; i <= lineCount; i++) {
      out += i === lineCount ? String(i) : `${i}\n`;
    }
    return out;
  }, [lineCount]);

  // Clean up any legacy dynamic style elements if present in DOM
  useEffect(() => {
    document.getElementById("hljs-theme")?.remove();
    document.getElementById("hljs-dark")?.remove();
    document.getElementById("hljs-light")?.remove();
  }, []);

  // ── Highlight.js — synchronous, bundled, zero dynamic-import failure ─────
  const highlighted = useMemo(() => {
    const escapeHtml = (str: string) =>
      str.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");

    if (isTooLarge) {
      return escapeHtml(code);
    }

    try {
      const h = getHljs();
      const lang = langInfo.hljsLang;
      if (lang && lang !== "plaintext" && typeof h?.getLanguage === "function" && h.getLanguage(lang)) {
        return h.highlight(code, {
          language: lang,
          ignoreIllegals: true,
        }).value;
      }
      return escapeHtml(code);
    } catch (err) {
      logger.warn("[SyntaxHighlighter] highlight error:", err);
      return escapeHtml(code);
    }
  }, [code, langInfo.hljsLang, isTooLarge]);

  // ── Theme-derived values ─────────────────────────────────────────────────
  const bg         = isDark ? "#000000" : "#ffffff";
  const gutterBg   = isDark ? "#0a0a0a" : "#f8fafd";
  const gutterText = isDark ? "#6b7280" : "#64748b";
  const gutterBdr  = isDark ? "rgba(255, 255, 255, 0.06)" : "#e2e8f0";
  const codeColor  = isDark ? "#d4d8e0" : "#24292f";

  return (
    <div
      className={`relative grid h-full w-full overflow-auto select-text pointer-events-auto ${className}`}
      style={{
        gridTemplateColumns: "min-content 1fr",
        background: bg,
        fontFamily: "'Geist Mono', 'Fira Code', 'JetBrains Mono', 'Cascadia Code', monospace",
        fontSize: `${fontSize}px`,
        lineHeight: `${lineHeightPx}px`,
        scrollbarWidth: "thin",
        scrollbarColor: isDark ? "#334155 transparent" : "#cbd5e1 transparent",
      }}
      role="region"
      aria-label={t("syntaxHighlighter.ariaLabel")}
    >
      {/* ── Sticky line-number gutter ─────────────────────────────────── */}
      {lineCount <= MAX_GUTTER_LINES ? (
        <div
          aria-hidden="true"
          className="sticky left-0 z-10 shrink-0 select-none text-right"
          style={{
            boxSizing: "border-box",
            minWidth: "3.5rem",
            paddingTop: "1rem",
            paddingBottom: "1rem",
            paddingRight: "1rem",
            paddingLeft: "0.75rem",
            background: gutterBg,
            color: gutterText,
            borderRight: `1px solid ${gutterBdr}`,
            whiteSpace: "pre",
            lineHeight: `${lineHeightPx}px`,
            fontSize: `${Math.max(fontSize - 1, 11)}px`,
            fontFamily: "inherit",
            userSelect: "none",
            pointerEvents: "none",
            transition: "background 0.2s, color 0.2s",
          }}
        >
          {gutterTextContent}
        </div>
      ) : (
        <div aria-hidden="true" />
      )}

      {/* ── Code block ───────────────────────────────────────────────── */}
      <pre
        className="m-0 overflow-visible"
        style={{
          padding: "1rem 1.5rem 1rem 0.75rem",
          background: "transparent",
          color: codeColor,
          whiteSpace: wrapLines ? "pre-wrap" : "pre",
          wordBreak: wrapLines ? "break-word" : "normal",
          lineHeight: `${lineHeightPx}px`,
          fontFamily: "inherit",
          fontSize: "inherit",
          transition: "color 0.2s",
        }}
      >
        {isTooLarge && (
          <div className="mb-3 inline-flex items-center gap-1.5 text-[11px] font-semibold rounded-md px-3 py-1.5 bg-amber-50 dark:bg-amber-950/35 text-amber-800 dark:text-amber-300 border border-amber-500/30">
            <span>{t("syntaxHighlighter.largeFile", { count: lineCount })}</span>
          </div>
        )}
        <code className="hljs font-mono" dangerouslySetInnerHTML={{ __html: highlighted }} />
      </pre>
    </div>
  );
});
