import React, { useEffect, useRef } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { Trans, useTranslation } from "react-i18next";
import { Cloud, GearSix, type IconWeight } from "@phosphor-icons/react";
import { NewActionButton } from "./NewActionButton";
import { SegmentedStorageBar } from "./SegmentedStorageBar";
import type { StorageBreakdown } from "@/lib/files/storageBreakdown";
import { cn } from "@/lib/utils";

interface DriveSidebarProps {
  navItems: Array<{
    label: string;
    icon: React.ComponentType<{ className?: string; weight?: IconWeight }>;
    path: string;
    badge: number | null;
    dropTarget: string | null;
  }>;
  formattedUsedSize: string;
  storageBreakdown?: StorageBreakdown;
  isMobile: boolean;
  isTouchInput?: boolean;
  setSidebarOpen: (open: boolean) => void;
  draggedItemIds: string[];
  actionableSidebarPaths: Set<string>;
  sidebarDragOverPath: string | null;
  setSidebarDragOverPath: (path: string | null) => void;
  handleSidebarDragOver: (e: React.DragEvent, path: string) => void;
  handleSidebarDragEnter: (e: React.DragEvent, path: string) => void;
  handleSidebarDragLeave: (e: React.DragEvent) => void;
  handleSidebarDrop: (e: React.DragEvent, path: string) => void;
}

