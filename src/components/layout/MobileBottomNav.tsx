import { useMemo } from "react";
import { Link, useLocation } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { GearSix, HardDrives, House, Images } from "@phosphor-icons/react";
import { cn } from "@/lib/utils";

/**
 * Shared 4-destination mobile bottom navigation bar (Home · Files · Gallery · Settings).
 * Follows Material 3 / SF Symbols weight switching (`regular` inactive, `fill` active)
 * and honors device safe-area insets.
 */
export function MobileBottomNav() {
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
    <nav
      aria-label={t("nav.mobileNavLabel", "Primary navigation")}
      className="fixed bottom-0 left-0 right-0 h-[calc(var(--mobile-nav-height)+var(--safe-area-bottom,0px))] border-t border-border/80 bg-background flex items-center justify-around z-40 pl-[var(--safe-area-left,0px)] pr-[var(--safe-area-right,0px)] pb-[var(--safe-area-bottom,0px)] pt-0.5 sm:pt-1 select-none"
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
            aria-current={isActive ? "page" : undefined}
            className={cn(
              "group flex flex-col items-center justify-center flex-1 max-w-[92px] min-w-0 h-full transition-colors duration-150 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring rounded-lg active:opacity-85",
              isActive
                ? "text-primary font-semibold"
                : "text-muted-foreground"
            )}
          >
            <div className="relative px-4 py-0.5 sm:py-1 rounded-full mb-0.5 flex items-center justify-center transition-transform duration-100 ease-out group-active:scale-92">
              <span
                aria-hidden="true"
                className={cn(
                  "absolute inset-0 rounded-full bg-accent transition-[transform,opacity] duration-220 ease-[cubic-bezier(0.16,1,0.3,1)]",
                  isActive ? "scale-x-100 opacity-100" : "scale-x-60 opacity-0"
                )}
              />
              <Icon
                weight={isActive ? "fill" : "regular"}
                className="relative h-5 w-5"
              />
            </div>
            <span className="text-[11px] font-medium tracking-tight truncate max-w-[84px] text-center">
              {item.label}
            </span>
          </Link>
        );
      })}
    </nav>
  );
}
