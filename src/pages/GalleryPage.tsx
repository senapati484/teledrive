import { useMemo, useRef, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  ArrowLeft,
  Check,
  CheckCircle,
  FolderSimple,
  GridFour,
  GridNine,
  Images,
  Rectangle,
  SquaresFour,
  Star,
  UploadSimple,
} from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { VideoCornerBadge, VideoPlaceholderIcon } from "@/components/files/FilePreviewWell";
import {
  GALLERY_COLUMNS_OPTIONS,
  usePinchGridZoom,
  type GalleryColumns,
} from "@/hooks/usePinchGridZoom";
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

const COLUMN_GRID_CLASSES: Record<GalleryColumns, string> = {
  1: "grid-cols-1 sm:grid-cols-[repeat(auto-fill,minmax(320px,1fr))] gap-3",
  2: "grid-cols-2 sm:grid-cols-[repeat(auto-fill,minmax(220px,1fr))] gap-2",
  3: "grid-cols-3 sm:grid-cols-[repeat(auto-fill,minmax(160px,1fr))] gap-1.5 sm:gap-2",
  4: "grid-cols-4 sm:grid-cols-[repeat(auto-fill,minmax(116px,1fr))] gap-1",
};

const COLUMN_TILE_RADIUS: Record<GalleryColumns, string> = {
  1: "rounded-2xl",
  2: "rounded-xl",
  3: "rounded-lg sm:rounded-xl",
  4: "rounded-md sm:rounded-lg",
};

