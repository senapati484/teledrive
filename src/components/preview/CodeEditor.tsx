/**
 * CodeEditor.tsx
 * Full CodeMirror 6 editor — lazy-loaded, CSP-nonce-aware, and theme-aware.
 *
 * Dark  → TeleDrive AMOLED Black with One Dark Pro syntax palette
 * Light → GitHub Light (inline custom theme, no extra package)
 *
 * Uses Compartments to hot-swap theme, font size, and word wrap without destroying the editor,
 * and propagates Tauri's runtime `style-src` CSP nonce so StyleModule <style> tags never fail
 * in production WebKit / WebView2 / WebKitGTK bundles.
 */
import { useEffect, useRef, useState } from "react";
import { logger } from "@/lib/logger";
import { CircleNotch as Loader2 } from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { useDarkMode } from "@/hooks/useDarkMode";
import { detectLang } from "@/lib/files/langDetect";

import {
  EditorView,
  keymap,
  lineNumbers,
  highlightActiveLine,
  highlightActiveLineGutter,
  drawSelection,
  dropCursor,
  rectangularSelection,
  crosshairCursor,
  highlightSpecialChars,
} from "@codemirror/view";
import { EditorState, Compartment } from "@codemirror/state";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { indentOnInput, syntaxHighlighting, defaultHighlightStyle, bracketMatching, indentUnit } from "@codemirror/language";
import { searchKeymap, highlightSelectionMatches } from "@codemirror/search";
import { autocompletion, completionKeymap, closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { oneDarkHighlightStyle } from "@codemirror/theme-one-dark";

interface CursorPosition { line: number; col: number; }

interface Props {
  value: string;
  onChange: (value: string) => void;
  fileName: string;
  wrapLines?: boolean;
  fontSize?: number;
  onCursorChange?: (pos: CursorPosition) => void;
  className?: string;
}

const CODE_FONT_FAMILY = "'Geist Mono','Fira Code','JetBrains Mono','Cascadia Code',ui-monospace,SFMono-Regular,Menlo,Monaco,Consolas,monospace";

/**
 * Extracts Tauri's active `style-src` CSP nonce (if present) from the document.
 * Tauri injects a `<style nonce="...">` into production HTML when CSP is active, which
 * causes browsers to ignore `'unsafe-inline'` for dynamically inserted `<style>` tags unless
 * CodeMirror's `EditorView.cspNonce` attaches that same nonce.
 */
export function getDocumentStyleNonce(doc: Document | undefined = typeof document !== "undefined" ? document : undefined): string | undefined {
  if (!doc) return undefined;
  const nonceMeta = doc.querySelector('meta[property="csp-nonce"]');
  const metaContent = nonceMeta?.getAttribute("content")?.trim();
  if (metaContent) return metaContent;

  const styles = doc.querySelectorAll("style");
  for (let i = 0; i < styles.length; i++) {
    const el = styles[i] as HTMLStyleElement;
    // Browsers clear the HTML `nonce` attribute string on parse and expose it via `.nonce`.
    const nonce = (el.nonce || el.getAttribute("nonce") || "").trim();
    if (nonce) return nonce;
  }
  return undefined;
}

interface EditorPalette {
  dark: boolean;
  bg: string;
  fg: string;
  caret: string;
  gutterBg: string;
  gutterBorder: string;
  gutterFg: string;
  activeGutterBg: string;
  activeGutterFg: string;
  activeLineBg: string;
  selectionBg: string;
  bracketBg: string;
  bracketOutline: string;
  scrollbarThumb: string;
  panelBg: string;
  panelFg: string;
  panelBorder: string;
  tooltipBg: string;
  tooltipBorder: string;
  tooltipFg: string;
  autocompleteBg: string;
  autocompleteFg: string;
}

const LIGHT_PALETTE: EditorPalette = {
  dark: false,
  bg: "#ffffff",
  fg: "#24292f",
  caret: "#0b57d0",
  gutterBg: "#f8fafd",
  gutterBorder: "1px solid #e2e8f0",
  gutterFg: "#64748b",
  activeGutterBg: "rgba(15, 23, 42, 0.05)",
  activeGutterFg: "#1e293b",
  activeLineBg: "rgba(15, 23, 42, 0.03)",
  selectionBg: "#b6d7ff !important",
  bracketBg: "#c8e1ff",
  bracketOutline: "1px solid #79b8ff",
  scrollbarThumb: "#cbd5e1 transparent",
  panelBg: "#f8fafd",
  panelFg: "#1f1f1f",
  panelBorder: "#e2e8f0",
  tooltipBg: "#ffffff",
  tooltipBorder: "1px solid #e2e8f0",
  tooltipFg: "#24292f",
  autocompleteBg: "#dbeafe",
  autocompleteFg: "#1e293b",
};

const DARK_PALETTE: EditorPalette = {
  dark: true,
  bg: "#000000",
  fg: "#d4d8e0",
  caret: "#8ab4f8",
  gutterBg: "#0a0a0a",
  gutterBorder: "1px solid rgba(255, 255, 255, 0.06)",
  gutterFg: "#6b7280",
  activeGutterBg: "rgba(255, 255, 255, 0.05)",
  activeGutterFg: "#e3e3e3",
  activeLineBg: "rgba(255, 255, 255, 0.035)",
  selectionBg: "rgba(11, 87, 208, 0.36) !important",
  bracketBg: "rgba(138, 180, 248, 0.18)",
  bracketOutline: "1px solid rgba(138, 180, 248, 0.45)",
  scrollbarThumb: "#26282e transparent",
  panelBg: "#0a0a0a",
  panelFg: "#e3e3e3",
  panelBorder: "rgba(255, 255, 255, 0.06)",
  tooltipBg: "#0e1015",
  tooltipBorder: "1px solid rgba(255, 255, 255, 0.08)",
  tooltipFg: "#e3e3e3",
  autocompleteBg: "#004a77",
  autocompleteFg: "#c2e7ff",
};

function buildEditorTheme(dark: boolean, fontSize: number) {
  const palette = dark ? DARK_PALETTE : LIGHT_PALETTE;
  const lineHeightPx = `${Math.round(fontSize * 1.62)}px`;
  const gutterFontSize = `${Math.max(11, fontSize - 1)}px`;

  const theme = EditorView.theme(
    {
      "&": {
        height: "100%",
        fontSize: `${fontSize}px`,
        fontFamily: CODE_FONT_FAMILY,
        backgroundColor: palette.bg,
        color: palette.fg,
      },
      ".cm-content": {
        caretColor: palette.caret,
        padding: "16px 0 16px 12px",
        lineHeight: lineHeightPx,
      },
      ".cm-line": {
        lineHeight: lineHeightPx,
      },
      ".cm-cursor, .cm-dropCursor": {
        borderLeftColor: palette.caret,
        borderLeftWidth: "2px",
      },
      ".cm-gutters": {
        backgroundColor: palette.gutterBg,
        borderRight: palette.gutterBorder,
        color: palette.gutterFg,
      },
      ".cm-lineNumbers .cm-gutterElement": {
        boxSizing: "border-box",
        minWidth: "3.5rem",
        paddingRight: "1rem",
        paddingLeft: "0.75rem",
        fontSize: gutterFontSize,
        lineHeight: lineHeightPx,
      },
      ".cm-activeLineGutter": {
        backgroundColor: palette.activeGutterBg,
        color: palette.activeGutterFg,
      },
      ".cm-activeLine": {
        backgroundColor: palette.activeLineBg,
      },
      "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
        backgroundColor: palette.selectionBg,
      },
      ".cm-selectionMatch": {
        backgroundColor: dark ? "rgba(138, 180, 248, 0.14)" : "rgba(11, 87, 208, 0.12)",
      },
      ".cm-searchMatch": {
        backgroundColor: dark ? "rgba(168, 199, 250, 0.24)" : "rgba(249, 171, 0, 0.28)",
        outline: dark ? "1px solid rgba(168, 199, 250, 0.55)" : "1px solid #f9ab00",
      },
      ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": {
        backgroundColor: palette.bracketBg,
        outline: palette.bracketOutline,
      },
      ".cm-scroller": {
        overflow: "auto",
        fontFamily: "inherit",
        backgroundColor: palette.bg,
        scrollbarWidth: "thin",
        scrollbarColor: palette.scrollbarThumb,
      },
      ".cm-panels": {
        backgroundColor: palette.panelBg,
        color: palette.panelFg,
        borderColor: palette.panelBorder,
      },
      ".cm-tooltip": {
        backgroundColor: palette.tooltipBg,
        border: palette.tooltipBorder,
        borderRadius: "0.75rem",
        color: palette.tooltipFg,
      },
      ".cm-tooltip-autocomplete ul li[aria-selected]": {
        backgroundColor: palette.autocompleteBg,
        color: palette.autocompleteFg,
      },
      "&.cm-focused": { outline: "none" },
    },
    { dark }
  );

  return dark ? [syntaxHighlighting(oneDarkHighlightStyle), theme] : theme;
}

