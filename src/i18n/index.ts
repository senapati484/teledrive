import i18n from "i18next";
import LanguageDetector from "i18next-browser-languagedetector";
import { initReactI18next } from "react-i18next";

/**
 * Translation resources live in `locales/<language>/<namespace>.json`.
 * Only English (`en`) is eagerly bundled as the synchronous fallback so
 * startup does not parse and retain ~1 MB of unused locale JSON in RAM.
 * Other languages load lazily on demand via `import.meta.glob`.
 */
const enModules = import.meta.glob<{ default: Record<string, unknown> }>("./locales/en/*.json", {
  eager: true,
});

const lazyLocaleModules = import.meta.glob<{ default: Record<string, unknown> }>([
  "./locales/*/*.json",
  "!./locales/en/*.json",
]);

const enResources: Record<string, Record<string, unknown>> = {};
for (const [path, mod] of Object.entries(enModules)) {
  const match = path.match(/\.\/locales\/en\/([^/]+)\.json$/);
  if (!match) continue;
  enResources[match[1]] = mod.default;
}

const resources: Record<string, Record<string, Record<string, unknown>>> = {
  en: enResources,
};

const lazyLocaleBackend = {
  type: "backend" as const,
  init() {},
  read(
    language: string,
    namespace: string,
    callback: (error: Error | null, data?: Record<string, unknown> | false) => void
  ) {
    if (language === "en") {
      callback(null, enResources[namespace] ?? false);
      return;
    }
    const key = `./locales/${language}/${namespace}.json`;
    const loader = lazyLocaleModules[key];
    if (!loader) {
      callback(null, false);
      return;
    }
    loader()
      .then((mod) => callback(null, mod.default))
      .catch((err) => callback(err instanceof Error ? err : new Error(String(err)), false));
  },
};

export const SUPPORTED_LANGUAGES = [
  { code: "en", label: "English" },
  { code: "pt-BR", label: "Português (Brasil)" },
  { code: "es", label: "Español" },
  { code: "zh-TW", label: "繁體中文" },
  { code: "zh-CN", label: "简体中文" },
  { code: "hi", label: "हिन्दी" },
  { code: "fr", label: "Français" },
  { code: "id", label: "Bahasa Indonesia" },
  { code: "ja", label: "日本語" },
  { code: "de", label: "Deutsch" },
  { code: "ru", label: "Русский" },
  { code: "bn", label: "বাংলা" },
  { code: "ar", label: "العربية" },
] as const;

export type SupportedLanguage = (typeof SUPPORTED_LANGUAGES)[number]["code"];

export const LANGUAGE_STORAGE_KEY = "teledrive-language";

void i18n
  .use(lazyLocaleBackend)
  .use(LanguageDetector)
  .use(initReactI18next)
  .init({
    resources,
    partialBundledLanguages: true,
    fallbackLng: "en",
    supportedLngs: SUPPORTED_LANGUAGES.map((l) => l.code),
    // "pt" / "pt-PT" system locales fall back to pt-BR before English.
    nonExplicitSupportedLngs: false,
    load: "currentOnly",
    defaultNS: "common",
    ns: Object.keys(resources.en ?? {}),
    interpolation: { escapeValue: false },
    detection: {
      order: ["localStorage", "navigator"],
      lookupLocalStorage: LANGUAGE_STORAGE_KEY,
      caches: ["localStorage"],
      convertDetectedLanguage: (lng: string) => {
        const lower = lng.toLowerCase();
        if (lower.startsWith("pt")) return "pt-BR";
        if (lower.startsWith("es")) return "es";
        if (lower === "zh-tw" || lower === "zh-hk" || lower === "zh-mo" || lower.includes("hant")) return "zh-TW";
        if (lower.startsWith("zh")) return "zh-CN";
        if (lower.startsWith("hi")) return "hi";
        if (lower.startsWith("fr")) return "fr";
        if (lower.startsWith("id") || lower.startsWith("in")) return "id";
        if (lower.startsWith("ja")) return "ja";
        if (lower.startsWith("de")) return "de";
        if (lower.startsWith("ru")) return "ru";
        if (lower.startsWith("bn")) return "bn";
        if (lower.startsWith("ar")) return "ar";
        return lng;
      },
    },
    returnNull: false,
  });

const RTL_LANGUAGES = new Set(["ar"]);

const applyDocumentLanguage = (lng: string) => {
  if (typeof document === "undefined") return;
  document.documentElement.lang = lng;
  document.documentElement.dir = RTL_LANGUAGES.has(lng.split("-")[0]) ? "rtl" : "ltr";
};

i18n.on("languageChanged", (lng) => {
  applyDocumentLanguage(lng);
});
applyDocumentLanguage(i18n.resolvedLanguage ?? "en");

export default i18n;
