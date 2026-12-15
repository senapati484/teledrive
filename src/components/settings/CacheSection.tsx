import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { open as tauriOpenDialog } from "@tauri-apps/plugin-dialog";
import { Database, FolderOpen, HardDrive, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { cn } from "@/lib/utils";
import { logger } from "@/lib/logger";
import {
  clearDiskCache,
  getCacheSettings,
  getCacheStats,
  setCacheSettings,
  type DiskCacheSettings,
  type DiskCacheStats,
} from "@/lib/cache/settings";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";

function formatBytes(bytes: number): string {
  if (!bytes || !Number.isFinite(bytes) || bytes <= 0) return "0 MB";
  const mb = bytes / (1024 * 1024);
  if (mb >= 1024) {
    return `${(mb / 1024).toFixed(2)} GB`;
  }
  return `${mb.toFixed(1)} MB`;
}

function formatLimitLabel(mb: number): string {
  if (mb >= 1024) {
    const gb = mb / 1024;
    return Number.isInteger(gb) ? `${gb} GB` : `${gb.toFixed(1)} GB`;
  }
  return `${mb} MB`;
}

const DEFAULT_SETTINGS: DiskCacheSettings = {
  enabled: false,
  maxSizeMb: 1024,
  cacheDir: "",
};

const DEFAULT_STATS: DiskCacheStats = {
  usedBytes: 0,
  fileCount: 0,
  previewUsedBytes: 0,
  previewFileCount: 0,
  cacheDir: "",
};

export default function CacheSection() {
  const { t } = useTranslation("settings");
  const [settings, setSettings] = useState<DiskCacheSettings>(DEFAULT_SETTINGS);
  const [stats, setStats] = useState<DiskCacheStats>(DEFAULT_STATS);
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [clearing, setClearing] = useState(false);

  const refreshStats = useCallback(async () => {
    try {
      const next = await getCacheStats();
      setStats(next);
    } catch (err) {
      logger.warn("[cache] Failed to refresh cache stats:", err);
    }
  }, []);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const [loaded, loadedStats] = await Promise.all([
          getCacheSettings(),
          getCacheStats(),
        ]);
        if (active) {
          setSettings(loaded);
          setStats(loadedStats);
        }
      } catch (err) {
        logger.warn("[cache] Failed to load cache settings:", err);
      } finally {
        if (active) setLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  const persist = useCallback(
    async (nextSettings: DiskCacheSettings, successMessage?: string) => {
      if (saving) return;
      setSaving(true);
      try {
        const saved = await setCacheSettings(nextSettings);
        setSettings(saved);
        await refreshStats();
        if (successMessage) toast.success(successMessage);
      } catch (err) {
        logger.error("[cache] Failed to save cache settings:", err);
        toast.error(t("cache.toasts.saveFailed", "Could not update disk cache settings."));
      } finally {
        setSaving(false);
      }
    },
    [refreshStats, saving, t]
  );

  const handleToggle = () => {
    const next = { ...settings, enabled: !settings.enabled };
    void persist(
      next,
      next.enabled
        ? t("cache.toasts.enabled", "Local disk cache enabled.")
        : t("cache.toasts.disabled", "Local disk cache disabled.")
    );
  };

  const handlePickDirectory = async () => {
    try {
      const selected = await tauriOpenDialog({
        directory: true,
        multiple: false,
        defaultPath: settings.cacheDir || undefined,
      });
      if (typeof selected === "string" && selected.trim()) {
        setSettings((prev) => ({ ...prev, cacheDir: selected }));
      }
    } catch (err) {
      logger.warn("[cache] Failed to pick cache directory:", err);
    }
  };

  const handleClear = async () => {
    if (clearing) return;
    setClearing(true);
    try {
      const nextStats = await clearDiskCache();
      setStats(nextStats);
      toast.success(t("cache.toasts.cleared", "Disk cache cleared."));
    } catch (err) {
      logger.error("[cache] Failed to clear disk cache:", err);
      toast.error(t("cache.toasts.clearFailed", "Failed to clear disk cache."));
    } finally {
      setClearing(false);
    }
  };

  return (
    <div className="space-y-6 select-none max-w-2xl">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3] flex items-center gap-2">
          <Database className="h-5 w-5 text-[#0B57D0] dark:text-[#8ab4f8]" />
          <span>{t("cache.title", "Local Disk Cache")}</span>
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {t(
            "cache.description",
            "Optionally cache accessed WebDAV and mounted drive files locally with LRU eviction for faster repeated reads."
          )}
        </p>
      </div>

      {/* Main Settings Card */}
      <div className="p-6 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5">
        <div className="flex items-center justify-between gap-4">
          <div className="flex items-start gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0 mt-0.5">
              <HardDrive className="h-4.5 w-4.5" />
            </div>
            <div className="space-y-0.5">
              <div className="text-sm font-semibold text-slate-900 dark:text-white">
                {t("cache.enable.title", "Enable local disk cache")}
              </div>
              <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                {t(
                  "cache.enable.description",
                  "Caches accessed files and 1 MB head/tail previews on disk. When disabled, no local cache files are created."
                )}
              </p>
            </div>
          </div>

          {loading ? (
            <div className="h-6 w-11 shrink-0 rounded-full bg-slate-200 dark:bg-white/10 animate-pulse" />
          ) : (
            <button
              type="button"
              role="switch"
              aria-checked={settings.enabled}
              aria-label={t("cache.enable.title", "Enable local disk cache")}
              disabled={saving}
              onClick={handleToggle}
              className={cn(
                "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-hidden disabled:opacity-60",
                settings.enabled ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/20"
              )}
            >
              <span
                className={cn(
                  "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm transition duration-200 ease-in-out",
                  settings.enabled ? "translate-x-5" : "translate-x-0"
                )}
              />
            </button>
          )}
        </div>

        {/* Max Size Slider (100 MB - 10 GB) */}
        <div className="space-y-2 pt-2 border-t border-slate-100 dark:border-white/[0.06]">
          <div className="flex items-center justify-between text-xs">
            <Label htmlFor="cache-max-size">
              {t("cache.maxSizeLabel", "Maximum Cache Size")}
            </Label>
            <span className="font-semibold text-[#0B57D0] dark:text-[#8ab4f8]">
              {formatLimitLabel(settings.maxSizeMb)}
            </span>
          </div>
          <input
            id="cache-max-size"
            type="range"
            min={100}
            max={10240}
            step={100}
            value={Math.min(10240, Math.max(100, settings.maxSizeMb))}
            disabled={saving || loading}
            onChange={(e) =>
              setSettings((prev) => ({
                ...prev,
                maxSizeMb: Number(e.target.value),
              }))
            }
            className="w-full accent-[#0B57D0] cursor-pointer"
          />
          <div className="flex justify-between text-[11px] text-slate-500 dark:text-slate-400">
            <span>100 MB</span>
            <span>5 GB</span>
            <span>10 GB</span>
          </div>
        </div>

        {/* Cache Directory Picker */}
        <div className="space-y-1.5">
          <Label htmlFor="cache-dir-input">
            {t("cache.directoryLabel", "Cache Directory")}
          </Label>
          <div className="flex items-center gap-2">
            <Input
              id="cache-dir-input"
              value={settings.cacheDir}
              disabled={saving || loading}
              onChange={(e) =>
                setSettings((prev) => ({ ...prev, cacheDir: e.target.value }))
              }
              placeholder={t("cache.directoryPlaceholder", "Default app cache folder")}
            />
            <Button
              type="button"
              variant="outline"
              disabled={saving || loading}
              onClick={() => void handlePickDirectory()}
            >
              <FolderOpen className="h-4 w-4 mr-1.5" />
              {t("cache.browse", "Browse")}
            </Button>
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            disabled={saving || loading}
            onClick={() =>
              void persist(
                settings,
                t("cache.toasts.saved", "Disk cache settings saved.")
              )
            }
          >
            <RefreshCw className={cn("h-4 w-4 mr-2", saving && "animate-spin")} />
            {t("cache.apply", "Apply")}
          </Button>
        </div>
      </div>

      {/* Cache Stats & Clear Card */}
      <div className="p-5 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
        <div className="flex items-center justify-between gap-4">
          <h3 className="text-sm font-semibold text-slate-900 dark:text-white">
            {t("cache.statsTitle", "Cache Usage")}
          </h3>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={clearing || loading}
            onClick={() => void handleClear()}
            className="text-red-600 dark:text-red-400 border-red-200 dark:border-red-900/40 hover:bg-red-50 dark:hover:bg-red-950/20"
          >
            <Trash2 className="h-3.5 w-3.5 mr-1.5" />
            {t("cache.clearButton", "Clear Cache")}
          </Button>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06]">
            <span className="text-[11px] font-medium text-slate-500 dark:text-slate-400 block">
              {t("cache.stats.usedSize", "Cached Size")}
            </span>
            <span className="font-bold text-base text-slate-900 dark:text-white">
              {formatBytes(stats.usedBytes)}
            </span>
          </div>
          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06]">
            <span className="text-[11px] font-medium text-slate-500 dark:text-slate-400 block">
              {t("cache.stats.fileCount", "Cached Files")}
            </span>
            <span className="font-bold text-base text-slate-900 dark:text-white">
              {stats.fileCount}
            </span>
          </div>
          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06]">
            <span className="text-[11px] font-medium text-slate-500 dark:text-slate-400 block">
              {t("cache.stats.previewSize", "Preview Cache (1 MB)")}
            </span>
            <span className="font-bold text-base text-slate-900 dark:text-white">
              {formatBytes(stats.previewUsedBytes)} ({stats.previewFileCount})
            </span>
          </div>
        </div>
      </div>
    </div>
  );
}
