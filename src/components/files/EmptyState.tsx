import React from "react";
import { useTranslation } from "react-i18next";
import {
  Archive,
  ClockCounterClockwise,
  Folder,
  FolderOpen,
  FolderPlus,
  FolderSimplePlus,
  ShieldCheck,
  Star,
  Trash,
  UploadSimple,
} from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";

export interface EmptyStateProps {
  mode: "drive" | "starred" | "recent" | "trash" | "archived" | "search" | "backups";
  folderPath?: string;
  searchQuery?: string;
  onUploadFiles?: () => void;
  onUploadFolder?: () => void;
  onCreateFolder?: () => void;
}

export const EmptyState = React.memo(function EmptyState({
  mode,
  folderPath = "/",
  searchQuery = "",
  onUploadFiles,
  onUploadFolder,
  onCreateFolder,
}: EmptyStateProps) {
  const { t } = useTranslation("files");

  let title = t("browser.emptyState.drive.title");
  let subtitle = t("browser.emptyState.drive.subtitle");
  let Icon = FolderOpen;

  if (mode === "starred") {
    title = t("browser.emptyState.starred.title");
    subtitle = t("browser.emptyState.starred.subtitle");
    Icon = Star;
  } else if (mode === "recent") {
    title = t("browser.emptyState.recent.title");
    subtitle = t("browser.emptyState.recent.subtitle");
    Icon = ClockCounterClockwise;
  } else if (mode === "trash") {
    title = t("browser.emptyState.trash.title");
    subtitle = t("browser.emptyState.trash.subtitle");
    Icon = Trash;
  } else if (mode === "archived") {
    title = t("browser.emptyState.archived.title");
    subtitle = t("browser.emptyState.archived.subtitle");
    Icon = Archive;
  } else if (mode === "search") {
    title = t("browser.emptyState.search.title");
    subtitle = t("browser.emptyState.search.subtitle", { query: searchQuery });
    Icon = FolderOpen;
  } else if (mode === "backups") {
    title = t("browser.emptyState.backups.title");
    subtitle = t("browser.emptyState.backups.subtitle");
    Icon = ShieldCheck;
  } else if (folderPath !== "/") {
    title = t("browser.emptyState.folder.title");
    subtitle = t("browser.emptyState.folder.subtitle");
    Icon = Folder;
  }

  return (
    <div className="flex-1 flex flex-col items-center justify-center py-16 px-4 text-center max-w-md mx-auto select-none animate-slide-up-fade">
      <div className="mb-4 h-14 w-14 rounded-2xl bg-secondary border border-border/80 flex items-center justify-center text-primary">
        <Icon weight="duotone" className="h-7 w-7" />
      </div>

      <h2 className="text-base font-semibold text-foreground mb-1 tracking-tight">
        {title}
      </h2>

      <p className="text-xs text-muted-foreground mb-5 leading-relaxed max-w-sm">
        {subtitle}
      </p>

      {mode === "drive" && (onUploadFiles || onUploadFolder || onCreateFolder) && (
        <div className="flex flex-col sm:flex-row sm:flex-wrap gap-2.5 justify-center w-full max-w-xs sm:max-w-none">
          {onUploadFiles && (
            <Button
              onClick={onUploadFiles}
              className="w-full sm:w-auto rounded-full font-semibold px-5 h-10 text-xs shadow-xs cursor-pointer transition-colors"
            >
              <UploadSimple weight="bold" className="mr-1.5 h-3.5 w-3.5" />
              {t("browser.emptyState.uploadFiles")}
            </Button>
          )}
          {(onUploadFolder || onCreateFolder) && (
            <div className="flex items-center gap-2.5 w-full sm:w-auto justify-center">
              {onUploadFolder && (
                <Button
                  variant="outline"
                  onClick={onUploadFolder}
                  className="flex-1 sm:flex-initial rounded-full font-medium px-4 h-10 text-xs border-border bg-card text-foreground hover:bg-muted cursor-pointer transition-colors whitespace-nowrap"
                >
                  <FolderPlus weight="duotone" className="mr-1.5 h-3.5 w-3.5 shrink-0" />
                  {t("browser.emptyState.uploadFolder", "Upload Folder")}
                </Button>
              )}
              {onCreateFolder && (
                <Button
                  variant="outline"
                  onClick={onCreateFolder}
                  className="flex-1 sm:flex-initial rounded-full font-medium px-4 h-10 text-xs border-border bg-card text-foreground hover:bg-muted cursor-pointer transition-colors whitespace-nowrap"
                >
                  <FolderSimplePlus weight="duotone" className="mr-1.5 h-3.5 w-3.5 shrink-0" />
                  {t("browser.emptyState.newFolder")}
                </Button>
              )}
            </div>
          )}
        </div>
      )}
    </div>
  );
});
