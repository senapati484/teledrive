import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  Archive,
  CaretRight,
  CircleNotch,
  Clock,
  CloudArrowUp,
  CloudCheck,
  HardDrives,
  Images,
  PaperPlaneTilt,
  PushPin,
  ShieldWarning,
  Star,
  Trash,
  UploadSimple,
} from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Progress } from "@/components/ui/progress";
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { FileCardFooter, FilePreviewWell } from "@/components/files/FilePreviewWell";
import { FOLDER_CARD_BASE_CLASS, FolderCardContent } from "@/components/files/FolderCard";
import { formatFileSize } from "@/lib/files/formatSize";
import { formatShortDate } from "@/lib/files/formatDate";
import { SegmentedStorageBar } from "@/components/layout/SegmentedStorageBar";
import { useFileStore } from "@/stores/fileStore";
import { useAuthStore } from "@/stores/authStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import { useLicenseStore } from "@/stores/licenseStore";
import { useFileThumbnails } from "@/hooks/useFileThumbnails";
import { useFileActions } from "@/hooks/useFileActions";
import {
  computeFolderItemCounts,
  computeStorageBreakdown,
  getFullFolderPath,
  isFolderFile,
  isGalleryVideo,
} from "@/lib/files/storageBreakdown";
import { isBackupItem } from "@/lib/backup/visibility";
import { cn } from "@/lib/utils";
import type { TeleFile } from "@/lib/types";

