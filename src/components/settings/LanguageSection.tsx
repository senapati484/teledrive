import { Trans, useTranslation } from "react-i18next";
import { Check, Info, Languages } from "lucide-react";
import { SUPPORTED_LANGUAGES } from "@/i18n";
import { cn } from "@/lib/utils";

export default function LanguageSection() {
  const { t, i18n } = useTranslation(["settings", "common"]);

  const currentLanguage = i18n.resolvedLanguage || i18n.language || "en";

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3]">
          {t("language.title")}
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {t("language.description")}
        </p>
      </div>

      <div className="p-4 sm:p-6 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4 sm:space-y-5">
        <div>
          <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
            {t("language.activeLanguage")}
          </h3>
          <p className="text-xs text-[#747775] dark:text-[#8E918F] mt-0.5">
            {t("language.cardDescription")}
          </p>
        </div>

        <div className="grid grid-cols-2 sm:grid-cols-3 gap-2.5 sm:gap-3.5">
          {SUPPORTED_LANGUAGES.map((lang) => {
            const isSelected = currentLanguage === lang.code;
            return (
              <button
                key={lang.code}
                type="button"
                lang={lang.code}
                aria-pressed={isSelected}
                className={cn(
                  "p-3 sm:p-4 min-h-[48px] rounded-xl flex items-center justify-between gap-2 sm:gap-3 border text-left transition-all duration-200 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-white dark:focus-visible:ring-offset-[#0c0d0f]",
                  isSelected
                    ? "bg-[#C2E7FF]/25 dark:bg-[#004A77]/40 border-[#0B57D0] dark:border-[#1a73e8] shadow-xs"
                    : "bg-[#F0F4F9]/60 dark:bg-[#060709] border-slate-200/80 dark:border-white/[0.06] hover:border-slate-300 dark:hover:border-white/[0.1] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.04]"
                )}
                onClick={() => i18n.changeLanguage(lang.code)}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <Languages
                    className={cn(
                      "h-4 w-4 shrink-0",
                      isSelected ? "text-[#0B57D0] dark:text-[#8ab4f8]" : "text-[#444746] dark:text-[#C4C7C5]"
                    )}
                  />
                  <span
                    className={cn(
                      "text-xs font-semibold truncate",
                      isSelected ? "text-[#001D35] dark:text-[#C2E7FF]" : "text-[#1F1F1F] dark:text-[#E3E3E3]"
                    )}
                  >
                    {lang.label}
                  </span>
                </div>

                <div
                  className={cn(
                    "h-4 w-4 shrink-0 rounded-full flex items-center justify-center transition-all",
                    isSelected
                      ? "bg-[#0B57D0] text-white dark:bg-[#1a73e8] dark:text-white"
                      : "border border-slate-300 dark:border-white/[0.1]"
                  )}
                >
                  {isSelected && <Check className="h-2.5 w-2.5 stroke-[3]" />}
                </div>
              </button>
            );
          })}
        </div>
      </div>

      {/* Info Callout */}
      <div className="p-4 rounded-2xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed flex items-start gap-3">
        <Info className="h-4.5 w-4.5 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
        <p><Trans t={t} i18nKey="language.callout" components={{ strong: <strong /> }} /></p>
      </div>
    </div>
  );
}
