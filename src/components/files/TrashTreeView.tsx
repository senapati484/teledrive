import React, { useMemo, useState, useCallback, useEffect, useRef } from "react";
import {
  ArrowCounterClockwise as RotateCcw,
  ArrowsInLineVertical as ChevronsDownUp,
  CaretDown as ChevronDown,
  CaretRight as ChevronRight,
  CaretUpDown as ChevronsUpDown,
  FolderOpen,
  Shield,
  Trash as Trash2,
} from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { TeleFile } from "@/lib/types";
import {
  buildTrashTree,
  collectTrashContainerKeys,
  flattenTrashTree,
  type TrashTreeNode,
} from "@/lib/files/trashTree";
import { FileIcon } from "./FileIcon";
import { FolderIcon } from "./FolderIcon";
import { computeFixedRange, useVirtualScrollState } from "@/hooks/useVirtualWindow";

const TRASH_ROW_HEIGHT = 56;

interface TrashTreeViewProps {
  items: readonly TeleFile[];
  sortBy: string;
  selectedIds: readonly string[];
  selectedIdsSet: ReadonlySet<string>;
  onSetSelectedIds: (ids: string[]) => void;
  onRestoreItem: (file: TeleFile) => void;
  onDeleteItem: (file: TeleFile) => void;
  onRestoreIds: (ids: string[]) => void;
  onDeleteIds: (ids: string[]) => void;
  formatSize: (bytes: unknown) => string;
  formatDate: (timestamp: number) => string;
}

