import { Info } from "lucide-react";
import { useTranslation } from "react-i18next";
import ProxySettingsPanel from "@/components/network/ProxySettingsPanel";

export default function NetworkSection() {
  const { t } = useTranslation("settings");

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