export default function HomePage() {
  const { t, i18n } = useTranslation("drive");
  const { t: tf } = useTranslation("files");
  const navigate = useNavigate();
  const files = useFileStore((s) => s.files);
  const displayName = useAuthStore((s) => s.displayName);
  const backupFolders = useLicenseStore((s) => s.backupFolders);
  const backupActive = useBackupProgressStore((s) => s.active);
  const backupStatus = useBackupProgressStore((s) => s.status);
  const backupUploaded = useBackupProgressStore((s) => s.uploaded);
  const backupTotal = useBackupProgressStore((s) => s.total);
  const backupLastResult = useBackupProgressStore((s) => s.lastResult);

  const {
    renameFile,
    toggleStar,
    moveToTrash,
    archiveFile,
    unarchiveFile,
    toggleOffline,
  } = useFileActions();

  const [renameTarget, setRenameTarget] = useState<TeleFile | null>(null);
  const [renameValue, setRenameValue] = useState("");
  const recentGridRef = useRef<HTMLDivElement | null>(null);
  const [recentMaxItems, setRecentMaxItems] = useState(8);

  const breakdown = useMemo(() => computeStorageBreakdown(files), [files]);
  const folderCounts = useMemo(() => computeFolderItemCounts(files), [files]);

  const {
    recentFiles,
    topFolders,
    starredCount,
    offlineCount,
    trashCount,
    hasFromTelegram,
  } = useMemo(() => {
    const visibleFiles: TeleFile[] = [];
    const rootFolders: TeleFile[] = [];
    let starred = 0;
    let offline = 0;
    let trash = 0;
    let fromTg = false;

    for (let i = 0; i < files.length; i++) {
      const f = files[i];
      if (f.trashed) {
        if (!isBackupItem(f)) trash += 1;
        continue;
      }
      if (f.archived || isBackupItem(f)) continue;
      if (f.starred) starred += 1;
      if (f.offline && !isFolderFile(f)) offline += 1;
      if (f.folderPath === "/From Telegram" || f.name === "From Telegram") fromTg = true;

      if (isFolderFile(f)) {
        if (!f.folderPath || f.folderPath === "/") rootFolders.push(f);
      } else {
        visibleFiles.push(f);
      }
    }

    visibleFiles.sort(
      (a, b) => (b.lastOpenedAt || b.uploadedAt || 0) - (a.lastOpenedAt || a.uploadedAt || 0)
    );
    rootFolders.sort((a, b) => {
      const ca = folderCounts.get(getFullFolderPath(a)) ?? 0;
      const cb = folderCounts.get(getFullFolderPath(b)) ?? 0;
      return cb - ca || a.name.localeCompare(b.name);
    });

    return {
      recentFiles: visibleFiles.slice(0, 20),
      topFolders: rootFolders.slice(0, 6),
      starredCount: starred,
      offlineCount: offline,
      trashCount: trash,
      hasFromTelegram: fromTg,
    };
  }, [files, folderCounts]);

  // Match Home Recent card count to 2 full auto-fill rows on desktop so cards stay
  // uniformly sized across narrow laptops and wide monitors without stretching or orphans.
  useEffect(() => {
    const el = recentGridRef.current;
    if (!el || typeof window === "undefined") return;
    const syncCount = () => {
      const style = window.getComputedStyle(el);
      if (style.display === "grid") {
        const rawCols = style.gridTemplateColumns.trim();
        const parsedCols =
          rawCols && rawCols !== "none" && !rawCols.includes("repeat(")
            ? rawCols.split(/\s+/).filter(Boolean).length
            : 0;
        const gap = Number.parseFloat(style.columnGap) || 14;
        const fallbackCols =
          el.clientWidth > 0
            ? Math.max(1, Math.floor((el.clientWidth + gap) / (210 + gap)))
            : 0;
        const cols = parsedCols > 0 ? parsedCols : fallbackCols;
        if (cols > 0) {
          setRecentMaxItems(Math.min(20, cols * 2));
          return;
        }
      }
      setRecentMaxItems(8);
    };
    syncCount();
    const rafId = window.requestAnimationFrame(syncCount);
    window.addEventListener("resize", syncCount);
    const observer =
      typeof ResizeObserver !== "undefined" ? new ResizeObserver(syncCount) : null;
    observer?.observe(el);
    return () => {
      window.cancelAnimationFrame(rafId);
      window.removeEventListener("resize", syncCount);
      observer?.disconnect();
    };
  }, [recentFiles.length]);

  const { getThumbSrc, handleThumbError } = useFileThumbnails(recentFiles);

  const hasBackupFolders = (backupFolders?.paths?.length ?? 0) > 0;
  const backupFailed =
    backupStatus === "failed" ||
    backupLastResult?.status === "failed" ||
    backupLastResult?.status === "partial";
  const backupProgressPct =
    backupTotal > 0 ? Math.min(100, Math.round((backupUploaded / backupTotal) * 100)) : 20;

  const openPreview = (file: TeleFile) => {
    window.dispatchEvent(new CustomEvent("teledrive-preview-file", { detail: file }));
  };

  const handleEdit = (file: TeleFile) => {
    window.dispatchEvent(new CustomEvent("teledrive-edit-file", { detail: file }));
  };

  const handleDownload = (file: TeleFile) => {
    window.dispatchEvent(new CustomEvent("teledrive-download-file", { detail: file }));
  };

  const openRename = (file: TeleFile) => {
    setRenameTarget(file);
    setRenameValue(file.name);
  };

  const submitRename = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!renameTarget) return;
    const trimmed = renameValue.trim();
    if (!trimmed || trimmed === renameTarget.name) {
      setRenameTarget(null);
      return;
    }
    await renameFile(renameTarget.id, trimmed);
    setRenameTarget(null);
  };

  const openFolder = (folder: TeleFile) => {
    const full = getFullFolderPath(folder);
    const encoded = full
      .split("/")
      .filter(Boolean)
      .map(encodeURIComponent)
      .join("/");
    navigate(`/drive/folder/${encoded}`);
  };

  const quickChips = [
    { label: t("nav.myDrive", "My Drive"), icon: HardDrives, path: "/drive/my-drive", count: null },
    { label: t("nav.gallery", "Gallery"), icon: Images, path: "/drive/gallery", count: null },
    { label: t("nav.starred", "Starred"), icon: Star, path: "/drive/starred", count: starredCount },
    { label: t("nav.recent", "Recent"), icon: Clock, path: "/drive/recent", count: null },
    ...(hasFromTelegram
      ? [{ label: "From Telegram", icon: PaperPlaneTilt, path: "/drive/folder/From%20Telegram", count: null }]
      : []),
    { label: t("nav.archived", "Archived"), icon: Archive, path: "/drive/archived", count: null },
    { label: t("nav.trash", "Trash"), icon: Trash, path: "/drive/trash", count: trashCount },
  ];

  const greetingName = displayName?.trim().split(/\s+/)[0];

  return (
    <div className="px-4 pt-4 pb-6 sm:px-6 sm:py-6 space-y-5 sm:space-y-6 select-none">
      {/* Header row — shared horizontal datum & hairline across every Drive view */}
      <div className="flex flex-wrap items-center justify-between gap-4 pb-3 border-b border-border/70">
        <div className="min-w-0">
          <h1 className="text-xl sm:text-2xl font-semibold tracking-tight text-foreground truncate">
            {greetingName
              ? t("home.greetingNamed", "Hi, {{name}}", { name: greetingName })
              : t("home.title", "Home")}
          </h1>
          <p className="text-[13px] text-muted-foreground mt-0.5 tabular-nums">
            {t("home.subtitle", "Everything in your Telegram drive, at a glance.")}
          </p>
        </div>

        <div className="hidden sm:flex items-center gap-2 shrink-0">
          <Button
            variant="outline"
            size="sm"
            onClick={() => navigate("/drive/my-drive")}
            className="rounded-full h-9 px-4 text-xs font-medium cursor-pointer"
          >
            <HardDrives weight="duotone" className="h-4 w-4 mr-1.5" />
            {t("home.openFiles", "Open files")}
          </Button>
          <Button
            size="sm"
            onClick={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))}
            className="rounded-full h-9 px-4 text-xs font-semibold cursor-pointer"
          >
            <UploadSimple weight="bold" className="h-3.5 w-3.5 mr-1.5" />
            {t("newMenu.fileUpload", "File upload")}
          </Button>
        </div>
      </div>

      {/* Desktop 2-column asymmetric Bento workspace (stacks naturally on mobile) */}
      <div className="grid grid-cols-1 lg:grid-cols-[minmax(0,1fr)_320px] xl:grid-cols-[minmax(0,1fr)_348px] gap-6 items-start">
        {/* Primary Work Plane */}
        <div className="min-w-0 space-y-6">
          {/* Quick access filter strip */}
          <div className="flex items-center gap-2 overflow-x-auto no-scrollbar sm:flex-wrap sm:overflow-visible pb-0.5">
            {quickChips.map((chip) => {
              const Icon = chip.icon;
              return (
                <button
                  key={chip.path}
                  type="button"
                  onClick={() => navigate(chip.path)}
                  className="inline-flex items-center gap-2 h-9 px-3.5 rounded-full bg-muted/80 hover:bg-accent/55 border border-border/70 text-[13px] font-medium text-foreground transition-colors whitespace-nowrap shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                >
                  <Icon weight="duotone" className="h-4 w-4 text-muted-foreground" />
                  <span>{chip.label}</span>
                  {typeof chip.count === "number" && chip.count > 0 && (
                    <span className="text-[11px] text-muted-foreground tabular-nums">
                      {chip.count}
                    </span>
                  )}
                </button>
              );
            })}
          </div>

          {/* Recent Activity Shelf — Unified rounded media/doc cards with top-right 3-dot menu */}
          <section aria-labelledby="home-recent-heading" className="space-y-3">
            <div className="flex items-center justify-between gap-2">
              <h2
                id="home-recent-heading"
                className="text-sm font-semibold text-foreground"
              >
                {t("home.recent.title", "Recent")}
              </h2>
              <button
                type="button"
                onClick={() => navigate("/drive/recent")}
                className="inline-flex items-center gap-0.5 text-xs font-medium text-primary hover:underline cursor-pointer"
              >
                <span>{t("home.seeAll", "See all")}</span>
                <CaretRight weight="bold" className="h-3.5 w-3.5" />
              </button>
            </div>

            {recentFiles.length === 0 ? (
              <div className="p-8 rounded-2xl bg-muted/45 border border-dashed border-border text-center space-y-3">
                <p className="text-sm font-medium text-foreground">
                  {t("home.recent.emptyTitle", "No recent files yet")}
                </p>
                <p className="text-xs text-muted-foreground max-w-sm mx-auto">
                  {t("home.recent.emptyBody", "Upload photos, videos, or documents to see them here instantly.")}
                </p>
                <Button
                  size="sm"
                  onClick={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))}
                  className="rounded-full h-9 px-4 text-xs font-semibold cursor-pointer"
                >
                  <UploadSimple weight="bold" className="h-3.5 w-3.5 mr-1.5" />
                  {t("newMenu.fileUpload", "File upload")}
                </Button>
              </div>
            ) : (
              <div
                ref={recentGridRef}
                className="flex gap-3 overflow-x-auto no-scrollbar snap-x pb-1 -mx-1 px-1 lg:grid lg:grid-cols-[repeat(auto-fill,minmax(210px,1fr))] lg:gap-3.5 lg:overflow-visible lg:mx-0 lg:px-0"
              >
                {recentFiles.slice(0, recentMaxItems).map((file) => {
                  const thumb = getThumbSrc(file);
                  const isVideo = isGalleryVideo(file);
                  const dateLabel = formatShortDate(file.uploadedAt, i18n.language);
                  return (
                    <div
                      key={file.id}
                      role="button"
                      tabIndex={0}
                      onClick={() => openPreview(file)}
                      onKeyDown={(e) => {
                        if (e.key === "Enter" || e.key === " ") {
                          e.preventDefault();
                          openPreview(file);
                        }
                      }}
                      className="group relative flex flex-col w-[210px] lg:w-auto h-48 sm:h-52 shrink-0 snap-start rounded-2xl bg-card border border-border/85 hover:border-border hover:shadow-md overflow-hidden text-left transition-[background-color,border-color,box-shadow] duration-150 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      {/* Shared unobstructed top preview well */}
                      <FilePreviewWell
                        file={file}
                        thumbSrc={thumb}
                        isVideo={isVideo}
                        onThumbError={handleThumbError}
                      />

                      {/* Shared 2-line bottom footer with blended 3-dot actions menu */}
                      <FileCardFooter
                        file={file}
                        formattedSize={formatFileSize(file.size)}
                        formattedDate={dateLabel}
                        onPreview={openPreview}
                        onEdit={handleEdit}
                        onDownload={handleDownload}
                        onRename={openRename}
                        onStarToggle={toggleStar}
                        onTrash={moveToTrash}
                        onArchive={archiveFile}
                        onUnarchive={unarchiveFile}
                        onOfflineToggle={toggleOffline}
                      />
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          {/* Horizontal Google Drive-style Folder Pills */}
          {topFolders.length > 0 && (
            <section aria-labelledby="home-folders-heading" className="space-y-3">
              <div className="flex items-center justify-between gap-2">
                <h2
                  id="home-folders-heading"
                  className="text-sm font-semibold text-foreground"
                >
                  {t("home.folders.title", "Folders")}
                </h2>
                <button
                  type="button"
                  onClick={() => navigate("/drive/my-drive")}
                  className="inline-flex items-center gap-0.5 text-xs font-medium text-primary hover:underline cursor-pointer"
                >
                  <span>{t("home.seeAll", "See all")}</span>
                  <CaretRight weight="bold" className="h-3.5 w-3.5" />
                </button>
              </div>

              <div className="grid grid-cols-1 min-[360px]:grid-cols-2 sm:grid-cols-[repeat(auto-fill,minmax(224px,1fr))] gap-2.5 sm:gap-3">
                {topFolders.map((folder) => {
                  const count = folderCounts.get(getFullFolderPath(folder)) ?? 0;
                  return (
                    <button
                      key={folder.id}
                      type="button"
                      onClick={() => openFolder(folder)}
                      className={cn(
                        FOLDER_CARD_BASE_CLASS,
                        "bg-muted hover:bg-[#e1e7ef] dark:hover:bg-[#1a1c20] text-foreground text-left pr-3"
                      )}
                    >
                      <FolderCardContent
                        name={folder.name}
                        itemCount={count}
                        itemCountLabel={t("home.folders.itemCount", {
                          count,
                          defaultValue: count === 1 ? "1 item" : "{{count}} items",
                        })}
                      />
                    </button>
                  );
                })}
              </div>
            </section>
          )}
        </div>

        {/* Right Vault Rail — Private Channel Health & Storage Composition */}
        <aside className="space-y-4">
          <section
            aria-label={t("home.backup.sectionLabel", "Backup status")}
            className={cn(
              "rounded-2xl p-4 sm:p-5 border space-y-4",
              backupFailed
                ? "bg-amber-50/70 border-amber-200/80 dark:bg-amber-950/20 dark:border-amber-700/40"
                : "bg-secondary/75 border-border/80 dark:bg-card"
            )}
          >
            <div className="flex items-start gap-3">
              <div
                className={cn(
                  "h-10 w-10 rounded-xl flex items-center justify-center shrink-0 border",
                  backupFailed
                    ? "bg-amber-100 text-amber-800 border-amber-200 dark:bg-amber-900/40 dark:text-amber-300 dark:border-amber-700/40"
                    : "bg-card text-primary border-border/80"
                )}
              >
                {backupActive ? (
                  <CircleNotch weight="bold" className="h-5 w-5 animate-spin" />
                ) : backupFailed ? (
                  <ShieldWarning weight="duotone" className="h-5 w-5" />
                ) : hasBackupFolders ? (
                  <CloudCheck weight="duotone" className="h-5 w-5" />
                ) : (
                  <CloudArrowUp weight="duotone" className="h-5 w-5" />
                )}
              </div>
              <div className="min-w-0 space-y-0.5 flex-1">
                <h2 className="text-sm font-semibold text-foreground leading-snug">
                  {backupActive
                    ? t("home.backup.runningTitle", "Backing up to Telegram")
                    : backupFailed
                      ? t("home.backup.attentionTitle", "Backup needs attention")
                      : hasBackupFolders
                        ? t("home.backup.readyTitle", "Backed up")
                        : t("home.backup.setupTitle", "Protect your folders")}
                </h2>
                <p className="text-xs text-muted-foreground leading-relaxed">
                  {backupActive
                    ? backupTotal > 0
                      ? t("home.backup.runningBody", "{{uploaded}} of {{total}} files uploaded", {
                          uploaded: backupUploaded,
                          total: backupTotal,
                        })
                      : t("home.backup.scanningBody", "Checking your backup folders for changes.")
                    : backupFailed
                      ? t("home.backup.attentionBody", "Some files could not be uploaded. Review your backup settings.")
                      : hasBackupFolders
                        ? t("home.backup.readyBody", {
                            count: backupFolders.paths.length,
                            defaultValue:
                              backupFolders.paths.length === 1
                                ? "1 folder synced directly to your private channel."
                                : "{{count}} folders synced directly to your private channel.",
                          })
                        : t("home.backup.setupBody", "Choose folders to keep safely mirrored in your private Telegram channel.")}
                </p>
              </div>
            </div>

            {backupActive && <Progress value={backupProgressPct} className="h-1.5" />}

            <div className="flex items-center justify-between gap-2 pt-3 border-t border-border/60 text-xs text-muted-foreground tabular-nums">
              <span className="inline-flex items-center gap-1.5 min-w-0 truncate">
                <span
                  className={cn(
                    "h-2 w-2 rounded-full shrink-0",
                    backupActive
                      ? "bg-primary animate-pulse"
                      : backupFailed
                        ? "bg-amber-500"
                        : hasBackupFolders
                          ? "bg-[#1e8e3e] dark:bg-[#81c995]"
                          : "bg-muted-foreground/50"
                  )}
                />
                <span className="truncate">
                  {backupActive
                    ? t("home.backup.statusRunning", "In progress")
                    : backupFailed
                      ? t("home.backup.statusAttention", "Needs attention")
                      : hasBackupFolders
                        ? t("home.backup.statusActive", "Active")
                        : t("home.backup.statusOff", "Not set up")}
                </span>
              </span>
              {offlineCount > 0 && (
                <span className="inline-flex items-center gap-1 shrink-0">
                  <PushPin weight="duotone" className="h-3 w-3" />
                  {t("home.offlineCount", { count: offlineCount, defaultValue: "{{count}} offline" })}
                </span>
              )}
              <button
                type="button"
                onClick={() => navigate("/settings?section=backup")}
                className="font-medium text-primary hover:underline cursor-pointer shrink-0"
              >
                {backupActive
                  ? t("home.backup.manageCta", "View backup")
                  : backupFailed
                    ? t("home.backup.reviewCta", "Review backup")
                    : t("home.backup.manageFoldersCta", "Choose folders")}
              </button>
            </div>
          </section>

          <section
            aria-labelledby="home-storage-heading"
            className="p-4 sm:p-5 rounded-2xl bg-card border border-border/80 space-y-4"
          >
            <div className="flex items-baseline justify-between gap-2">
              <h2
                id="home-storage-heading"
                className="text-sm font-semibold text-foreground"
              >
                {t("home.storage.title", "Storage")}
              </h2>
              <button
                type="button"
                onClick={() => navigate("/settings?section=storage")}
                className="text-xs font-medium text-primary hover:underline cursor-pointer shrink-0"
              >
                {t("home.storage.details", "Details")}
              </button>
            </div>

            <div className="flex items-baseline justify-between gap-2 text-xs tabular-nums">
              <span className="font-semibold text-foreground text-sm">
                {formatFileSize(breakdown.totalBytes)}
              </span>
              <span className="text-muted-foreground">
                {t("home.storage.fileCount", {
                  count: breakdown.totalFiles,
                  defaultValue:
                    breakdown.totalFiles === 1
                      ? "1 file · Unlimited Telegram Cloud"
                      : "{{count}} files · Unlimited Telegram Cloud",
                })}
              </span>
            </div>

            <SegmentedStorageBar breakdown={breakdown} variant="full" />
          </section>
        </aside>
      </div>

      {/* Inline Rename Dialog for Home Recent card 3-dot menu */}
      <Dialog
        open={Boolean(renameTarget)}
        onOpenChange={(open) => {
          if (!open) setRenameTarget(null);
        }}
      >
        <DialogContent className="max-w-sm">
          <form onSubmit={submitRename} className="space-y-4">
            <DialogHeader>
              <DialogTitle>{tf("menu.rename", "Rename")}</DialogTitle>
            </DialogHeader>
            <Input
              autoFocus
              aria-label={tf("browser.dialogs.rename.placeholder", "New name")}
              value={renameValue}
              onChange={(e) => setRenameValue(e.target.value)}
            />
            <DialogFooter>
              <Button
                type="button"
                variant="ghost"
                onClick={() => setRenameTarget(null)}
                className="cursor-pointer"
              >
                {tf("browser.dialogs.rename.cancel", "Cancel")}
              </Button>
              <Button
                type="submit"
                disabled={!renameValue.trim() || renameValue.trim() === renameTarget?.name}
                className="cursor-pointer"
              >
                {tf("browser.dialogs.rename.save", "Save")}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
    </div>
  );
}
