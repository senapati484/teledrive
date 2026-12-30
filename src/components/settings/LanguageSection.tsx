import { Trans, useTranslation } from "react-i18next";
import { Check, Info, Translate as Languages } from "@phosphor-icons/react";
import { SUPPORTED_LANGUAGES } from "@/i18n";
import { cn } from "@/lib/utils";

export default function LanguageSection() {
  const { t, i18n } = useTranslation(["settings", "common"]);

  const currentLanguage = i18n.resolvedLanguage || i18n.language || "en";

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          {t("language.title")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t("language.description")}
        </p>
      </div>

      <div className="p-4 sm:p-6 border border-border rounded-2xl bg-card shadow-xs space-y-4 sm:space-y-5">
        <div>
          <h3 className="text-sm font-semibold text-foreground">
            {t("language.activeLanguage")}
          </h3>
          <p className="text-xs text-muted-foreground mt-0.5">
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
                  "p-3 sm:p-4 min-h-[48px] rounded-xl flex items-center justify-between gap-2 sm:gap-3 border text-left transition-[background-color,border-color,box-shadow] duration-200 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-card",
                  isSelected
                    ? "bg-accent/30 border-primary shadow-xs"
                    : "bg-muted/60 border-border/80 hover:border-slate-300 dark:hover:border-white/[0.1] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.04]"
                )}
                onClick={() => i18n.changeLanguage(lang.code)}
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <Languages weight="duotone"
                    className={cn(
                      "hidden sm:block h-4 w-4 shrink-0",
                      isSelected ? "text-primary" : "text-muted-foreground"
                    )}
                  />
                  <span
                    className={cn(
                      "text-xs font-semibold truncate",
                      isSelected ? "text-accent-foreground" : "text-foreground"
                    )}
                  >
                    {lang.label}
                  </span>
                </div>

                <div
                  className={cn(
                    "h-4 w-4 shrink-0 rounded-full flex items-center justify-center transition-[background-color,border-color]",
                    isSelected
                      ? "bg-primary text-primary-foreground"
                      : "border border-slate-300 dark:border-white/[0.1]"
                  )}
                >
                  {isSelected && <Check weight="bold" className="h-2.5 w-2.5" />}
                </div>
              </button>
            );
          })}
        </div>
      </div>

      {/* Info Callout */}
      <div className="p-4 rounded-2xl bg-muted/60 border border-border/70 text-xs text-muted-foreground leading-relaxed flex items-start gap-3">
        <Info weight="duotone" className="h-4.5 w-4.5 text-primary shrink-0 mt-0.5" />
        <p><Trans t={t} i18nKey="language.callout" components={{ strong: <strong /> }} /></p>
      </div>
    </div>
  );
}