const COLUMN_ICON: Record<GalleryColumns, typeof Rectangle> = {
  1: Rectangle,
  2: SquaresFour,
  3: GridFour,
  4: GridNine,
};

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
  const [renderLimit, setRenderLimit] = useState(INITIAL_RENDER_LIMIT);
  const gridRegionRef = useRef<HTMLDivElement | null>(null);
  const { columns, setColumns, previewScale, indicatorVisible, isSettling } =
    usePinchGridZoom(gridRegionRef);
  const ActiveDensityIcon = COLUMN_ICON[columns];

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

  const smartAlbums = useMemo(() => albums.filter((a) => a.kind === "smart"), [albums]);
  const folderAlbums = useMemo(() => albums.filter((a) => a.kind === "folder"), [albums]);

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

  const gridColsClass = COLUMN_GRID_CLASSES[columns];
  const tileRadiusClass = COLUMN_TILE_RADIUS[columns];

  return (
    <div className="px-4 pt-4 pb-6 sm:px-6 sm:py-6 space-y-5 select-none">
      {/* Unified Toolbar Header: Title left, inline underline switcher + density toggle right */}
      <div className="flex flex-col sm:flex-row sm:items-end justify-between gap-3 border-b border-border/70">
        <div className="flex items-center gap-2.5 min-w-0 pb-1 sm:pb-3">
          {selectedAlbum && (
            <Button
              variant="ghost"
              size="icon"
              onClick={() => setSelectedAlbumId(null)}
              aria-label={t("gallery.backToAlbums", "Back to albums")}
              className="h-9 w-9 rounded-full shrink-0 cursor-pointer"
            >
              <ArrowLeft weight="bold" className="h-5 w-5" />
            </Button>
          )}
          <div className="flex items-baseline gap-2.5 min-w-0">
            <h1 className="text-xl sm:text-2xl font-semibold tracking-tight text-foreground truncate">
              {selectedAlbum ? selectedAlbum.title : t("gallery.title", "Gallery")}
            </h1>
            <span className="text-xs text-muted-foreground tabular-nums shrink-0">
              {selectedAlbum
                ? t("gallery.itemCount", {
                    count: selectedAlbum.count,
                    defaultValue: selectedAlbum.count === 1 ? "1 item" : "{{count}} items",
                  })
                : activeTab === "albums"
                  ? t("gallery.albumCount", {
                      count: albums.length,
                      defaultValue: albums.length === 1 ? "1 album" : "{{count}} albums",
                    })
                  : t("gallery.itemCount", {
                      count: filteredMedia.length,
                      defaultValue: filteredMedia.length === 1 ? "1 item" : "{{count}} items",
                    })}
            </span>
          </div>
        </div>

        <div className="flex items-center justify-between sm:justify-end gap-2">
          {/* Underline tab bar — visually distinct from floating pill capsules */}
          <div
            role="tablist"
            aria-label={t("gallery.filterLabel", "Gallery filter")}
            className="flex items-center gap-1 overflow-x-auto no-scrollbar"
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
                    "relative px-3 py-2.5 text-[13px] font-medium whitespace-nowrap transition-colors shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring rounded-t-lg",
                    isActive
                      ? "text-primary font-semibold"
                      : "text-muted-foreground hover:text-foreground"
                  )}
                >
                  {tab.label}
                  {isActive && (
                    <span className="absolute left-2 right-2 bottom-0 h-0.5 rounded-full bg-primary" />
                  )}
                </button>
              );
            })}
          </div>

          {(activeTab !== "albums" || selectedAlbum) && filteredMedia.length > 0 && (
            <DropdownMenu>
              <DropdownMenuTrigger asChild>
                <Button
                  variant="ghost"
                  size="icon"
                  aria-label={t("gallery.gridDensity", "Grid layout ({{count}} columns)", {
                    count: columns,
                  })}
                  title={t("gallery.gridDensity", "Grid layout ({{count}} columns)", {
                    count: columns,
                  })}
                  className="h-9 w-9 mb-0.5 rounded-full text-muted-foreground hover:text-foreground hover:bg-muted cursor-pointer shrink-0"
                >
                  <ActiveDensityIcon weight="duotone" className="h-4 w-4" />
                </Button>
              </DropdownMenuTrigger>
              <DropdownMenuContent
                align="end"
                className="w-44 rounded-2xl p-1.5 bg-popover border border-border/80 shadow-xl z-50"
              >
                {GALLERY_COLUMNS_OPTIONS.map((opt) => {
                  const OptionIcon = COLUMN_ICON[opt];
                  const isActive = columns === opt;
                  return (
                    <DropdownMenuItem
                      key={opt}
                      onSelect={() => setColumns(opt, { showIndicator: true })}
                      className={cn(
                        "flex items-center justify-between gap-2 px-3 py-2 min-h-[38px] text-xs font-medium rounded-xl cursor-pointer",
                        isActive
                          ? "bg-accent text-accent-foreground font-semibold"
                          : "text-foreground hover:bg-muted"
                      )}
                    >
                      <span className="flex items-center gap-2.5">
                        <OptionIcon
                          weight={isActive ? "fill" : "duotone"}
                          className="h-4 w-4 shrink-0"
                        />
                        <span>
                          {t("gallery.columnOption", {
                            count: opt,
                            defaultValue: opt === 1 ? "1 column" : "{{count}} columns",
                          })}
                        </span>
                      </span>
                      {isActive && <Check weight="bold" className="h-3.5 w-3.5 shrink-0" />}
                    </DropdownMenuItem>
                  );
                })}
                <DropdownMenuSeparator className="-mx-1.5 my-1 bg-border/70" />
                <p className="px-3 py-1 text-[11px] text-muted-foreground leading-snug select-none">
                  {t("gallery.pinchHint", "Pinch gallery to zoom")}
                </p>
              </DropdownMenuContent>
            </DropdownMenu>
          )}
        </div>
      </div>

      {/* Two-tier Editorial Albums View */}
      {activeTab === "albums" && !selectedAlbum ? (
        albums.length === 0 ? (
          <GalleryEmptyState
            onUpload={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))}
            onOpenFiles={() => navigate("/drive/my-drive")}
          />
        ) : (
          <div className="space-y-7">
            {/* Smart Collections — compact horizontal editorial cards */}
            {smartAlbums.length > 0 && (
              <section className="space-y-3">
                <h2 className="text-xs font-semibold text-muted-foreground tracking-wide">
                  {t("gallery.smartAlbum", "Smart")}
                </h2>
                <div className="grid grid-cols-1 sm:grid-cols-2 lg:grid-cols-4 gap-2.5">
                  {smartAlbums.map((album) => {
                    const cover = getThumbSrc(album.coverFile);
                    return (
                      <button
                        key={album.id}
                        type="button"
                        onClick={() => {
                          setSelectedAlbumId(album.id);
                          setRenderLimit(INITIAL_RENDER_LIMIT);
                        }}
                        className="group flex items-center gap-3 p-2 pr-3.5 rounded-2xl bg-card border border-border/80 hover:border-primary/40 transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <div className="h-14 w-14 rounded-xl overflow-hidden bg-muted shrink-0 flex items-center justify-center">
                          {cover ? (
                            <img
                              src={cover}
                              alt={album.title}
                              loading="lazy"
                              className="w-full h-full object-cover"
                              onError={() => handleThumbError(album.coverFile, cover)}
                            />
                          ) : (
                            <Images weight="duotone" className="h-5 w-5 text-muted-foreground" />
                          )}
                        </div>
                        <div className="min-w-0 flex-1">
                          <p className="text-sm font-medium text-foreground truncate">
                            {album.title}
                          </p>
                          <p className="text-xs text-muted-foreground tabular-nums">
                            {t("gallery.itemCount", {
                              count: album.count,
                              defaultValue: album.count === 1 ? "1 item" : "{{count}} items",
                            })}
                          </p>
                        </div>
                      </button>
                    );
                  })}
                </div>
              </section>
            )}

            {/* Folder Albums — crisp cover grid */}
            {folderAlbums.length > 0 && (
              <section className="space-y-3">
                <h2 className="text-xs font-semibold text-muted-foreground tracking-wide">
                  {t("home.folders.title", "Folders")}
                </h2>
                <div className="grid grid-cols-2 sm:grid-cols-[repeat(auto-fill,minmax(210px,1fr))] gap-3 sm:gap-4">
                  {folderAlbums.map((album) => {
                    const cover = getThumbSrc(album.coverFile);
                    return (
                      <button
                        key={album.id}
                        type="button"
                        onClick={() => {
                          setSelectedAlbumId(album.id);
                          setRenderLimit(INITIAL_RENDER_LIMIT);
                        }}
                        className="group text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring rounded-2xl"
                      >
                        <div className="relative aspect-[4/3] w-full rounded-2xl overflow-hidden bg-muted border border-border/80 group-hover:border-primary/40 transition-colors flex items-center justify-center">
                          {cover ? (
                            <img
                              src={cover}
                              alt={album.title}
                              loading="lazy"
                              className="w-full h-full object-cover transition-transform duration-300 group-hover:scale-[1.03]"
                              onError={() => handleThumbError(album.coverFile, cover)}
                            />
                          ) : (
                            <FolderSimple weight="duotone" className="h-8 w-8 text-muted-foreground/60" />
                          )}
                        </div>
                        <div className="mt-2 flex items-center gap-1.5 min-w-0">
                          <FolderSimple weight="duotone" className="h-3.5 w-3.5 text-muted-foreground shrink-0" />
                          <p className="text-sm font-medium text-foreground truncate">
                            {album.title}
                          </p>
                        </div>
                        <p className="text-xs text-muted-foreground tabular-nums">
                          {t("gallery.itemCount", {
                            count: album.count,
                            defaultValue: album.count === 1 ? "1 item" : "{{count}} items",
                          })}
                        </p>
                      </button>
                    );
                  })}
                </div>
              </section>
            )}
          </div>
        )
      ) : filteredMedia.length === 0 ? (
        <GalleryEmptyState
          onUpload={() => window.dispatchEvent(new Event("teledrive-trigger-upload"))}
          onOpenFiles={() => navigate("/drive/my-drive")}
        />
      ) : (
        <>
          {/* Transient pinch / density indicator pill (outside scaled container so fixed stays centered) */}
          {indicatorVisible && (
            <div
              role="status"
              aria-live="polite"
              className="pointer-events-none fixed top-[calc(var(--safe-area-top,0px)+4.75rem)] md:top-[calc(var(--topbar-height)+var(--safe-area-top,0px)+1rem)] left-1/2 -translate-x-1/2 z-40 px-3.5 py-1.5 rounded-full bg-card/95 border border-border/80 shadow-lg text-xs font-semibold text-foreground tabular-nums animate-fade-in"
            >
              {t("gallery.columnOption", {
                count: columns,
                defaultValue: columns === 1 ? "1 column" : "{{count}} columns",
              })}
            </div>
          )}

          <div
            ref={gridRegionRef}
            className="relative space-y-6 origin-center"
            style={
              previewScale !== 1
                ? { transform: `scale(${previewScale})`, willChange: "transform" }
                : undefined
            }
          >

          {dateGroups.map((group) => (
            <section key={group.key} aria-labelledby={`gallery-group-${group.key}`} className="space-y-2.5">
              {/* Editorial date rule header: label — hairline — count */}
              <div className="sticky top-0 z-10 py-1.5 flex items-center gap-3 bg-surface">
                <h2
                  id={`gallery-group-${group.key}`}
                  className="text-[13px] font-semibold text-foreground shrink-0"
                >
                  {group.label}
                </h2>
                <span className="h-px flex-1 bg-border/70" aria-hidden="true" />
                <span className="text-[11px] font-medium text-muted-foreground tabular-nums shrink-0">
                  {group.items.length}
                </span>
              </div>

              <div
                className={cn(
                  "grid",
                  gridColsClass,
                  isSettling && "animate-gallery-grid-settle"
                )}
              >
                {group.items.map((item) => {
                  const thumb = getThumbSrc(item);
                  const isVideo = isGalleryVideo(item);
                  return (
                    <button
                      key={item.id}
                      data-gallery-item={item.id}
                      type="button"
                      onClick={() => openPreview(item)}
                      aria-label={item.name}
                      className={cn(
                        "group relative aspect-square overflow-hidden bg-muted border border-transparent hover:border-primary/50 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [content-visibility:auto]",
                        tileRadiusClass
                      )}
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
                        <div className={cn("w-full h-full relative flex items-center justify-center bg-muted/75 border border-border/45 p-2", tileRadiusClass)}>
                          {isVideo ? (
                            <VideoPlaceholderIcon className="h-10 w-10 sm:h-11 sm:w-11" />
                          ) : (
                            <Images weight="duotone" className="h-6 w-6 text-muted-foreground" />
                          )}
                          <span className="absolute inset-x-2 bottom-2 text-[11px] text-muted-foreground truncate text-center leading-tight">
                            {item.name}
                          </span>
                        </div>
                      )}

                      {/* Shared bottom-left video pill (only when a thumbnail exists, avoiding double play icon) */}
                      {thumb && isVideo && (
                        <VideoCornerBadge className="absolute bottom-1.5 left-1.5" />
                      )}

                      {item.starred && (
                        <Star weight="fill" className="absolute top-1.5 right-1.5 h-3.5 w-3.5 text-amber-400 drop-shadow-xs" />
                      )}

                      {item.offline && !isVideo && (
                        <span
                          aria-hidden="true"
                          className="absolute bottom-1.5 left-1.5 inline-flex items-center justify-center h-5 w-5 rounded-full bg-black/65 ring-1 ring-white/20"
                        >
                          <CheckCircle weight="fill" className="h-3 w-3 text-emerald-400" />
                        </span>
                      )}

                      {/* Hover filename reveal on desktop pointer devices */}
                      <span className="pointer-events-none hidden sm:block absolute inset-x-0 bottom-0 px-2 py-1.5 text-left text-[11px] text-white truncate bg-gradient-to-t from-black/75 to-transparent opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 transition-opacity">
                        {item.name}
                      </span>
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
        </>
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
      <div className="mx-auto h-14 w-14 rounded-2xl bg-secondary border border-border flex items-center justify-center text-primary">
        <Images weight="duotone" className="h-7 w-7" />
      </div>
      <div className="space-y-1 max-w-sm mx-auto">
        <h2 className="text-base font-semibold text-foreground">
          {t("gallery.emptyTitle", "Your gallery is empty")}
        </h2>
        <p className="text-xs text-muted-foreground leading-relaxed">
          {t(
            "gallery.emptyBody",
            "Photos and videos uploaded anywhere in TeleDrive automatically appear here, organized by date and albums."
          )}
        </p>
      </div>
      <div className="flex items-center justify-center gap-2.5 pt-1">
        <Button
          onClick={onUpload}
          className="rounded-full h-10 px-5 text-xs font-semibold cursor-pointer"
        >
          <UploadSimple weight="bold" className="h-3.5 w-3.5 mr-1.5" />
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
