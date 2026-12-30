import React, { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowBendUpRight as FolderInput,
  CaretDown as ChevronDown,
  CaretRight as ChevronRight,
  CircleNotch as Loader2,
  FolderSimple as Folder,
  FolderSimplePlus as FolderPlus,
  House as Home,
  MagnifyingGlass as Search,
  X,
} from "@phosphor-icons/react";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { cn, normalizeFolderFullPath } from "@/lib/utils";
import type { TeleFile } from "@/lib/types";
import {
  buildFolderTree,
  getDisallowedMoveTargets,
  isSameOrDescendantPath,
  type FolderTreeNode,
} from "@/lib/files/folderOperations";

interface MoveToDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  files: TeleFile[];
  targetItems: TeleFile[];
  isOperating?: boolean;
  onConfirmMove: (
    itemIds: string[],
    destinationPath: string
  ) => Promise<boolean> | Promise<unknown>;
  onCreateFolder: (name: string, parentPath: string) => Promise<TeleFile | null>;
}

function flattenNodes(nodes: FolderTreeNode[]): FolderTreeNode[] {
  const result: FolderTreeNode[] = [];
  const walk = (list: FolderTreeNode[]) => {
    for (const node of list) {
      result.push(node);
      if (node.children.length > 0) walk(node.children);
    }
  };
  walk(nodes);
  return result;
}

