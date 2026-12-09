/**
 * CodeEditor.tsx
 * Full CodeMirror 6 editor — lazy-loaded, fully theme-aware.
 *
 * Dark  → TeleDrive AMOLED Black with One Dark Pro syntax palette
 * Light → GitHub Light (inline custom theme, no extra package)
 *
 * Uses a Compartment to hot-swap the theme without destroying the editor.
 * Performance: single dynamic import on first mount, compartment reconfigure on theme change.
 */
import { useEffect, useRef, useState } from "react";
import { logger } from "@/lib/logger";
import { Loader2 } from "lucide-react";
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
  onCursorChange?: (pos: CursorPosition) => void;
  className?: string;
}

// ─── GitHub Light inline theme ─────────────────────────────────────────────
function buildLightTheme(EditorView: any) {
  return EditorView.theme({
    "&": {
      height: "100%",
      fontSize: "13px",
      fontFamily: "'Geist Mono','Fira Code','JetBrains Mono','Cascadia Code',monospace",
      backgroundColor: "#ffffff",
      color: "#24292f",
    },
    ".cm-content": {
      caretColor: "#0b57d0",
      padding: "16px 0 16px 12px",
      lineHeight: "21px",
    },
    ".cm-line": {
      lineHeight: "21px",
    },
    ".cm-cursor, .cm-dropCursor": { borderLeftColor: "#0b57d0", borderLeftWidth: "2px" },
    ".cm-gutters": {
      backgroundColor: "#f8fafd",
      borderRight: "1px solid #e2e8f0",
      color: "#64748b",
    },
    ".cm-lineNumbers .cm-gutterElement": {
      boxSizing: "border-box",
      minWidth: "3.5rem",
      paddingRight: "1rem",
      paddingLeft: "0.75rem",
      fontSize: "12px",
      lineHeight: "21px",
    },
    ".cm-activeLineGutter": { backgroundColor: "rgba(15, 23, 42, 0.05)", color: "#1e293b" },
    ".cm-activeLine": { backgroundColor: "rgba(15, 23, 42, 0.03)" },
    "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
      backgroundColor: "#b6d7ff !important",
    },
    ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": {
      backgroundColor: "#c8e1ff",
      outline: "1px solid #79b8ff",
    },
    ".cm-scroller": {
      overflow: "auto",
      fontFamily: "inherit",
      scrollbarWidth: "thin",
      scrollbarColor: "#cbd5e1 transparent",
    },
    ".cm-panels": { backgroundColor: "#f8fafd", color: "#1f1f1f", borderColor: "#e2e8f0" },
    ".cm-tooltip": { backgroundColor: "#ffffff", border: "1px solid #e2e8f0", borderRadius: "8px", color: "#24292f" },
    ".cm-tooltip-autocomplete ul li[aria-selected]": { backgroundColor: "#dbeafe", color: "#1e293b" },
    "&.cm-focused": { outline: "none" },
  }, { dark: false });
}

function buildDarkTheme(EditorView: any) {
  return [
    syntaxHighlighting(oneDarkHighlightStyle),
    EditorView.theme({
      "&": {
        height: "100%",
        fontSize: "13px",
        fontFamily: "'Geist Mono','Fira Code','JetBrains Mono','Cascadia Code',monospace",
        backgroundColor: "#000000",
        color: "#d4d8e0",
      },
      ".cm-content": {
        caretColor: "#8ab4f8",
        padding: "16px 0 16px 12px",
        lineHeight: "21px",
      },
      ".cm-line": {
        lineHeight: "21px",
      },
      ".cm-cursor, .cm-dropCursor": { borderLeftColor: "#8ab4f8", borderLeftWidth: "2px" },
      ".cm-gutters": {
        backgroundColor: "#060709",
        borderRight: "1px solid rgba(255, 255, 255, 0.06)",
        color: "#6b7280",
      },
      ".cm-lineNumbers .cm-gutterElement": {
        boxSizing: "border-box",
        minWidth: "3.5rem",
        paddingRight: "1rem",
        paddingLeft: "0.75rem",
        fontSize: "12px",
        lineHeight: "21px",
      },
      ".cm-activeLineGutter": {
        backgroundColor: "rgba(255, 255, 255, 0.05)",
        color: "#e3e3e3",
      },
      ".cm-activeLine": { backgroundColor: "rgba(255, 255, 255, 0.035)" },
      "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection": {
        backgroundColor: "rgba(11, 87, 208, 0.36) !important",
      },
      ".cm-selectionMatch": { backgroundColor: "rgba(138, 180, 248, 0.14)" },
      ".cm-searchMatch": {
        backgroundColor: "rgba(138, 180, 248, 0.24)",
        outline: "1px solid rgba(138, 180, 248, 0.55)",
      },
      ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": {
        backgroundColor: "rgba(138, 180, 248, 0.18)",
        outline: "1px solid rgba(138, 180, 248, 0.45)",
      },
      ".cm-scroller": {
        overflow: "auto",
        fontFamily: "inherit",
        backgroundColor: "#000000",
        scrollbarWidth: "thin",
        scrollbarColor: "#26282e transparent",
      },
      ".cm-panels": {
        backgroundColor: "#0a0a0a",
        color: "#e3e3e3",
        borderColor: "rgba(255, 255, 255, 0.06)",
      },
      ".cm-tooltip": {
        backgroundColor: "#0e1015",
        border: "1px solid rgba(255, 255, 255, 0.08)",
        borderRadius: "8px",
        color: "#e3e3e3",
      },
      ".cm-tooltip-autocomplete ul li[aria-selected]": {
        backgroundColor: "#004a77",
        color: "#c2e7ff",
      },
      "&.cm-focused": { outline: "none" },
    }, { dark: true }),
  ];
}

// ─── Component ─────────────────────────────────────────────────────────────

export function CodeEditor({ value, onChange, fileName, onCursorChange, className = "" }: Props) {
  const { t } = useTranslation("preview");
  const isDark = useDarkMode();
  const containerRef = useRef<HTMLDivElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const themeCompartmentRef = useRef<Compartment | null>(null);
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
      // Language support (optional)
      let langExt: any[] = [];
      if (langInfo.cmLoader) {
        try { langExt = [langInfo.cmLoader()]; } catch { /* skip */ }
      }

      // Theme compartment — allows hot-swapping without recreating the editor
      const themeCompartment = new Compartment();
      themeCompartmentRef.current = themeCompartment;

      const isDarkNow = document.documentElement.classList.contains("dark");
      const themeExt = themeCompartment.of(
        isDarkNow ? buildDarkTheme(EditorView) : buildLightTheme(EditorView)
      );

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
          EditorView.lineWrapping,
          ...langExt,
          themeExt,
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
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [fileName]);

  // ── Hot-swap theme via Compartment (no editor rebuild) ───────────────────
  useEffect(() => {
    const compartment = themeCompartmentRef.current;
    if (!compartment || !viewRef.current) return;
    viewRef.current.dispatch({
      effects: compartment.reconfigure(
        isDark ? buildDarkTheme(EditorView) : buildLightTheme(EditorView)
      ),
    });
  }, [isDark]);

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
          <Loader2 className="h-6 w-6 animate-spin text-blue-500" />
          <span
            className="text-[10px] font-mono font-bold uppercase tracking-widest"
            style={{ color: isDark ? "#475569" : "#94a3b8" }}
          >
            {t("codeEditor.loading")}
          </span>
        </div>
      )}
      <div
        ref={containerRef}
        className="flex-1 overflow-hidden"
        style={{ display: isLoading ? "none" : "block", height: "100%" }}
      />
    </div>
  );
}
