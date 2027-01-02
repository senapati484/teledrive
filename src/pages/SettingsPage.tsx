import { useState } from "react";
import { logger } from "@/lib/logger";
import { useNavigate, useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import {
  ArrowLeft,
  CaretRight,
  Cloud,
  Database,
  DeviceMobile,
  Eye,
  Globe,
  HardDrives,
  Info,
  LockKey,
  ShieldCheck,
  SignOut,
  SlidersHorizontal,
  Translate,
  UsersThree,
  type IconWeight,
} from "@phosphor-icons/react";
import { useViewportLayout } from "@/hooks/useIsMobile";
import { isProxySupported } from "@/lib/telegram/proxy";
import { isWebdavSupported } from "@/lib/webdav/settings";
import { isDiskCacheSupported } from "@/lib/cache/settings";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import TelegramAccountSection from "@/components/settings/TelegramAccountSection";
import GeneralSection from "@/components/settings/GeneralSection";
import NetworkSection from "@/components/settings/NetworkSection";
import WebdavSection from "@/components/settings/WebdavSection";
import CacheSection from "@/components/settings/CacheSection";
import AppearanceSection from "@/components/settings/AppearanceSection";
import LanguageSection from "@/components/settings/LanguageSection";
import StorageSection from "@/components/settings/StorageSection";
import BackupSection from "@/components/settings/BackupSection";
import PeopleSection from "@/components/settings/PeopleSection";
import SecuritySection from "@/components/settings/SecuritySection";
import AboutSection from "@/components/settings/AboutSection";
import RecoveryDialog from "@/components/settings/RecoveryDialog";
import { MobileBottomNav } from "@/components/layout/MobileBottomNav";
import { APP_VERSION } from "@/lib/telegram/config";

type SectionType =
  | "account"
  | "backup"
  | "people"
  | "security"
  | "general"
  | "network"
  | "webdav"
  | "cache"
  | "appearance"
  | "language"
  | "storage"
  | "about";

interface SectionItem {
  id: SectionType;
  label: string;
  subtitle: string;
  icon: React.ComponentType<{ className?: string; weight?: IconWeight }>;
  component: React.ComponentType;
}

interface SectionGroup {
  id: string;
  label: string;
  items: SectionItem[];
}

export default function SettingsPage() {
  const { t } = useTranslation("settings");
  const navigate = useNavigate();
  const [searchParams, setSearchParams] = useSearchParams();
  const { isCompact: isMobile, isTouchInput } = useViewportLayout();
  const rowHeightClass =
    isMobile || isTouchInput
      ? "min-h-[52px] py-2 md:min-h-0 md:py-0 md:h-10"
      : "min-h-[52px] py-2 md:min-h-0 md:py-0 md:h-9";

  const requestedSection = searchParams.get("section") as SectionType | null;
  const validSections: SectionType[] = [
    "account",
    "backup",
    "people",
    "security",
    "general",
    "network",
    "webdav",
    "cache",
    "appearance",
    "language",
    "storage",
    "about",
  ];
  const initialSection: SectionType =
    requestedSection && validSections.includes(requestedSection)
      ? requestedSection
      : "account";

  const [activeSection, setActiveSection] = useState<SectionType>(initialSection);
  const [mobileShowContent, setMobileShowContent] = useState(
    Boolean(requestedSection && validSections.includes(requestedSection))
  );

  // Quiet Vault grouping — uniform monochrome iconography (Single Cobalt Rule)
  const groups: SectionGroup[] = [
    {
      id: "vault",
      label: t("groups.accountVault", "Account & Vault"),
      items: [
        {
          id: "account",
          label: t("nav.account"),
          subtitle: t("navSub.account", "Telegram session, sync, accounts"),
          icon: DeviceMobile,
          component: TelegramAccountSection,
        },
        {
          id: "backup",
          label: t("nav.backup"),
          subtitle: t("navSub.backup", "Folders, schedule, rules"),
          icon: ShieldCheck,
          component: BackupSection,
        },
        {
          id: "people",
          label: t("nav.people", "People (Local)"),
          subtitle: t("navSub.people", "On-device face grouping"),
          icon: UsersThree,
          component: PeopleSection,
        },
      ],
    },
    {
      id: "security",
      label: t("groups.securityNetwork", "Security & Connectivity"),
      items: [
        {
          id: "security",
          label: t("nav.security", "Security & App Lock"),
          subtitle: t("navSub.security", "App lock, biometrics, privacy shield"),
          icon: LockKey,
          component: SecuritySection,
        },
        ...(isProxySupported()
          ? [
              {
                id: "network" as const,
                label: t("nav.network", "Network & Proxy"),
                subtitle: t("navSub.network", "MTProxy, SOCKS5, routing"),
                icon: Globe,
                component: NetworkSection,
              },
            ]
          : []),
        ...(isWebdavSupported()
          ? [
              {
                id: "webdav" as const,
                label: t("nav.webdav", "Network Drive"),
                subtitle: t("navSub.webdav", "Mount local WebDAV drive"),
                icon: Cloud,
                component: WebdavSection,
              },
            ]
          : []),
      ],
    },
    {
      id: "preferences",
      label: t("groups.preferences", "Preferences"),
      items: [
        {
          id: "general",
          label: t("nav.general", "General"),
          subtitle: t("navSub.general", "Notifications, transfers, startup"),
          icon: SlidersHorizontal,
          component: GeneralSection,
        },
        {
          id: "appearance",
          label: t("nav.appearance"),
          subtitle: t("navSub.appearance", "Theme, dark mode, layout"),
          icon: Eye,
          component: AppearanceSection,
        },
        {
          id: "language",
          label: t("nav.language"),
          subtitle: t("navSub.language", "13 built-in app languages"),
          icon: Translate,
          component: LanguageSection,
        },
        {
          id: "storage",
          label: t("nav.storage"),
          subtitle: t("navSub.storage", "Cache, recalculation, usage"),
          icon: HardDrives,
          component: StorageSection,
        },
        ...(isDiskCacheSupported()
          ? [
              {
                id: "cache" as const,
                label: t("nav.cache", "Disk Cache"),
                subtitle: t("navSub.cache", "LRU cache, 1 MB previews, limits"),
                icon: Database,
                component: CacheSection,
              },
            ]
          : []),
      ],
    },
    {
      id: "info",
      label: t("groups.info", "About"),
      items: [
        {
          id: "about",
          label: t("nav.about"),
          subtitle: t("navSub.about", "Version, updates, license"),
          icon: Info,
          component: AboutSection,
        },
      ],
    },
  ];

  const allSections = groups.flatMap((g) => g.items);
  const ActiveComponent =
    allSections.find((s) => s.id === activeSection)?.component || TelegramAccountSection;

  const handleDesktopSelect = (secId: SectionType) => {
    setActiveSection(secId);
    const params = new URLSearchParams(searchParams);
    params.set("section", secId);
    setSearchParams(params, { replace: true });
  };

  const handleMobileSelect = (secId: SectionType) => {
    setActiveSection(secId);
    setMobileShowContent(true);
    const params = new URLSearchParams(searchParams);
    params.set("section", secId);
    setSearchParams(params, { replace: true });
  };

  // Logout state
  const [logoutDialogOpen, setLogoutDialogOpen] = useState(false);
  const [isLoggingOut, setIsLoggingOut] = useState(false);

  const handleLogout = async () => {
    setIsLoggingOut(true);
    try {
      const { useAuthStore } = await import("@/stores/authStore");
      const { signOutAccount } = await import("@/lib/telegram/accounts");
      const { activeAccountId, phoneNumber } = useAuthStore.getState();
      const targetId = activeAccountId ?? phoneNumber ?? "";
      if (targetId) {
        const res = await signOutAccount(targetId);
        if (res.switchedTo) {
          toast.success(
            t(
              "account.toasts.switchedAfterSignOut",
              "Signed out and switched to {{account}}",
              { account: res.switchedTo.displayName || res.switchedTo.phone }
            )
          );
          setLogoutDialogOpen(false);
          return;
        }
      }
      navigate("/auth", { replace: true });
    } catch (err: any) {
      logger.error("Logout error:", err);
      toast.error(err?.message || t("account.toasts.disconnectFailed"));
    } finally {
      setIsLoggingOut(false);
    }
  };

  return (
    <div className="flex flex-col h-[100dvh] min-h-[100dvh] overflow-hidden bg-background text-foreground select-none">
      {/* Topbar Settings Header */}
      <header className="flex items-center gap-3 h-[calc(3.5rem+var(--safe-area-top,0px))] md:h-[calc(4rem+var(--safe-area-top,0px))] pt-[var(--safe-area-top,0px)] pl-[max(0.75rem,var(--safe-area-left,0px))] pr-[max(0.75rem,var(--safe-area-right,0px))] md:pl-[max(1rem,var(--safe-area-left,0px))] md:pr-[max(1rem,var(--safe-area-right,0px))] shrink-0 bg-background border-b md:border-b-0 border-border/60">
        <Button
          variant="ghost"
          size="icon"
          className="rounded-full h-10 w-10 hover:bg-secondary text-muted-foreground hover:text-foreground cursor-pointer transition-colors"
          onClick={() => {
            if (isMobile && mobileShowContent) {
              setMobileShowContent(false);
              const params = new URLSearchParams(searchParams);
              params.delete("section");
              setSearchParams(params, { replace: true });
            } else {
              navigate("/drive/home");
            }
          }}
          aria-label={isMobile && mobileShowContent ? t("page.title") : t("page.backToDrive")}
          title={isMobile && mobileShowContent ? t("page.title") : t("page.backToDrive")}
        >
          <ArrowLeft weight="bold" className="h-5 w-5" />
        </Button>
        <div className="flex items-center gap-2.5">
          <img src="/teledrive.png" alt="TeleDrive" className="h-7 w-7 object-contain shrink-0" />
          <h1 className="text-lg font-semibold tracking-tight text-foreground">
            {isMobile && mobileShowContent
              ? allSections.find((s) => s.id === activeSection)?.label ?? t("page.title")
              : t("page.title")}
          </h1>
        </div>
      </header>

      {/* Main settings body */}
      <div className="flex-1 flex overflow-hidden">
        {/* Desktop Split View / Mobile Grouped Sheets */}
        {(!isMobile || !mobileShowContent) && (
          <aside
            className={`w-full md:w-[var(--sidebar-width)] shrink-0 overflow-y-auto px-3.5 py-2 md:pt-1 md:pb-[max(0.75rem,var(--safe-area-bottom,0px))] flex flex-col justify-between gap-4 ${
              isMobile && !mobileShowContent
                ? "pb-[calc(var(--mobile-dock-clearance)+1.5rem)]"
                : "pb-[max(var(--safe-area-bottom,1.5rem),1.5rem)]"
            }`}
          >
            <nav aria-label={t("page.title")} className="space-y-4 md:space-y-3.5">
              {groups.map((group, groupIdx) => {
                const headingId = `settings-group-${group.id}`;
                return (
                  <div
                    key={group.id}
                    role="group"
                    aria-labelledby={headingId}
                    className={
                      groupIdx > 0 ? "md:pt-3.5 md:border-t md:border-border/60" : undefined
                    }
                  >
                    <p
                      id={headingId}
                      className="px-2.5 md:px-3.5 mb-2 text-[11px] font-semibold uppercase tracking-[0.06em] text-muted-foreground select-none"
                    >
                      {group.label}
                    </p>
                    <div className="rounded-2xl bg-card border border-border/80 divide-y divide-border/70 overflow-hidden md:rounded-none md:bg-transparent md:border-0 md:divide-y-0 md:space-y-0.5">
                      {group.items.map((sec) => {
                        const Icon = sec.icon;
                        const isSelected = activeSection === sec.id;
                        return (
                          <button
                            key={sec.id}
                            type="button"
                            aria-current={isSelected && !isMobile ? "page" : undefined}
                            onClick={() =>
                              isMobile ? handleMobileSelect(sec.id) : handleDesktopSelect(sec.id)
                            }
                            className={`group w-full flex items-center justify-between gap-3 px-3.5 ${rowHeightClass} md:rounded-full text-[13.5px] transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring ${
                              isSelected && !isMobile
                                ? "bg-accent text-accent-foreground font-semibold"
                                : "font-medium text-foreground md:text-foreground/80 hover:bg-muted md:hover:text-foreground"
                            }`}
                          >
                            <div className="flex items-center gap-3 min-w-0">
                              <span
                                className={`h-8 w-8 md:h-auto md:w-auto rounded-lg md:rounded-none flex items-center justify-center shrink-0 md:bg-transparent transition-colors ${
                                  isSelected && !isMobile
                                    ? "text-accent-foreground"
                                    : "bg-muted text-muted-foreground md:group-hover:text-foreground"
                                }`}
                              >
                                <Icon
                                  weight={isSelected && !isMobile ? "fill" : "duotone"}
                                  className="h-4.5 w-4.5 shrink-0"
                                />
                              </span>
                              <div className="min-w-0">
                                <span className="block truncate leading-tight">{sec.label}</span>
                                <span className="block md:hidden text-xs font-normal text-muted-foreground truncate mt-0.5">
                                  {sec.subtitle}
                                </span>
                              </div>
                            </div>
                            <CaretRight weight="bold" className="h-4 w-4 text-muted-foreground/70 shrink-0 md:hidden" />
                          </button>
                        );
                      })}
                    </div>
                  </div>
                );
              })}
            </nav>

            {/* Logout button + subtle version readout pinned to bottom of sidebar */}
            <div className="pt-3 border-t border-border/60 mb-1 flex items-center justify-between gap-2 shrink-0">
              <button
                type="button"
                onClick={() => setLogoutDialogOpen(true)}
                className={`flex-1 flex items-center gap-3 px-3.5 ${rowHeightClass} rounded-2xl md:rounded-full text-[13.5px] font-medium text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/25 transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring`}
              >
                <SignOut weight="duotone" className="h-4.5 w-4.5 shrink-0" />
                <span>{t("logout.button")}</span>
              </button>
              <span className="hidden md:inline-block pr-2.5 text-[11px] font-mono text-muted-foreground/75 tabular-nums shrink-0">
                v{APP_VERSION}
              </span>
            </div>
          </aside>
        )}

        {/* Settings Panel Content Area */}
        {(!isMobile || mobileShowContent) && (
          <div className="flex-1 overflow-hidden md:mr-3 md:mb-3 lg:mr-4 lg:mb-4 md:rounded-[20px] bg-surface border-0 md:border md:border-border/80 shadow-xs flex flex-col">
            <div className="flex-1 overflow-y-auto p-4 sm:p-5 md:p-6 pb-[max(var(--safe-area-bottom,1.5rem),1.5rem)] md:pb-[max(1.5rem,var(--safe-area-bottom,0px))]">
              <div key={activeSection} className="w-full max-w-4xl animate-fade-in">
                <ActiveComponent />
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Logout Confirmation Dialog */}
      <Dialog
        open={logoutDialogOpen}
        onOpenChange={(next) => {
          if (!isLoggingOut) setLogoutDialogOpen(next);
        }}
      >
        <DialogContent className="max-w-sm" showCloseButton={!isLoggingOut}>
          <DialogHeader className="items-center text-center">
            <div className="flex items-center justify-center w-11 h-11 rounded-2xl bg-rose-50 dark:bg-rose-950/40 border border-rose-200/60 dark:border-rose-500/20 text-rose-600 dark:text-rose-400 mb-1">
              <SignOut weight="duotone" className="h-5 w-5" />
            </div>
            <DialogTitle className="pr-0 text-center">{t("logout.title")}</DialogTitle>
            <DialogDescription className="text-center">{t("logout.description")}</DialogDescription>
          </DialogHeader>

          <DialogFooter className="grid grid-cols-2 gap-2 sm:flex-row">
            <Button
              variant="ghost"
              className="rounded-lg h-9 text-xs font-medium text-muted-foreground hover:bg-muted cursor-pointer"
              disabled={isLoggingOut}
              onClick={() => setLogoutDialogOpen(false)}
            >
              {t("logout.cancel")}
            </Button>
            <Button
              className="rounded-lg h-9 text-xs font-semibold bg-red-600 hover:bg-red-700 text-white border-0 shadow-xs cursor-pointer disabled:opacity-45"
              disabled={isLoggingOut}
              onClick={handleLogout}
            >
              {isLoggingOut ? (
                <span className="flex items-center gap-2">
                  <svg className="h-3.5 w-3.5 animate-spin" fill="none" viewBox="0 0 24 24">
                    <circle
                      className="opacity-25"
                      cx="12"
                      cy="12"
                      r="10"
                      stroke="currentColor"
                      strokeWidth="4"
                    />
                    <path
                      className="opacity-75"
                      fill="currentColor"
                      d="M4 12a8 8 0 018-8v8z"
                    />
                  </svg>
                  {t("logout.loggingOut")}
                </span>
              ) : (
                t("logout.confirm")
              )}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
      <RecoveryDialog />
      {isMobile && !mobileShowContent && <MobileBottomNav />}
    </div>
  );
}
