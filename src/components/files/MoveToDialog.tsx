import React, { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ChevronDown,
  ChevronRight,
  Folder,
  FolderInput,
  FolderPlus,
  Home,
  Search,
} from "lucide-react";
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
  onConfirmMove: (itemIds: string[], destinationPath: string) => Promise<boolean> | Promise<unknown>;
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
  const [expandedPaths, setExpandedPaths] = useState<Set<string>>(() => new Set(["/"]));
  const [searchQuery, setSearchQuery] = useState("");
  const [creatingSubfolder, setCreatingSubfolder] = useState(false);
  const [newSubfolderName, setNewSubfolderName] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const prevOpenRef = useRef(false);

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

  const toggleExpand = (path: string) => {
    setExpandedPaths((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  const newFolderParent = isDisallowed(selectedPath) ? "/" : selectedPath;
  const newFolderParentLabel =
    newFolderParent === "/"
      ? t("browser.header.myDrive")
      : newFolderParent.split("/").filter(Boolean).pop() ?? newFolderParent;

  const canConfirm =
    targetIds.length > 0 &&
    !submitting &&
    !isOperating &&
    !isDisallowed(selectedPath) &&
    selectedPath !== currentCommonParent;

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
          defaultValue: "Move \"{{name}}\"",
          name: targetItems[0]?.name ?? "",
        })
      : t("browser.dialogs.moveTo.titleMultiple", {
          defaultValue: "Move {{count}} items",
          count: targetItems.length,
        });

  const renderTreeNodes = (nodes: FolderTreeNode[], depth: number) =>
    nodes.map((node) => {
      const disabled = isDisallowed(node.path);
      const isCurrent = node.path === currentCommonParent;
      const isSelected = selectedPath === node.path;
      const hasChildren = node.children.length > 0;
      const isExpanded = expandedPaths.has(node.path);

      return (
        <div key={node.path}>
          <div
            role="button"
            tabIndex={disabled ? -1 : 0}
            aria-disabled={disabled}
            onClick={() => {
              if (!disabled) setSelectedPath(node.path);
            }}
            onDoubleClick={() => {
              if (!disabled && hasChildren) toggleExpand(node.path);
            }}
            onKeyDown={(e) => {
              if (disabled) return;
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                setSelectedPath(node.path);
              } else if (e.key === "ArrowRight" && hasChildren && !isExpanded) {
                e.preventDefault();
                toggleExpand(node.path);
              } else if (e.key === "ArrowLeft" && isExpanded) {
                e.preventDefault();
                toggleExpand(node.path);
              }
            }}
            style={{ paddingLeft: `${depth * 18 + 8}px` }}
            className={cn(
              "flex items-center gap-1.5 pr-3 py-2 rounded-xl text-xs transition-colors select-none",
              disabled
                ? "opacity-40 cursor-not-allowed text-slate-400 dark:text-slate-500"
                : isSelected
                ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-semibold cursor-pointer"
                : "text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124] cursor-pointer"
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
                "h-5 w-5 rounded-md flex items-center justify-center shrink-0 border-0 bg-transparent",
                hasChildren
                  ? "hover:bg-black/5 dark:hover:bg-white/10 cursor-pointer"
                  : "opacity-0 pointer-events-none"
              )}
            >
              {hasChildren &&
                (isExpanded ? (
                  <ChevronDown className="h-3.5 w-3.5" />
                ) : (
                  <ChevronRight className="h-3.5 w-3.5" />
                ))}
            </button>
            <Folder className="h-4 w-4 shrink-0 text-[#444746] dark:text-[#c4c7c5]" />
            <span className="truncate flex-1">{node.name}</span>
            {isCurrent && (
              <span className="text-[10px] font-medium px-1.5 py-0.5 rounded-md bg-black/5 dark:bg-white/10 text-[#444746] dark:text-[#c4c7c5] shrink-0">
                {t("browser.dialogs.moveTo.current", "Current")}
              </span>
            )}
          </div>
          {hasChildren && isExpanded && renderTreeNodes(node.children, depth + 1)}
        </div>
      );
    });

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="rounded-2xl sm:rounded-3xl max-w-md p-5 sm:p-6 bg-white dark:bg-[#0e1015] border border-slate-200/90 dark:border-white/[0.08] shadow-2xl">
        <DialogHeader>
          <DialogTitle className="text-base sm:text-lg font-bold text-slate-900 dark:text-white flex items-center gap-2 pr-6 truncate">
            <FolderInput className="h-4.5 w-4.5 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
            <span className="truncate">{titleText}</span>
          </DialogTitle>
        </DialogHeader>

        <div className="space-y-3 pt-1">
          {/* Search filter */}
          <div className="relative">
            <Search className="h-3.5 w-3.5 text-slate-400 dark:text-[#8e918f] absolute left-3 top-1/2 -translate-y-1/2 pointer-events-none" />
            <Input
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              placeholder={t("browser.dialogs.moveTo.searchPlaceholder", "Search folders...")}
              className="pl-8.5 h-9.5 text-xs rounded-xl border-slate-200 dark:border-white/[0.08] bg-slate-50/70 dark:bg-[#060709]"
            />
          </div>

          {/* Folder Tree / Search Results */}
          <div className="max-h-64 min-h-40 overflow-y-auto rounded-xl border border-slate-200/80 dark:border-white/[0.06] bg-slate-50/40 dark:bg-[#060709] p-1.5 space-y-0.5">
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
                      disabled={disabled}
                      onClick={() => setSelectedPath(node.path)}
                      className={cn(
                        "w-full flex items-center gap-2 px-3 py-2 rounded-xl text-left text-xs transition-colors border-0",
                        disabled
                          ? "opacity-40 cursor-not-allowed bg-transparent text-slate-400"
                          : isSelected
                          ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-semibold cursor-pointer"
                          : "bg-transparent text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124] cursor-pointer"
                      )}
                    >
                      <Folder className="h-4 w-4 shrink-0 text-[#444746] dark:text-[#c4c7c5]" />
                      <div className="min-w-0 flex-1">
                        <div className="truncate font-medium">{node.name}</div>
                        <div className="truncate text-[10px] opacity-70">{node.path}</div>
                      </div>
                      {isCurrent && (
                        <span className="text-[10px] font-medium px-1.5 py-0.5 rounded-md bg-black/5 dark:bg-white/10 shrink-0">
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
                  onClick={() => setSelectedPath("/")}
                  className={cn(
                    "w-full flex items-center gap-2 px-2.5 py-2 rounded-xl text-left text-xs transition-colors border-0 cursor-pointer",
                    selectedPath === "/"
                      ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-semibold"
                      : "bg-transparent text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
                  )}
                >
                  <Home className="h-4 w-4 shrink-0" />
                  <span className="flex-1 truncate">{t("browser.header.myDrive")}</span>
                  {currentCommonParent === "/" && (
                    <span className="text-[10px] font-medium px-1.5 py-0.5 rounded-md bg-black/5 dark:bg-white/10 shrink-0">
                      {t("browser.dialogs.moveTo.current", "Current")}
                    </span>
                  )}
                </button>
                {folderTree.length > 0 && (
                  <div className="space-y-0.5 pt-0.5">
                    {renderTreeNodes(folderTree, 1)}
                  </div>
                )}
              </>
            )}
          </div>

          {/* Inline New Folder form inside picker */}
          {creatingSubfolder && (
            <form onSubmit={handleCreateSubfolder} className="flex items-center gap-2 pt-0.5">
              <Input
                value={newSubfolderName}
                onChange={(e) => setNewSubfolderName(e.target.value)}
                placeholder={t("browser.dialogs.moveTo.newFolderPlaceholder", {
                  defaultValue: "New folder in {{parent}}",
                  parent: newFolderParentLabel,
                })}
                autoFocus
                className="h-9 text-xs rounded-xl border-slate-200 dark:border-white/[0.08] bg-white dark:bg-[#060709]"
              />
              <Button
                type="submit"
                size="sm"
                disabled={!newSubfolderName.trim() || submitting}
                className="h-9 px-3 rounded-xl text-xs bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-blue-600 dark:hover:bg-blue-500 text-white border-0 cursor-pointer shrink-0"
              >
                {t("browser.dialogs.createFolder.submit")}
              </Button>
              <Button
                type="button"
                variant="ghost"
                size="sm"
                onClick={() => {
                  setCreatingSubfolder(false);
                  setNewSubfolderName("");
                }}
                className="h-9 px-2.5 rounded-xl text-xs cursor-pointer shrink-0"
              >
                {t("browser.dialogs.cancel")}
              </Button>
            </form>
          )}
        </div>

        <DialogFooter className="mt-4 flex flex-wrap items-center justify-between gap-2 sm:justify-between">
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={() => setCreatingSubfolder((v) => !v)}
            className="rounded-xl h-9 px-3 text-xs font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124] cursor-pointer"
          >
            <FolderPlus className="h-3.5 w-3.5 mr-1.5" />
            {t("browser.dialogs.moveTo.newFolder", "New folder")}
          </Button>

          <div className="flex items-center gap-2 ml-auto">
            <Button
              type="button"
              variant="ghost"
              onClick={() => onOpenChange(false)}
              className="rounded-xl h-9.5 px-4 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
            >
              {t("browser.dialogs.cancel")}
            </Button>
            <Button
              type="button"
              disabled={!canConfirm}
              onClick={() => void handleConfirm()}
              className="rounded-xl h-9.5 px-5 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-blue-600 dark:hover:bg-blue-500 text-white text-xs font-semibold shadow-sm cursor-pointer border-0 disabled:opacity-40"
            >
              {t("browser.dialogs.moveTo.submit", "Move here")}
            </Button>
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
