import React from "react";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuSeparator,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Button } from "@/components/ui/button";
import {
  MoreVertical,
  Eye,
  Download,
  Edit2,
  Pencil,
  FolderInput,
  Star,
  Trash2,
  RotateCcw,
  Archive,
  ArchiveRestore,
  CheckCircle,
  Check,
  Info,
} from "lucide-react";
import { TeleFile } from "@/lib/types";
import { cn } from "@/lib/utils";
import { isEditableFile } from "@/lib/files/editableTypes";
import { useTranslation } from "react-i18next";

interface FileActionsMenuProps {
  file: TeleFile;
  onPreview: (file: TeleFile) => void;
  onDownload: (file: TeleFile) => void;
  onEdit?: (file: TeleFile) => void;
  onRename: (file: TeleFile) => void;
  onStarToggle: (file: TeleFile) => void;
  onTrash: (file: TeleFile) => void;
  onMoveTo?: (file: TeleFile) => void;
  /** Called when user clicks "Delete Permanently" in trash mode */
  onDeletePermanently?: (file: TeleFile) => void;
  onArchive?: (file: TeleFile) => void;
  onUnarchive?: (file: TeleFile) => void;
  onOfflineToggle?: (file: TeleFile) => void;
  onGetInfo?: (file: TeleFile) => void;
  triggerClassName?: string;
}