export function MoveToDialog({
  open,
  onOpenChange,
  files,
  targetItems,
  isOperating = false,
  onConfirmMove,
  onCreateFolder,
}: MoveToDialogProps) {
  const { t } = useTranslation("files");
  const [selectedPath, setSelectedPath] = useState<string>("/");
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(
    () => new Set(["/"])
  );
  const [searchQuery, setSearchQuery] = useState("");
  const [creatingSubfolder, setCreatingSubfolder] = useState(false);
  const [newSubfolderName, setNewSubfolderName] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const prevOpenRef = useRef(false);
  const treeContainerRef = useRef<HTMLDivElement>(null);

  const targetIds = useMemo(() => targetItems.map((i) => i.id), [targetItems]);
  const folderTree = useMemo(
    () => (open ? buildFolderTree(files) : []),
    [open, files]
  );
  const flatFolders = useMemo(
    () => (open ? flattenNodes(folderTree) : []),
    [open, folderTree]
  );

  const { disallowedPrefixes, currentCommonParent } = useMemo(
    () =>
      open
        ? getDisallowedMoveTargets(files, targetIds)
        : { disallowedPrefixes: [], currentCommonParent: null },
    [open, files, targetIds]
  );

  const isDisallowed = (path: string) =>
    disallowedPrefixes.length > 0 &&
    disallowedPrefixes.some((prefix) => isSameOrDescendantPath(path, prefix));

  // Initialize expansion + highlight only on open transition so live catalog updates don't reset navigation.
  useEffect(() => {
    const wasOpen = prevOpenRef.current;
    prevOpenRef.current = open;
    if (!open || wasOpen) return;
    const initialPath = currentCommonParent ?? "/";
    setSelectedPath(initialPath);
    setSearchQuery("");
    setCreatingSubfolder(false);
    setNewSubfolderName("");
    setSubmitting(false);

    const nextExpanded = new Set<string>(["/"]);
    if (initialPath !== "/") {
      const segments = initialPath.split("/").filter(Boolean);
      let acc = "";
      for (const seg of segments) {
        acc += `/${seg}`;
        nextExpanded.add(acc);
      }
    }
    setExpandedPaths(nextExpanded);
  }, [open, currentCommonParent]);

  const trimmedQuery = searchQuery.trim().toLowerCase();
  const matchingFolders = useMemo(() => {
    if (!trimmedQuery) return [];
    return flatFolders.filter(
      (node) =>
        node.name.toLowerCase().includes(trimmedQuery) ||
        node.path.toLowerCase().includes(trimmedQuery)
    );
  }, [flatFolders, trimmedQuery]);

  // Visible ordered selectable paths for ArrowUp / ArrowDown tree & search navigation.
  const visibleSelectablePaths = useMemo(() => {
    if (trimmedQuery) {
      return matchingFolders.filter((n) => !isDisallowed(n.path)).map((n) => n.path);
    }
    const ordered: string[] = ["/"];
    const walk = (nodes: FolderTreeNode[]) => {
      for (const node of nodes) {
        if (!isDisallowed(node.path)) ordered.push(node.path);
        if (node.children.length > 0 && expandedPaths.has(node.path)) {
          walk(node.children);
        }
      }
    };
    walk(folderTree);
    return ordered;
  }, [trimmedQuery, matchingFolders, folderTree, expandedPaths, disallowedPrefixes]);

  const moveSelectionByStep = (delta: -1 | 1) => {
    if (visibleSelectablePaths.length === 0) return;
    const idx = visibleSelectablePaths.indexOf(selectedPath);
    const nextIdx =
      idx === -1
        ? 0
        : Math.max(0, Math.min(visibleSelectablePaths.length - 1, idx + delta));
    const nextPath = visibleSelectablePaths[nextIdx];
    setSelectedPath(nextPath);
    const escaped =
      typeof CSS !== "undefined" && typeof CSS.escape === "function"
        ? CSS.escape(nextPath)
        : nextPath.replace(/"/g, '\\"');
    const row = treeContainerRef.current?.querySelector<HTMLElement>(
      `[data-folder-path="${escaped}"]`
    );
    row?.focus();
  };

  const toggleExpand = (path: string) => {
    setExpandedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const newFolderParent = isDisallowed(selectedPath) ? "/" : selectedPath;
  const myDriveLabel = t("browser.header.myDrive");
  const newFolderParentLabel =
    newFolderParent === "/"
      ? myDriveLabel
      : newFolderParent.split("/").filter(Boolean).pop() ?? newFolderParent;

  const destinationDisplay =
    selectedPath === "/"
      ? myDriveLabel
      : `${myDriveLabel}${selectedPath.replace(/\//g, " / ")}`;

  const selectedIsDisallowed = isDisallowed(selectedPath);
  const selectedIsCurrent = selectedPath === currentCommonParent;
  const canConfirm =
    targetIds.length > 0 &&
    !submitting &&
    !isOperating &&
    !selectedIsDisallowed &&
    !selectedIsCurrent;

  const handleConfirm = async () => {
    if (!canConfirm) return;
    setSubmitting(true);
    try {
      const ok = await onConfirmMove(targetIds, selectedPath);
      if (ok !== false) {
        onOpenChange(false);
      }
    } finally {
      setSubmitting(false);
    }
  };

  const handleCreateSubfolder = async (e: React.FormEvent) => {
    e.preventDefault();
    const clean = newSubfolderName.trim();
    if (!clean || submitting) return;
    setSubmitting(true);
    try {
      const created = await onCreateFolder(clean, newFolderParent);
      if (created) {
        const createdPath = normalizeFolderFullPath(created.folderPath, created.name);
        setExpandedPaths((prev) => {
          const next = new Set(prev);
          next.add("/");
          if (newFolderParent !== "/") {
            let acc = "";
            for (const seg of newFolderParent.split("/").filter(Boolean)) {
              acc += `/${seg}`;
              next.add(acc);
            }
          }
          next.add(createdPath);
          return next;
        });
        setSelectedPath(createdPath);
        setNewSubfolderName("");
        setCreatingSubfolder(false);
      }
    } finally {
      setSubmitting(false);
    }
  };

  const titleText =
    targetItems.length === 1
      ? t("browser.dialogs.moveTo.titleSingle", {
          defaultValue: 'Move "{{name}}"',
          name: targetItems[0]?.name ?? "",
        })
      : t("browser.dialogs.moveTo.titleMultiple", {
          defaultValue: "Move {{count}} items",
          count: targetItems.length,
        });

  const busy = submitting || isOperating;

  const renderTreeNodes = (nodes: FolderTreeNode[], depth: number) =>
    nodes.map((node) => {
      const disabled = isDisallowed(node.path);
      const isCurrent = node.path === currentCommonParent;
      const isSelected = selectedPath === node.path;
      const hasChildren = node.children.length > 0;
      const isExpanded = expandedPaths.has(node.path);

      return (
        <div key={node.path} role="none">
          <div
            role="treeitem"
            data-folder-path={node.path}
            tabIndex={disabled ? -1 : 0}
            aria-expanded={hasChildren ? isExpanded : undefined}
            aria-selected={isSelected}
            aria-disabled={disabled}
            onClick={() => {
              if (!disabled) setSelectedPath(node.path);
            }}
            onDoubleClick={() => {
              if (!disabled && hasChildren) toggleExpand(node.path);
            }}
            onKeyDown={(e) => {
              if (disabled) return;
              if (e.key === "ArrowDown") {
                e.preventDefault();
                moveSelectionByStep(1);
              } else if (e.key === "ArrowUp") {
                e.preventDefault();
                moveSelectionByStep(-1);
              } else if (e.key === "ArrowRight" && hasChildren && !isExpanded) {
                e.preventDefault();
                toggleExpand(node.path);
              } else if (e.key === "ArrowLeft" && isExpanded) {
                e.preventDefault();
                toggleExpand(node.path);
              } else if (e.key === " ") {
                e.preventDefault();
                setSelectedPath(node.path);
              } else if (e.key === "Enter") {
                e.preventDefault();
                if (!isSelected) {
                  setSelectedPath(node.path);
                } else if (canConfirm) {
                  void handleConfirm();
                }
              }
            }}
            style={{ paddingLeft: `${depth * 18 + 6}px` }}
            className={cn(
              "group flex items-center gap-1.5 pr-2.5 min-h-[38px] sm:min-h-[36px] py-1.5 rounded-lg text-[13px] transition-colors select-none outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40",
              disabled
                ? "opacity-40 cursor-not-allowed text-slate-400 dark:text-slate-500"
                : isSelected
                ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-medium cursor-pointer"
                : "text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#edf2f8] dark:hover:bg-white/[0.06] cursor-pointer"
            )}
          >
            <button
              type="button"
              tabIndex={-1}
              aria-label={hasChildren ? node.name : undefined}
              onClick={(e) => {
                e.stopPropagation();
                if (hasChildren) toggleExpand(node.path);
              }}
              className={cn(
                "relative h-9 w-9 sm:h-6 sm:w-6 before:content-[''] before:absolute before:-inset-1 sm:before:hidden rounded-md flex items-center justify-center shrink-0 border-0 bg-transparent transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40",
                hasChildren
                  ? "text-[#444746] dark:text-[#c4c7c5] hover:bg-black/[0.06] dark:hover:bg-white/[0.1] cursor-pointer"
                  : "opacity-0 pointer-events-none"
              )}
            >
              {hasChildren &&
                (isExpanded ? (
                  <ChevronDown weight="bold" className="h-3.5 w-3.5" />
                ) : (
                  <ChevronRight weight="bold" className="h-3.5 w-3.5" />
                ))}
            </button>
            <Folder weight="duotone"
              className={cn(
                "h-4 w-4 shrink-0 transition-colors",
                isSelected
                  ? "text-[#001d35] dark:text-[#c2e7ff]"
                  : "text-[#5f6368] dark:text-[#9aa0a6]"
              )}
            />
            <span className="truncate flex-1">{node.name}</span>
            {isCurrent && (
              <span
                className={cn(
                  "text-[11px] font-medium px-1.5 py-0.5 rounded-md shrink-0",
                  isSelected
                    ? "bg-[#001d35]/10 text-[#001d35] dark:bg-white/15 dark:text-[#c2e7ff]"
                    : "bg-slate-200/70 text-slate-600 dark:bg-white/[0.08] dark:text-slate-300"
                )}
              >
                {t("browser.dialogs.moveTo.current", "Current")}
              </span>
            )}
          </div>
          {hasChildren && isExpanded && (
            <div role="group">{renderTreeNodes(node.children, depth + 1)}</div>
          )}
        </div>
      );
    });

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="rounded-2xl max-w-md p-5 sm:p-6 gap-4 bg-white dark:bg-[#0e1015] border border-slate-200/90 dark:border-white/[0.08] shadow-2xl">
        <DialogHeader className="gap-1">
          <DialogTitle className="text-[15px] sm:text-base font-semibold tracking-[-0.01em] text-slate-900 dark:text-white flex items-center gap-2 pr-8">
            <FolderInput weight="duotone" className="h-4.5 w-4.5 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
            <span className="truncate">{titleText}</span>
          </DialogTitle>
        </DialogHeader>

        <div className="space-y-2.5">
          {/* Search filter */}
          <div className="relative">
            <Search weight="regular" className="h-3.5 w-3.5 text-slate-400 dark:text-[#8e918f] absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
            <Input
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "ArrowDown") {
                  e.preventDefault();
                  moveSelectionByStep(1);
                }
              }}
              placeholder={t(
                "browser.dialogs.moveTo.searchPlaceholder",
                "Search folders..."
              )}
              aria-label={t(
                "browser.dialogs.moveTo.searchPlaceholder",
                "Search folders..."
              )}
              className="pl-8.5 pr-11 sm:pr-8 h-10 sm:h-9 text-base sm:text-[13px] rounded-xl border-border bg-muted/40 focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/20"
            />
            {searchQuery.length > 0 && (
              <button
                type="button"
                aria-label={t("browser.dialogs.moveTo.clearSearch", "Clear search")}
                onClick={() => setSearchQuery("")}
                className="absolute right-0.5 sm:right-2 top-1/2 -translate-y-1/2 h-9 w-9 sm:h-6 sm:w-6 before:content-[''] before:absolute before:-inset-1 sm:before:hidden rounded-md flex items-center justify-center text-slate-400 hover:text-slate-600 dark:hover:text-slate-200 hover:bg-slate-200/60 dark:hover:bg-white/[0.08] transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
              >
                <X weight="bold" className="h-3.5 w-3.5" />
              </button>
            )}
          </div>

          {/* Folder Tree / Search Results (concentric rounded-lg rows inside rounded-xl panel) */}
          <div
            ref={treeContainerRef}
            role="tree"
            aria-label={titleText}
            className="max-h-60 min-h-[132px] overflow-y-auto rounded-xl border border-border/80 bg-muted/35 p-1.5 space-y-0.5"
          >
            {trimmedQuery ? (
              matchingFolders.length === 0 ? (
                <div className="py-10 text-center text-xs text-slate-500 dark:text-[#8e918f]">
                  {t("browser.dialogs.moveTo.noMatchingFolders", "No matching folders")}
                </div>
              ) : (
                matchingFolders.map((node) => {
                  const disabled = isDisallowed(node.path);
                  const isCurrent = node.path === currentCommonParent;
                  const isSelected = selectedPath === node.path;
                  return (
                    <button
                      key={node.path}
                      type="button"
                      role="treeitem"
                      data-folder-path={node.path}
                      aria-selected={isSelected}
                      disabled={disabled}
                      onClick={() => setSelectedPath(node.path)}
                      onKeyDown={(e) => {
                        if (e.key === "ArrowDown") {
                          e.preventDefault();
                          moveSelectionByStep(1);
                        } else if (e.key === "ArrowUp") {
                          e.preventDefault();
                          moveSelectionByStep(-1);
                        } else if (e.key === "Enter" && isSelected && canConfirm) {
                          e.preventDefault();
                          void handleConfirm();
                        }
                      }}
                      className={cn(
                        "w-full flex items-center gap-2.5 px-2.5 min-h-[42px] py-1.5 rounded-lg text-left text-[13px] transition-colors border-0 outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40",
                        disabled
                          ? "opacity-40 cursor-not-allowed bg-transparent text-slate-400"
                          : isSelected
                          ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-medium cursor-pointer"
                          : "bg-transparent text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#edf2f8] dark:hover:bg-white/[0.06] cursor-pointer"
                      )}
                    >
                      <Folder weight="duotone"
                        className={cn(
                          "h-4 w-4 shrink-0",
                          isSelected
                            ? "text-[#001d35] dark:text-[#c2e7ff]"
                            : "text-[#5f6368] dark:text-[#9aa0a6]"
                        )}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="truncate font-medium leading-tight">
                          {node.name}
                        </div>
                        <div className="truncate text-[11px] opacity-70 leading-tight mt-0.5">
                          {node.path}
                        </div>
                      </div>
                      {isCurrent && (
                        <span
                          className={cn(
                            "text-[11px] font-medium px-1.5 py-0.5 rounded-md shrink-0",
                            isSelected
                              ? "bg-[#001d35]/10 text-[#001d35] dark:bg-white/15 dark:text-[#c2e7ff]"
                              : "bg-slate-200/70 text-slate-600 dark:bg-white/[0.08] dark:text-slate-300"
                          )}
                        >
                          {t("browser.dialogs.moveTo.current", "Current")}
                        </span>
                      )}
                    </button>
                  );
                })
              )
            ) : (
              <>
                <button
                  type="button"
                  role="treeitem"
                  data-folder-path="/"
                  aria-selected={selectedPath === "/"}
                  onClick={() => setSelectedPath("/")}
                  onKeyDown={(e) => {
                    if (e.key === "ArrowDown") {
                      e.preventDefault();
                      moveSelectionByStep(1);
                    } else if (e.key === "Enter" && selectedPath === "/" && canConfirm) {
                      e.preventDefault();
                      void handleConfirm();
                    }
                  }}
                  className={cn(
                    "w-full flex items-center gap-2 px-2.5 min-h-[38px] sm:min-h-[36px] py-1.5 rounded-lg text-left text-[13px] transition-colors border-0 cursor-pointer outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40",
                    selectedPath === "/"
                      ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-medium"
                      : "bg-transparent text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#edf2f8] dark:hover:bg-white/[0.06]"
                  )}
                >
                  <Home weight="duotone"
                    className={cn(
                      "h-4 w-4 shrink-0",
                      selectedPath === "/"
                        ? "text-[#001d35] dark:text-[#c2e7ff]"
                        : "text-[#5f6368] dark:text-[#9aa0a6]"
                    )}
                  />
                  <span className="flex-1 truncate">{myDriveLabel}</span>
                  {currentCommonParent === "/" && (
                    <span
                      className={cn(
                        "text-[11px] font-medium px-1.5 py-0.5 rounded-md shrink-0",
                        selectedPath === "/"
                          ? "bg-[#001d35]/10 text-[#001d35] dark:bg-white/15 dark:text-[#c2e7ff]"
                          : "bg-slate-200/70 text-slate-600 dark:bg-white/[0.08] dark:text-slate-300"
                      )}
                    >
                      {t("browser.dialogs.moveTo.current", "Current")}
                    </span>
                  )}
                </button>
                {folderTree.length > 0 ? (
                  <div role="group" className="space-y-0.5 pt-0.5">
                    {renderTreeNodes(folderTree, 1)}
                  </div>
                ) : (
                  <div className="py-6 text-center text-xs text-slate-400 dark:text-[#8e918f]">
                    {t("browser.dialogs.moveTo.noSubfolders", "No subfolders yet")}
                  </div>
                )}
              </>
            )}
          </div>

          {/* Destination readout: explains why Move is disabled or confirms target path */}
          <div className="flex items-center justify-between gap-2 px-0.5 text-xs min-h-[20px]">
            {selectedIsDisallowed ? (
              <span className="truncate text-amber-700 dark:text-amber-300 font-medium">
                {t(
                  "browser.dialogs.moveTo.cannotMoveIntoSelf",
                  "Cannot move a folder into itself"
                )}
              </span>
            ) : selectedIsCurrent ? (
              <span className="truncate text-slate-500 dark:text-[#8e918f]">
                {t("browser.dialogs.moveTo.alreadyHere", {
                  defaultValue: "Already in {{destination}}",
                  destination: destinationDisplay,
                })}
              </span>
            ) : (
              <span className="truncate text-slate-600 dark:text-slate-300 font-medium">
                {t("browser.dialogs.moveTo.movingTo", {
                  defaultValue: "Moving to {{destination}}",
                  destination: destinationDisplay,
                })}
              </span>
            )}
          </div>

          {/* Inline New Folder form inside picker */}
          {creatingSubfolder && (
            <form
              onSubmit={handleCreateSubfolder}
              className="flex items-center gap-1.5 rounded-xl border border-border/80 bg-muted/40 p-1.5"
            >
              <Input
                value={newSubfolderName}
                onChange={(e) => setNewSubfolderName(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Escape") {
                    e.stopPropagation();
                    setCreatingSubfolder(false);
                    setNewSubfolderName("");
                  }
                }}
                placeholder={t("browser.dialogs.moveTo.newFolderPlaceholder", {
                  defaultValue: "New folder in {{parent}}",
                  parent: newFolderParentLabel,
                })}
                autoFocus
                className="h-8 text-[13px] rounded-lg border-slate-200/80 dark:border-white/[0.08] bg-white dark:bg-[#0e1015] focus-visible:border-[#0b57d0] dark:focus-visible:border-[#a8c7fa] focus-visible:ring-2 focus-visible:ring-[#0b57d0]/18"
              />
              <Button
                type="submit"
                size="sm"
                disabled={!newSubfolderName.trim() || submitting}
                className="h-8 px-3 rounded-lg text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] border-0 cursor-pointer shrink-0"
              >
                {t("browser.dialogs.createFolder.submit")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="icon-sm"
                aria-label={t("browser.dialogs.cancel")}
                onClick={() => {
                  setCreatingSubfolder(false);
                  setNewSubfolderName("");
                }}
                className="h-8 w-8 rounded-lg text-slate-400 hover:text-slate-700 dark:hover:text-slate-200 cursor-pointer shrink-0"
              >
                <X weight="bold" className="h-3.5 w-3.5" />
              </Button>
            </form>
          )}
        </div>

        <DialogFooter className="flex flex-row flex-wrap items-center justify-between gap-2 sm:justify-between pt-0.5">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => setCreatingSubfolder((v) => !v)}
            className="rounded-lg h-9 px-2.5 text-xs font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:bg-[#edf2f8] dark:hover:bg-white/[0.06] cursor-pointer"
          >
            <FolderPlus weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
            {t("browser.dialogs.moveTo.newFolder", "New folder")}
          </Button>

          <div className="flex items-center gap-2 ml-auto">
            <Button
              type="button"
              variant="ghost"
              onClick={() => onOpenChange(false)}
              className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
            >
              {t("browser.dialogs.cancel")}
            </Button>
            <Button
              type="button"
              disabled={!canConfirm}
              onClick={() => void handleConfirm()}
              className="rounded-lg h-9 px-4 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] text-xs font-semibold shadow-xs cursor-pointer border-0 disabled:opacity-45 min-w-[92px]"
            >
              {busy ? (
                <>
                  <Loader2 weight="bold" className="h-3.5 w-3.5 mr-1.5 animate-spin" />
                  {t("browser.dialogs.moveTo.moving", "Moving...")}
                </>
              ) : (
                t("browser.dialogs.moveTo.submit", "Move here")
              )}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
