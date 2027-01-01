import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ArrowsClockwise as FolderSync,
  CursorClick as MousePointerClick,
  DeviceMobile as Smartphone,
  Eye,
  FileCode as FileCode2,
  Globe,
  Lightning as Zap,
  ShieldCheck,
  Sparkle as Sparkles,
  Stack as Layers,
  Star,
  X,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import { APP_VERSION } from "@/lib/telegram/config";
import { runtimeGetVersion, runtimeOpenUrl } from "@/lib/runtime/bridge";
import { parseFeatureItem, type WhatsNewIconKey } from "@/lib/support/whatsNewLogic";

import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { useSupportStore } from "@/stores/supportStore";

const GITHUB_URL = "https://github.com/senapati484/teledrive";

const ICON_MAP: Record<WhatsNewIconKey, typeof Sparkles> = {
  security: ShieldCheck,
  transfer: Layers,
  speed: Zap,
  preview: Eye,
  sync: FolderSync,
  mobile: Smartphone,
  code: FileCode2,
  language: Globe,
  dnd: MousePointerClick,
  sparkle: Sparkles,
};

export default function WhatsNewDialog() {
  const { t } = useTranslation(["support", "settings"]);
  const [open, setOpen] = useState(false);
  const [version, setVersion] = useState<string | null>(null);
  const contentRef = useRef<HTMLDivElement>(null);

  const lastSeenVersion = useSupportStore((s) => s.lastSeenVersion);
  const starredAt = useSupportStore((s) => s.starredAt);
  const markWhatsNewSeen = useSupportStore((s) => s.markWhatsNewSeen);
  const markStarred = useSupportStore((s) => s.markStarred);

  useEffect(() => {
    let cancelled = false;
    // Listen for manual trigger events (e.g. from About section or console)
    const handleTrigger = () => setOpen(true);
    window.addEventListener("teledrive:show-whats-new", handleTrigger);
    (window as unknown as { showWhatsNew?: () => void }).showWhatsNew = handleTrigger;

    runtimeGetVersion(APP_VERSION).then((v) => {
      if (cancelled) return;
      setVersion(v);
      if (v !== lastSeenVersion) {
        setOpen(true);
      }
    });

    return () => {
      cancelled = true;
      window.removeEventListener("teledrive:show-whats-new", handleTrigger);
      delete (window as unknown as { showWhatsNew?: () => void }).showWhatsNew;
    };
  }, [lastSeenVersion]);

  const dismiss = () => {
    markWhatsNewSeen(version ?? APP_VERSION);
    setOpen(false);
  };

  const handleStar = async () => {
    try {
      await runtimeOpenUrl(GITHUB_URL);
    } catch {
      toast.error(t("settings:about.toasts.openLinkFailed"));
    }
    markStarred();
    dismiss();
  };

  const rawFeatures = t("whatsNew.features", { returnObjects: true });
  const features: string[] = Array.isArray(rawFeatures) ? rawFeatures : [];

  // Strip leading emoji to avoid double stars in button
  const rawStarButton = t("whatsNew.starButton");
  const starButtonText = rawStarButton.replace(/^[⭐\s]+/, "").trim() || rawStarButton;

  const versionToken = version ? `v${version}` : null;
  const rawSubtitle = t("whatsNew.subtitle", { defaultValue: "" });
  const versionIdx = versionToken ? rawSubtitle.indexOf(versionToken) : -1;

  return (
    <Dialog open={open} onOpenChange={(next) => { if (!next) dismiss(); }}>
      <DialogContent
        ref={contentRef}
        tabIndex={-1}
        showCloseButton={false}
        onOpenAutoFocus={(e) => {
          e.preventDefault();
          contentRef.current?.focus();
        }}
        className="w-[calc(100%-1.5rem)] sm:w-[calc(100%-2rem)] max-w-[460px] sm:max-w-[496px] p-0 sm:p-0 gap-0 rounded-[20px] border border-[#e0e3e7] dark:border-white/[0.09] ring-0 bg-white dark:bg-[#0a0a0a] shadow-[0_24px_60px_-16px_rgba(15,23,42,0.18),0_4px_16px_-4px_rgba(15,23,42,0.06)] dark:shadow-[0_28px_72px_-16px_rgba(0,0,0,0.88)] max-h-[calc(100dvh-1.5rem)] sm:max-h-[85dvh] flex flex-col overflow-hidden"
      >
        {/* ── Header ── */}
        <div className="px-4 pt-4 pb-3 sm:px-6 sm:pt-5 sm:pb-4 shrink-0">
          <div className="flex items-start justify-between gap-2.5 sm:gap-3">
            <div className="flex items-center gap-3 sm:gap-3.5 min-w-0 flex-1">
              <img
                src="/teledrive.png"
                alt=""
                width={38}
                height={38}
                draggable={false}
                className="h-9 w-9 sm:h-9.5 sm:w-9.5 shrink-0 object-contain select-none"
              />
              <div className="min-w-0 flex-1">
                <DialogTitle
                  dir="auto"
                  className="text-[16.5px] sm:text-[18px] font-semibold tracking-[-0.02em] text-[#1f1f1f] dark:text-[#e3e3e3] leading-tight pr-0 text-left"
                >
                  {t("whatsNew.title")}
                </DialogTitle>
                <DialogDescription
                  dir="auto"
                  className="mt-0.5 sm:mt-1 text-[12px] sm:text-[13px] text-[#444746] dark:text-[#8e918f] leading-snug text-left"
                >
                  {versionToken && versionIdx >= 0 ? (
                    <>
                      {rawSubtitle.slice(0, versionIdx)}
                      <span
                        dir="ltr"
                        className="inline-flex items-center align-[-0.05em] whitespace-nowrap font-mono tabular-nums text-[11px] sm:text-[11.5px] font-medium px-1.5 py-[3px] rounded-md bg-[#edf2fc] dark:bg-[#004a77]/50 text-[#0b57d0] dark:text-[#a8c7fa] border border-[#0b57d0]/15 dark:border-[#a8c7fa]/25 leading-none"
                      >
                        {versionToken}
                      </span>
                      {rawSubtitle.slice(versionIdx + versionToken.length)}
                    </>
                  ) : (
                    rawSubtitle
                  )}
                </DialogDescription>
              </div>
            </div>

            <button
              type="button"
              onClick={dismiss}
              aria-label={t("whatsNew.close")}
              className="h-11 w-11 -mr-2.5 -mt-2 sm:h-9 sm:w-9 sm:-mr-1.5 sm:-mt-1 rounded-full flex items-center justify-center text-[#444746] hover:text-[#1f1f1f] dark:text-[#8e918f] dark:hover:text-[#e3e3e3] hover:bg-[#f0f4f9] dark:hover:bg-white/[0.08] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] focus-visible:ring-offset-2 focus-visible:ring-offset-white dark:focus-visible:ring-offset-[#0a0a0a] transition-colors cursor-pointer shrink-0"
            >
              <X weight="bold" className="h-4 w-4" />
            </button>
          </div>
        </div>

        {/* ── Feature Highlights List ── */}
        <div className="min-h-0 px-4 sm:px-6 pb-4 sm:pb-5 flex-1 overflow-y-auto overscroll-contain custom-scrollbar">
          <ul className="rounded-2xl bg-[#f8fafd] dark:bg-[#111214] border border-[#e0e3e7]/90 dark:border-white/[0.08] divide-y divide-[#e0e3e7]/80 dark:divide-white/[0.07] overflow-hidden motion-safe:animate-[slideUpFadeIn_0.28s_cubic-bezier(0.16,1,0.3,1)_both]">
            {features.map((feature, i) => {
              const { title, description, iconKey } = parseFeatureItem(feature, i);
              const Icon = ICON_MAP[iconKey] ?? Sparkles;
              return (
                <li
                  key={i}
                  className="flex items-start gap-3 sm:gap-3.5 px-3.5 py-3 sm:px-4 sm:py-3.5 transition-colors duration-150 hover:bg-[#edf2fc]/60 dark:hover:bg-white/[0.03]"
                >
                  <div className="h-8.5 w-8.5 sm:h-9 sm:w-9 rounded-[10px] sm:rounded-[11px] bg-white dark:bg-[#161719] border border-[#e0e3e7]/90 dark:border-white/[0.08] text-[#0b57d0] dark:text-[#a8c7fa] flex items-center justify-center shrink-0 mt-0.5">
                    <Icon weight="duotone" className="h-[17px] w-[17px] sm:h-[18px] sm:w-[18px]" />
                  </div>
                  <div className="min-w-0 flex-1">
                    <h3
                      dir="auto"
                      className="text-[13px] sm:text-[13.5px] font-semibold text-[#1f1f1f] dark:text-[#e3e3e3] leading-[1.35] tracking-[-0.01em] text-left"
                    >
                      {title}
                    </h3>
                    {description && (
                      <p
                        dir="auto"
                        className="mt-0.5 text-[12px] sm:text-[12.5px] text-[#444746] dark:text-[#8e918f] leading-[1.45] sm:leading-[1.48] text-left"
                      >
                        {description}
                      </p>
                    )}
                  </div>
                </li>
              );
            })}
          </ul>
        </div>

        {/* ── Footer Actions ── */}
        <DialogFooter
          className={`px-4 py-3 sm:px-6 sm:py-3.5 border-t border-[#e0e3e7]/80 dark:border-white/[0.08] bg-[#f8fafd] dark:bg-[#111214] flex flex-col-reverse sm:flex-row sm:items-center gap-2 sm:gap-2.5 shrink-0 ${
            starredAt ? "sm:justify-end" : "sm:justify-between"
          }`}
        >
          {!starredAt && (
            <button
              type="button"
              onClick={handleStar}
              className="w-full sm:w-auto h-11 sm:h-9 px-4 inline-flex items-center justify-center gap-2 rounded-lg border border-[#e0e3e7] dark:border-white/[0.12] bg-white hover:bg-[#f0f4f9] dark:bg-[#161719] dark:hover:bg-white/[0.06] text-[#1f1f1f] dark:text-[#e3e3e3] text-[13.5px] sm:text-[13px] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] focus-visible:ring-offset-2 focus-visible:ring-offset-[#f8fafd] dark:focus-visible:ring-offset-[#111214] cursor-pointer active:translate-y-px"
            >
              <Star weight="duotone" className="h-4 w-4 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
              <span dir="auto" className="truncate">{starButtonText}</span>
            </button>
          )}

          <Button
            onClick={dismiss}
            className="w-full sm:w-auto sm:min-w-[96px] h-11 sm:h-9 px-5 rounded-lg text-[13.5px] sm:text-[13px] font-semibold bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa] focus-visible:ring-offset-2 focus-visible:ring-offset-[#f8fafd] dark:focus-visible:ring-offset-[#111214] cursor-pointer border-0 active:translate-y-px"
          >
            <span dir="auto">{t("whatsNew.close")}</span>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
