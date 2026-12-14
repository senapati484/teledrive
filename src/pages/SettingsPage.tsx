import { useState } from "react";
import { logger } from "@/lib/logger";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { ArrowLeft, ChevronRight, Smartphone, Eye, HardDrive, Info, Shield, Languages, Lock, SlidersHorizontal, Globe, Cloud, ShieldCheck, Database } from "lucide-react";
import { useViewportLayout } from "@/hooks/useIsMobile";
import { isProxySupported } from "@/lib/telegram/proxy";
import { isWebdavSupported } from "@/lib/webdav/settings";
import { isDiskCacheSupported } from "@/lib/cache/settings";
import { Button } from "@/components/ui/button";
import TelegramAccountSection from "@/components/settings/TelegramAccountSection";
import GeneralSection from "@/components/settings/GeneralSection";
import NetworkSection from "@/components/settings/NetworkSection";
import WebdavSection from "@/components/settings/WebdavSection";
import CacheSection from "@/components/settings/CacheSection";
import AppearanceSection from "@/components/settings/AppearanceSection";
import LanguageSection from "@/components/settings/LanguageSection";
import StorageSection from "@/components/settings/StorageSection";
import BackupSection from "@/components/settings/BackupSection";
import SecuritySection from "@/components/settings/SecuritySection";
import EncryptionSection from "@/components/settings/EncryptionSection";
import AboutSection from "@/components/settings/AboutSection";
import RecoveryDialog from "@/components/settings/RecoveryDialog";

type SectionType = "account" | "backup" | "security" | "encryption" | "general" | "network" | "webdav" | "cache" | "appearance" | "language" | "storage" | "about";

