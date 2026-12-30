import React from "react";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  Archive,
  ArrowBendUpRight,
  ArrowCounterClockwise,
  ArrowSquareOut,
  BoxArrowUp,
  Check,
  CheckCircle,
  DownloadSimple,
  Eye,
  Info,
  NotePencil,
  PencilSimple,
  Star,
  Trash,
} from "@phosphor-icons/react";
import { TeleFile } from "@/lib/types";
import { isEditableFile } from "@/lib/files/editableTypes";
import { useTranslation } from "react-i18next";

interface FileContextMenuProps {
  file: TeleFile;
  children: React.ReactNode;
  onPreview: (file: TeleFile) => void;
  onDownload: (file: TeleFile) => void;
  onOpenInSystemApp?: (file: TeleFile) => void;
  onEdit?: (file: TeleFile) => void;
  onRename: (file: TeleFile) => void;
  onStarToggle: (file: TeleFile) => void;
  onTrash: (file: TeleFile) => void;
  onMoveTo?: (file: TeleFile) => void;
  onDeletePermanently?: (file: TeleFile) => void;
  onArchive?: (file: TeleFile) => void;
  onUnarchive?: (file: TeleFile) => void;
  onOfflineToggle?: (file: TeleFile) => void;
  onGetInfo?: (file: TeleFile) => void;
}

export const FileContextMenu = React.memo(function FileContextMenu({
  file,
  children,
  onPreview,
  onDownload,
  onOpenInSystemApp,
  onEdit,
  onRename,
  onStarToggle,
  onTrash,
  onMoveTo,
  onDeletePermanently,
  onArchive,
  onUnarchive,
  onOfflineToggle,
  onGetInfo,
}: FileContextMenuProps) {
  const { t } = useTranslation("files");
  const isDirectory = file.mime === "inode/directory" || file.mime === "application/x-directory";

  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>{children}</ContextMenuTrigger>
      <ContextMenuContent className="w-52 rounded-2xl p-1.5 bg-popover border border-border/80 shadow-xl z-50">
        {!isDirectory && !file.trashed && !file.archived && (
          <ContextMenuItem
            onClick={() => onPreview(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <Eye weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.preview")}</span>
          </ContextMenuItem>
        )}
        {!isDirectory && !file.trashed && !file.archived && onOpenInSystemApp && (
          <ContextMenuItem
            onClick={() => onOpenInSystemApp(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <ArrowSquareOut weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.openInSystemApp")}</span>
          </ContextMenuItem>
        )}
        {!isDirectory && !file.trashed && !file.archived && onEdit && isEditableFile(file) && (
          <ContextMenuItem
            onClick={() => onEdit(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <NotePencil weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.edit")}</span>
          </ContextMenuItem>
        )}
        {!file.trashed && !file.archived && (
          <ContextMenuItem
            onClick={() => onDownload(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <DownloadSimple weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{isDirectory ? t("menu.downloadAsZip", "Download as ZIP") : t("menu.download")}</span>
          </ContextMenuItem>
        )}
        {!isDirectory && !file.trashed && !file.archived && onOfflineToggle && (
          <ContextMenuItem
            onClick={() => onOfflineToggle(file)}
            className="flex items-center justify-between px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <div className="flex items-center gap-2.5">
              <CheckCircle
                weight={file.offline ? "fill" : "duotone"}
                className={`h-4 w-4 shrink-0 ${file.offline ? "text-emerald-500" : "text-muted-foreground"}`}
              />
              <span>{t("menu.availableOffline")}</span>
            </div>
            {file.offline && <Check weight="bold" className="h-3.5 w-3.5 text-emerald-500 shrink-0" />}
          </ContextMenuItem>
        )}

        {!file.trashed && !file.archived && (
          <ContextMenuItem
            onClick={() => onRename(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <PencilSimple weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.rename")}</span>
          </ContextMenuItem>
        )}

        {onMoveTo && !file.trashed && !file.archived && (
          <ContextMenuItem
            onClick={() => onMoveTo(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <ArrowBendUpRight weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.moveTo")}</span>
          </ContextMenuItem>
        )}

        {!file.trashed && !file.archived && (
          <ContextMenuItem
            onClick={() => onStarToggle(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <Star
              weight={file.starred ? "fill" : "duotone"}
              className={`h-4 w-4 shrink-0 ${file.starred ? "text-amber-400" : "text-muted-foreground"}`}
            />
            <span>{file.starred ? t("menu.removeStar") : t("menu.addStar")}</span>
          </ContextMenuItem>
        )}

        {onGetInfo && (
          <ContextMenuItem
            onClick={() => onGetInfo(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <Info weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
            <span>{t("menu.getInfo", "Get Info")}</span>
          </ContextMenuItem>
        )}

        {/* Archive / Unarchive */}
        {!file.trashed && !file.archived && onArchive && (
          <>
            <ContextMenuSeparator className="-mx-1.5 my-1 bg-border/70" />
            <ContextMenuItem
              onClick={() => onArchive(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
            >
              <Archive weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
              <span>{t("menu.archive")}</span>
            </ContextMenuItem>
          </>
        )}
        {file.archived && onUnarchive && (
          <ContextMenuItem
            onClick={() => onUnarchive(file)}
            className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
          >
            <BoxArrowUp weight="duotone" className="h-4 w-4 text-primary shrink-0" />
            <span>{t("menu.unarchive")}</span>
          </ContextMenuItem>
        )}

        {/* Trash / Restore / Delete Permanently */}
        {file.trashed ? (
          <>
            <ContextMenuSeparator className="-mx-1.5 my-1 bg-border/70" />
            <ContextMenuItem
              onClick={() => onTrash(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-foreground hover:bg-muted focus:bg-muted focus:text-foreground"
            >
              <ArrowCounterClockwise weight="duotone" className="h-4 w-4 text-muted-foreground shrink-0" />
              <span>{t("menu.restore")}</span>
            </ContextMenuItem>
            {onDeletePermanently && (
              <>
                <ContextMenuSeparator className="-mx-1.5 my-1 bg-border/70" />
                <ContextMenuItem
                  onClick={() => onDeletePermanently(file)}
                  className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/20 focus:bg-red-50 dark:focus:bg-red-950/25 focus:text-red-600 dark:focus:text-red-400"
                >
                  <Trash weight="duotone" className="h-4 w-4 shrink-0" />
                  <span>{t("menu.deletePermanently")}</span>
                </ContextMenuItem>
              </>
            )}
          </>
        ) : !file.archived ? (
          <>
            <ContextMenuSeparator className="-mx-1.5 my-1 bg-border/70" />
            <ContextMenuItem
              onClick={() => onTrash(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/20 focus:bg-red-50 dark:focus:bg-red-950/25 focus:text-red-600 dark:focus:text-red-400"
            >
              <Trash weight="duotone" className="h-4 w-4 shrink-0" />
              <span>{t("menu.moveToTrash")}</span>
            </ContextMenuItem>
          </>
        ) : null}
      </ContextMenuContent>
    </ContextMenu>
  );
});
