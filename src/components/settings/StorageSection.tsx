import { useState, useCallback, useEffect, useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { logger } from "@/lib/logger";
import {
  ArrowCounterClockwise as RotateCcw,
  ArrowsClockwise as RefreshCw,
  ArrowsLeftRight as ArrowLeftRight,
  ChatCircle as MessageSquare,
  Check,
  CircleNotch as Loader2,
  Copy,
  Files,
  FolderSimple as Folder,
  HardDrives as HardDrive,
  Info,
  Radio,
  ShieldCheck,
  Trash as Trash2,
} from "@phosphor-icons/react";
import { Trans, useTranslation } from "react-i18next";
import { useFileStore } from "@/stores/fileStore";
import { useUIStore, type SyncIntervalMs } from "@/stores/uiStore";
import { recalculateChannelStorage } from "@/lib/storage/recalculateStorage";
import { isFolderMime } from "@/lib/storage/indexFormat";
import { formatFileSize } from "@/lib/files/formatSize";
import { computeStorageBreakdown } from "@/lib/files/storageBreakdown";
import { SegmentedStorageBar } from "@/components/layout/SegmentedStorageBar";
import { runManualSync } from "@/lib/sync/manualSync";
import { retryIndexDiscovery } from "@/lib/telegram/bootstrap";
import { useRecoveryStore } from "@/stores/recoveryStore";
import {
  getStorageChannelId,
  listEligibleStorageChannels,
  type EligibleChannel,
} from "@/lib/telegram/channelManager";
import { switchActiveChannel } from "@/lib/telegram/accounts";
import { useAuthStore } from "@/stores/authStore";
import { Button } from "@/components/ui/button";
import { getErrorMessage } from "@/lib/utils";
import { toast } from "sonner";

function formatLastSynced(
  timestamp: number | null,
  locale: string,
  justNowLabel: string,
  formatMinutesAgo: (mins: number) => string
): string | null {
  if (!timestamp || !Number.isFinite(timestamp)) return null;
  const elapsedSec = Math.max(0, Math.round((Date.now() - timestamp) / 1000));
  if (elapsedSec < 45) return justNowLabel;
  const elapsedMin = Math.round(elapsedSec / 60);
  if (elapsedMin < 60) return formatMinutesAgo(elapsedMin);
  return new Intl.DateTimeFormat(locale, {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  }).format(timestamp);
}

export default function StorageSection() {
  const { t, i18n } = useTranslation("settings");
  const navigate = useNavigate();
  const files = useFileStore((state) => state.files);
  const indexQueueState = useFileStore((state) => state.indexQueueState);
  const indexQueueRetryInSec = useFileStore((state) => state.indexQueueRetryInSec);
  const lastRemoteSyncAt = useFileStore((state) => state.lastRemoteSyncAt);
  const phoneNumber = useAuthStore((state) => state.phoneNumber);
  const syncIntervalMs = useUIStore((state) => state.syncIntervalMs);
  const setSyncIntervalMs = useUIStore((state) => state.setSyncIntervalMs);
  const syncTelegramUploads = useUIStore((state) => state.syncTelegramUploads);
  const setSyncTelegramUploads = useUIStore((state) => state.setSyncTelegramUploads);

  const [isRefreshing, setIsRefreshing] = useState(false);
  const [isSyncingNow, setIsSyncingNow] = useState(false);
  const [activeChannelId, setActiveChannelId] = useState<string | null>(null);
  const [copiedId, setCopiedId] = useState(false);
  const [showChannelSwitcher, setShowChannelSwitcher] = useState(false);
  const [loadingChannels, setLoadingChannels] = useState(false);
  const [channelsError, setChannelsError] = useState<string | null>(null);
  const [switchingChannel, setSwitchingChannel] = useState(false);
  const [eligibleChannels, setEligibleChannels] = useState<EligibleChannel[]>([]);
  const [customChannelInput, setCustomChannelInput] = useState("");
  const openRecovery = useRecoveryStore((s) => s.openFor);

  useEffect(() => {
    let active = true;
    void getStorageChannelId(phoneNumber).then((id) => {
      if (active) setActiveChannelId(id ?? null);
    });
    return () => {
      active = false;
    };
  }, [phoneNumber]);

  const breakdown = useMemo(() => computeStorageBreakdown(files), [files]);

  const { activeFileCount, activeFolderCount, trashedCount } = useMemo(() => {
    let fileCount = 0;
    let folderCount = 0;
    let trashCount = 0;
    for (let i = 0; i < files.length; i++) {
      const f = files[i];
      if (f.trashed) {
        trashCount += 1;
      } else if (isFolderMime(f.mime)) {
        folderCount += 1;
      } else {
        fileCount += 1;
      }
    }
    return {
      activeFileCount: fileCount,
      activeFolderCount: folderCount,
      trashedCount: trashCount,
    };
  }, [files]);

  const formattedSize =
    breakdown.totalBytes > 0 ? formatFileSize(breakdown.totalBytes) : "0 B";
  const lastSyncedText = formatLastSynced(
    lastRemoteSyncAt,
    i18n.language,
    t("storage.sync.justNow", "just now"),
    (mins) => t("storage.sync.minutesAgo", { count: mins, defaultValue: "{{count}}m ago" })
  );

  const handleRecalculate = useCallback(async () => {
    setIsRefreshing(true);
    try {
      const channelId = await getStorageChannelId(phoneNumber);
      if (!channelId) {
        toast.error(t("storage.toasts.channelNotInitialised"));
        return;
      }
      setActiveChannelId(channelId);
      const outcome = await recalculateChannelStorage(channelId);
      if (outcome.status !== "ready") {
        retryIndexDiscovery(channelId);
        toast.error(t("storage.toasts.indexIncomplete"));
        return;
      }
      const recoveredTotal =
        outcome.preservedCount + outcome.orphanRecoveredCount;
      if (recoveredTotal > 0) {
        toast.success(
          t("storage.toasts.refreshedRecovered", {
            count: recoveredTotal,
            defaultValue: `Storage refreshed and kept ${recoveredTotal} unindexed file(s).`,
          })
        );
      } else {
        toast.success(t("storage.toasts.refreshed"));
      }
    } catch (err: unknown) {
      logger.error("[StorageSection] Recalculate failed:", err);
      toast.error(getErrorMessage(err, t("storage.toasts.refreshFailed")));
    } finally {
      setIsRefreshing(false);
    }
  }, [phoneNumber, t]);

  const handleOpenRecovery = useCallback(async () => {
    const channelId = await getStorageChannelId(phoneNumber);
    if (!channelId) {
      toast.error(t("storage.toasts.channelNotInitialised"));
      return;
    }
    setActiveChannelId(channelId);
    openRecovery(channelId);
  }, [openRecovery, phoneNumber, t]);

  const handleSyncNow = useCallback(async () => {
    setIsSyncingNow(true);
    try {
      const result = await runManualSync({ phoneNumber });
      setActiveChannelId(result.channelId);
      if (result.status === "synced") {
        toast.success(t("storage.sync.syncedChanges", "Synced remote changes"));
      } else if (result.status === "up-to-date") {
        toast.info(t("storage.sync.upToDate", "Already up to date"));
      } else if (result.status === "busy") {
        toast.info(
          result.reason === "transfers-active" || result.reason === "backup-active"
            ? t(
                "storage.sync.busyTransfers",
                "Sync deferred while active uploads or a backup are in progress."
              )
            : t(
                "storage.sync.busySaving",
                "Another sync or save is already running. Try again in a moment."
              )
        );
      } else {
        toast.warning(
          t(
            "storage.sync.incomplete",
            "Couldn't load the full index from Telegram. Check your connection and try again."
          )
        );
      }
    } catch (err: unknown) {
      logger.error("[StorageSection] Manual sync failed:", err);
      toast.error(getErrorMessage(err, t("storage.toasts.refreshFailed")));
    } finally {
      setIsSyncingNow(false);
    }
  }, [phoneNumber, t]);

  const handleToggleTelegramImports = useCallback(() => {
    const next = !syncTelegramUploads;
    setSyncTelegramUploads(next);
    if (next) {
      toast.info(
        t(
          "storage.sync.importEnabledToast",
          "Automatic Telegram imports enabled — checking for new files."
        )
      );
      void runManualSync({ phoneNumber }).catch((err) => {
        logger.debug("[StorageSection] Background import check skipped:", err);
      });
    } else {
      toast.info(
        t(
          "storage.sync.importPausedToast",
          "Automatic imports from Telegram paused."
        )
      );
    }
  }, [phoneNumber, setSyncTelegramUploads, syncTelegramUploads, t]);

  const loadChannels = useCallback(async () => {
    setLoadingChannels(true);
    setChannelsError(null);
    try {
      const list = await listEligibleStorageChannels();
      setEligibleChannels(list);
    } catch (err) {
      logger.warn("[StorageSection] Failed to list eligible channels:", err);
      setChannelsError(
        getErrorMessage(
          err,
          t("storage.channel.loadFailed", "Couldn't load your Telegram channels. Paste an ID or link above.")
        )
      );
    } finally {
      setLoadingChannels(false);
    }
  }, [t]);

  const handleToggleChannelSwitcher = useCallback(() => {
    const next = !showChannelSwitcher;
    setShowChannelSwitcher(next);
    if (next) {
      void loadChannels();
    }
  }, [loadChannels, showChannelSwitcher]);

  const handleCopyChannelId = useCallback(async () => {
    if (!activeChannelId) return;
    try {
      await navigator.clipboard.writeText(activeChannelId);
      setCopiedId(true);
      toast.success(t("account.toasts.channelIdCopied", "Channel ID copied to clipboard"));
      setTimeout(() => setCopiedId(false), 1800);
    } catch {
      toast.error(t("storage.toasts.refreshFailed"));
    }
  }, [activeChannelId, t]);

  const handleSwitchChannel = useCallback(
    async (channelInput: string) => {
      const trimmed = channelInput.trim();
      if (!trimmed) return;
      setSwitchingChannel(true);
      try {
        const boundId = await switchActiveChannel(trimmed, phoneNumber);
        setActiveChannelId(boundId);
        setCustomChannelInput("");
        setShowChannelSwitcher(false);
        toast.success(
          t("storage.channel.switchedToast", "Switched storage channel and synced files.")
        );
      } catch (err: unknown) {
        logger.error("[StorageSection] Failed to switch storage channel:", err);
        toast.error(
          getErrorMessage(
            err,
            t("storage.channel.switchFailed", "Could not switch storage channel.")
          )
        );
      } finally {
        setSwitchingChannel(false);
      }
    },
    [phoneNumber, t]
  );

  return (
    <div className="space-y-5 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          {t("storage.title")}
        </h2>
        <p className="text-sm text-muted-foreground">{t("storage.description")}</p>
      </div>

      {/* Main Storage Overview & Live Breakdown Card */}
      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card space-y-5 animate-fade-in">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
          <div className="flex items-center gap-3.5 min-w-0">
            <div className="h-10 w-10 rounded-xl bg-muted border border-border/70 flex items-center justify-center text-primary shrink-0">
              <HardDrive weight="duotone" className="h-5 w-5" />
            </div>
            <div className="min-w-0">
              <span className="text-xs font-medium text-muted-foreground block">
                {t("storage.totalUsed")}
              </span>
              {isRefreshing ? (
                <span className="text-lg font-semibold flex items-center gap-2 text-muted-foreground">
                  <Loader2 weight="bold" className="h-4 w-4 animate-spin text-primary" />
                  {t("storage.calculating")}
                </span>
              ) : (
                <div className="flex items-baseline gap-2 tabular-nums">
                  <span className="text-2xl font-semibold text-foreground tracking-tight">
                    {formattedSize}
                  </span>
                  <span className="text-xs font-medium text-muted-foreground">
                    {t("storage.ofUnlimited")}
                  </span>
                </div>
              )}
            </div>
          </div>

          <span className="inline-flex items-center gap-1.5 text-xs font-medium text-emerald-700 dark:text-emerald-300 bg-emerald-50 dark:bg-emerald-950/35 border border-emerald-500/20 rounded-full px-3 py-1 self-start sm:self-auto shrink-0">
            <ShieldCheck weight="duotone" className="h-3.5 w-3.5" />
            {t("storage.unlimitedBadge")}
          </span>
        </div>

        {/* Real interactive storage breakdown by file type (replaces static placeholder bar) */}
        <div className="pt-1">
          <SegmentedStorageBar breakdown={breakdown} variant="full" legendLayout="wide" />
        </div>

        {/* 3-Column Interactive Stats Grid */}
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5 pt-4 border-t border-border/70">
          <button
            type="button"
            onClick={() => navigate("/drive/my-drive")}
            className="p-3.5 rounded-xl bg-muted/65 hover:bg-muted border border-border/60 flex items-center gap-3 text-left transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <div className="h-9 w-9 rounded-lg bg-card border border-border/70 text-muted-foreground flex items-center justify-center shrink-0">
              <Files weight="duotone" className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <span className="text-[11px] font-medium text-muted-foreground block truncate">
                {t("storage.stats.files")}
              </span>
              <span className="font-semibold text-base text-foreground tabular-nums">
                {isRefreshing ? "…" : activeFileCount}
              </span>
            </div>
          </button>

          <button
            type="button"
            onClick={() => navigate("/drive/my-drive")}
            className="p-3.5 rounded-xl bg-muted/65 hover:bg-muted border border-border/60 flex items-center gap-3 text-left transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <div className="h-9 w-9 rounded-lg bg-card border border-border/70 text-muted-foreground flex items-center justify-center shrink-0">
              <Folder weight="duotone" className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <span className="text-[11px] font-medium text-muted-foreground block truncate">
                {t("storage.stats.folders")}
              </span>
              <span className="font-semibold text-base text-foreground tabular-nums">
                {isRefreshing ? "…" : activeFolderCount}
              </span>
            </div>
          </button>

          <button
            type="button"
            onClick={() => navigate("/drive/trash")}
            className="p-3.5 rounded-xl bg-muted/65 hover:bg-muted border border-border/60 flex items-center gap-3 text-left transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <div className="h-9 w-9 rounded-lg bg-card border border-border/70 text-muted-foreground flex items-center justify-center shrink-0">
              <Trash2 weight="duotone" className="h-4 w-4" />
            </div>
            <div className="min-w-0">
              <span className="text-[11px] font-medium text-muted-foreground block truncate">
                {t("storage.stats.trash")}
              </span>
              <span className="font-semibold text-base text-foreground tabular-nums">
                {isRefreshing ? "…" : trashedCount}
              </span>
            </div>
          </button>
        </div>

        <div className="flex flex-wrap gap-2">
          <Button
            variant="outline"
            size="sm"
            disabled={isRefreshing}
            onClick={handleRecalculate}
            className="rounded-full text-xs font-medium gap-2 h-9 px-4 cursor-pointer"
          >
            {isRefreshing ? (
              <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin text-primary" />
            ) : (
              <RefreshCw weight="bold" className="h-3.5 w-3.5" />
            )}
            {isRefreshing ? t("storage.recalculating") : t("storage.recalculate")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={handleOpenRecovery}
            className="rounded-full text-xs font-medium gap-2 h-9 px-4 border-amber-500/40 text-amber-800 dark:text-amber-200 hover:bg-amber-50 dark:hover:bg-amber-950/30 cursor-pointer"
          >
            <RotateCcw weight="bold" className="h-3.5 w-3.5" />
            {t("storage.recovery.button")}
          </Button>
        </div>

        {(indexQueueState === "saving" ||
          (indexQueueState === "retrying" && indexQueueRetryInSec > 0)) && (
          <p role="status" aria-live="polite" className="text-xs text-muted-foreground">
            {indexQueueState === "retrying"
              ? t("storage.indexSave.retrying", { seconds: indexQueueRetryInSec })
              : t("storage.indexSave.saving")}
          </p>
        )}
      </div>

      {/* Multi-Device Sync Interval Card */}
      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card space-y-4">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-muted border border-border/70 text-muted-foreground flex items-center justify-center shrink-0">
              <Radio weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <div className="min-w-0">
              <h3 className="text-sm font-semibold text-foreground">
                {t("storage.sync.title", "Multi-Device Sync Frequency")}
              </h3>
              <p className="text-xs text-muted-foreground">
                {t(
                  "storage.sync.description",
                  "How often TeleDrive checks your Telegram channel for updates from other devices."
                )}
              </p>
            </div>
          </div>

          <Button
            variant="outline"
            size="sm"
            disabled={isSyncingNow}
            aria-busy={isSyncingNow}
            onClick={() => void handleSyncNow()}
            className="rounded-full text-xs font-medium gap-1.5 h-9 px-4 cursor-pointer self-start sm:self-auto shrink-0"
          >
            {isSyncingNow ? (
              <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin text-primary" />
            ) : (
              <RefreshCw weight="bold" className="h-3.5 w-3.5" />
            )}
            {isSyncingNow
              ? t("account.syncing", "Syncing...")
              : t("storage.sync.syncNow", "Sync now")}
          </Button>
        </div>

        <div className="space-y-2">
          <div
            role="radiogroup"
            aria-label={t("storage.sync.title", "Multi-Device Sync Frequency")}
            className="flex flex-wrap gap-2"
          >
            {(
              [
                { value: 15000 as SyncIntervalMs, label: t("storage.sync.every15s", "15 sec") },
                { value: 30000 as SyncIntervalMs, label: t("storage.sync.every30s", "30 sec (Default)") },
                { value: 60000 as SyncIntervalMs, label: t("storage.sync.every60s", "1 min") },
                { value: 300000 as SyncIntervalMs, label: t("storage.sync.every5m", "5 min") },
                { value: 0 as SyncIntervalMs, label: t("storage.sync.manual", "Manual only") },
              ]
            ).map((option) => {
              const selected = syncIntervalMs === option.value;
              return (
                <button
                  key={option.value}
                  type="button"
                  role="radio"
                  aria-checked={selected}
                  onClick={() => setSyncIntervalMs(option.value)}
                  className={`px-3.5 py-1.5 rounded-full text-xs font-medium border transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring ${
                    selected
                      ? "bg-accent text-accent-foreground border-transparent font-semibold"
                      : "bg-muted/70 text-muted-foreground border-border/70 hover:bg-muted hover:text-foreground"
                  }`}
                >
                  {option.label}
                </button>
              );
            })}
          </div>

          {(syncIntervalMs === 0 || lastSyncedText) && (
            <p className="text-[11px] text-muted-foreground tabular-nums">
              {syncIntervalMs === 0
                ? t(
                    "storage.sync.manualHint",
                    "Automatic polling is paused. Use Sync now to pull changes from other devices."
                  )
                : t("storage.sync.lastSynced", {
                    time: lastSyncedText,
                    defaultValue: "Last checked {{time}}",
                  })}
            </p>
          )}
        </div>

        <div className="flex items-center justify-between gap-4 pt-4 border-t border-border/70">
          <div className="min-w-0">
            <div className="text-xs font-semibold text-foreground">
              {t("storage.sync.importTelegramTitle", "Show files uploaded via Telegram")}
            </div>
            <p className="text-xs text-muted-foreground mt-0.5 leading-relaxed">
              {t(
                "storage.sync.importTelegramDescription",
                "Automatically import files, videos, and photos sent directly to your storage channel from Telegram into a From Telegram folder."
              )}
            </p>
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={syncTelegramUploads}
            aria-label={t(
              "storage.sync.importTelegramTitle",
              "Show files uploaded via Telegram"
            )}
            onClick={handleToggleTelegramImports}
            className={`relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-card ${
              syncTelegramUploads
                ? "bg-primary"
                : "bg-slate-300 dark:bg-white/20"
            }`}
          >
            <span
              className={`pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out ${
                syncTelegramUploads
                  ? "translate-x-5 dark:bg-[#003258]"
                  : "translate-x-0"
              }`}
            />
          </button>
        </div>
      </div>

      {/* Storage Channel Card */}
      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card space-y-4">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-muted border border-border/70 text-muted-foreground flex items-center justify-center shrink-0">
              <MessageSquare weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <div className="min-w-0">
              <h3 className="text-sm font-semibold text-foreground">
                {t("storage.channel.title", "Telegram Storage Channel")}
              </h3>
              <div className="flex items-center gap-1.5 min-w-0 mt-0.5">
                <p className="text-xs text-muted-foreground truncate tabular-nums">
                  {activeChannelId
                    ? t("storage.channel.connectedId", {
                        id: activeChannelId,
                        defaultValue: `Connected channel ID: ${activeChannelId}`,
                      })
                    : t("storage.toasts.channelNotInitialised")}
                </p>
                {activeChannelId && (
                  <button
                    type="button"
                    onClick={() => void handleCopyChannelId()}
                    aria-label={t("account.channel.copyId", "Copy Channel ID")}
                    title={t("account.channel.copyId", "Copy Channel ID")}
                    className="inline-flex items-center justify-center h-6 w-6 rounded-md text-muted-foreground hover:text-foreground hover:bg-muted transition-colors shrink-0 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    {copiedId ? (
                      <Check weight="bold" className="h-3.5 w-3.5 text-emerald-500" />
                    ) : (
                      <Copy weight="duotone" className="h-3.5 w-3.5" />
                    )}
                  </button>
                )}
              </div>
            </div>
          </div>

          <Button
            variant="outline"
            size="sm"
            onClick={handleToggleChannelSwitcher}
            disabled={switchingChannel}
            className="rounded-full text-xs font-medium gap-1.5 h-9 px-4 cursor-pointer self-start sm:self-auto shrink-0"
          >
            <ArrowLeftRight weight="bold" className="h-3.5 w-3.5" />
            {t("storage.channel.switchButton", "Switch Channel")}
          </Button>
        </div>

        {showChannelSwitcher && (
          <div className="space-y-3 pt-3 border-t border-border/70">
            <p className="text-xs text-muted-foreground">
              {t(
                "storage.channel.switchHint",
                "If your files live in another TeleDrive Storage channel or custom channel, select it below or paste its channel link, @username, or -100 ID."
              )}
            </p>
            <div className="flex gap-2">
              <input
                type="text"
                value={customChannelInput}
                onChange={(e) => setCustomChannelInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && customChannelInput.trim() && !switchingChannel) {
                    void handleSwitchChannel(customChannelInput);
                  }
                }}
                placeholder={t(
                  "storage.channel.inputPlaceholder",
                  "Paste link, @username, or -100 ID"
                )}
                aria-label={t(
                  "storage.channel.inputPlaceholder",
                  "Paste link, @username, or -100 ID"
                )}
                className="flex-1 min-w-0 h-9 text-base md:text-sm px-3 rounded-xl border border-border bg-muted/40 text-foreground focus:outline-none focus:border-ring focus:ring-2 focus:ring-ring/20"
              />
              <Button
                type="button"
                size="sm"
                disabled={switchingChannel || !customChannelInput.trim()}
                onClick={() => void handleSwitchChannel(customChannelInput)}
                className="rounded-xl text-xs font-semibold h-9 px-4 cursor-pointer shrink-0"
              >
                {switchingChannel ? (
                  <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  t("storage.channel.connectButton", "Connect")
                )}
              </Button>
            </div>

            {loadingChannels ? (
              <div className="flex items-center gap-2 text-xs text-muted-foreground py-1">
                <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                {t("storage.channel.loadingList", "Loading your Telegram channels…")}
              </div>
            ) : channelsError ? (
              <div className="flex items-center justify-between gap-3 rounded-xl border border-amber-500/30 bg-amber-50/70 dark:bg-amber-950/20 px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                <span>{channelsError}</span>
                <button
                  type="button"
                  onClick={() => void loadChannels()}
                  className="font-semibold underline shrink-0 cursor-pointer"
                >
                  {t("storage.channel.retry", "Retry")}
                </button>
              </div>
            ) : eligibleChannels.length > 0 ? (
              <div className="max-h-44 overflow-y-auto rounded-xl border border-border bg-muted/35 p-1.5 space-y-1">
                {eligibleChannels.map((ch) => {
                  const isCurrent = activeChannelId === ch.id;
                  return (
                    <button
                      key={ch.id}
                      type="button"
                      disabled={switchingChannel || isCurrent}
                      onClick={() => void handleSwitchChannel(ch.id)}
                      className={`w-full text-left text-xs px-2.5 py-2 rounded-lg transition-colors flex items-center justify-between gap-2 cursor-pointer ${
                        isCurrent
                          ? "bg-accent text-accent-foreground font-medium"
                          : "bg-transparent hover:bg-muted"
                      }`}
                    >
                      <div className="min-w-0">
                        <span className="font-medium truncate block">{ch.title}</span>
                        <span className="text-[11px] text-muted-foreground font-mono">
                          {ch.id}
                        </span>
                      </div>
                      <span className="text-[11px] font-medium shrink-0 text-muted-foreground">
                        {isCurrent
                          ? t("storage.channel.activeBadge", "Active")
                          : ch.isCreator
                          ? t("storage.channel.ownerBadge", "Owner")
                          : t("storage.channel.adminBadge", "Admin")}
                      </span>
                    </button>
                  );
                })}
              </div>
            ) : (
              <p className="text-xs text-muted-foreground py-1">
                {t(
                  "storage.channel.emptyList",
                  "No eligible admin channels found. Paste a channel link, @username, or -100 ID above."
                )}
              </p>
            )}
          </div>
        )}
      </div>

      {/* Storage Guidelines Info Box */}
      <div className="p-4 rounded-2xl border border-border/70 bg-muted/60 text-xs text-muted-foreground leading-relaxed flex items-start gap-3">
        <Info weight="duotone" className="h-4.5 w-4.5 text-primary shrink-0 mt-0.5" />
        <div className="space-y-1">
          <p>{t("storage.info.noLimit")}</p>
          <p>
            <Trans t={t} i18nKey="storage.info.fileLimits" components={{ strong: <strong className="text-foreground font-semibold" /> }} />
          </p>
        </div>
      </div>
    </div>
  );
}
