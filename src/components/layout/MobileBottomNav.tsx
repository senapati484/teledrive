import React, { useMemo } from "react";
import { Link, useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { GearSix, HardDrives, House, Images } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";

/**
 * Shared floating dock surface recipe used by both the bottom navigation capsule
 * and the paired circular `+` action trigger so elevation and hairline match.
 */
export const MOBILE_DOCK_SURFACE_CLASS =
  "bg-white/90 dark:bg-[#141518]/90 backdrop-blur-md border border-slate-900/[0.08] dark:border-white/[0.11] shadow-[0_8px_24px_-4px_rgba(15,23,42,0.12),0_2px_6px_-1px_rgba(15,23,42,0.06)] dark:shadow-[0_12px_32px_-4px_rgba(0,0,0,0.75),0_2px_8px_rgba(0,0,0,0.5)]";

interface MobileBottomNavProps {
  /** Optional detached circular action button (e.g. `<NewActionButton isFab />`) paired on the same row. */
  action?: React.ReactNode;
}

/**
 * Shared 4-destination floating mobile dock (Home · Files · Gallery · Settings).
 * Uses pill-in-pill active indicators, Phosphor weight switching (`regular` → `fill`),
 * a zero-blur bottom fade scrim, and honors safe-area insets.
 */
export function MobileBottomNav({ action }: MobileBottomNavProps) {
  const location = useLocation();
  const { t } = useTranslation("drive");

  const tabs = useMemo(
    () => [
      { label: t("nav.home", "Home"), icon: House, path: "/drive/home" },
      { label: t("nav.filesShort", "Files"), icon: HardDrives, path: "/drive/my-drive" },
      { label: t("nav.gallery", "Gallery"), icon: Images, path: "/drive/gallery" },
      { label: t("nav.settings", "Settings"), icon: GearSix, path: "/settings" },
    ],
    [t]
  );

  return (
    <>
      {/* Zero-blur gradient scrim so scrolling cards soften under the floating dock */}
      <div
        aria-hidden="true"
        className="fixed inset-x-0 bottom-0 h-[calc(var(--mobile-dock-clearance)+28px)] bg-gradient-to-t from-background via-background/70 to-transparent pointer-events-none z-30"
      />
      <div className="fixed bottom-[var(--mobile-dock-offset)] left-0 right-0 z-40 pl-[max(0.75rem,var(--safe-area-left,0px))] pr-[max(0.75rem,var(--safe-area-right,0px))] sm:pl-[max(1rem,var(--safe-area-left,0px))] sm:pr-[max(1rem,var(--safe-area-right,0px))] flex items-center justify-center gap-2.5 pointer-events-none select-none">
        <nav
          aria-label={t("nav.mobileNavLabel", "Primary navigation")}
          className={cn(
            "pointer-events-auto flex items-center justify-around gap-0.5 h-[var(--mobile-nav-height)] rounded-full p-1.5",
            action ? "flex-1 min-w-0 max-w-[380px]" : "w-full max-w-[380px]",
            MOBILE_DOCK_SURFACE_CLASS
          )}
        >
          {tabs.map((item) => {
            const Icon = item.icon;
            const isActive =
              location.pathname === item.path ||
              (item.path === "/drive/my-drive" &&
                (location.pathname.startsWith("/drive/folder/") ||
                  location.pathname === "/drive/starred" ||
                  location.pathname === "/drive/recent" ||
                  location.pathname === "/drive/archived" ||
                  location.pathname === "/drive/trash" ||
                  location.pathname.startsWith("/drive/backups"))) ||
              (item.path === "/settings" && location.pathname.startsWith("/settings"));

            return (
              <Link
                key={item.path}
                to={item.path}
                aria-label={item.label}
                aria-current={isActive ? "page" : undefined}
                className={cn(
                  "group relative flex flex-col items-center justify-center flex-1 min-w-0 h-full rounded-full transition-colors duration-150 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring active:scale-[0.94]",
                  isActive
                    ? "text-accent-foreground font-semibold"
                    : "text-muted-foreground hover:text-foreground"
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "absolute inset-0 rounded-full bg-accent transition-[transform,opacity] duration-220 ease-[cubic-bezier(0.16,1,0.3,1)]",
                    isActive ? "scale-100 opacity-100" : "scale-90 opacity-0"
                  )}
                />
                <Icon
                  weight={isActive ? "fill" : "regular"}
                  className="relative h-5 w-5 shrink-0"
                />
                <span
                  className={cn(
                    "relative text-[11px] leading-none font-medium tracking-tight truncate max-w-full px-1 mt-0.5",
                    action && "hidden min-[360px]:block"
                  )}
                >
                  {item.label}
                </span>
              </Link>
            );
          })}
        </nav>
        {action && <div className="pointer-events-auto shrink-0">{action}</div>}
      </div>
    </>
  );
}