// ─── Component ─────────────────────────────────────────────────────────────

export function CodeEditor({
  value,
  onChange,
  fileName,
  wrapLines = false,
  fontSize = 13,
  onCursorChange,
  className = "",
}: Props) {
  const { t } = useTranslation("preview");
  const isDark = useDarkMode();
  const containerRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const themeCompartmentRef = useRef<Compartment | null>(null);
  const wrapCompartmentRef = useRef<Compartment | null>(null);
  const onChangeRef = useRef(onChange);
  const onCursorRef = useRef(onCursorChange);
  const [isLoading, setIsLoading] = useState(false);
  const langInfo = detectLang(fileName);

  // Keep callback refs fresh
  useEffect(() => { onChangeRef.current = onChange; }, [onChange]);
  useEffect(() => { onCursorRef.current = onCursorChange; }, [onCursorChange]);

  // ── Build + mount editor (once per fileName) ─────────────────────────────
  useEffect(() => {
    if (!containerRef.current) return;
    let view: EditorView | null = null;

    try {
      let langExt: any[] = [];
      if (langInfo.cmLoader) {
        try { langExt = [langInfo.cmLoader()]; } catch { /* skip */ }
      }

      const themeCompartment = new Compartment();
      const wrapCompartment = new Compartment();
      themeCompartmentRef.current = themeCompartment;
      wrapCompartmentRef.current = wrapCompartment;

      const isDarkNow = document.documentElement.classList.contains("dark");
      const cspNonce = getDocumentStyleNonce();

      const updateListener = EditorView.updateListener.of((update) => {
        if (update.docChanged) onChangeRef.current(update.state.doc.toString());
        if (update.selectionSet && onCursorRef.current) {
          const pos = update.state.selection.main.head;
          const line = update.state.doc.lineAt(pos);
          onCursorRef.current({ line: line.number, col: pos - line.from + 1 });
        }
      });

      const state = EditorState.create({
        doc: value,
        extensions: [
          ...(cspNonce ? [EditorView.cspNonce.of(cspNonce)] : []),
          history(),
          drawSelection(),
          dropCursor(),
          EditorState.allowMultipleSelections.of(true),
          rectangularSelection(),
          crosshairCursor(),
          highlightSpecialChars(),
          highlightSelectionMatches(),
          lineNumbers(),
          highlightActiveLine(),
          highlightActiveLineGutter(),
          indentOnInput(),
          bracketMatching(),
          closeBrackets(),
          syntaxHighlighting(defaultHighlightStyle, { fallback: true }),
          indentUnit.of("  "),
          autocompletion(),
          keymap.of([
            indentWithTab,
            ...closeBracketsKeymap,
            ...defaultKeymap,
            ...historyKeymap,
            ...searchKeymap,
            ...completionKeymap,
          ]),
          wrapCompartment.of(wrapLines ? EditorView.lineWrapping : []),
          ...langExt,
          themeCompartment.of(buildEditorTheme(isDarkNow, fontSize)),
          updateListener,
        ],
      });

      view = new EditorView({ state, parent: containerRef.current });
      viewRef.current = view;
      setIsLoading(false);
    } catch (err) {
      logger.error("[CodeEditor] init error:", err);
      setIsLoading(false);
    }

    return () => {
      view?.destroy();
      viewRef.current = null;
      themeCompartmentRef.current = null;
      wrapCompartmentRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fileName]);

  // ── Hot-swap theme & font size via Compartment (no editor rebuild) ───────
  useEffect(() => {
    const compartment = themeCompartmentRef.current;
    if (!compartment || !viewRef.current) return;
    viewRef.current.dispatch({
      effects: compartment.reconfigure(buildEditorTheme(isDark, fontSize)),
    });
  }, [isDark, fontSize]);

  // ── Hot-swap word wrap via Compartment ───────────────────────────────────
  useEffect(() => {
    const compartment = wrapCompartmentRef.current;
    if (!compartment || !viewRef.current) return;
    viewRef.current.dispatch({
      effects: compartment.reconfigure(wrapLines ? EditorView.lineWrapping : []),
    });
  }, [wrapLines]);

  // ── Sync external value without recreating the editor ───────────────────
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    const curr = view.state.doc.toString();
    if (curr !== value) {
      view.dispatch({ changes: { from: 0, to: curr.length, insert: value } });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [value]);

  const bg = isDark ? "#000000" : "#ffffff";

  return (
    <div
      className={`relative w-full h-full flex flex-col overflow-hidden ${className}`}
      style={{ background: bg }}
    >
      {isLoading && (
        <div
          className="absolute inset-0 z-10 flex flex-col items-center justify-center gap-3"
          style={{ background: bg }}
        >
          <Loader2 weight="bold" className="h-6 w-6 animate-spin text-blue-500" />
          <span
            className="text-[11px] font-mono font-bold uppercase tracking-widest"
            style={{ color: isDark ? "#475569" : "#94a3b8" }}
          >
            {t("codeEditor.loading")}
          </span>
        </div>
      )}
      <div
        ref={containerRef}
        className="flex-1 min-h-0 overflow-hidden"
        style={{ display: isLoading ? "none" : "block", height: "100%" }}
      />
    </div>
  );
}
