import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { open as tauriOpenDialog } from "@tauri-apps/plugin-dialog";
import {
  ArrowCounterClockwise,
  ArrowsClockwise,
  ArrowSquareOut,
  FolderOpen,
  FolderSimple,
  Info,
  Warning as AlertTriangle,
} from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { cn } from "@/lib/utils";
import { logger } from "@/lib/logger";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  getDefaultSyncFolder,
  getOsFileManagerLabel,
  getSyncFolderStatus,
  isSyncFolderSupported,
  loadSyncFolderConfig,
  revealFolderInOs,
  saveSyncFolderConfig,
  startSyncFolderWatch,
  stopSyncFolderWatch,
  SYNC_FOLDER_CHANGE_EVENT,
  type SyncFolderConfig,
  type SyncFolderDirection,
} from "@/lib/sync/syncFolder";
import {
  requestSyncFolderPass,
  useSyncFolderStore,
} from "@/lib/sync/syncFolderEngine";

export default function SyncFolderCard() {
  const { t } = useTranslation("settings");
  const supported = isSyncFolderSupported();
  const fileManagerLabel = getOsFileManagerLabel();

  const [config, setConfig] = useState<SyncFolderConfig>(() => loadSyncFolderConfig());
  const [defaultPath, setDefaultPath] = useState("");
  const [watching, setWatching] = useState(false);
  const [isLoading, setIsLoading] = useState(supported);
  const [isBusy, setIsBusy] = useState(false);
  const [recentEventsCount, setRecentEventsCount] = useState(0);

  const syncing = useSyncFolderStore((s) => s.syncing);
  const currentFile = useSyncFolderStore((s) => s.currentFile);
  const lastSyncAt = useSyncFolderStore((s) => s.lastSyncAt);
  const lastError = useSyncFolderStore((s) => s.lastError);
  const uploadedCount = useSyncFolderStore((s) => s.uploadedCount);
  const downloadedCount = useSyncFolderStore((s) => s.downloadedCount);
  const trashedCount = useSyncFolderStore((s) => s.trashedCount);
  const conflictCount = useSyncFolderStore((s) => s.conflictCount);

  const persistConfig = useCallback((next: SyncFolderConfig) => {
    setConfig(next);
    saveSyncFolderConfig(next);
  }, []);

  useEffect(() => {
    if (!supported) {
      setIsLoading(false);
      return;
    }
    let active = true;
    void (async () => {
      try {
        const [resolvedDefault, status] = await Promise.all([
          getDefaultSyncFolder(),
          getSyncFolderStatus(),
        ]);
        if (!active) return;
        setDefaultPath(resolvedDefault);
        setWatching(status.watching);

        const stored = loadSyncFolderConfig();
        const effectivePath = stored.folderPath || resolvedDefault;
        if (!stored.folderPath && resolvedDefault) {
          const updated: SyncFolderConfig = { ...stored, folderPath: resolvedDefault };
          setConfig(updated);
          saveSyncFolderConfig(updated);
        }
        if (stored.enabled && !status.watching && effectivePath) {
          try {
            const started = await startSyncFolderWatch(effectivePath);
            if (active) setWatching(started.watching);
          } catch (err) {
            logger.warn("[sync-folder] Could not resume watcher:", err);
          }
        }
      } catch (err) {
        logger.warn("[sync-folder] Failed to initialize sync folder:", err);
      } finally {
        if (active) setIsLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [supported]);

  useEffect(() => {
    if (!supported) return;
    let cancelled = false;
    let unlisten: (() => void) | null = null;
    void listen<string[]>(SYNC_FOLDER_CHANGE_EVENT, (event) => {
      const count = Array.isArray(event.payload) ? event.payload.length : 0;
      setRecentEventsCount((prev) => prev + Math.max(count, 1));
    }).then((dispose) => {
      if (cancelled) {
        dispose();
      } else {
        unlisten = dispose;
      }
    });
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [supported]);

  const effectivePath = config.folderPath || defaultPath;

  const handleToggleWatch = async () => {
    if (!supported || isBusy) return;
    const nextEnabled = !config.enabled;
    const targetPath = effectivePath || defaultPath;
    if (nextEnabled && !targetPath) {
      toast.error(
        t("syncFolder.toasts.noPath", "Choose a local folder before enabling watching.")
      );
      return;
    }

    setIsBusy(true);
    try {
      if (nextEnabled) {
        const status = await startSyncFolderWatch(targetPath);
        const resolved = status.path || targetPath;
        setWatching(status.watching);
        setRecentEventsCount(0);
        persistConfig({ ...config, enabled: true, folderPath: resolved });
        useSyncFolderStore.getState().setState({ watching: status.watching });
        toast.success(
          t("syncFolder.toasts.started", "Watching {{path}}", { path: resolved })
        );
        void requestSyncFolderPass();
      } else {
        const status = await stopSyncFolderWatch();
        setWatching(status.watching);
        persistConfig({ ...config, enabled: false });
        useSyncFolderStore.getState().setState({ watching: false });
        toast.success(t("syncFolder.toasts.stopped", "Local folder watcher stopped."));
      }
    } catch (err) {
      logger.error("[sync-folder] Toggle watch failed:", err);
      toast.error(
        err instanceof Error
          ? err.message
          : t("syncFolder.toasts.watchFailed", "Could not update local folder watcher.")
      );
    } finally {
      setIsBusy(false);
    }
  };

  const handleChooseFolder = async () => {
    if (!supported || isBusy) return;
    try {
      const selected = await tauriOpenDialog({
        directory: true,
        multiple: false,
        defaultPath: effectivePath || undefined,
        title: t("syncFolder.chooseTitle", "Choose TeleDrive Sync Folder"),
      });
      if (!selected || typeof selected !== "string") return;

      setIsBusy(true);
      const nextConfig: SyncFolderConfig = { ...config, folderPath: selected };
      if (config.enabled) {
        const status = await startSyncFolderWatch(selected);
        const resolved = status.path || selected;
        setWatching(status.watching);
        setRecentEventsCount(0);
        persistConfig({ ...nextConfig, folderPath: resolved });
      } else {
        persistConfig(nextConfig);
      }
      toast.success(
        t("syncFolder.toasts.folderUpdated", "Sync folder updated to {{path}}", {
          path: selected,
        })
      );
    } catch (err) {
      logger.error("[sync-folder] Folder picker failed:", err);
      toast.error(t("syncFolder.toasts.pickFailed", "Could not select that folder."));
    } finally {
      setIsBusy(false);
    }
  };

  const handleResetDefault = async () => {
    if (!supported || !defaultPath || isBusy) return;
    setIsBusy(true);
    try {
      if (config.enabled) {
        const status = await startSyncFolderWatch(defaultPath);
        setWatching(status.watching);
        setRecentEventsCount(0);
        persistConfig({ ...config, folderPath: status.path || defaultPath });
      } else {
        persistConfig({ ...config, folderPath: defaultPath });
      }
    } catch (err) {
      logger.error("[sync-folder] Reset default failed:", err);
      toast.error(t("syncFolder.toasts.watchFailed", "Could not update local folder watcher."));
    } finally {
      setIsBusy(false);
    }
  };

  const handleRevealFolder = async () => {
    if (!supported || !effectivePath || isBusy) return;
    setIsBusy(true);
    try {
      const canonical = await revealFolderInOs(effectivePath);
      if (canonical && canonical !== config.folderPath) {
        persistConfig({ ...config, folderPath: canonical });
      }
    } catch (err) {
      logger.error("[sync-folder] Reveal folder failed:", err);
      toast.error(
        err instanceof Error
          ? err.message
          : t("syncFolder.toasts.openFailed", "Could not open folder in {{manager}}.", {
              manager: fileManagerLabel,
            })
      );
    } finally {
      setIsBusy(false);
    }
  };

  const handleDirectionChange = (direction: SyncFolderDirection) => {
    persistConfig({ ...config, direction });
  };

  const handleToggleSyncDeletes = () => {
    const next = !config.syncDeletes;
    persistConfig({ ...config, syncDeletes: next });
    toast.success(
      next
        ? t("syncFolder.toasts.deletesEnabled", "Deletions will move to Trash.")
        : t("syncFolder.toasts.deletesDisabled", "Deletions will no longer propagate.")
    );
  };

  const handleSyncNow = () => {
    if (!supported || !config.enabled || syncing) return;
    void requestSyncFolderPass();
  };

  const formattedLastSync = lastSyncAt
    ? new Date(lastSyncAt).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })
    : null;

  return (
    <div className="p-4 sm:p-6 border border-border rounded-2xl bg-card shadow-xs space-y-5">
      <div className="flex items-center justify-between gap-4">
        <div className="flex items-start gap-3 min-w-0">
          <div className="h-9 w-9 rounded-xl bg-primary/10 text-primary flex items-center justify-center shrink-0 mt-0.5">
            <FolderSimple weight="duotone" className="h-4.5 w-4.5" />
          </div>
          <div className="space-y-1 min-w-0">
            <div className="flex items-center gap-2 flex-wrap">
              <span className="text-sm font-semibold text-foreground">
                {t("syncFolder.title", "Local Sync Folder")}
              </span>
              <span
                className={cn(
                  "inline-flex items-center gap-1.5 text-[11px] font-semibold px-2.5 py-0.5 rounded-full",
                  syncing
                    ? "bg-accent text-accent-foreground"
                    : watching
                      ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                      : "bg-muted text-muted-foreground"
                )}
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    "h-1.5 w-1.5 rounded-full",
                    syncing
                      ? "bg-primary animate-pulse"
                      : watching
                        ? "bg-emerald-600 dark:bg-emerald-400"
                        : "bg-slate-400 dark:bg-slate-500"
                  )}
                />
                {syncing
                  ? t("syncFolder.status.syncing", "Syncing…")
                  : watching
                    ? t("syncFolder.status.active", "Sync active")
                    : t("syncFolder.status.stopped", "Stopped")}
              </span>
              {!syncing && recentEventsCount > 0 && watching && (
                <span className="inline-flex items-center text-[11px] font-medium px-2 py-0.5 rounded-full bg-accent text-accent-foreground tabular-nums">
                  {t("syncFolder.status.changesDetected", "{{count}} detected", {
                    count: recentEventsCount,
                  })}
                </span>
              )}
            </div>
            <p className="text-xs text-muted-foreground leading-relaxed">
              {t(
                "syncFolder.description",
                "Zero-driver folder sync between your OS file manager and Telegram. Works on macOS, Windows, and Linux without paid certificates or kernel drivers."
              )}
            </p>
          </div>
        </div>

        {isLoading ? (
          <div className="h-6 w-11 shrink-0 rounded-full bg-muted animate-pulse" />
        ) : (
          <button
            type="button"
            role="switch"
            aria-checked={config.enabled}
            aria-label={t("syncFolder.enableLabel", "Watch local sync folder")}
            disabled={!supported || isBusy}
            onClick={() => void handleToggleWatch()}
            className={cn(
              "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-primary/50 focus-visible:ring-offset-2 focus-visible:ring-offset-card disabled:opacity-60 disabled:cursor-not-allowed",
              config.enabled ? "bg-primary" : "bg-slate-300 dark:bg-white/20"
            )}
          >
            <span
              className={cn(
                "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out",
                config.enabled ? "translate-x-5" : "translate-x-0"
              )}
            />
          </button>
        )}
      </div>

      {/* Folder Path + Actions */}
      <div className="space-y-2 pt-4 border-t border-border/70">
        <Label htmlFor="sync-folder-path">
          {t("syncFolder.pathLabel", "Folder location")}
        </Label>
        <div className="flex flex-col sm:flex-row sm:items-center gap-2">
          <Input
            id="sync-folder-path"
            readOnly
            value={
              effectivePath ||
              (supported
                ? t("syncFolder.pathLoading", "Resolving default folder…")
                : t("syncFolder.desktopOnly", "Available in the TeleDrive desktop app"))
            }
            className="font-mono text-xs select-text h-10 sm:h-9 flex-1 min-w-0"
          />
          <div className="flex items-center gap-2 shrink-0">
            <Button
              type="button"
              variant="outline"
              disabled={!supported || isBusy}
              onClick={() => void handleChooseFolder()}
              className="h-10 sm:h-9 px-3 rounded-xl text-xs font-medium gap-1.5 cursor-pointer"
            >
              <FolderOpen weight="duotone" className="h-4 w-4" />
              {t("syncFolder.actions.choose", "Choose")}
            </Button>
            {defaultPath && config.folderPath && config.folderPath !== defaultPath && (
              <Button
                type="button"
                variant="outline"
                size="icon"
                disabled={!supported || isBusy}
                onClick={() => void handleResetDefault()}
                aria-label={t("syncFolder.actions.resetDefault", "Reset to ~/TeleDrive")}
                title={t("syncFolder.actions.resetDefault", "Reset to ~/TeleDrive")}
                className="h-10 w-10 sm:h-9 sm:w-9 shrink-0 rounded-xl cursor-pointer"
              >
                <ArrowCounterClockwise weight="bold" className="h-4 w-4" />
              </Button>
            )}
          </div>
        </div>
      </div>

      {/* Preferred Mode (saved for automatic transfer loop) + Reveal Button */}
      <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
        <div
          role="radiogroup"
          aria-label={t("syncFolder.modeLabel", "Sync mode preference")}
          className="inline-flex items-center p-1 rounded-full bg-muted border border-border/70 gap-1"
        >
          {(
            [
              { id: "two-way", label: t("syncFolder.modes.twoWay", "Two-way") },
              { id: "upload-only", label: t("syncFolder.modes.uploadOnly", "Upload only") },
            ] as const
          ).map((mode) => {
            const active = config.direction === mode.id;
            return (
              <button
                key={mode.id}
                type="button"
                role="radio"
                aria-checked={active}
                disabled={!supported}
                onClick={() => handleDirectionChange(mode.id)}
                className={cn(
                  "px-3 py-1.5 rounded-full text-xs font-medium transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary/50 disabled:opacity-60 disabled:cursor-not-allowed",
                  active
                    ? "bg-card text-foreground shadow-xs font-semibold"
                    : "text-muted-foreground hover:text-foreground"
                )}
              >
                {mode.label}
              </button>
            );
          })}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            variant="outline"
            disabled={!supported || !config.enabled || syncing || isBusy}
            onClick={handleSyncNow}
            className="h-10 sm:h-9 px-3.5 rounded-full text-xs font-semibold gap-1.5 cursor-pointer"
          >
            <ArrowsClockwise
              weight="bold"
              className={cn("h-3.5 w-3.5", syncing && "animate-spin")}
            />
            {syncing
              ? t("syncFolder.actions.syncing", "Syncing…")
              : t("syncFolder.actions.syncNow", "Sync now")}
          </Button>
          <Button
            type="button"
            variant="outline"
            disabled={!supported || !effectivePath || isBusy}
            onClick={() => void handleRevealFolder()}
            className="h-10 sm:h-9 px-4 rounded-full text-xs font-semibold gap-2 cursor-pointer"
          >
            <ArrowSquareOut weight="duotone" className="h-4 w-4" />
            {t("syncFolder.actions.openInOs", "Open in {{manager}}", {
              manager: fileManagerLabel,
            })}
          </Button>
        </div>
      </div>

      {/* Opt-in Recoverable Delete Propagation */}
      <div className="flex items-center justify-between gap-4 pt-3 border-t border-border/70">
        <div className="space-y-0.5 min-w-0">
          <span className="text-xs font-semibold text-foreground">
            {t("syncFolder.deletes.title", "Propagate deletions to Trash")}
          </span>
          <p className="text-[11px] text-muted-foreground leading-relaxed">
            {t(
              "syncFolder.deletes.description",
              "Moves removed files to TeleDrive Trash or .teledrive-trash instead of permanently deleting them."
            )}
          </p>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={Boolean(config.syncDeletes)}
          aria-label={t("syncFolder.deletes.title", "Propagate deletions to Trash")}
          disabled={!supported || isBusy}
          onClick={handleToggleSyncDeletes}
          className={cn(
            "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-primary/50 focus-visible:ring-offset-2 focus-visible:ring-offset-card disabled:opacity-60 disabled:cursor-not-allowed",
            config.syncDeletes ? "bg-primary" : "bg-slate-300 dark:bg-white/20"
          )}
        >
          <span
            className={cn(
              "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out",
              config.syncDeletes ? "translate-x-5" : "translate-x-0"
            )}
          />
        </button>
      </div>

      {/* Live Transfer Telemetry */}
      {(syncing ||
        formattedLastSync ||
        uploadedCount > 0 ||
        downloadedCount > 0 ||
        trashedCount > 0 ||
        conflictCount > 0) && (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1.5 text-[11px] text-muted-foreground tabular-nums pt-1">
          {syncing && currentFile ? (
            <span className="text-foreground font-medium truncate max-w-full">
              {t("syncFolder.telemetry.current", "Transferring: {{name}}", { name: currentFile })}
            </span>
          ) : (
            <>
              {formattedLastSync && (
                <span>
                  {t("syncFolder.telemetry.lastSync", "Last synced at {{time}}", {
                    time: formattedLastSync,
                  })}
                </span>
              )}
              <span>
                {t("syncFolder.telemetry.counts", "{{up}} uploaded · {{down}} downloaded", {
                  up: uploadedCount,
                  down: downloadedCount,
                })}
                {trashedCount > 0
                  ? ` · ${t("syncFolder.telemetry.trashed", "{{count}} trashed", {
                      count: trashedCount,
                    })}`
                  : ""}
              </span>
              {conflictCount > 0 && (
                <span className="text-amber-700 dark:text-amber-300 font-medium">
                  {t("syncFolder.telemetry.conflicts", "{{count}} conflict copy kept", {
                    count: conflictCount,
                  })}
                </span>
              )}
            </>
          )}
        </div>
      )}

      {lastError && (
        <div
          role="alert"
          className="select-text flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3.5 py-2.5 text-xs text-amber-800 dark:text-amber-300"
        >
          <AlertTriangle weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
          <span>{lastError}</span>
        </div>
      )}

      {/* Safety Notice */}
      <div className="flex items-start gap-2.5 rounded-xl border border-border/70 bg-muted/60 px-3.5 py-2.5 text-xs text-muted-foreground leading-relaxed">
        <Info weight="duotone" className="h-4 w-4 text-primary shrink-0 mt-0.5" />
        <span>
          {config.syncDeletes
            ? t(
                "syncFolder.safetyNoteDeletesOn",
                "Trash sync is on: removed files move to TeleDrive Trash or .teledrive-trash so you can recover them anytime. Simultaneous edits keep both copies with a conflict suffix."
              )
            : t(
                "syncFolder.safetyNote",
                "Non-destructive sync is active: new and edited files transfer automatically, and simultaneous edits keep both copies with a conflict suffix. Deletions are skipped until you opt in above."
              )}
        </span>
      </div>
    </div>
  );
}
