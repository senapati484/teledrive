import React, { useState, useDeferredValue, useEffect, useMemo } from "react";
import { MagnifyingGlass, X } from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { useNavigate } from "react-router-dom";
import { Button } from "@/components/ui/button";
import { useFileStore } from "@/stores/fileStore";
import { fuzzySearch } from "@/lib/search/searchEngine";
import { queryNativeSearchIndex, syncNativeSearchIndex } from "@/lib/search/nativeSearch";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import { isBackupItem } from "@/lib/backup/visibility";
import { FileIcon } from "../files/FileIcon";
import { TeleFile } from "@/lib/types";
import { buildDriveFolderRoute, normalizeFolderFullPath } from "@/lib/utils";

export default function SearchBar({ autoFocus, onBlur }: { autoFocus?: boolean; onBlur?: () => void }) {
  const [query, setQuery] = useState("");
  const [isFocused, setIsFocused] = useState(false);
  const navigate = useNavigate();
  const { t } = useTranslation("drive");
  
  const files = useFileStore((state) => state.files);

  const searchableFiles = useMemo(
    () => files.filter((f) => !f.trashed && !f.archived && !isBackupItem(f)),
    [files]
  );

  const inTauri = isTauriRuntime();
  const [nativeResults, setNativeResults] = useState<TeleFile[] | null>(null);
  const blurTimerRef = React.useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    return () => {
      if (blurTimerRef.current) clearTimeout(blurTimerRef.current);
    };
  }, []);

  useEffect(() => {
    if (!inTauri) return;
    void syncNativeSearchIndex(searchableFiles);
  }, [inTauri, searchableFiles]);

  // Defer the fuzzy-search computation so the input stays responsive
  const deferredQuery = useDeferredValue(query);

  // Use Rust native trigram index on Tauri when available; keep JS fallback for web.
  useEffect(() => {
    if (!inTauri || !deferredQuery.trim()) {
      setNativeResults(null);
      return;
    }
    let cancelled = false;
    void queryNativeSearchIndex(searchableFiles, deferredQuery, { limit: 5 }).then((res) => {
      if (!cancelled && res !== null) {
        setNativeResults(res);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [inTauri, searchableFiles, deferredQuery]);

  // Get top 5 fuzzy match quick results for visible non-trashed/non-archived/non-backup files
  const quickResults = useMemo(() => {
    if (!deferredQuery.trim()) return [];
    if (inTauri && nativeResults !== null) return nativeResults;
    return fuzzySearch(searchableFiles, deferredQuery).slice(0, 5);
  }, [inTauri, nativeResults, searchableFiles, deferredQuery]);

  // Whether search results are stale (input faster than search)
  const isStale = deferredQuery !== query;

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (query.trim()) {
      navigate(`/drive/search?q=${encodeURIComponent(query.trim())}`);
      setIsFocused(false);
    }
  };

  const handleClear = () => {
    setQuery("");
  };

  const handleQuickResultClick = (file: TeleFile) => {
    setQuery("");
    setIsFocused(false);
    
    const isDir = file.mime === "inode/directory" || file.mime === "application/x-directory";
    if (isDir) {
      // Navigate to the virtual folder
      navigate(buildDriveFolderRoute(normalizeFolderFullPath(file.folderPath, file.name)));
    } else {
      // Trigger global preview event
      const event = new CustomEvent("teledrive-preview-file", { detail: file });
      window.dispatchEvent(event);
    }
  };

  return (
    <div className="relative w-full">
      <form
        onSubmit={handleSubmit}
        className={`relative flex items-center w-full h-10 md:h-11 transition-all duration-200 rounded-full pl-3.5 md:pl-4 ${query ? "pr-[3px] md:pr-[5px]" : "pr-3.5 md:pr-4"} border ${
          isFocused
            ? "bg-white dark:bg-[#111318] border-slate-300/80 dark:border-white/[0.14] shadow-[0_1px_3px_0_rgba(60,64,67,0.28),0_4px_8px_3px_rgba(60,64,67,0.12)] dark:shadow-[0_4px_16px_rgba(0,0,0,0.65)] ring-1 ring-[#0B57D0]/15 dark:ring-[#8ab4f8]/20"
            : "bg-[#edf2fc] hover:bg-[#e1e8f5] dark:bg-secondary dark:hover:bg-muted border-slate-200/70 dark:border-white/[0.08] shadow-xs"
        }`}
      >
        <MagnifyingGlass weight="regular" className="h-4.5 w-4.5 md:h-5 md:w-5 text-muted-foreground mr-2 md:mr-3 shrink-0" />
        
        <input
          id="main-search-input"
          type="text"
          placeholder={t("search.placeholder")}
          aria-label={t("search.placeholder")}
          value={query}
          autoFocus={autoFocus}
          onChange={(e) => setQuery(e.target.value)}
          onFocus={() => setIsFocused(true)}
          onBlur={() => {
            if (blurTimerRef.current) clearTimeout(blurTimerRef.current);
            blurTimerRef.current = setTimeout(() => {
              blurTimerRef.current = null;
              setIsFocused(false);
              onBlur?.();
            }, 200);
          }}
          className="w-full h-full bg-transparent border-0 outline-none focus:outline-none focus:ring-0 px-0 text-base md:text-sm text-foreground placeholder:text-muted-foreground"
        />

        {query && (
          <Button
            type="button"
            variant="ghost"
            size="icon"
            onClick={handleClear}
            aria-label={t("search.clear", "Clear search")}
            className="relative h-8 w-8 before:content-[''] before:absolute before:-inset-1.5 sm:before:hidden rounded-full hover:bg-black/[0.06] dark:hover:bg-white/[0.08] text-muted-foreground hover:text-foreground shrink-0 ml-1 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X weight="bold" className="h-4 w-4" />
          </Button>
        )}
      </form>

      {/* Inline Quick Search Results Suggestion Dropdown */}
      {isFocused && query.trim() !== "" && (
        <div className={`absolute left-0 right-0 top-full mt-2 bg-white dark:bg-popover border border-slate-200/80 dark:border-white/[0.06] shadow-2xl rounded-2xl overflow-hidden z-50 animate-fade-in py-1.5 transition-opacity duration-150 ${isStale ? "opacity-60" : "opacity-100"}`}>
          {quickResults.length > 0 ? (
            <div>
              <div className="px-4 py-2 text-[11px] font-semibold text-[#444746] dark:text-[#c4c7c5] uppercase tracking-wider">
                {t("search.matchingHeader")}
              </div>
              {quickResults.map((file) => {
                const isDir = file.mime === "inode/directory" || file.mime === "application/x-directory";
                return (
                  <div
                    key={file.id}
                    onMouseDown={(e) => e.preventDefault()} // prevent input blur from unmounting suggestions prematurely
                    onClick={() => handleQuickResultClick(file)}
                    onDoubleClick={() => handleQuickResultClick(file)}
                    className="flex items-center gap-3 px-4 py-2.5 hover:bg-[#f0f4f9] dark:hover:bg-muted cursor-pointer transition-colors"
                  >
                    <FileIcon name={file.name} mime={file.mime} size="sm" className="p-0.5 rounded shrink-0" />
                    <div className="flex-1 min-w-0">
                      <div className="text-xs font-semibold text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                        {file.name}
                      </div>
                      <div className="text-[11px] text-[#444746] dark:text-[#c4c7c5] truncate">
                        {isDir ? t("search.folder") : t("search.fileIn", { location: file.folderPath === "/" ? t("nav.myDrive") : file.folderPath })}
                      </div>
                    </div>
                  </div>
                );
              })}
            </div>
          ) : (
            <div className="px-4 py-4 text-xs text-center text-[#444746] dark:text-[#c4c7c5] font-medium">
              {t("search.noResults")}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
