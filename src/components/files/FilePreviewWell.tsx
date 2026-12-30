import { CheckCircle, Play, Star } from "@phosphor-icons/react";
import { FileIcon } from "@/components/files/FileIcon";
import { FileActionsMenu } from "@/components/files/FileActionsMenu";
import { cn } from "@/lib/utils";
import type { TeleFile } from "@/lib/types";

/**
 * Shared circular Play indicator used whenever a video file has no thumbnail
 * across Home, My Drive, Recent, Search, Backups, and Gallery.
 */
export function VideoPlaceholderIcon({ className }: { className?: string }) {
  return (
    <div
      className={cn(
        "h-11 w-11 rounded-full bg-card border border-border/70 flex items-center justify-center shadow-xs pointer-events-none select-none",
        className
      )}
    >
      <Play weight="fill" className="h-5 w-5 text-primary ml-0.5" />
    </div>
  );
}

/**
 * Shared bottom-left video pill rendered only when a video thumbnail exists,
 * keeping video chrome consistent across Home, FileBrowser, and Gallery.
 */
export function VideoCornerBadge({ className }: { className?: string }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "inline-flex items-center justify-center px-1.5 py-0.5 rounded-full bg-black/65 ring-1 ring-white/20 text-white text-[11px] font-medium leading-none pointer-events-none",
        className
      )}
    >
      <Play weight="fill" className="h-2.5 w-2.5 text-white" />
    </span>
  );
}

interface FilePreviewWellProps {
  file: TeleFile;
  thumbSrc: string | undefined;
  isVideo: boolean;
  onThumbError: (file: TeleFile, badSrc: string) => void;
  className?: string;
}

/**
 * Unobstructed rounded top preview well shared by Home and FileBrowser file cards.
 * Zero overlaid buttons on thumbnails so white PDFs and transparent PNGs stay clean
 * in both Porcelain light and AMOLED dark modes.
 */
export function FilePreviewWell({
  file,
  thumbSrc,
  isVideo,
  onThumbError,
  className,
}: FilePreviewWellProps) {
  return (
    <div
      className={cn(
        "flex-1 mx-1.5 mt-1.5 rounded-xl relative overflow-hidden flex items-center justify-center border border-border/45",
        thumbSrc ? "bg-muted/45" : "bg-muted/75",
        className
      )}
    >
      {thumbSrc ? (
        <img
          src={thumbSrc}
          alt={file.name}
          loading="lazy"
          decoding="async"
          className="w-full h-full object-cover pointer-events-none"
          onError={() => onThumbError(file, thumbSrc)}
        />
      ) : isVideo ? (
        <VideoPlaceholderIcon />
      ) : (
        <div className="w-16 h-20 bg-card rounded-md shadow-xs border border-border/80 p-2 flex flex-col items-center justify-between pointer-events-none select-none">
          <div className="w-full space-y-1 mt-0.5 opacity-40">
            <div className="h-0.5 bg-muted-foreground rounded-full w-full" />
            <div className="h-0.5 bg-muted-foreground rounded-full w-4/5" />
            <div className="h-0.5 bg-muted-foreground rounded-full w-3/5" />
          </div>
          <div className="my-auto py-0.5">
            <FileIcon name={file.name} mime={file.mime} size="md" bare />
          </div>
          <div className="w-full space-y-1 mb-0.5 opacity-30">
            <div className="h-0.5 bg-muted-foreground rounded-full w-full" />
            <div className="h-0.5 bg-muted-foreground rounded-full w-2/3" />
          </div>
        </div>
      )}

      {thumbSrc && isVideo && (
        <VideoCornerBadge className="absolute bottom-1.5 left-1.5" />
      )}
    </div>
  );
}

interface FileCardFooterProps {
  file: TeleFile;
  formattedSize: string;
  formattedDate: string;
  alwaysShowMenu?: boolean;
  onPreview: (file: TeleFile) => void;
  onEdit: (file: TeleFile) => void;
  onDownload: (file: TeleFile) => void;
  onRename: (file: TeleFile) => void;
  onMoveTo?: (file: TeleFile) => void;
  onStarToggle: (file: TeleFile) => void;
  onTrash: (file: TeleFile) => void;
  onDeletePermanently?: (file: TeleFile) => void;
  onArchive: (file: TeleFile) => void;
  onUnarchive: (file: TeleFile) => void;
  onOfflineToggle?: (file: TeleFile) => void;
  onGetInfo?: (file: TeleFile) => void;
}

/**
 * Shared 2-line card footer with blended 3-dot menu, inline Star, and inline offline checkmark.
 */
export function FileCardFooter({
  file,
  formattedSize,
  formattedDate,
  alwaysShowMenu = false,
  onPreview,
  onEdit,
  onDownload,
  onRename,
  onMoveTo,
  onStarToggle,
  onTrash,
  onDeletePermanently,
  onArchive,
  onUnarchive,
  onOfflineToggle,
  onGetInfo,
}: FileCardFooterProps) {
  return (
    <div className="pl-2.5 pr-1 pt-1.5 pb-2 shrink-0">
      <div className="flex items-center justify-between gap-1 min-w-0">
        <p className="text-xs font-medium text-foreground truncate leading-tight flex-1 min-w-0 pointer-events-none">
          {file.name}
        </p>
        <div className="flex items-center gap-0.5 shrink-0">
          {file.starred && (
            <Star weight="fill" className="h-3.5 w-3.5 text-amber-400 shrink-0 pointer-events-none" />
          )}
          <div
            className={cn(
              "shrink-0 transition-opacity",
              alwaysShowMenu
                ? "opacity-100"
                : "opacity-100 sm:opacity-75 sm:group-hover:opacity-100 sm:focus-within:opacity-100"
            )}
            data-no-drag
            onClick={(e) => e.stopPropagation()}
            onKeyDown={(e) => e.stopPropagation()}
          >
            <FileActionsMenu
              file={file}
              triggerClassName="relative h-7 w-7 text-muted-foreground hover:text-foreground hover:bg-muted before:content-[''] before:absolute before:-inset-2 sm:before:hidden"
              onPreview={onPreview}
              onEdit={onEdit}
              onDownload={onDownload}
              onRename={onRename}
              onMoveTo={onMoveTo}
              onStarToggle={onStarToggle}
              onTrash={onTrash}
              onDeletePermanently={onDeletePermanently}
              onArchive={onArchive}
              onUnarchive={onUnarchive}
              onOfflineToggle={onOfflineToggle}
              onGetInfo={onGetInfo}
            />
          </div>
        </div>
      </div>
      <div className="pr-1.5 mt-0.5 flex items-center justify-between gap-2 text-[11px] text-muted-foreground tabular-nums leading-tight pointer-events-none">
        <span className="inline-flex items-center gap-1 min-w-0">
          <span className="truncate">{formattedSize}</span>
          {file.offline && (
            <CheckCircle weight="fill" className="h-3 w-3 text-emerald-500 shrink-0" />
          )}
        </span>
        <span className="truncate shrink-0">{formattedDate}</span>
      </div>
    </div>
  );
}