export const DriveSidebar = React.memo(function DriveSidebar({
  navItems,
  formattedUsedSize,
  storageBreakdown,
  isMobile,
  isTouchInput = false,
  setSidebarOpen,
  draggedItemIds,
  actionableSidebarPaths,
  sidebarDragOverPath,
  setSidebarDragOverPath,
  handleSidebarDragOver,
  handleSidebarDragEnter,
  handleSidebarDragLeave,
  handleSidebarDrop,
}: DriveSidebarProps) {
  const location = useLocation();
  const navigate = useNavigate();
  const { t } = useTranslation("drive");
  const navTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (navTimerRef.current !== null) {
        window.clearTimeout(navTimerRef.current);
      }
    };
  }, []);

  /**
   * On mobile, start the drawer slide-out immediately and defer the route
   * transition slightly so the new section mounts mid-glide instead of
   * stuttering frame 1 of the close animation.
   */
  const handleMobileNavClick = (
    e: React.MouseEvent<HTMLAnchorElement>,
    path: string
  ) => {
    if (!isMobile) return;
    if (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey || e.button !== 0) {
      setSidebarOpen(false);
      return;
    }
    e.preventDefault();
    setSidebarOpen(false);
    if (location.pathname === path) return;
    if (navTimerRef.current !== null) {
      window.clearTimeout(navTimerRef.current);
    }
    navTimerRef.current = window.setTimeout(() => {
      navTimerRef.current = null;
      navigate(path);
    }, 95);
  };

  return (
    <div className="flex flex-col h-full bg-background select-none">
      {/* Google Drive "+ New" button — Desktop only (Mobile uses the FAB) */}
      {!isMobile && (
        <div className="px-4 pt-3 pb-3">
          <NewActionButton />
        </div>
      )}

      {/* Navigation items: Google Drive full-rounded pills */}
      <nav className="flex-1 px-3 py-2 space-y-1 overflow-y-auto">
        {navItems.map((item, idx) => {
          const Icon = item.icon;
          const isActive =
            location.pathname === item.path ||
            (item.path === "/drive/my-drive" && location.pathname.startsWith("/drive/folder/")) ||
            (item.path === "/drive/backups" && location.pathname.startsWith("/drive/backups"));
          return (
            <Link
              key={item.label}
              to={item.path}
              style={isMobile ? { animationDelay: `${Math.min(idx * 22, 160)}ms` } : undefined}
              onClick={(e) => handleMobileNavClick(e, item.path)}
              onDragOver={(e) => handleSidebarDragOver(e, item.path)}
              onDragEnter={(e) => handleSidebarDragEnter(e, item.path)}
              onDragLeave={handleSidebarDragLeave}
              onDrop={(e) => handleSidebarDrop(e, item.path)}
              onMouseEnter={() => {
                if (draggedItemIds.length > 0 && actionableSidebarPaths.has(item.path)) {
                  setSidebarDragOverPath(item.path);
                }
              }}
              onMouseLeave={() => {
                if (draggedItemIds.length > 0 && sidebarDragOverPath === item.path) {
                  setSidebarDragOverPath(null);
                }
              }}
              data-drop-target={item.dropTarget ?? undefined}
              className={cn(
                "flex items-center gap-3.5 px-4 rounded-full text-sm font-medium transition-[transform,background-color,color] duration-150 ease-out active:scale-[0.98] select-none cursor-pointer",
                isMobile && "drawer-item-enter",
                isMobile || isTouchInput ? "h-11" : "h-11 sm:h-10",
                isActive
                  ? "bg-[#c2e7ff] text-[#001d35] font-semibold dark:bg-[#004a77] dark:text-[#c2e7ff]"
                  : sidebarDragOverPath === item.path
                  ? "bg-[#c2e7ff]/70 text-[#001d35] dark:bg-[#004a77]/70 dark:text-[#c2e7ff]"
                  : "text-[#444746] dark:text-[#c4c7c5] hover:bg-[#e9eef6] dark:hover:bg-[#161719] hover:text-[#1f1f1f] dark:hover:text-[#e3e3e3]"
              )}
            >
              <Icon
                weight={isActive ? "fill" : "regular"}
                className={cn(
                  "h-5 w-5 sm:h-4.5 sm:w-4.5 shrink-0",
                  isActive
                    ? "text-[#001d35] dark:text-[#c2e7ff]"
                    : "text-[#444746] dark:text-[#c4c7c5]"
                )}
              />
              <span className="flex-1 truncate">{item.label}</span>
              {typeof item.badge === "number" && item.badge > 0 && (
                <span className="text-[11px] font-semibold opacity-70 px-1.5 py-0.5 rounded-full">
                  {item.badge}
                </span>
              )}
            </Link>
          );
        })}

        {/* Settings item in mobile drawer */}
        {isMobile && (
          <div className="pt-2 mt-2 border-t border-slate-200/50 dark:border-white/[0.04]">
            <Link
              to="/settings"
              style={{ animationDelay: `${Math.min(navItems.length * 22, 180)}ms` }}
              onClick={(e) => handleMobileNavClick(e, "/settings")}
              className={cn(
                "drawer-item-enter flex items-center gap-3.5 px-4 h-11 rounded-full text-sm font-medium transition-[transform,background-color,color] duration-150 ease-out active:scale-[0.98] select-none cursor-pointer",
                location.pathname === "/settings"
                  ? "bg-[#c2e7ff] text-[#001d35] font-semibold dark:bg-[#004a77] dark:text-[#c2e7ff]"
                  : "text-[#444746] dark:text-[#c4c7c5] hover:bg-[#e9eef6] dark:hover:bg-[#161719]"
              )}
            >
              <GearSix weight={location.pathname === "/settings" ? "fill" : "regular"} className="h-5 w-5 shrink-0 text-[#444746] dark:text-[#c4c7c5]" />
              <span className="flex-1 truncate">{t("nav.settings") ?? "Settings"}</span>
            </Link>
          </div>
        )}
      </nav>

      {/* Storage panel: Google Drive Cloud Storage meter */}
      <div className="px-4 pb-[max(var(--safe-area-bottom,0px),20px)] pt-3.5 space-y-2.5 select-none border-t border-slate-200/50 dark:border-white/[0.06]">
        <div className="flex items-center gap-2 text-xs font-semibold text-[#444746] dark:text-[#c4c7c5]">
          <Cloud weight="duotone" className="h-4.5 w-4.5 text-[#0b57d0] dark:text-[#a8c7fa]" />
          <span>{t("sidebar.storage")}</span>
        </div>

        {/* Segmented storage bar by category */}
        {storageBreakdown ? (
          <SegmentedStorageBar breakdown={storageBreakdown} variant="compact" />
        ) : (
          <div className="w-full h-1.5 bg-[#e0e2ec] dark:bg-[#161719] rounded-full overflow-hidden">
            <div className="h-full bg-[#0b57d0] dark:bg-[#a8c7fa] rounded-full w-2" />
          </div>
        )}

        <div className="flex flex-col gap-0.5">
          <span className="text-xs text-[#444746] dark:text-[#c4c7c5]">
            <Trans
              t={t}
              i18nKey="sidebar.usedOfUnlimited"
              values={{ size: formattedUsedSize }}
              components={{ strong: <strong className="font-semibold text-[#1f1f1f] dark:text-[#e3e3e3]" /> }}
            />
          </span>
          <span className="text-[11px] text-[#0b57d0] dark:text-[#a8c7fa] font-medium">
            {t("sidebar.telegramCloudStorage")}
          </span>
        </div>
      </div>
    </div>
  );
});