export default function SettingsPage() {
  const { t } = useTranslation("settings");
  const navigate = useNavigate();
  const { isCompact: isMobile, isTouchInput } = useViewportLayout();
  const rowHeightClass = isMobile || isTouchInput ? "h-12 md:h-11" : "h-12 md:h-10";

  // Default active section is Telegram Account
  const [activeSection, setActiveSection] = useState<SectionType>("account");

  // For mobile navigation flow: nav list -> tap -> shows content screen with a back button to nav list
  const [mobileShowContent, setMobileShowContent] = useState(false);

  const sections = [
    {
      id: "account" as const,
      label: t("nav.account"),
      icon: Smartphone,
      component: TelegramAccountSection,
    },
    {
      id: "backup" as const,
      label: t("nav.backup"),
      icon: Shield,
      component: BackupSection,
    },
    {
      id: "security" as const,
      label: t("nav.security", "Security & App Lock"),
      icon: Lock,
      component: SecuritySection,
    },
    {
      id: "encryption" as const,
      label: t("nav.encryption", "Encryption"),
      icon: ShieldCheck,
      component: EncryptionSection,
    },
    {
      id: "general" as const,
      label: t("nav.general", "General"),
      icon: SlidersHorizontal,
      component: GeneralSection,
    },
    ...(isProxySupported()
      ? [
          {
            id: "network" as const,
            label: t("nav.network", "Network & Proxy"),
            icon: Globe,
            component: NetworkSection,
          },
        ]
      : []),
    ...(isWebdavSupported()
      ? [
          {
            id: "webdav" as const,
            label: t("nav.webdav", "Network Drive (WebDAV)"),
            icon: Cloud,
            component: WebdavSection,
          },
        ]
      : []),
    ...(isDiskCacheSupported()
      ? [
          {
            id: "cache" as const,
            label: t("nav.cache", "Disk Cache"),
            icon: Database,
            component: CacheSection,
          },
        ]
      : []),
    {
      id: "appearance" as const,
      label: t("nav.appearance"),
      icon: Eye,
      component: AppearanceSection,
    },
    {
      id: "language" as const,
      label: t("nav.language"),
      icon: Languages,
      component: LanguageSection,
    },
    {
      id: "storage" as const,
      label: t("nav.storage"),
      icon: HardDrive,
      component: StorageSection,
    },
    {
      id: "about" as const,
      label: t("nav.about"),
      icon: Info,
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
              navigate("/drive/my-drive");
            }
          }}
          title={t("page.backToDrive")}
        >
          <ArrowLeft className="h-5 w-5" />
        </Button>
        <div className="flex items-center gap-2.5">
          <img src="/teledrive.png" alt="TeleDrive" className="h-7 w-7 object-contain shrink-0" />
          <h2 className="text-lg font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3]">
            {isMobile && mobileShowContent
              ? sections.find((s) => s.id === activeSection)?.label ?? t("page.title")
              : t("page.title")}
          </h2>
        </div>
      </header>

      {/* Main settings body */}
      <div className="flex-1 flex overflow-hidden">
        {/* Desktop Split View: Nav List */}
        {(!isMobile || !mobileShowContent) && (
          <aside className="w-full md:w-[var(--sidebar-width)] shrink-0 overflow-y-auto px-3 py-2 pb-[max(var(--safe-area-bottom,1.5rem),1.5rem)] md:pb-[max(0.75rem,var(--safe-area-bottom,0px))] flex flex-col justify-between">
            <div className="space-y-1">
              {sections.map((sec) => {
                const Icon = sec.icon;
                const isSelected = activeSection === sec.id;
                return (
                  <button
                    key={sec.id}
                    onClick={() => (isMobile ? handleMobileSelect(sec.id) : setActiveSection(sec.id))}
                    className={`w-full flex items-center justify-between gap-3.5 px-4 ${rowHeightClass} rounded-2xl md:rounded-full text-sm font-medium transition-colors text-left cursor-pointer ${
                      isSelected && !isMobile
                        ? "bg-[#C2E7FF] dark:bg-[#004A77]/60 text-[#001D35] dark:text-[#C2E7FF] font-semibold"
                        : "text-[#444746] dark:text-[#C4C7C5] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.04] active:bg-[#F0F4F9] dark:active:bg-white/[0.06] hover:text-[#1F1F1F] dark:hover:text-[#E3E3E3]"
                    }`}
                  >
                    <div className="flex items-center gap-3.5 min-w-0">
                      <Icon className={`h-5 w-5 md:h-4.5 md:w-4.5 shrink-0 ${isSelected && !isMobile ? "text-[#0B57D0] dark:text-[#8ab4f8]" : "text-[#444746] dark:text-[#C4C7C5]"}`} />
                      <span className="truncate">{sec.label}</span>
                    </div>
                    <ChevronRight className="h-4 w-4 text-[#747775]/60 dark:text-[#9aa0a6]/60 shrink-0 md:hidden" />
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
      {logoutDialogOpen && (
        <div className="fixed inset-0 z-50 flex items-center justify-center p-4">
          {/* Backdrop */}
          <div
            className="absolute inset-0 bg-black/60 dark:bg-black/80 backdrop-blur-xs"
            onClick={() => !isLoggingOut && setLogoutDialogOpen(false)}
          />
          {/* Dialog card */}
          <div className="relative z-10 w-full max-w-sm bg-white dark:bg-[#0d0e11] border border-slate-200 dark:border-white/[0.08] rounded-3xl shadow-2xl p-6 animate-in fade-in zoom-in-95 duration-200">
            {/* Icon */}
            <div className="flex items-center justify-center w-12 h-12 rounded-full bg-rose-50 dark:bg-rose-950/30 border border-rose-200/60 dark:border-rose-500/20 text-rose-600 dark:text-rose-400 mx-auto mb-4">
              <svg
                className="h-6 w-6"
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

            <h3 className="text-base font-semibold text-[#1F1F1F] dark:text-[#E3E3E3] text-center mb-1.5">
              {t("logout.title")}
            </h3>
            <p className="text-sm text-[#444746] dark:text-[#C4C7C5] text-center leading-relaxed mb-6">
              {t("logout.description")}
            </p>

            <div className="flex gap-3">
              <Button
                variant="ghost"
                className="flex-1 rounded-full h-10 text-sm font-medium border border-slate-300 dark:border-white/[0.08] text-slate-700 dark:text-slate-200 hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] cursor-pointer"
                disabled={isLoggingOut}
                onClick={() => setLogoutDialogOpen(false)}
              >
                {t("logout.cancel")}
              </Button>
              <Button
                className="flex-1 rounded-full h-10 text-sm font-medium bg-red-600 hover:bg-red-700 dark:bg-red-600/90 dark:hover:bg-red-600 text-white border-0 shadow-sm cursor-pointer disabled:opacity-40"
                disabled={isLoggingOut}
                onClick={handleLogout}
              >
                {isLoggingOut ? (
                  <span className="flex items-center gap-2">
                    <svg className="h-4 w-4 animate-spin" fill="none" viewBox="0 0 24 24">
                      <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
                      <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8v8z" />
                    </svg>
                    {t("logout.loggingOut")}
                  </span>
                ) : (
                  t("logout.confirm")
                )}
              </Button>
            </div>
          </div>
        </div>
      )}
      <RecoveryDialog />
    </div>
  );
}
