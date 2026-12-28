import { useState, useCallback, useEffect } from "react";
import { logger } from "@/lib/logger";
import { HardDrive, RefreshCw, Info, Loader2, Files, Folder, Trash2, ShieldCheck, RotateCcw, Radio, MessageSquare, ArrowLeftRight } from "lucide-react";
import { Trans, useTranslation } from "react-i18next";
import { useFileStore } from "@/stores/fileStore";
import { useUIStore, type SyncIntervalMs } from "@/stores/uiStore";
import { recalculateChannelStorage } from "@/lib/storage/recalculateStorage";
import { isFolderMime } from "@/lib/storage/indexFormat";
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

function formatBytes(bytes: number): string {
  if (!bytes || !isFinite(bytes) || bytes <= 0) return "0 Bytes";
  const k = 1024;
  const sizes = ["Bytes", "KB", "MB", "GB", "TB"];
  const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), sizes.length - 1);
  const value = parseFloat((bytes / Math.pow(k, i)).toFixed(2));
  return `${value} ${sizes[i]}`;
}

function safeSize(raw: unknown): number {
  if (raw == null) return 0;
  const n = Number(raw);
  return isFinite(n) && n >= 0 ? n : 0;
}

export default function StorageSection() {
  const { t } = useTranslation("settings");
  const files = useFileStore((state) => state.files);
  const indexQueueState = useFileStore((state) => state.indexQueueState);
  const indexQueueRetryInSec = useFileStore(
    (state) => state.indexQueueRetryInSec
  );
  const phoneNumber = useAuthStore((state) => state.phoneNumber);
  const syncIntervalMs = useUIStore((state) => state.syncIntervalMs);
  const setSyncIntervalMs = useUIStore((state) => state.setSyncIntervalMs);
  const syncTelegramUploads = useUIStore((state) => state.syncTelegramUploads);
  const setSyncTelegramUploads = useUIStore(
    (state) => state.setSyncTelegramUploads
  );
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [isSyncingNow, setIsSyncingNow] = useState(false);
  const [activeChannelId, setActiveChannelId] = useState<string | null>(null);
  const [showChannelSwitcher, setShowChannelSwitcher] = useState(false);
  const [loadingChannels, setLoadingChannels] = useState(false);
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

  const activeFiles = files.filter((f) => !f.trashed && !isFolderMime(f.mime));
  const activeFolders = files.filter((f) => !f.trashed && isFolderMime(f.mime));
  const trashedItems = files.filter((f) => f.trashed);

  const totalSizeBytes = activeFiles.reduce(
    (acc, f) => acc + safeSize(f.enc?.plainSize ?? f.size),
    0
  );
  const formattedSize = formatBytes(totalSizeBytes);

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
        toast.success(
          t("storage.sync.syncedChanges", "Synced remote changes"),
        );
      } else if (result.status === "up-to-date") {
        toast.info(t("storage.sync.upToDate", "Already up to date"));
      } else if (result.status === "busy") {
        toast.info(
          result.reason === "transfers-active" || result.reason === "backup-active"
            ? t(
                "storage.sync.busyTransfers",
                "Sync deferred while active uploads or a backup are in progress.",
              )
            : t(
                "storage.sync.busySaving",
                "Another sync or save is already running. Try again in a moment.",
              ),
        );
      } else {
        toast.warning(
          t(
            "storage.sync.incomplete",
            "Couldn't load the full index from Telegram. Check your connection and try again.",
          ),
        );
      }
    } catch (err: unknown) {
      logger.error("[StorageSection] Manual sync failed:", err);
      toast.error(getErrorMessage(err, t("storage.toasts.refreshFailed")));
    } finally {
      setIsSyncingNow(false);
    }
  }, [phoneNumber, t]);

  const handleToggleChannelSwitcher = useCallback(async () => {
    const next = !showChannelSwitcher;
    setShowChannelSwitcher(next);
    if (!next || eligibleChannels.length > 0) return;
    setLoadingChannels(true);
    try {
      const list = await listEligibleStorageChannels();
      setEligibleChannels(list);
    } catch (err) {
      logger.warn("[StorageSection] Failed to list eligible channels:", err);
    } finally {
      setLoadingChannels(false);
    }
  }, [showChannelSwitcher, eligibleChannels.length]);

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
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3]">
          {t("storage.title")}
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {t("storage.description")}
        </p>
      </div>

      {/* Main Storage Meter Card */}
      <div className="p-4 sm:p-6 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5 sm:space-y-6 animate-fade-in">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-4">
          <div className="flex items-center gap-3.5">
            <div className="h-11 w-11 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border border-[#0B57D0]/20 dark:border-[#1a73e8]/20 flex items-center justify-center text-[#0B57D0] dark:text-[#8ab4f8] shrink-0">
              <HardDrive className="h-5 w-5" />
            </div>
            <div>
              <span className="text-[11px] font-semibold text-[#747775] dark:text-[#8E918F] uppercase tracking-wider block">
                {t("storage.totalUsed")}
              </span>
              {isRefreshing ? (
                <span className="text-xl font-bold flex items-center gap-2 text-slate-500 dark:text-slate-400">
                  <Loader2 className="h-4 w-4 animate-spin text-[#0B57D0] dark:text-[#8ab4f8]" />
                  {t("storage.calculating")}
                </span>
              ) : (
                <div className="flex items-baseline gap-2">
                  <span className="text-2xl font-bold text-[#1F1F1F] dark:text-[#E3E3E3] tracking-tight">
                    {formattedSize}
                  </span>
                  <span className="text-xs font-medium text-[#747775] dark:text-[#8E918F]">
                    {t("storage.ofUnlimited")}
                  </span>
                </div>
              )}
            </div>
          </div>

          <span className="inline-flex items-center gap-1.5 text-xs font-semibold text-emerald-700 dark:text-emerald-300 bg-emerald-50 dark:bg-emerald-950/40 border border-emerald-500/20 rounded-full px-3 py-1 self-start sm:self-auto">
            <ShieldCheck className="h-3.5 w-3.5" />
            {t("storage.unlimitedBadge")}
          </span>
        </div>

        {/* Google Drive style linear progress meter */}
        <div className="space-y-1.5">
          <div className="h-2 rounded-full bg-slate-100 dark:bg-[#060709] overflow-hidden">
            <div className="h-full bg-[#0B57D0] dark:bg-[#1a73e8] w-3 rounded-full" />
          </div>
          <div className="flex justify-between text-[11px] text-[#747775] dark:text-[#8E918F] font-medium">
            <span>0 Bytes</span>
            <span>{t("storage.meterLabel")}</span>
          </div>
        </div>

        {/* 3-Column Stats Grid */}
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 pt-2 border-t border-slate-100 dark:border-white/[0.06]">
          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] flex items-center gap-3">
            <div className="h-9 w-9 rounded-lg bg-blue-500/10 dark:bg-blue-500/20 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0">
              <Files className="h-4 w-4" />
            </div>
            <div>
              <span className="text-[11px] font-medium text-[#747775] dark:text-[#8E918F] block">
                {t("storage.stats.files")}
              </span>
              <span className="font-bold text-base text-[#1F1F1F] dark:text-[#E3E3E3]">
                {isRefreshing ? "…" : activeFiles.length}
              </span>
            </div>
          </div>

          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] flex items-center gap-3">
            <div className="h-9 w-9 rounded-lg bg-amber-500/10 dark:bg-amber-500/20 text-amber-600 dark:text-amber-400 flex items-center justify-center shrink-0">
              <Folder className="h-4 w-4" />
            </div>
            <div>
              <span className="text-[11px] font-medium text-[#747775] dark:text-[#8E918F] block">
                {t("storage.stats.folders")}
              </span>
              <span className="font-bold text-base text-[#1F1F1F] dark:text-[#E3E3E3]">
                {isRefreshing ? "…" : activeFolders.length}
              </span>
            </div>
          </div>

          <div className="p-3.5 rounded-xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] flex items-center gap-3">
            <div className="h-9 w-9 rounded-lg bg-rose-500/10 dark:bg-rose-500/20 text-rose-600 dark:text-rose-400 flex items-center justify-center shrink-0">
              <Trash2 className="h-4 w-4" />
            </div>
            <div>
              <span className="text-[11px] font-medium text-[#747775] dark:text-[#8E918F] block">
                {t("storage.stats.trash")}
              </span>
              <span className="font-bold text-base text-[#1F1F1F] dark:text-[#E3E3E3]">
                {isRefreshing ? "…" : trashedItems.length}
              </span>
            </div>
          </div>
        </div>

        <div className="flex flex-wrap gap-2 pt-2">
          <Button
            variant="outline"
            size="sm"
            disabled={isRefreshing}
            onClick={handleRecalculate}
            className="rounded-full text-xs font-medium gap-2 h-9 px-4 border border-slate-300 dark:border-white/[0.08] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer"
          >
            {isRefreshing ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin text-[#0B57D0] dark:text-[#8ab4f8]" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5 text-[#444746] dark:text-[#C4C7C5]" />
            )}
            {isRefreshing ? t("storage.recalculating") : t("storage.recalculate")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={handleOpenRecovery}
            className="rounded-full text-xs font-medium gap-2 h-9 px-4 border border-amber-500/40 text-amber-800 dark:text-amber-200 hover:bg-amber-50 dark:hover:bg-amber-950/30 cursor-pointer"
          >
            <RotateCcw className="h-3.5 w-3.5" />
            {t("storage.recovery.button")}
          </Button>
        </div>

        {(indexQueueState === "saving" ||
          (indexQueueState === "retrying" && indexQueueRetryInSec > 0)) && (
          <p
            role="status"
            aria-live="polite"
            className="text-xs text-slate-500 dark:text-slate-400"
          >
            {indexQueueState === "retrying"
              ? t("storage.indexSave.retrying", {
                  seconds: indexQueueRetryInSec,
                })
              : t("storage.indexSave.saving")}
          </p>
        )}
      </div>

      {/* Multi-Device Sync Interval Card */}
      <div className="p-5 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
          <div className="flex items-center gap-3">
            <div className="h-9 w-9 rounded-full bg-blue-500/10 dark:bg-blue-500/20 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0">
              <Radio className="h-4.5 w-4.5" />
            </div>
            <div>
              <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("storage.sync.title", "Multi-Device Sync Frequency")}
              </h3>
              <p className="text-xs text-[#747775] dark:text-[#8E918F]">
                {t(
                  "storage.sync.description",
                  "How often TeleDrive checks your Telegram channel for updates from other devices.",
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
            className="rounded-full text-xs font-medium gap-1.5 h-8 px-3.5 border border-slate-300 dark:border-white/[0.08] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer self-start sm:self-auto shrink-0"
          >
            {isSyncingNow ? (
              <Loader2 className="h-3.5 w-3.5 animate-spin text-[#0B57D0] dark:text-[#8ab4f8]" />
            ) : (
              <RefreshCw className="h-3.5 w-3.5" />
            )}
            {isSyncingNow
              ? t("account.syncing", "Syncing...")
              : t("storage.sync.syncNow", "Sync now")}
          </Button>
        </div>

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
                className={`px-3.5 py-1.5 rounded-full text-xs font-medium border transition-colors cursor-pointer ${
                  selected
                    ? "bg-[#C2E7FF] dark:bg-[#004A77] text-[#001D35] dark:text-[#C2E7FF] border-transparent font-semibold"
                    : "bg-[#F0F4F9] dark:bg-[#060709] text-[#444746] dark:text-[#C4C7C5] border-slate-200/70 dark:border-white/[0.06] hover:bg-slate-200/70 dark:hover:bg-white/[0.08]"
                }`}
              >
                {option.label}
              </button>
            );
          })}
        </div>

        <div className="flex items-center justify-between gap-4 pt-3.5 border-t border-slate-100 dark:border-white/[0.06]">
          <div className="min-w-0">
            <div className="text-xs font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {t(
                "storage.sync.importTelegramTitle",
                "Show files uploaded via Telegram"
              )}
            </div>
            <p className="text-xs text-[#747775] dark:text-[#8E918F] mt-0.5 leading-relaxed">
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
            onClick={() => setSyncTelegramUploads(!syncTelegramUploads)}
            className={`relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-white dark:focus-visible:ring-offset-[#0c0d0f] ${
              syncTelegramUploads
                ? "bg-[#0B57D0]"
                : "bg-slate-300 dark:bg-white/20"
            }`}
          >
            <span
              className={`pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out ${
                syncTelegramUploads ? "translate-x-5" : "translate-x-0"
              }`}
            />
          </button>
        </div>
      </div>

      {/* Storage Channel Card */}
      <div className="p-5 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-3.5">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
          <div className="flex items-center gap-3 min-w-0">
            <div className="h-9 w-9 rounded-full bg-indigo-500/10 dark:bg-indigo-500/20 text-indigo-600 dark:text-indigo-300 flex items-center justify-center shrink-0">
              <MessageSquare className="h-4.5 w-4.5" />
            </div>
            <div className="min-w-0">
              <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("storage.channel.title", "Telegram Storage Channel")}
              </h3>
              <p className="text-xs text-[#747775] dark:text-[#8E918F] truncate">
                {activeChannelId
                  ? t("storage.channel.connectedId", {
                      id: activeChannelId,
                      defaultValue: `Connected channel ID: ${activeChannelId}`,
                    })
                  : t("storage.toasts.channelNotInitialised")}
              </p>
            </div>
          </div>

          <Button
            variant="outline"
            size="sm"
            onClick={() => void handleToggleChannelSwitcher()}
            disabled={switchingChannel}
            className="rounded-full text-xs font-medium gap-1.5 h-8 px-3.5 border border-slate-300 dark:border-white/[0.08] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer self-start sm:self-auto shrink-0"
          >
            <ArrowLeftRight className="h-3.5 w-3.5" />
            {t("storage.channel.switchButton", "Switch Channel")}
          </Button>
        </div>

        {showChannelSwitcher && (
          <div className="space-y-3 pt-2 border-t border-slate-100 dark:border-white/[0.06]">
            <p className="text-xs text-[#747775] dark:text-[#8E918F]">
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
                placeholder={t(
                  "storage.channel.inputPlaceholder",
                  "Paste link, @username, or -100 ID"
                )}
                aria-label={t(
                  "storage.channel.inputPlaceholder",
                  "Paste link, @username, or -100 ID"
                )}
                className="flex-1 min-w-0 h-9 text-base md:text-sm px-3 rounded-xl border border-slate-200/90 dark:border-white/[0.09] bg-slate-50/70 dark:bg-[#060709] text-foreground focus:outline-none focus:border-[#0b57d0] dark:focus:border-[#a8c7fa] focus:ring-2 focus:ring-[#0b57d0]/18 dark:focus:ring-[#a8c7fa]/20"
              />
              <Button
                type="button"
                size="sm"
                disabled={switchingChannel || !customChannelInput.trim()}
                onClick={() => void handleSwitchChannel(customChannelInput)}
                className="rounded-lg text-xs font-semibold h-9 px-3.5 cursor-pointer shrink-0 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] border-0 shadow-xs disabled:opacity-45"
              >
                {switchingChannel ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  t("storage.channel.connectButton", "Connect")
                )}
              </Button>
            </div>

            {loadingChannels ? (
              <div className="flex items-center gap-2 text-xs text-muted-foreground py-1">
                <Loader2 className="h-3.5 w-3.5 animate-spin" />
                {t("storage.channel.loadingList", "Loading your Telegram channels…")}
              </div>
            ) : eligibleChannels.length > 0 ? (
              <div className="max-h-44 overflow-y-auto rounded-xl border border-slate-200/80 dark:border-white/[0.07] bg-slate-50/45 dark:bg-[#060709] p-1.5 space-y-1">
                {eligibleChannels.map((ch) => {
                  const isCurrent = activeChannelId === ch.id;
                  return (
                    <button
                      key={ch.id}
                      type="button"
                      disabled={switchingChannel || isCurrent}
                      onClick={() => void handleSwitchChannel(ch.id)}
                      className={`w-full text-left text-xs px-2.5 py-2 rounded-lg transition-colors flex items-center justify-between gap-2 cursor-pointer border-0 ${
                        isCurrent
                          ? "bg-[#c2e7ff] text-[#001d35] dark:bg-[#004a77] dark:text-[#c2e7ff]"
                          : "bg-transparent hover:bg-[#edf2f8] dark:hover:bg-white/[0.06]"
                      }`}
                    >
                      <div className="min-w-0">
                        <span className="font-medium truncate block">{ch.title}</span>
                        <span className="text-[11px] text-muted-foreground font-mono">{ch.id}</span>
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
            ) : null}
          </div>
        )}
      </div>

      {/* Storage Guidelines Info Box */}
      <div className="p-4 rounded-2xl border border-slate-200/60 dark:border-white/[0.06] bg-[#F0F4F9] dark:bg-[#060709] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed flex items-start gap-3">
        <Info className="h-4.5 w-4.5 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
        <div className="space-y-1">
          <p>
            {t("storage.info.noLimit")}
          </p>
          <p>
            <Trans t={t} i18nKey="storage.info.fileLimits" components={{ strong: <strong /> }} />
          </p>
        </div>
      </div>
    </div>
  );
}
