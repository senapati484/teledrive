import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { FolderSimple, FolderSimplePlus, Images, UploadSimple } from "@phosphor-icons/react";
import {
  triggerFilePicker,
  triggerFolderPicker,
  triggerPhotoPicker,
} from "@/lib/upload/fileSelector";
import { getPlatform } from "@/lib/platform";
import { MOBILE_DOCK_SURFACE_CLASS } from "./MobileBottomNav";
import { cn } from "@/lib/utils";

// Google Drive multi-color Plus icon
export function GooglePlusIcon({ className }: { className?: string }) {
  return (
    <svg className={cn("h-7 w-7 shrink-0", className)} viewBox="0 0 24 24" fill="none">
      {/* Top arm (Blue) */}
      <path d="M12 4c-.83 0-1.5.67-1.5 1.5V11h3V5.5c0-.83-.67-1.5-1.5-1.5z" fill="#4285F4" />
      {/* Right arm (Red) */}
      <path d="M18.5 10.5H13v3h5.5c.83 0 1.5-.67 1.5-1.5s-.67-1.5-1.5-1.5z" fill="#EA4335" />
      {/* Bottom arm (Green) */}
      <path d="M12 20c.83 0 1.5-.67 1.5-1.5V13h-3v5.5c0 .83.67 1.5 1.5 1.5z" fill="#34A853" />
      {/* Left arm (Yellow) */}
      <path d="M5.5 10.5C4.67 10.5 4 11.17 4 12s.67 1.5 1.5 1.5H11v-3H5.5z" fill="#FBBC05" />
      {/* Center junction */}
      <rect x="10.5" y="10.5" width="3" height="3" fill="#4285F4" />
    </svg>
  );
}

interface NewActionButtonProps {
  className?: string;
  isFab?: boolean;
}

export const NewActionButton = React.memo(function NewActionButton({
  className,
  isFab = false,
}: NewActionButtonProps) {
  const [open, setOpen] = useState(false);
  const { t } = useTranslation("drive");
  const isIos = getPlatform() === "ios";

  const handleCreateFolder = () => {
    setOpen(false);
    window.dispatchEvent(new CustomEvent("teledrive-trigger-create-folder"));
  };

  const handleUploadPhotos = () => {
    setOpen(false);
    triggerPhotoPicker();
  };

  const handleUploadFile = () => {
    setOpen(false);
    triggerFilePicker();
  };

  const handleUploadFolder = () => {
    setOpen(false);
    triggerFolderPicker();
  };

  return (
    <DropdownMenu open={open} onOpenChange={setOpen}>
      <DropdownMenuTrigger asChild>
        <button
          type="button"
          aria-label={t("newMenu.ariaLabel")}
          aria-expanded={open}
          className={cn(
            "outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-ring",
            isFab
              ? cn(
                  "h-[var(--mobile-nav-height)] w-[var(--mobile-nav-height)] shrink-0 rounded-full text-foreground flex items-center justify-center cursor-pointer active:scale-[0.92] transition-[transform,box-shadow,background-color] duration-150 ease-[cubic-bezier(0.16,1,0.3,1)] hover:shadow-2xl",
                  MOBILE_DOCK_SURFACE_CLASS
                )
              : "inline-flex items-center gap-3.5 h-14 min-w-[124px] px-5 rounded-2xl bg-card text-foreground border border-transparent dark:border-white/[0.06] shadow-[0_1px_2px_0_rgba(60,64,67,0.3),0_1px_3px_1px_rgba(60,64,67,0.15)] hover:shadow-[0_1px_3px_0_rgba(60,64,67,0.3),0_4px_8px_3px_rgba(60,64,67,0.15)] dark:shadow-[0_1px_2px_0_rgba(0,0,0,0.5)] dark:hover:shadow-[0_2px_6px_2px_rgba(0,0,0,0.6)] hover:bg-muted transition-[transform,box-shadow,background-color] duration-150 cursor-pointer select-none active:scale-[0.97]",
            className
          )}
        >
          <GooglePlusIcon
            className={cn(
              "transition-transform duration-220 ease-[cubic-bezier(0.16,1,0.3,1)]",
              open && "rotate-45"
            )}
          />
          {!isFab && (
            <span className="text-sm font-semibold tracking-wide text-foreground">
              {t("newMenu.new")}
            </span>
          )}
        </button>
      </DropdownMenuTrigger>
      <DropdownMenuContent
        align={isFab ? "end" : "start"}
        side={isFab ? "top" : "bottom"}
        sideOffset={isFab ? 12 : 8}
        className={cn(
          "w-56 p-1.5 rounded-2xl bg-popover border border-border/80 shadow-[0_4px_16px_rgba(0,0,0,0.12),0_1px_4px_rgba(0,0,0,0.08)] dark:shadow-[0_8px_24px_rgba(0,0,0,0.6)] z-50 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-open:duration-180 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95 data-closed:duration-120",
          isFab ? "origin-bottom-right" : "origin-top-left"
        )}
      >
        <DropdownMenuItem
          onSelect={(e) => {
            e.preventDefault();
            handleCreateFolder();
          }}
          className="rounded-xl text-xs font-semibold px-3.5 py-2.5 min-h-[40px] sm:min-h-0 cursor-pointer hover:bg-muted focus:bg-muted focus:text-foreground flex items-center gap-3 text-foreground"
        >
          <FolderSimplePlus weight="duotone" className="h-4.5 w-4.5 text-primary" />
          <span>{t("newMenu.newFolder")}</span>
        </DropdownMenuItem>
        <div className="h-px bg-border/70 my-1.5" />
        {isIos && (
          <DropdownMenuItem
            onSelect={(e) => {
              e.preventDefault();
              handleUploadPhotos();
            }}
            className="rounded-xl text-xs font-semibold px-3.5 py-2.5 min-h-[40px] sm:min-h-0 cursor-pointer hover:bg-muted focus:bg-muted focus:text-foreground flex items-center gap-3 text-foreground"
          >
            <Images weight="duotone" className="h-4.5 w-4.5 text-primary" />
            <span>{t("newMenu.photoUpload", "Photos & Videos")}</span>
          </DropdownMenuItem>
        )}
        <DropdownMenuItem
          onSelect={(e) => {
            e.preventDefault();
            handleUploadFile();
          }}
          className="rounded-xl text-xs font-semibold px-3.5 py-2.5 min-h-[40px] sm:min-h-0 cursor-pointer hover:bg-muted focus:bg-muted focus:text-foreground flex items-center gap-3 text-foreground"
        >
          <UploadSimple weight="duotone" className="h-4.5 w-4.5 text-primary" />
          <span>{t("newMenu.fileUpload")}</span>
        </DropdownMenuItem>
        <DropdownMenuItem
          onSelect={(e) => {
            e.preventDefault();
            handleUploadFolder();
          }}
          className="rounded-xl text-xs font-semibold px-3.5 py-2.5 min-h-[40px] sm:min-h-0 cursor-pointer hover:bg-muted focus:bg-muted focus:text-foreground flex items-center gap-3 text-foreground"
        >
          <FolderSimple weight="duotone" className="h-4.5 w-4.5 text-muted-foreground" />
          <span>{t("newMenu.folderUpload")}</span>
        </DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
});
