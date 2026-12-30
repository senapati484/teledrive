import { useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  Archive,
  ChevronRight,
  Clock,
  CloudCheck,
  CloudUpload,
  FolderOpen,
  HardDrive,
  Images,
  Loader2,
  Send,
  ShieldAlert,
  Star,
  Trash2,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { Progress } from "@/components/ui/progress";
import { FileIcon } from "@/components/files/FileIcon";
import { FolderIcon } from "@/components/files/FolderIcon";
import { formatFileSize } from "@/lib/files/formatSize";
import { SegmentedStorageBar } from "@/components/layout/SegmentedStorageBar";
import { useFileStore } from "@/stores/fileStore";
import { useAuthStore } from "@/stores/authStore";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import { useLicenseStore } from "@/stores/licenseStore";
import { useFileThumbnails } from "@/hooks/useFileThumbnails";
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
  const { t } = useTranslation("drive");
  const navigate = useNavigate();
  const files = useFileStore((s) => s.files);
  const displayName = useAuthStore((s) => s.displayName);
  const backupFolders = useLicenseStore((s) => s.backupFolders);
  const backupActive = useBackupProgressStore((s) => s.active);
  const backupStatus = useBackupProgressStore((s) => s.status);
  const backupUploaded = useBackupProgressStore((s) => s.uploaded);
  const backupTotal = useBackupProgressStore((s) => s.total);
  const backupLastResult = useBackupProgressStore((s) => s.lastResult);

  const breakdown = useMemo(() => computeStorageBreakdown(files), [files]);
  const folderCounts = useMemo(() => computeFolderItemCounts(files), [files]);

  const { recentFiles, topFolders, starredCount, trashCount, hasFromTelegram } = useMemo(() => {
    const visibleFiles: TeleFile[] = [];
    const rootFolders: TeleFile[] = [];
    let starred = 0;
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
      recentFiles: visibleFiles.slice(0, 12),
      topFolders: rootFolders.slice(0, 6),
      starredCount: starred,
      trashCount: trash,
      hasFromTelegram: fromTg,
    };
  }, [files, folderCounts]);

  const { getThumbSrc, handleThumbError } = useFileThumbnails(recentFiles);

  const hasBackupFolders = (backupFolders?.paths?.length ?? 0) > 0;
  const backupFailed =
    backupStatus === "failed" || backupLastResult?.status === "failed" || backupLastResult?.status === "partial";
  const backupProgressPct =
    backupTotal > 0 ? Math.min(100, Math.round((backupUploaded / backupTotal) * 100)) : 20;

  const openPreview = (file: TeleFile) => {
    window.dispatchEvent(new CustomEvent("teledrive-preview-file", { detail: file }));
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
    { label: t("nav.starred", "Starred"), icon: Star, path: "/drive/starred", count: starredCount },
    { label: t("nav.recent", "Recent"), icon: Clock, path: "/drive/recent", count: null },
    { label: t("nav.gallery", "Gallery"), icon: Images, path: "/drive/gallery", count: null },
    ...(hasFromTelegram
      ? [{ label: "From Telegram", icon: Send, path: "/drive/folder/From%20Telegram", count: null }]
      : []),
    { label: t("nav.archived", "Archived"), icon: Archive, path: "/drive/archived", count: null },
    { label: t("nav.trash", "Trash"), icon: Trash2, path: "/drive/trash", count: trashCount },
  ];

  const greetingName = displayName?.trim().split(/\s+/)[0];

  return (
    <div className="px-4 sm:px-6 lg:px-8 py-5 sm:py-6 max-w-5xl mx-auto space-y-6 select-none">
      {/* Page greeting */}
      <div className="flex items-end justify-between gap-4">
        <div className="min-w-0">
          <h1 className="text-2xl sm:text-[26px] font-semibold tracking-tight text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
            {greetingName
              ? t("home.greetingNamed", "Hi, {{name}}", { name: greetingName })
              : t("home.title", "Home")}
          </h1>
          <p className="text-[13px] text-[#444746] dark:text-[#8e918f] mt-0.5">
            {t("home.subtitle", "Everything in your Telegram drive, at a glance.")}
          </p>
        </div>
        <Button
          variant="outline"
          size="sm"
          onClick={() => navigate("/drive/my-drive")}
          className="hidden sm:inline-flex rounded-full h-9 px-4 text-xs font-medium cursor-pointer"
        >
          <HardDrive className="h-3.5 w-3.5 mr-1.5" />
          {t("home.openFiles", "Open files")}
        </Button>
      </div>

      {/* Backup Status Hero Card */}
      <section
        aria-label={t("home.backup.sectionLabel", "Backup status")}
        className={cn(
          "rounded-3xl p-5 sm:p-6 border transition-colors",
          backupFailed
            ? "bg-amber-50/90 border-amber-200/80 dark:bg-amber-950/25 dark:border-amber-700/40"
            : hasBackupFolders && !backupActive
              ? "bg-[#e6f4ea] border-[#ceead6] dark:bg-[#0c1f16] dark:border-[#1e4631]"
              : "bg-[#edf2fc] border-[#d2e3fc] dark:bg-[#0b1829] dark:border-[#1a3454]"
        )}
      >
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
          <div className="flex items-start gap-3.5 min-w-0">
            <div
              className={cn(
                "h-11 w-11 rounded-2xl flex items-center justify-center shrink-0",
                backupFailed
                  ? "bg-amber-100 text-amber-700 dark:bg-amber-900/50 dark:text-amber-300"
                  : hasBackupFolders && !backupActive
                    ? "bg-[#ceead6] text-[#137333] dark:bg-[#163a28] dark:text-[#81c995]"
                    : "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff]"
              )}
            >
              {backupActive ? (
                <Loader2 className="h-5 w-5 animate-spin" />
              ) : backupFailed ? (
                <ShieldAlert className="h-5 w-5" />
              ) : hasBackupFolders ? (
                <CloudCheck className="h-5 w-5" />
              ) : (
                <CloudUpload className="h-5 w-5" />
              )}
            </div>
            <div className="min-w-0 space-y-0.5">
              <h2 className="text-base font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]">
                {backupActive
                  ? t("home.backup.runningTitle", "Backing up to Telegram")
                  : backupFailed
                    ? t("home.backup.attentionTitle", "Backup needs attention")
                    : hasBackupFolders
                      ? t("home.backup.readyTitle", "Backed up")
                      : t("home.backup.setupTitle", "Protect your folders")}
              </h2>
              <p className="text-[13px] text-[#444746] dark:text-[#c4c7c5]">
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
                      ? t("home.backup.readyBody", "{{count}} folder(s) synced directly to your private channel.", {
                          count: backupFolders.paths.length,
                        })
                      : t("home.backup.setupBody", "Choose folders to keep safely mirrored in your private Telegram channel.")}
              </p>
            </div>
          </div>

          <Button
            onClick={() => navigate("/settings?section=backup")}
            className={cn(
              "rounded-full h-10 px-5 text-xs sm:text-[13px] font-semibold shrink-0 cursor-pointer self-start sm:self-center",
              backupFailed
                ? "bg-amber-600 hover:bg-amber-700 text-white"
                : hasBackupFolders && !backupActive
                  ? "bg-white hover:bg-[#f8fafd] text-[#137333] border border-[#b7dfc2] dark:bg-[#163a28] dark:hover:bg-[#1d4b34] dark:text-[#c4f1d2] dark:border-[#24593e]"
                  : "bg-[#0b57d0] hover:bg-[#0842a0] text-white dark:bg-[#a8c7fa] dark:hover:bg-[#8ab4f8] dark:text-[#003258]"
            )}
          >
            {backupActive
              ? t("home.backup.manageCta", "View backup")
              : backupFailed
                ? t("home.backup.reviewCta", "Review backup")
                : hasBackupFolders
                  ? t("home.backup.manageFoldersCta", "Choose folders")
                  : t("home.backup.setupCta", "Choose folders")}
          </Button>
        </div>

        {backupActive && (
          <div className="mt-4">
            <Progress value={backupProgressPct} className="h-1.5" />
          </div>
        )}
      </section>

      {/* Quick access chips */}
      <div className="flex items-center gap-2 overflow-x-auto no-scrollbar pb-0.5">
        {quickChips.map((chip) => {
          const Icon = chip.icon;
          return (
            <button
              key={chip.path}
              type="button"
              onClick={() => navigate(chip.path)}
              className="inline-flex items-center gap-2 h-10 px-4 rounded-full bg-white dark:bg-[#111214] border border-[#e0e3e7] dark:border-white/[0.08] text-[13px] font-medium text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#edf2fc] dark:hover:bg-[#161719] hover:border-[#c2e7ff] dark:hover:border-white/[0.14] transition-colors whitespace-nowrap shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa]"
            >
              <Icon className="h-4 w-4 text-[#0b57d0] dark:text-[#a8c7fa]" />
              <span>{chip.label}</span>
              {typeof chip.count === "number" && chip.count > 0 && (
                <span className="text-[11px] text-[#444746] dark:text-[#8e918f] tabular-nums">
                  {chip.count}
                </span>
              )}
            </button>
          );
        })}
      </div>

      {/* Recent Files Horizontal Strip */}
      <section aria-labelledby="home-recent-heading" className="space-y-3">
        <div className="flex items-center justify-between">
          <h2
            id="home-recent-heading"
            className="text-base font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]"
          >
            {t("home.recent.title", "Recent")}
          </h2>
          <button
            type="button"
            onClick={() => navigate("/drive/recent")}
            className="inline-flex items-center gap-0.5 text-xs font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:underline cursor-pointer"
          >
            <span>{t("home.seeAll", "See all")}</span>
            <ChevronRight className="h-3.5 w-3.5" />
          </button>
        </div>

        {recentFiles.length === 0 ? (
          <div className="p-6 rounded-2xl bg-[#f8fafd] dark:bg-[#111214] border border-dashed border-[#e0e3e7] dark:border-white/[0.09] text-center space-y-2">
            <p className="text-sm font-medium text-[#1f1f1f] dark:text-[#e3e3e3]">
              {t("home.recent.emptyTitle", "No recent files yet")}
            </p>
            <p className="text-xs text-[#444746] dark:text-[#8e918f]">
              {t("home.recent.emptyBody", "Upload photos, videos, or documents to see them here instantly.")}
            </p>
          </div>
        ) : (
          <div className="flex gap-3 overflow-x-auto no-scrollbar snap-x pb-1 -mx-1 px-1">
            {recentFiles.map((file) => {
              const thumb = getThumbSrc(file);
              const isVideo = isGalleryVideo(file);
              return (
                <button
                  key={file.id}
                  type="button"
                  onClick={() => openPreview(file)}
                  className="group w-[124px] sm:w-[144px] shrink-0 snap-start text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] rounded-2xl"
                >
                  <div className="relative aspect-square w-full rounded-2xl overflow-hidden bg-[#f0f4f9] dark:bg-[#111214] border border-[#e0e3e7]/80 dark:border-white/[0.07] flex items-center justify-center group-hover:border-[#0b57d0]/40 dark:group-hover:border-[#a8c7fa]/40 transition-colors">
                    {thumb ? (
                      <img
                        src={thumb}
                        alt={file.name}
                        loading="lazy"
                        className="w-full h-full object-cover"
                        onError={() => handleThumbError(file, thumb)}
                      />
                    ) : (
                      <FileIcon name={file.name} mime={file.mime} size="lg" bare />
                    )}
                    {isVideo && (
                      <span className="absolute bottom-1.5 right-1.5 px-1.5 py-0.5 rounded-md bg-black/70 text-white text-[11px] font-semibold leading-none">
                        {t("home.videoBadge", "Video")}
                      </span>
                    )}
                    {file.starred && (
                      <Star className="absolute top-1.5 right-1.5 h-3.5 w-3.5 fill-amber-400 text-amber-400 drop-shadow-xs" />
                    )}
                  </div>
                  <p className="mt-2 text-xs font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                    {file.name}
                  </p>
                  <p className="text-[11px] text-[#444746] dark:text-[#8e918f] tabular-nums">
                    {formatFileSize(file.size)}
                  </p>
                </button>
              );
            })}
          </div>
        )}
      </section>

      {/* Storage Breakdown Card */}
      <section
        aria-labelledby="home-storage-heading"
        className="p-5 sm:p-6 rounded-3xl bg-white dark:bg-[#111214] border border-[#e0e3e7] dark:border-white/[0.08] space-y-5"
      >
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2
              id="home-storage-heading"
              className="text-sm font-medium text-[#444746] dark:text-[#8e918f]"
            >
              {t("home.storage.title", "Storage")}
            </h2>
            <p className="text-2xl sm:text-3xl font-semibold tracking-tight text-[#1f1f1f] dark:text-[#e3e3e3] tabular-nums mt-0.5">
              {formatFileSize(breakdown.totalBytes)}
            </p>
            <p className="text-xs text-[#444746] dark:text-[#8e918f] tabular-nums mt-0.5">
              {t("home.storage.fileCount", "{{count}} files · Unlimited Telegram Cloud", {
                count: breakdown.totalFiles,
              })}
            </p>
          </div>
          <Button
            variant="ghost"
            size="sm"
            onClick={() => navigate("/settings?section=storage")}
            className="rounded-full text-xs text-[#0b57d0] dark:text-[#a8c7fa] hover:bg-[#edf2fc] dark:hover:bg-white/[0.05] cursor-pointer"
          >
            {t("home.storage.details", "Details")}
          </Button>
        </div>

        <SegmentedStorageBar breakdown={breakdown} variant="full" />
      </section>

      {/* Folders at a glance */}
      {topFolders.length > 0 && (
        <section aria-labelledby="home-folders-heading" className="space-y-3">
          <div className="flex items-center justify-between">
            <h2
              id="home-folders-heading"
              className="text-base font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]"
            >
              {t("home.folders.title", "Folders")}
            </h2>
            <button
              type="button"
              onClick={() => navigate("/drive/my-drive")}
              className="inline-flex items-center gap-0.5 text-xs font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:underline cursor-pointer"
            >
              <span>{t("home.seeAll", "See all")}</span>
              <ChevronRight className="h-3.5 w-3.5" />
            </button>
          </div>

          <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-6 gap-2.5 sm:gap-3">
            {topFolders.map((folder) => {
              const count = folderCounts.get(getFullFolderPath(folder)) ?? 0;
              return (
                <button
                  key={folder.id}
                  type="button"
                  onClick={() => openFolder(folder)}
                  className="group p-3.5 rounded-2xl bg-[#f0f4f9] dark:bg-[#111214] border border-transparent dark:border-white/[0.07] hover:bg-[#e1e7ef] dark:hover:bg-[#161719] hover:border-[#d2e3fc] dark:hover:border-white/[0.12] transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa]"
                >
                  <div className="h-10 w-10 rounded-xl bg-white dark:bg-[#1a1c20] flex items-center justify-center mb-2.5 border border-[#e0e3e7]/60 dark:border-white/[0.05]">
                    {count > 0 ? (
                      <FolderIcon size="sm" className="h-5 w-5 text-[#0b57d0] dark:text-[#a8c7fa]" />
                    ) : (
                      <FolderOpen className="h-5 w-5 text-[#444746] dark:text-[#8e918f]" />
                    )}
                  </div>
                  <p className="text-[13px] font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                    {folder.name}
                  </p>
                  <p className="text-[11px] text-[#444746] dark:text-[#8e918f] tabular-nums mt-0.5">
                    {t("home.folders.itemCount", "{{count}} items", { count })}
                  </p>
                </button>
              );
            })}
          </div>
        </section>
      )}
    </div>
  );
}
