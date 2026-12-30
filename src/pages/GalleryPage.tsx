import { useMemo, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  ArrowLeft,
  CheckCircle,
  Grid2x2,
  Grid3x3,
  Images,
  Play,
  Star,
  Upload,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { useFileStore } from "@/stores/fileStore";
import { useFileThumbnails } from "@/hooks/useFileThumbnails";
import {
  buildGalleryAlbums,
  groupMediaByDate,
  isGalleryMedia,
  isGalleryPhoto,
  isGalleryVideo,
  type GalleryAlbum,
} from "@/lib/files/storageBreakdown";
import { isBackupItem } from "@/lib/backup/visibility";
import { cn } from "@/lib/utils";
import type { TeleFile } from "@/lib/types";

type GalleryTab = "all" | "photos" | "videos" | "albums";

const INITIAL_RENDER_LIMIT = 240;

export default function GalleryPage() {
  const { t, i18n } = useTranslation("drive");
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const files = useFileStore((s) => s.files);

  const initialTabParam = searchParams.get("tab");
  const initialTab: GalleryTab =
    initialTabParam === "photos" ||
    initialTabParam === "videos" ||
    initialTabParam === "albums"
      ? initialTabParam
      : "all";

  const [activeTab, setActiveTab] = useState<GalleryTab>(initialTab);
  const [selectedAlbumId, setSelectedAlbumId] = useState<string | null>(null);
  const [compactGrid, setCompactGrid] = useState(false);
  const [renderLimit, setRenderLimit] = useState(INITIAL_RENDER_LIMIT);

  const changeTab = (next: GalleryTab) => {
    setActiveTab(next);
    setSelectedAlbumId(null);
    setRenderLimit(INITIAL_RENDER_LIMIT);
    const params = new URLSearchParams(searchParams);
    if (next === "all") params.delete("tab");
    else params.set("tab", next);
    setSearchParams(params, { replace: true });
  };

  const allMedia = useMemo(() => {
    return files
      .filter((f) => isGalleryMedia(f) && !isBackupItem(f))
      .sort((a, b) => (b.uploadedAt || 0) - (a.uploadedAt || 0));
  }, [files]);

  const albums = useMemo(
    () =>
      buildGalleryAlbums(files, {
        videos: t("gallery.albums.videos", "Videos"),
        favorites: t("nav.starred", "Starred"),
        fromTelegram: "From Telegram",
        screenshots: t("gallery.albums.screenshots", "Screenshots"),
        rootPhotos: t("nav.myDrive", "My Drive"),
      }),
    [files, t]
  );

  const selectedAlbum: GalleryAlbum | undefined = useMemo(
    () => (selectedAlbumId ? albums.find((a) => a.id === selectedAlbumId) : undefined),
    [albums, selectedAlbumId]
  );

  const filteredMedia = useMemo(() => {
    if (selectedAlbum) return selectedAlbum.items;
    if (activeTab === "photos") return allMedia.filter(isGalleryPhoto);
    if (activeTab === "videos") return allMedia.filter(isGalleryVideo);
    return allMedia;
  }, [allMedia, activeTab, selectedAlbum]);

  const visibleSlice = useMemo(
    () => filteredMedia.slice(0, renderLimit),
    [filteredMedia, renderLimit]
  );

  const dateGroups = useMemo(
    () =>
      groupMediaByDate(visibleSlice, {
        todayLabel: t("gallery.dates.today", "Today"),
        yesterdayLabel: t("gallery.dates.yesterday", "Yesterday"),
        thisWeekLabel: t("gallery.dates.thisWeek", "This week"),
        earlierLabel: t("gallery.dates.earlier", "Earlier"),
        locale: i18n.language,
      }),
    [visibleSlice, t, i18n.language]
  );

  const albumCoverFiles = useMemo(() => albums.map((a) => a.coverFile), [albums]);
  const thumbTargets = activeTab === "albums" && !selectedAlbum ? albumCoverFiles : visibleSlice;
  const { getThumbSrc, handleThumbError } = useFileThumbnails(thumbTargets);

  const openPreview = (file: TeleFile) => {
    window.dispatchEvent(new CustomEvent("teledrive-preview-file", { detail: file }));
  };

  const tabs: Array<{ id: GalleryTab; label: string }> = [
    { id: "all", label: t("gallery.tabs.all", "All") },
    { id: "photos", label: t("gallery.tabs.photos", "Photos") },
    { id: "videos", label: t("gallery.tabs.videos", "Videos") },
    { id: "albums", label: t("gallery.tabs.albums", "Albums") },
  ];

  const gridColsClass = compactGrid
    ? "grid-cols-4 sm:grid-cols-5 md:grid-cols-6 lg:grid-cols-7 gap-1"
    : "grid-cols-3 sm:grid-cols-4 md:grid-cols-5 lg:grid-cols-6 gap-1.5 sm:gap-2";

  return (
    <div className="px-3 sm:px-6 lg:px-8 py-4 sm:py-6 max-w-6xl mx-auto space-y-5 select-none">
      {/* Header */}
      <div className="flex items-center justify-between gap-3">
        <div className="flex items-center gap-2.5 min-w-0">
          {selectedAlbum && (
            <Button
              variant="ghost"
              size="icon"
              onClick={() => setSelectedAlbumId(null)}
              aria-label={t("gallery.backToAlbums", "Back to albums")}
              className="h-9 w-9 rounded-full shrink-0 cursor-pointer"
            >
              <ArrowLeft className="h-5 w-5" />
            </Button>
          )}
          <div className="min-w-0">
            <h1 className="text-xl sm:text-2xl font-semibold tracking-tight text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
              {selectedAlbum ? selectedAlbum.title : t("gallery.title", "Gallery")}
            </h1>
            <p className="text-xs text-[#444746] dark:text-[#8e918f] tabular-nums">
              {selectedAlbum
                ? t("gallery.itemCount", "{{count}} items", { count: selectedAlbum.count })
                : activeTab === "albums"
                  ? t("gallery.albumCount", "{{count}} albums", { count: albums.length })
                  : t("gallery.itemCount", "{{count}} items", { count: filteredMedia.length })}
            </p>
          </div>
        </div>

        {(activeTab !== "albums" || selectedAlbum) && filteredMedia.length > 0 && (
          <Button
            variant="ghost"
            size="icon"
            onClick={() => setCompactGrid((c) => !c)}
            aria-label={
              compactGrid
                ? t("gallery.comfortableGrid", "Switch to larger thumbnails")
                : t("gallery.compactGrid", "Switch to compact grid")
            }
            title={
              compactGrid
                ? t("gallery.comfortableGrid", "Switch to larger thumbnails")
                : t("gallery.compactGrid", "Switch to compact grid")
            }
            className="h-10 w-10 rounded-full text-[#444746] dark:text-[#c4c7c5] hover:bg-[#f0f4f9] dark:hover:bg-white/[0.06] cursor-pointer shrink-0"
          >
            {compactGrid ? <Grid2x2 className="h-4.5 w-4.5" /> : <Grid3x3 className="h-4.5 w-4.5" />}
          </Button>
        )}
      </div>

      {/* Segmented filter pills */}
      <div
        role="tablist"
        aria-label={t("gallery.filterLabel", "Gallery filter")}
        className="flex items-center gap-1.5 overflow-x-auto no-scrollbar pb-0.5"
      >
        {tabs.map((tab) => {
          const isActive = activeTab === tab.id && !selectedAlbum;
          return (
            <button
              key={tab.id}
              type="button"
              role="tab"
              aria-selected={isActive}
              onClick={() => changeTab(tab.id)}
              className={cn(
                "h-9 px-4 rounded-full text-[13px] font-medium whitespace-nowrap transition-colors shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa]",
                isActive
                  ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff] font-semibold"
                  : "bg-[#f0f4f9] text-[#444746] dark:bg-[#141518] dark:text-[#c4c7c5] hover:bg-[#e1e7ef] dark:hover:bg-[#1c1e22]"
              )}
            >
              {tab.label}
            </button>
          );
        })}
      </div>

      {/* Albums Grid */}
      {activeTab === "albums" && !selectedAlbum ? (
        albums.length === 0 ? (
          <GalleryEmptyState onUpload={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))} onOpenFiles={() => navigate("/drive/my-drive")} />
        ) : (
          <div className="grid grid-cols-2 sm:grid-cols-3 lg:grid-cols-4 gap-3 sm:gap-4">
            {albums.map((album) => {
              const cover = getThumbSrc(album.coverFile);
              return (
                <button
                  key={album.id}
                  type="button"
                  onClick={() => {
                    setSelectedAlbumId(album.id);
                    setRenderLimit(INITIAL_RENDER_LIMIT);
                  }}
                  className="group text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] rounded-2xl"
                >
                  <div className="relative aspect-square w-full rounded-2xl overflow-hidden bg-[#f0f4f9] dark:bg-[#111214] border border-[#e0e3e7]/80 dark:border-white/[0.07] group-hover:border-[#0b57d0]/40 dark:group-hover:border-[#a8c7fa]/40 transition-colors">
                    {cover ? (
                      <img
                        src={cover}
                        alt={album.title}
                        loading="lazy"
                        className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                        onError={() => handleThumbError(album.coverFile, cover)}
                      />
                    ) : (
                      <div className="w-full h-full flex items-center justify-center">
                        <Images className="h-8 w-8 text-[#444746]/50 dark:text-[#8e918f]/50" />
                      </div>
                    )}
                    {album.kind === "smart" && (
                      <span className="absolute top-2 left-2 px-2 py-0.5 rounded-full bg-black/65 text-white text-[11px] font-medium leading-tight">
                        {t("gallery.smartAlbum", "Smart")}
                      </span>
                    )}
                  </div>
                  <p className="mt-2 text-sm font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                    {album.title}
                  </p>
                  <p className="text-xs text-[#444746] dark:text-[#8e918f] tabular-nums">
                    {t("gallery.itemCount", "{{count}} items", { count: album.count })}
                  </p>
                </button>
              );
            })}
          </div>
        )
      ) : filteredMedia.length === 0 ? (
        <GalleryEmptyState onUpload={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))} onOpenFiles={() => navigate("/drive/my-drive")} />
      ) : (
        <div className="space-y-6">
          {dateGroups.map((group) => (
            <section key={group.key} aria-labelledby={`gallery-group-${group.key}`} className="space-y-2">
              <h2
                id={`gallery-group-${group.key}`}
                className="sticky top-0 z-10 py-1.5 -mx-1 px-1 text-[13px] font-semibold text-[#1f1f1f] dark:text-[#e3e3e3] bg-surface"
              >
                {group.label}
              </h2>
              <div className={cn("grid", gridColsClass)}>
                {group.items.map((item) => {
                  const thumb = getThumbSrc(item);
                  const isVideo = isGalleryVideo(item);
                  return (
                    <button
                      key={item.id}
                      type="button"
                      onClick={() => openPreview(item)}
                      aria-label={item.name}
                      className="group relative aspect-square rounded-lg sm:rounded-xl overflow-hidden bg-[#f0f4f9] dark:bg-[#111214] border border-transparent hover:border-[#0b57d0]/50 dark:hover:border-[#a8c7fa]/50 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] [content-visibility:auto]"
                    >
                      {thumb ? (
                        <img
                          src={thumb}
                          alt={item.name}
                          loading="lazy"
                          className="w-full h-full object-cover"
                          onError={() => handleThumbError(item, thumb)}
                        />
                      ) : (
                        <div className="w-full h-full flex flex-col items-center justify-center p-2 text-center gap-1">
                          {isVideo ? (
                            <Play className="h-6 w-6 text-[#7c3aed] dark:text-[#b69df8]" />
                          ) : (
                            <Images className="h-6 w-6 text-[#0b57d0]/60 dark:text-[#8ab4f8]/60" />
                          )}
                          <span className="text-[11px] text-[#444746] dark:text-[#8e918f] line-clamp-2 break-all leading-tight">
                            {item.name}
                          </span>
                        </div>
                      )}
                      {isVideo && (
                        <span className="absolute top-1.5 right-1.5 inline-flex items-center justify-center h-6 w-6 rounded-full bg-black/60 text-white">
                          <Play className="h-3 w-3 fill-white ml-0.5" />
                        </span>
                      )}
                      {item.starred && !isVideo && (
                        <Star className="absolute top-1.5 right-1.5 h-3.5 w-3.5 fill-amber-400 text-amber-400 drop-shadow-xs" />
                      )}
                      {item.offline && (
                        <CheckCircle className="absolute bottom-1.5 left-1.5 h-3.5 w-3.5 text-emerald-400 fill-black/40" />
                      )}
                    </button>
                  );
                })}
              </div>
            </section>
          ))}

          {filteredMedia.length > renderLimit && (
            <div className="flex justify-center pt-2">
              <Button
                variant="outline"
                onClick={() => setRenderLimit((prev) => prev + INITIAL_RENDER_LIMIT)}
                className="rounded-full h-10 px-6 text-xs font-medium cursor-pointer"
              >
                {t("gallery.loadMore", "Load more ({{remaining}} remaining)", {
                  remaining: filteredMedia.length - renderLimit,
                })}
              </Button>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function GalleryEmptyState({
  onUpload,
  onOpenFiles,
}: {
  onUpload: () => void;
  onOpenFiles: () => void;
}) {
  const { t } = useTranslation("drive");
  return (
    <div className="py-16 px-4 text-center space-y-4">
      <div className="mx-auto h-14 w-14 rounded-2xl bg-[#edf2fc] dark:bg-[#111214] border border-[#d2e3fc] dark:border-white/[0.08] flex items-center justify-center text-[#0b57d0] dark:text-[#a8c7fa]">
        <Images className="h-7 w-7" />
      </div>
      <div className="space-y-1 max-w-sm mx-auto">
        <h2 className="text-base font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]">
          {t("gallery.emptyTitle", "Your gallery is empty")}
        </h2>
        <p className="text-xs text-[#444746] dark:text-[#8e918f] leading-relaxed">
          {t(
            "gallery.emptyBody",
            "Photos and videos uploaded anywhere in TeleDrive automatically appear here, organized by date and albums."
          )}
        </p>
      </div>
      <div className="flex items-center justify-center gap-2.5 pt-1">
        <Button
          onClick={onUpload}
          className="rounded-full h-10 px-5 text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] text-white dark:bg-[#a8c7fa] dark:text-[#003258] cursor-pointer"
        >
          <Upload className="h-3.5 w-3.5 mr-1.5" />
          {t("gallery.uploadMedia", "Upload photos")}
        </Button>
        <Button
          variant="outline"
          onClick={onOpenFiles}
          className="rounded-full h-10 px-5 text-xs font-medium cursor-pointer"
        >
          {t("home.openFiles", "Open files")}
        </Button>
      </div>
    </div>
  );
}