export const FileActionsMenu = React.memo(function FileActionsMenu({
  file,
  onPreview,
  onDownload,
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
  triggerClassName,
}: FileActionsMenuProps) {
  const { t } = useTranslation("files");
  const isDirectory = file.mime === "inode/directory" || file.mime === "application/x-directory";

  return (
    <DropdownMenu>
      <DropdownMenuTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          aria-label={t("menu.moreActions", "More actions")}
          className={cn(
            "h-7.5 w-7.5 sm:h-8 sm:w-8 rounded-full shrink-0 text-[#444746] dark:text-[#c4c7c5] hover:bg-[#e9eef6] dark:hover:bg-[#1f2124] data-[state=open]:bg-[#c2e7ff]/60 dark:data-[state=open]:bg-[#004a77]/60 cursor-pointer transition-colors",
            triggerClassName
          )}
          onClick={(e) => e.stopPropagation()} // Prevent trigger select/click row
        >
          <MoreVertical className="h-3.5 w-3.5 sm:h-4 sm:w-4 text-current" />
        </Button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align="end"
        className="w-52 rounded-2xl p-1.5 bg-white dark:bg-[#141518] border border-slate-200/80 dark:border-white/[0.06] shadow-xl ring-0 z-50"
        onClick={(e) => e.stopPropagation()}
      >
        {/* Group 1: Retrieve Actions (Preview, Edit & Download) */}
        {!file.trashed && !file.archived && (
          <>
            {!isDirectory && (
              <>
                <DropdownMenuItem
                  onClick={() => onPreview(file)}
                  className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
                >
                  <Eye className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
                  <span>{t("menu.preview")}</span>
                </DropdownMenuItem>
                {onEdit && isEditableFile(file) && (
                  <DropdownMenuItem
                    onClick={() => onEdit(file)}
                    className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
                  >
                    <Pencil className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
                    <span>{t("menu.edit")}</span>
                  </DropdownMenuItem>
                )}
              </>
            )}
            <DropdownMenuItem
              onClick={() => onDownload(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <Download className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
              <span>{isDirectory ? t("menu.downloadAsZip", "Download as ZIP") : t("menu.download")}</span>
            </DropdownMenuItem>
            {!isDirectory && onOfflineToggle && (
              <DropdownMenuItem
                onClick={() => onOfflineToggle(file)}
                className="flex items-center justify-between px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
              >
                <div className="flex items-center gap-2.5">
                  <CheckCircle className={cn(
                    "h-4 w-4 shrink-0 transition-colors",
                    file.offline ? "text-emerald-500 fill-emerald-500/20" : "text-[#444746] dark:text-[#c4c7c5]"
                  )} strokeWidth={1.75} />
                  <span>{t("menu.availableOffline")}</span>
                </div>
                {file.offline && <Check className="h-3.5 w-3.5 text-emerald-500 shrink-0" />}
              </DropdownMenuItem>
            )}
            <DropdownMenuSeparator className="-mx-1.5 my-1 bg-slate-200/70 dark:bg-white/[0.06]" />
          </>
        )}

        {/* Group 2: Metadata Modifications (Rename, Move, Star) */}
        {!file.trashed && !file.archived && (
          <>
            <DropdownMenuItem
              onClick={() => onRename(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <Edit2 className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
              <span>{t("menu.rename")}</span>
            </DropdownMenuItem>
            {onMoveTo && (
              <DropdownMenuItem
                onClick={() => onMoveTo(file)}
                className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
              >
                <FolderInput className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
                <span>{t("menu.moveTo")}</span>
              </DropdownMenuItem>
            )}
            <DropdownMenuItem
              onClick={() => onStarToggle(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <Star
                className={cn(
                  "h-4 w-4 shrink-0 transition-colors",
                  file.starred
                    ? "fill-amber-400 text-amber-400"
                    : "text-[#444746] dark:text-[#c4c7c5]"
                )}
                strokeWidth={1.75}
              />
              <span>{file.starred ? t("menu.removeStar") : t("menu.addStar")}</span>
            </DropdownMenuItem>
            {onGetInfo && (
              <DropdownMenuItem
                onClick={() => onGetInfo(file)}
                className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
              >
                <Info className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
                <span>{t("menu.getInfo", "Get Info")}</span>
              </DropdownMenuItem>
            )}
            <DropdownMenuSeparator className="-mx-1.5 my-1 bg-slate-200/70 dark:bg-white/[0.06]" />
          </>
        )}

        {/* Group 3: Archive Operations */}
        {!file.trashed && !file.archived && onArchive && (
          <>
            <DropdownMenuItem
              onClick={() => onArchive(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <Archive className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
              <span>{t("menu.archive")}</span>
            </DropdownMenuItem>
            <DropdownMenuSeparator className="-mx-1.5 my-1 bg-slate-200/70 dark:bg-white/[0.06]" />
          </>
        )}
        {file.archived && onUnarchive && (
          <>
            <DropdownMenuItem
              onClick={() => onUnarchive(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <ArchiveRestore className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
              <span>{t("menu.unarchive")}</span>
            </DropdownMenuItem>
            <DropdownMenuSeparator className="-mx-1.5 my-1 bg-slate-200/70 dark:bg-white/[0.06]" />
          </>
        )}

        {/* Group 4: Trash Operations */}
        {file.trashed ? (
          <>
            <DropdownMenuItem
              onClick={() => onTrash(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-[#1f1f1f] dark:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-[#1f2124]"
            >
              <RotateCcw className="h-4 w-4 text-[#444746] dark:text-[#c4c7c5] shrink-0" strokeWidth={1.75} />
              <span>{t("menu.restore")}</span>
            </DropdownMenuItem>
            {onDeletePermanently && (
              <>
                <DropdownMenuSeparator className="-mx-1.5 my-1 bg-slate-200/70 dark:bg-white/[0.06]" />
                <DropdownMenuItem
                  onClick={() => onDeletePermanently(file)}
                  className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/20"
                >
                  <Trash2 className="h-4 w-4 shrink-0" strokeWidth={1.75} />
                  <span>{t("menu.deletePermanently")}</span>
                </DropdownMenuItem>
              </>
            )}
          </>
        ) : (
          !file.archived && (
            <DropdownMenuItem
              onClick={() => onTrash(file)}
              className="flex items-center gap-2.5 px-3 py-2.5 sm:py-2 min-h-[40px] sm:min-h-0 text-xs font-medium cursor-pointer rounded-xl text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/20"
            >
              <Trash2 className="h-4 w-4 shrink-0" strokeWidth={1.75} />
              <span>{t("menu.moveToTrash")}</span>
            </DropdownMenuItem>
          )
        )}
      </DropdownMenuContent>
    </DropdownMenu>
  );
});