export const TrashTreeView = React.memo(function TrashTreeView({
  items,
  sortBy,
  selectedIds,
  selectedIdsSet,
  onSetSelectedIds,
  onRestoreItem,
  onDeleteItem,
  onRestoreIds,
  onDeleteIds,
  formatSize,
  formatDate,
}: TrashTreeViewProps) {
  const { t } = useTranslation("files");

  const treeRoots = useMemo(
    () => buildTrashTree(items, sortBy),
    [items, sortBy]
  );

  const allContainerKeys = useMemo(
    () => collectTrashContainerKeys(treeRoots),
    [treeRoots]
  );

  const [collapsedKeys, setCollapsedKeys] = useState<Set<string>>(() => new Set());

  // Prune stale collapsed keys when items are restored/deleted.
  useEffect(() => {
    setCollapsedKeys((prev) => {
      if (prev.size === 0) return prev;
      const valid = new Set(allContainerKeys);
      let changed = false;
      const next = new Set<string>();
      for (const k of prev) {
        if (valid.has(k)) next.add(k);
        else changed = true;
      }
      return changed ? next : prev;
    });
  }, [allContainerKeys]);

  const rows = useMemo(
    () => flattenTrashTree(treeRoots, collapsedKeys),
    [treeRoots, collapsedKeys]
  );

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const { scrollTop, viewportHeight } = useVirtualScrollState(scrollRef);
  const virtualRange = useMemo(
    () => computeFixedRange(scrollTop, viewportHeight, rows.length, TRASH_ROW_HEIGHT, 8),
    [scrollTop, viewportHeight, rows.length]
  );
  const visibleRows = useMemo(
    () => rows.slice(virtualRange.start, virtualRange.end),
    [rows, virtualRange.start, virtualRange.end]
  );

  const allRealIds = useMemo(() => items.map((item) => item.id), [items]);
  const allSelected =
    allRealIds.length > 0 && selectedIds.length === allRealIds.length;
  const anyCollapsed = collapsedKeys.size > 0;

  const toggleExpand = useCallback((key: string) => {
    setCollapsedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  }, []);

  const toggleExpandAll = useCallback(() => {
    if (anyCollapsed) {
      setCollapsedKeys(new Set());
    } else {
      setCollapsedKeys(new Set(allContainerKeys));
    }
  }, [anyCollapsed, allContainerKeys]);

  const toggleNodeSelection = useCallback(
    (node: TrashTreeNode) => {
      const ids = node.kind === "file" ? [node.file!.id] : node.descendantIds;
      if (ids.length === 0) return;
      const allInNodeSelected = ids.every((id) => selectedIdsSet.has(id));
      const next = new Set(selectedIds);
      if (allInNodeSelected) {
        for (const id of ids) next.delete(id);
      } else {
        for (const id of ids) next.add(id);
      }
      onSetSelectedIds(Array.from(next));
    },
    [selectedIds, selectedIdsSet, onSetSelectedIds]
  );

  const handleSelectAll = useCallback(
    (checked: boolean) => {
      onSetSelectedIds(checked ? [...allRealIds] : []);
    },
    [allRealIds, onSetSelectedIds]
  );

  return (
    <div
      ref={scrollRef}
      data-testid="trash-tree-view"
      className="flex-1 overflow-y-auto overflow-x-hidden min-h-0 select-none pb-20 md:pb-2 border border-border/80 rounded-2xl bg-card shadow-xs"
    >
      {/* Header */}
      <div className="sticky top-0 z-10 flex items-center gap-2 sm:gap-3 px-3 sm:px-4 py-2.5 border-b border-border/80 bg-muted text-[11px] font-semibold text-muted-foreground">
        <input
          type="checkbox"
          aria-label={t("browser.selectAll", "Select all items")}
          checked={allSelected}
          onChange={(e) => handleSelectAll(e.target.checked)}
          className="h-4.5 w-4.5 sm:h-4 sm:w-4 rounded-sm border-slate-300 dark:border-white/[0.14] text-[#0b57d0] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40 dark:bg-[#161719] transition-colors cursor-pointer shrink-0"
        />
        <span className="flex-1 min-w-0 truncate">{t("browser.columns.name")}</span>
        <span className="hidden md:inline-block w-24 text-right shrink-0">
          {t("browser.columns.fileSize")}
        </span>
        <span className="hidden lg:inline-block w-32 text-right shrink-0">
          {t("browser.columns.lastModified")}
        </span>
        <div className="w-20 sm:w-24 flex items-center justify-end shrink-0">
          {allContainerKeys.length > 0 && (
            <button
              type="button"
              onClick={toggleExpandAll}
              className="inline-flex items-center gap-1 px-1.5 py-1 rounded-md text-[11px] font-medium text-[#444746] dark:text-[#c4c7c5] hover:bg-slate-200/60 dark:hover:bg-white/[0.08] cursor-pointer transition-colors border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
              title={
                anyCollapsed
                  ? t("browser.trashTree.expandAll", "Expand all")
                  : t("browser.trashTree.collapseAll", "Collapse all")
              }
              aria-label={
                anyCollapsed
                  ? t("browser.trashTree.expandAll", "Expand all")
                  : t("browser.trashTree.collapseAll", "Collapse all")
              }
            >
              {anyCollapsed ? (
                <ChevronsUpDown weight="bold" className="h-3.5 w-3.5" />
              ) : (
                <ChevronsDownUp weight="bold" className="h-3.5 w-3.5" />
              )}
            </button>
          )}
        </div>
      </div>

      {/* Tree rows (windowed for large trashes) */}
      <div role="tree" aria-label={t("browser.header.trash")} className="divide-y divide-slate-100/80 dark:divide-white/[0.04]">
        {virtualRange.topSpacer > 0 && (
          <div aria-hidden="true" style={{ height: virtualRange.topSpacer }} />
        )}
        {visibleRows.map(({ node, depth, expanded }) => {
          const isContainer = node.kind !== "file";
          const targetIds = node.kind === "file" ? [node.file!.id] : node.descendantIds;
          const allNodeSelected =
            targetIds.length > 0 && targetIds.every((id) => selectedIdsSet.has(id));
          const someNodeSelected =
            !allNodeSelected && targetIds.some((id) => selectedIdsSet.has(id));
          // Cap visual indent on deep nested folders so mobile rows remain readable.
          const indentPx = Math.min(depth, 6) * 20;

          return (
            <div
              key={node.key}
              role="treeitem"
              aria-level={depth + 1}
              aria-expanded={isContainer ? expanded : undefined}
              aria-selected={allNodeSelected}
              className={cn(
                "group flex items-center gap-2 sm:gap-3 px-3 sm:px-4 h-[56px] min-h-[56px] transition-colors",
                allNodeSelected
                  ? "bg-accent/35"
                  : "hover:bg-muted/70"
              )}
            >
              <input
                type="checkbox"
                aria-label={node.name}
                checked={allNodeSelected}
                ref={(el) => {
                  if (el) el.indeterminate = someNodeSelected;
                }}
                onChange={() => toggleNodeSelection(node)}
                className="h-4.5 w-4.5 sm:h-4 sm:w-4 rounded-sm border-slate-300 dark:border-white/[0.14] text-[#0b57d0] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40 dark:bg-[#161719] transition-colors cursor-pointer shrink-0"
              />

              <div
                className="flex-1 min-w-0 flex items-center gap-1.5 sm:gap-2"
                style={{ paddingLeft: indentPx }}
              >
                {isContainer ? (
                  <button
                    type="button"
                    onClick={() => toggleExpand(node.key)}
                    aria-label={
                      expanded
                        ? t("browser.trashTree.collapseFolder", {
                            name: node.name,
                            defaultValue: `Collapse ${node.name}`,
                          })
                        : t("browser.trashTree.expandFolder", {
                            name: node.name,
                            defaultValue: `Expand ${node.name}`,
                          })
                    }
                    className="relative h-9 w-9 sm:h-6 sm:w-6 before:content-[''] before:absolute before:-inset-1 sm:before:hidden rounded-md flex items-center justify-center text-[#747775] dark:text-[#8e918f] hover:bg-slate-200/70 dark:hover:bg-white/[0.08] cursor-pointer shrink-0 border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                  >
                    {expanded ? (
                      <ChevronDown weight="bold" className="h-3.5 w-3.5" />
                    ) : (
                      <ChevronRight weight="bold" className="h-3.5 w-3.5" />
                    )}
                  </button>
                ) : (
                  <span className="w-9 sm:w-6 shrink-0" aria-hidden="true" />
                )}

                {node.kind === "file" ? (
                  <FileIcon
                    name={node.name}
                    mime={node.file!.mime}
                    size="sm"
                    className="shrink-0"
                  />
                ) : node.kind === "group" ? (
                  <FolderOpen weight="duotone" className="h-4.5 w-4.5 text-[#747775] dark:text-[#8e918f] shrink-0" />
                ) : (
                  <FolderIcon size="sm" className="shrink-0" />
                )}

                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-1.5 min-w-0">
                    {isContainer ? (
                      <button
                        type="button"
                        onClick={() => toggleExpand(node.key)}
                        className={cn(
                          "text-left text-xs sm:text-[13px] truncate cursor-pointer border-0 bg-transparent p-0 focus-visible:outline-none focus-visible:underline",
                          node.isVirtual
                            ? "font-medium text-[#444746] dark:text-[#c4c7c5]"
                            : "font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]"
                        )}
                      >
                        {node.name}
                      </button>
                    ) : (
                      <span className="text-xs sm:text-[13px] font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                        {node.name}
                      </span>
                    )}

                    {node.isBackup && (depth === 0 || node.kind === "file") && (
                      <span className="inline-flex items-center gap-1 px-1.5 py-0.5 rounded-full bg-emerald-500/10 text-emerald-700 dark:text-emerald-300 text-[11px] font-medium shrink-0">
                        <Shield weight="duotone" className="h-2.5 w-2.5" />
                        <span className="hidden sm:inline">
                          {t("browser.trashTree.backupBadge", "Backup")}
                        </span>
                      </span>
                    )}

                    {node.isVirtual && (
                      <span className="hidden sm:inline-flex items-center px-1.5 py-0.5 rounded-full bg-slate-100 dark:bg-white/[0.06] text-[#747775] dark:text-[#8e918f] text-[11px] font-medium shrink-0">
                        {t("browser.trashTree.originalLocation", "Original folder")}
                      </span>
                    )}
                  </div>

                  {isContainer && (
                    <div className="text-[11px] text-[#747775] dark:text-[#8e918f] truncate tabular-nums">
                      {t("browser.trashTree.itemCount", {
                        count: node.fileCount,
                        defaultValue:
                          node.fileCount === 1
                            ? "1 item"
                            : `${node.fileCount} items`,
                      })}
                      {node.totalSize > 0 ? ` · ${formatSize(node.totalSize)}` : ""}
                    </div>
                  )}
                </div>
              </div>

              <span className="hidden md:inline-block w-24 text-right text-xs text-[#444746] dark:text-[#8e918f] tabular-nums shrink-0">
                {node.totalSize > 0 ? formatSize(node.totalSize) : "—"}
              </span>

              <span className="hidden lg:inline-block w-32 text-right text-xs text-[#444746] dark:text-[#8e918f] shrink-0">
                {node.file ? formatDate(node.file.uploadedAt) : "—"}
              </span>

              <div className="w-20 sm:w-24 flex items-center justify-end gap-1 shrink-0">
                <button
                  type="button"
                  onClick={() => {
                    if (node.kind === "group") {
                      onRestoreIds(node.descendantIds);
                    } else {
                      onRestoreItem(node.file!);
                    }
                  }}
                  title={
                    node.kind === "group"
                      ? t("browser.trashTree.restoreAll", "Restore all")
                      : t("menu.restore")
                  }
                  aria-label={
                    node.kind === "group"
                      ? `${t("browser.trashTree.restoreAll", "Restore all")} ${node.name}`
                      : `${t("menu.restore")} ${node.name}`
                  }
                  className="min-h-[36px] min-w-[36px] sm:min-h-[30px] sm:min-w-[30px] rounded-full flex items-center justify-center text-[#0b57d0] dark:text-[#a8c7fa] hover:bg-[#c2e7ff]/50 dark:hover:bg-[#004a77]/50 cursor-pointer transition-colors border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                >
                  <RotateCcw weight="bold" className="h-3.5 w-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => {
                    if (node.kind === "group") {
                      onDeleteIds(node.descendantIds);
                    } else {
                      onDeleteItem(node.file!);
                    }
                  }}
                  title={
                    node.kind === "group"
                      ? t("browser.trashTree.deleteAll", "Delete all permanently")
                      : t("menu.deletePermanently")
                  }
                  aria-label={
                    node.kind === "group"
                      ? `${t("browser.trashTree.deleteAll", "Delete all permanently")} ${node.name}`
                      : `${t("menu.deletePermanently")} ${node.name}`
                  }
                  className="min-h-[36px] min-w-[36px] sm:min-h-[30px] sm:min-w-[30px] rounded-full flex items-center justify-center text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/30 cursor-pointer transition-colors border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-red-500/40"
                >
                  <Trash2 weight="duotone" className="h-3.5 w-3.5" />
                </button>
              </div>
            </div>
          );
        })}
        {virtualRange.bottomSpacer > 0 && (
          <div aria-hidden="true" style={{ height: virtualRange.bottomSpacer }} />
        )}
      </div>
    </div>
  );
});
