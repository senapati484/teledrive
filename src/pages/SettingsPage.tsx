import { useState } from "react";
import { logger } from "@/lib/logger";
import { useNavigate, useSearchParams } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowLeft, ChevronRight, Smartphone, Eye, HardDrive, Info, Shield, Languages, Lock, SlidersHorizontal, Globe, Users, Cloud } from "lucide-react";
import { useViewportLayout } from "@/hooks/useIsMobile";
import { isProxySupported } from "@/lib/telegram/proxy";
import { isWebdavSupported } from "@/lib/webdav/settings";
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
import AppearanceSection from "@/components/settings/AppearanceSection";
import LanguageSection from "@/components/settings/LanguageSection";
import StorageSection from "@/components/settings/StorageSection";
import BackupSection from "@/components/settings/BackupSection";
import PeopleSection from "@/components/settings/PeopleSection";
import SecuritySection from "@/components/settings/SecuritySection";
import AboutSection from "@/components/settings/AboutSection";
import RecoveryDialog from "@/components/settings/RecoveryDialog";
import { MobileBottomNav } from "@/components/layout/MobileBottomNav";

type SectionType = "account" | "backup" | "people" | "security" | "general" | "network" | "webdav" | "appearance" | "language" | "storage" | "about";

export default function SettingsPage() {
  const { t } = useTranslation("settings");
  const navigate = useNavigate();
  const [searchParams] = useSearchParams();
  const { isCompact: isMobile, isTouchInput } = useViewportLayout();
  const rowHeightClass = isMobile || isTouchInput ? "min-h-[60px] py-2.5 md:min-h-0 md:py-0 md:h-11" : "min-h-[60px] py-2.5 md:min-h-0 md:py-0 md:h-10";

  const requestedSection = searchParams.get("section") as SectionType | null;
  const validSections: SectionType[] = [
    "account",
    "backup",
    "people",
    "security",
    "general",
    "network",
    "webdav",
    "appearance",
    "language",
    "storage",
    "about",
  ];
  const initialSection: SectionType =
    requestedSection && validSections.includes(requestedSection)
      ? requestedSection
      : "account";

  // Default active section respects ?section=<id> deep-links from Home
  const [activeSection, setActiveSection] = useState<SectionType>(initialSection);

  // For mobile navigation flow: nav list -> tap -> shows content screen with a back button to nav list
  const [mobileShowContent, setMobileShowContent] = useState(
    Boolean(requestedSection && validSections.includes(requestedSection))
  );

  const sections = [
    {
      id: "account" as const,
      label: t("nav.account"),
      subtitle: t("navSub.account", "Telegram session, sync, accounts"),
      icon: Smartphone,
      badgeClass: "bg-[#edf2fc] text-[#0b57d0] dark:bg-[#004a77]/45 dark:text-[#a8c7fa]",
      component: TelegramAccountSection,
    },
    {
      id: "backup" as const,
      label: t("nav.backup"),
      subtitle: t("navSub.backup", "Folders, schedule, rules"),
      icon: Shield,
      badgeClass: "bg-[#e6f4ea] text-[#137333] dark:bg-[#163a28] dark:text-[#81c995]",
      component: BackupSection,
    },
    {
      id: "people" as const,
      label: t("nav.people", "People (Local)"),
      subtitle: t("navSub.people", "On-device face grouping"),
      icon: Users,
      badgeClass: "bg-[#f3e8fd] text-[#7c3aed] dark:bg-[#2a1d45] dark:text-[#c4b5fd]",
      component: PeopleSection,
    },
    {
      id: "security" as const,
      label: t("nav.security", "Security & App Lock"),
      subtitle: t("navSub.security", "App lock, biometrics, encryption"),
      icon: Lock,
      badgeClass: "bg-[#fef7e0] text-[#b45309] dark:bg-[#3a2e12] dark:text-[#fdd663]",
      component: SecuritySection,
    },
    {
      id: "general" as const,
      label: t("nav.general", "General"),
      subtitle: t("navSub.general", "Notifications, transfers, startup"),
      icon: SlidersHorizontal,
      badgeClass: "bg-[#f0f4f9] text-[#444746] dark:bg-white/[0.07] dark:text-[#c4c7c5]",
      component: GeneralSection,
    },
    ...(isProxySupported()
      ? [
          {
            id: "network" as const,
            label: t("nav.network", "Network & Proxy"),
            subtitle: t("navSub.network", "MTProxy, SOCKS5, routing"),
            icon: Globe,
            badgeClass: "bg-[#edf2fc] text-[#0b57d0] dark:bg-[#004a77]/45 dark:text-[#a8c7fa]",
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
            badgeClass: "bg-[#e8f0fe] text-[#0b57d0] dark:bg-[#004a77]/45 dark:text-[#a8c7fa]",
            component: WebdavSection,
          },
        ]
      : []),
    {
      id: "appearance" as const,
      label: t("nav.appearance"),
      subtitle: t("navSub.appearance", "Theme, dark mode, layout"),
      icon: Eye,
      badgeClass: "bg-[#f3e8fd] text-[#7c3aed] dark:bg-[#2a1d45] dark:text-[#c4b5fd]",
      component: AppearanceSection,
    },
    {
      id: "language" as const,
      label: t("nav.language"),
      subtitle: t("navSub.language", "11 built-in app languages"),
      icon: Languages,
      badgeClass: "bg-[#f0f4f9] text-[#444746] dark:bg-white/[0.07] dark:text-[#c4c7c5]",
      component: LanguageSection,
    },
    {
      id: "storage" as const,
      label: t("nav.storage"),
      subtitle: t("navSub.storage", "Cache, recalculation, usage"),
      icon: HardDrive,
      badgeClass: "bg-[#e6f4ea] text-[#137333] dark:bg-[#163a28] dark:text-[#81c995]",
      component: StorageSection,
    },
    {
      id: "about" as const,
      label: t("nav.about"),
      subtitle: t("navSub.about", "Version, updates, license"),
      icon: Info,
      badgeClass: "bg-[#f0f4f9] text-[#444746] dark:bg-white/[0.07] dark:text-[#c4c7c5]",
      component: AboutSection,
    },
  ];

  const ActiveComponent = sections.find((s) => s.id === activeSection)?.component || TelegramAccountSection;

  const handleMobileSelect = (secId: SectionType) => {
    setActiveSection(secId);
    setMobileShowContent(true);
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
      <header className="flex items-center gap-3 px-4 h-[calc(3.5rem+var(--safe-area-top,0px))] md:h-[calc(4rem+var(--safe-area-top,0px))] pt-[var(--safe-area-top,0px)] pl-[max(1rem,var(--safe-area-left,0px))] pr-[max(1rem,var(--safe-area-right,0px))] shrink-0 bg-background border-b md:border-b-0 border-slate-200/60 dark:border-white/[0.08]">
        <Button
          variant="ghost"
          size="icon"
          className="rounded-full h-10 w-10 hover:bg-[#EDF2FC] dark:hover:bg-[#1f2124] text-[#444746] dark:text-[#C4C7C5] hover:text-[#1F1F1F] dark:hover:text-[#E3E3E3] cursor-pointer transition-colors"
          onClick={() => {
            if (isMobile && mobileShowContent) {
              setMobileShowContent(false);
            } else {
              navigate("/drive/home");
            }
          }}
          aria-label={isMobile && mobileShowContent ? t("page.title") : t("page.backToDrive")}
          title={isMobile && mobileShowContent ? t("page.title") : t("page.backToDrive")}
        >
          <ArrowLeft className="h-5 w-5" />
        </Button>
        <div className="flex items-center gap-2.5">
          <img src="/teledrive.png" alt="TeleDrive" className="h-7 w-7 object-contain shrink-0" />
          <h1 className="text-lg font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3]">
            {isMobile && mobileShowContent
              ? sections.find((s) => s.id === activeSection)?.label ?? t("page.title")
              : t("page.title")}
          </h1>
        </div>
      </header>

      {/* Main settings body */}
      <div className="flex-1 flex overflow-hidden">
        {/* Desktop Split View: Nav List */}
        {(!isMobile || !mobileShowContent) && (
          <aside
            className={`w-full md:w-[var(--sidebar-width)] shrink-0 overflow-y-auto px-3 py-2 flex flex-col justify-between ${
              isMobile && !mobileShowContent
                ? "pb-[calc(var(--mobile-nav-height)+var(--safe-area-bottom,0px)+1rem)]"
                : "pb-[max(var(--safe-area-bottom,1.5rem),1.5rem)] md:pb-[max(0.75rem,var(--safe-area-bottom,0px))]"
            }`}
          >
            <div className="space-y-2 md:space-y-1">
              {sections.map((sec) => {
                const Icon = sec.icon;
                const isSelected = activeSection === sec.id;
                return (
                  <button
                    key={sec.id}
                    onClick={() => (isMobile ? handleMobileSelect(sec.id) : setActiveSection(sec.id))}
                    className={`w-full flex items-center justify-between gap-3.5 px-3.5 md:px-4 ${rowHeightClass} rounded-2xl md:rounded-full text-sm font-medium transition-all active:scale-[0.99] md:active:scale-100 text-left cursor-pointer border md:border-transparent ${
                      isSelected && !isMobile
                        ? "bg-[#C2E7FF] dark:bg-[#004A77]/60 text-[#001D35] dark:text-[#C2E7FF] font-semibold"
                        : "bg-white dark:bg-[#111214] md:bg-transparent md:dark:bg-transparent border-slate-200/80 dark:border-white/[0.07] text-[#1F1F1F] dark:text-[#E3E3E3] md:text-[#444746] md:dark:text-[#C4C7C5] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.05] hover:text-[#1F1F1F] dark:hover:text-[#E3E3E3]"
                    }`}
                  >
                    <div className="flex items-center gap-3 min-w-0">
                      <span
                        className={`h-9 w-9 md:h-auto md:w-auto rounded-full md:rounded-none flex items-center justify-center shrink-0 md:bg-transparent md:dark:bg-transparent ${sec.badgeClass}`}
                      >
                        <Icon className={`h-4.5 w-4.5 shrink-0 ${isSelected && !isMobile ? "text-[#0B57D0] dark:text-[#8ab4f8]" : ""}`} />
                      </span>
                      <div className="min-w-0">
                        <span className="block truncate">{sec.label}</span>
                        <span className="block md:hidden text-xs font-normal text-[#444746] dark:text-[#8e918f] truncate">
                          {sec.subtitle}
                        </span>
                      </div>
                    </div>
                    <ChevronRight className="h-4 w-4 text-[#747775]/70 dark:text-[#8e918f]/70 shrink-0 md:hidden" />
                  </button>
                );
              })}
            </div>

            {/* Logout button pinned to bottom of sidebar */}
            <div className="pt-4 border-t border-slate-200/60 dark:border-white/[0.08] mb-2">
              <button
                onClick={() => setLogoutDialogOpen(true)}
                className={`w-full flex items-center gap-3.5 px-4 ${rowHeightClass} rounded-2xl md:rounded-full text-sm font-medium text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/20 transition-colors text-left cursor-pointer`}
              >
                <svg
                  className="h-4.5 w-4.5 shrink-0 text-rose-500"
                  fill="none"
                  viewBox="0 0 24 24"
                  stroke="currentColor"
                  strokeWidth="2"
                >
                  <path
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    d="M17 16l4-4m0 0l-4-4m4 4H7m6 4v1a3 3 0 01-3 3H6a3 3 0 01-3-3V7a3 3 0 013-3h4a3 3 0 013 3v1"
                  />
                </svg>
                <span>{t("logout.button")}</span>
              </button>
            </div>
          </aside>
        )}

        {/* Settings Panel Content Area */}
        {(!isMobile || mobileShowContent) && (
          <div className="flex-1 overflow-hidden md:mr-3 md:mb-3 lg:mr-4 lg:mb-4 md:rounded-[20px] bg-surface dark:bg-surface border-0 md:border md:border-slate-200/60 md:dark:border-white/[0.08] shadow-xs flex flex-col">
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
              <svg
                className="h-5 w-5"
                fill="none"
                viewBox="0 0 24 24"
                stroke="currentColor"
                strokeWidth="2"
              >
                <path
                  strokeLinecap="round"
                  strokeLinejoin="round"
                  d="M17 16l4-4m0 0l-4-4m4 4H7m6 4v1a3 3 0 01-3 3H6a3 3 0 01-3-3V7a3 3 0 013-3h4a3 3 0 013 3v1"
                />
              </svg>
            </div>
            <DialogTitle className="pr-0 text-center">
              {t("logout.title")}
            </DialogTitle>
            <DialogDescription className="text-center">
              {t("logout.description")}
            </DialogDescription>
          </DialogHeader>

          <DialogFooter className="grid grid-cols-2 gap-2 sm:flex-row">
            <Button
              variant="ghost"
              className="rounded-lg h-9 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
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
                    <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
                    <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v8z" />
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
