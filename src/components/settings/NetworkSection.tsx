import { Check, Gauge, Info } from "lucide-react";
import { useTranslation } from "react-i18next";
import ProxySettingsPanel from "@/components/network/ProxySettingsPanel";
import { cn } from "@/lib/utils";
import { useUIStore, type UploadConcurrencyMode } from "@/stores/uiStore";

const UPLOAD_MODES: { value: UploadConcurrencyMode; labelKey: string; descKey: string; fallbackLabel: string; fallbackDesc: string }[] = [
  {
    value: "conservative",
    labelKey: "network.parallelUploads.conservative.label",
    descKey: "network.parallelUploads.conservative.description",
    fallbackLabel: "Conservative",
    fallbackDesc: "1 large / 2 small · 2 chunks · 1 connection",
  },
  {
    value: "balanced",
    labelKey: "network.parallelUploads.balanced.label",
    descKey: "network.parallelUploads.balanced.description",
    fallbackLabel: "Balanced",
    fallbackDesc: "1 large / 4 small · 4 chunks · 2 connections (Default)",
  },
  {
    value: "fast",
    labelKey: "network.parallelUploads.fast.label",
    descKey: "network.parallelUploads.fast.description",
    fallbackLabel: "Fast",
    fallbackDesc: "2 large / 6 small · 8 chunks · 4 connections",
  },
];

export default function NetworkSection() {
  const { t } = useTranslation("settings");
  const uploadConcurrencyMode = useUIStore((s) => s.uploadConcurrencyMode);
  const setUploadConcurrencyMode = useUIStore((s) => s.setUploadConcurrencyMode);

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3]">
          {t("network.title", "Network & Proxy")}
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {t(
            "network.description",
            "Configure an MTProto, SOCKS5, or HTTP proxy when Telegram direct connections are restricted in your region."
          )}
        </p>
      </div>

      <div className="p-5 sm:p-6 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
        <div className="flex items-start gap-3">
          <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0 mt-0.5">
            <Gauge className="h-4.5 w-4.5" />
          </div>
          <div className="space-y-0.5">
            <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {t("network.parallelUploads.title", "Parallel Uploads")}
            </h3>
            <p className="text-xs text-[#747775] dark:text-[#8E918F]">
              {t(
                "network.parallelUploads.description",
                "Balance upload speed against Telegram rate limits. Adaptive FLOOD_WAIT backoff stays active in all modes."
              )}
            </p>
          </div>
        </div>

        <div
          role="radiogroup"
          aria-label={t("network.parallelUploads.title", "Parallel Uploads")}
          className="grid grid-cols-1 sm:grid-cols-3 gap-2.5"
        >
          {UPLOAD_MODES.map((opt) => {
            const active = uploadConcurrencyMode === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => setUploadConcurrencyMode(opt.value)}
                className={cn(
                  "p-3.5 rounded-xl border text-left transition-all duration-150 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-white dark:focus-visible:ring-offset-[#0c0d0f]",
                  active
                    ? "border-[#0B57D0] bg-[#E8F0FE]/40 dark:bg-[#0B57D0]/15 dark:border-[#8ab4f8] shadow-xs"
                    : "border-slate-200/80 dark:border-white/[0.08] bg-slate-50/40 dark:bg-white/[0.02] hover:border-slate-300 dark:hover:border-white/[0.15]"
                )}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className={cn("text-xs font-semibold", active ? "text-[#001D35] dark:text-[#C2E7FF]" : "text-[#1F1F1F] dark:text-[#E3E3E3]")}>
                    {t(opt.labelKey, opt.fallbackLabel)}
                  </span>
                  <span
                    className={cn(
                      "h-4 w-4 rounded-full flex items-center justify-center shrink-0 transition-colors",
                      active
                        ? "bg-[#0B57D0] text-white dark:bg-[#1a73e8]"
                        : "border border-slate-300 dark:border-white/[0.12]"
                    )}
                  >
                    {active && <Check className="h-2.5 w-2.5 stroke-[3]" />}
                  </span>
                </div>
                <div className="text-[11px] text-[#747775] dark:text-[#8E918F] mt-1 tabular-nums leading-relaxed">
                  {t(opt.descKey, opt.fallbackDesc)}
                </div>
              </button>
            );
          })}
        </div>
      </div>

      <div className="p-5 sm:p-6 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs animate-fade-in">
        <ProxySettingsPanel />
      </div>

      <div className="p-4 rounded-2xl border border-slate-200/60 dark:border-white/[0.06] bg-[#F0F4F9] dark:bg-[#060709] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed flex items-start gap-3">
        <Info className="h-4.5 w-4.5 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
        <p>
          {t(
            "network.autoFallbackNote",
            "When no custom proxy is set, TeleDrive automatically falls back between Telegram WebSocket, direct MTProto TCP, and system SOCKS5/HTTP proxies."
          )}
        </p>
      </div>
    </div>
  );
}
