import { useCallback, useEffect, useState } from "react";
import { logger } from "@/lib/logger";
import { Trans, useTranslation } from "react-i18next";
import {
  ArrowsClockwise as RefreshCw,
  ArrowsLeftRight as ArrowLeftRight,
  Check,
  CircleNotch as Loader2,
  Cloud,
  Copy,
  Crown,
  Database,
  DeviceMobile as Smartphone,
  Info,
  Plus,
  ShieldCheck,
  SignOut as LogOut,
  Trash as Trash2,
  UsersThree as Users,
} from "@phosphor-icons/react";
import { useAuthStore } from "@/stores/authStore";
import {
  getStorageChannelId,
  listEligibleStorageChannels,
  type EligibleChannel,
} from "@/lib/telegram/channelManager";
import { runManualSync } from "@/lib/sync/manualSync";
import {
  formatAccountInitials,
  formatAccountLabel,
  hasActiveTransfersInFlight,
  listSavedAccounts,
  signOutAccount,
  switchActiveChannel,
  switchToAccount,
  type SavedTelegramAccount,
} from "@/lib/telegram/accounts";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { toast } from "sonner";
import { useNavigate } from "react-router-dom";
import { cn, getErrorMessage } from "@/lib/utils";

export default function TelegramAccountSection() {
  const { t } = useTranslation("settings");
  const navigate = useNavigate();
  const isAuthenticated = useAuthStore((state) => state.isAuthenticated);
  const phoneNumber = useAuthStore((state) => state.phoneNumber);
  const activeAccountId = useAuthStore((state) => state.activeAccountId);
  const displayName = useAuthStore((state) => state.displayName);
  const username = useAuthStore((state) => state.username);
  const isPremium = useAuthStore((state) => state.isPremium);
  const sessionString = useAuthStore((state) => state.sessionString);

  const [savedAccounts, setSavedAccounts] = useState<SavedTelegramAccount[]>([]);
  const [switchingAccountId, setSwitchingAccountId] = useState<string | null>(null);
  const [removingAccountId, setRemovingAccountId] = useState<string | null>(null);

  const [channelId, setChannelId] = useState<string | null>(null);
  const [isDialogOpen, setIsDialogOpen] = useState(false);
  const [eligibleChannels, setEligibleChannels] = useState<EligibleChannel[]>([]);
  const [loadingChannels, setLoadingChannels] = useState(false);
  const [channelsError, setChannelsError] = useState<string | null>(null);
  const [customChannelInput, setCustomChannelInput] = useState("");
  const [switchingChannel, setSwitchingChannel] = useState(false);

  const [isSyncing, setIsSyncing] = useState(false);
  const [copiedId, setCopiedId] = useState(false);

  const refreshAccounts = useCallback(async () => {
    const snap = await listSavedAccounts();
    setSavedAccounts(snap.accounts);
  }, []);

  const refreshActiveChannel = useCallback(async () => {
    const savedChannel = await getStorageChannelId(phoneNumber);
    setChannelId(savedChannel ?? null);
  }, [phoneNumber]);

  useEffect(() => {
    if (!isAuthenticated) return;
    void refreshAccounts();
    void refreshActiveChannel();
  }, [
    isAuthenticated,
    phoneNumber,
    activeAccountId,
    displayName,
    username,
    isPremium,
    refreshAccounts,
    refreshActiveChannel,
  ]);

  const handleCopyChannelId = async () => {
    if (!channelId) return;
    try {
      await navigator.clipboard.writeText(channelId);
      setCopiedId(true);
      toast.success(t("account.toasts.channelIdCopied"));
      setTimeout(() => setCopiedId(false), 2000);
    } catch {
      toast.error(t("storage.toasts.refreshFailed"));
    }
  };

  const handleSyncNow = async () => {
    if (isSyncing) return;
    setIsSyncing(true);
    try {
      const result = await runManualSync({ channelId, phoneNumber });
      setChannelId(result.channelId);
      if (result.status === "synced") {
        toast.success(t("account.toasts.syncSuccess"));
      } else if (result.status === "up-to-date") {
        toast.info(t("account.toasts.alreadyUpToDate"));
      } else if (result.status === "busy") {
        toast.info(
          result.reason === "transfers-active" || result.reason === "backup-active"
            ? t(
                "account.toasts.syncBusyTransfers",
                "Sync deferred while active uploads or a backup are in progress.",
              )
            : t(
                "account.toasts.syncBusySaving",
                "Another sync or save is already running. Try again in a moment.",
              ),
        );
      } else {
        toast.warning(
          t(
            "account.toasts.syncIncomplete",
            "Couldn't load the full index from Telegram. Check your connection and try again.",
          ),
        );
      }
    } catch (err: unknown) {
      logger.error("[TelegramAccountSection] Manual sync failed:", err);
      toast.error(getErrorMessage(err, t("account.toasts.syncFailed")));
    } finally {
      setIsSyncing(false);
    }
  };

  const handleAddAccount = () => {
    if (hasActiveTransfersInFlight()) {
      toast.warning(
        t(
          "account.toasts.transfersInProgress",
          "Wait for active uploads, downloads, or backups to finish before adding or switching accounts."
        )
      );
      return;
    }
    navigate("/auth?addAccount=1");
  };

  const handleSwitchAccount = async (target: SavedTelegramAccount) => {
    if (switchingAccountId || removingAccountId) return;
    if (hasActiveTransfersInFlight()) {
      toast.warning(
        t(
          "account.toasts.transfersInProgress",
          "Wait for active uploads, downloads, or backups to finish before switching accounts."
        )
      );
      return;
    }

    setSwitchingAccountId(target.id);
    try {
      const switched = await switchToAccount(target.id);
      await refreshAccounts();
      const nextChannel = await getStorageChannelId(switched.phone);
      setChannelId(nextChannel ?? null);
      toast.success(
        t("account.toasts.switchedAccount", "Switched to {{account}}", {
          account: formatAccountLabel(switched),
        })
      );
    } catch (err) {
      logger.error("[TelegramAccountSection] Switch failed:", err);
      toast.error(
        getErrorMessage(
          err,
          t("account.toasts.switchFailed", "Could not switch Telegram account.")
        )
      );
      await refreshAccounts();
    } finally {
      setSwitchingAccountId(null);
    }
  };

  const handleSignOutAccount = async (targetId: string, label?: string) => {
    if (switchingAccountId || removingAccountId) return;
    setRemovingAccountId(targetId);
    try {
      const result = await signOutAccount(targetId);
      await refreshAccounts();
      if (result.remainingCount === 0) {
        toast.success(t("account.toasts.disconnected"));
        navigate("/auth");
        return;
      }
      if (result.switchedTo) {
        toast.success(
          t(
            "account.toasts.switchedAfterSignOut",
            "Signed out and switched to {{account}}",
            { account: formatAccountLabel(result.switchedTo) }
          )
        );
      } else {
        toast.success(
          t("account.toasts.removedAccount", "Removed {{account}}", {
            account: label || targetId,
          })
        );
      }
    } catch (err: any) {
      logger.error("Failed to sign out account:", err);
      toast.error(err?.message || t("account.toasts.disconnectFailed"));
    } finally {
      setRemovingAccountId(null);
    }
  };

  const loadEligibleChannels = useCallback(async () => {
    setLoadingChannels(true);
    setChannelsError(null);
    try {
      const list = await listEligibleStorageChannels();
      setEligibleChannels(list);
    } catch (err) {
      logger.warn("[TelegramAccountSection] Failed to list eligible channels:", err);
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

  const openChannelDialog = () => {
    setIsDialogOpen(true);
    setCustomChannelInput("");
    void loadEligibleChannels();
  };

  const handleBindChannel = async (targetChannelInput: string) => {
    const trimmed = targetChannelInput.trim();
    if (!trimmed || switchingChannel) return;
    setSwitchingChannel(true);
    try {
      const boundId = await switchActiveChannel(trimmed, phoneNumber);
      setChannelId(boundId);
      setIsDialogOpen(false);
      toast.success(
        t(
          "storage.channel.switchedToast",
          "Switched storage channel and synced files."
        )
      );
    } catch (err) {
      logger.error("[TelegramAccountSection] Failed to switch channel:", err);
      toast.error(
        getErrorMessage(
          err,
          t("storage.channel.switchFailed", "Could not switch storage channel.")
        )
      );
    } finally {
      setSwitchingChannel(false);
    }
  };

  const currentAccountKey = activeAccountId ?? phoneNumber ?? "";
  const displayedAccounts: SavedTelegramAccount[] =
    savedAccounts.length > 0
      ? savedAccounts
      : phoneNumber && sessionString
        ? [
            {
              id: currentAccountKey || phoneNumber,
              phone: phoneNumber,
              session: sessionString,
              displayName: displayName ?? undefined,
              username: username ?? undefined,
              isPremium,
              lastUsedAt: Date.now(),
            },
          ]
        : [];

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          {t("account.title")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t("account.description")}
        </p>
      </div>

      {!isAuthenticated ? (
        <div className="p-8 border border-border rounded-2xl bg-card text-center shadow-xs">
          <div className="h-12 w-12 rounded-full bg-[#EDF2FC] dark:bg-muted/50 border border-border/70 flex items-center justify-center text-primary mx-auto mb-3">
            <Smartphone weight="duotone" className="h-6 w-6" />
          </div>
          <h4 className="font-semibold text-foreground text-sm">
            {t("account.notConnected.title")}
          </h4>
          <p className="text-xs text-muted-foreground max-w-sm mx-auto mt-1 mb-5 leading-relaxed">
            {t("account.notConnected.description")}
          </p>
          <Button
            className="rounded-full bg-[#0B57D0] hover:bg-[#0842A0] text-white dark:bg-[#1a73e8] dark:hover:bg-[#1558b0] font-medium px-6 h-10 text-xs shadow-xs cursor-pointer border-0"
            onClick={() => navigate("/auth")}
          >
            {t("account.notConnected.connect")}
          </Button>
        </div>
      ) : (
        <div className="space-y-4 animate-fade-in">
          {/* Card 1: Saved Telegram Accounts & 1-Click Switcher */}
          <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card space-y-4">
            <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
              <div className="flex items-center gap-3 min-w-0">
                <div className="h-10 w-10 rounded-xl bg-muted border border-border/70 flex items-center justify-center text-muted-foreground shrink-0">
                  <Users weight="duotone" className="h-4.5 w-4.5" />
                </div>
                <div className="min-w-0">
                  <h4 className="text-sm font-semibold text-foreground">
                    {t("account.accounts.title", "Signed-In Accounts")}
                  </h4>
                  <p className="text-xs text-muted-foreground mt-0.5">
                    {t(
                      "account.accounts.description",
                      "Add multiple Telegram accounts and switch between their storage channels with one click."
                    )}
                  </p>
                </div>
              </div>
              <Button
                type="button"
                size="sm"
                onClick={handleAddAccount}
                disabled={switchingAccountId !== null || removingAccountId !== null}
                className="rounded-full text-xs font-semibold h-9 px-4 shrink-0 cursor-pointer gap-1.5"
              >
                <Plus weight="bold" className="h-3.5 w-3.5" />
                {t("account.accounts.add", "Add Account")}
              </Button>
            </div>

            <div className="divide-y divide-slate-100 dark:divide-white/[0.06] pt-1 border-t border-slate-100 dark:border-white/[0.06]">
              {displayedAccounts.map((acc) => {
                const isActive =
                  acc.id === currentAccountKey ||
                  (phoneNumber && acc.phone === phoneNumber);
                const isSwitchingThis = switchingAccountId === acc.id;
                const isRemovingThis = removingAccountId === acc.id;
                const busy =
                  switchingAccountId !== null || removingAccountId !== null;
                const primaryLabel = formatAccountLabel(acc);
                const secondaryParts = [
                  acc.displayName && acc.username ? `@${acc.username}` : null,
                  acc.phone && acc.phone !== primaryLabel ? acc.phone : null,
                ].filter(Boolean);

                return (
                  <div
                    key={acc.id}
                    className="py-3 first:pt-1 last:pb-1 flex flex-col sm:flex-row sm:items-center justify-between gap-3"
                  >
                    <div className="flex items-center gap-3 min-w-0">
                      <div
                        className={cn(
                          "h-10 w-10 rounded-full flex items-center justify-center text-xs font-semibold shrink-0 border",
                          isActive
                            ? "bg-[#C2E7FF]/70 dark:bg-[#004A77]/50 border-[#0B57D0]/30 text-primary"
                            : "bg-slate-100 dark:bg-white/[0.06] border-border/70 text-slate-600 dark:text-slate-300"
                        )}
                      >
                        {formatAccountInitials(acc)}
                      </div>
                      <div className="min-w-0 space-y-0.5">
                        <div className="flex items-center gap-2 flex-wrap">
                          <span className="font-semibold text-foreground text-sm truncate">
                            {primaryLabel}
                          </span>
                          {acc.isPremium && (
                            <span className="inline-flex items-center gap-1 bg-amber-500/15 text-amber-700 dark:text-amber-300 font-medium text-[11px] px-2 py-0.5 rounded-full">
                              <Crown weight="duotone" className="h-2.5 w-2.5" />
                              Premium
                            </span>
                          )}
                          {isActive && (
                            <span className="inline-flex items-center gap-1 bg-emerald-50 dark:bg-emerald-950/40 text-emerald-700 dark:text-emerald-300 font-medium text-[11px] px-2 py-0.5 rounded-full border border-emerald-500/20">
                              <ShieldCheck weight="duotone" className="h-2.5 w-2.5" />
                              {t("account.activeSession")}
                            </span>
                          )}
                        </div>
                        <p className="text-xs text-muted-foreground truncate">
                          {secondaryParts.length > 0
                            ? secondaryParts.join(" · ")
                            : t("account.connectedVia")}
                        </p>
                      </div>
                    </div>

                    <div className="flex items-center gap-2 shrink-0">
                      {!isActive && (
                        <Button
                          type="button"
                          variant="outline"
                          size="sm"
                          disabled={busy}
                          onClick={() => void handleSwitchAccount(acc)}
                          className="rounded-full text-xs font-medium border border-slate-300 dark:border-white/[0.08] hover:bg-[#EDF2FC] dark:hover:bg-white/[0.06] text-primary cursor-pointer h-8.5 px-3.5 gap-1.5"
                        >
                          {isSwitchingThis ? (
                            <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                          ) : (
                            <ArrowLeftRight weight="bold" className="h-3.5 w-3.5" />
                          )}
                          {isSwitchingThis
                            ? t("account.accounts.switching", "Switching…")
                            : t("account.accounts.switch", "Switch")}
                        </Button>
                      )}
                      <Button
                        type="button"
                        variant="outline"
                        size="sm"
                        disabled={busy}
                        onClick={() => void handleSignOutAccount(acc.id, primaryLabel)}
                        className="rounded-full text-xs font-medium border border-slate-200 dark:border-rose-500/20 text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/30 cursor-pointer h-8.5 px-3 gap-1.5"
                        title={
                          isActive
                            ? t("account.disconnect")
                            : t("account.accounts.remove", "Remove account")
                        }
                      >
                        {isRemovingThis ? (
                          <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                        ) : isActive ? (
                          <LogOut weight="duotone" className="h-3.5 w-3.5" />
                        ) : (
                          <Trash2 weight="duotone" className="h-3.5 w-3.5" />
                        )}
                        {isActive
                          ? t("account.disconnect")
                          : t("account.accounts.removeShort", "Remove")}
                      </Button>
                    </div>
                  </div>
                );
              })}
            </div>
          </div>

          {/* Card 2: Active Storage Channel */}
          <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card space-y-4">
            <div className="flex items-center gap-3 min-w-0">
              <div className="h-10 w-10 rounded-xl bg-muted border border-border/70 flex items-center justify-center text-muted-foreground shrink-0">
                <Database weight="duotone" className="h-4.5 w-4.5" />
              </div>
              <div className="min-w-0">
                <h4 className="text-sm font-semibold text-foreground">
                  {t("account.channel.title")}
                </h4>
                <p className="text-xs text-muted-foreground mt-0.5">
                  {t("account.channel.description")}
                </p>
              </div>
            </div>

            {/* Structured Channel Details — flush with card edges & action buttons */}
            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3">
              <div className="p-3.5 rounded-xl bg-muted/60 border border-border/70 space-y-1">
                <span className="text-[11px] font-medium text-[#5f6368] dark:text-[#9aa0a6] block">
                  {t("account.channel.name")}
                </span>
                <div className="flex items-center gap-1.5 font-medium text-xs text-foreground">
                  <Cloud weight="duotone" className="h-3.5 w-3.5 text-primary shrink-0" />
                  <span>TeleDrive Storage</span>
                </div>
              </div>

              <div className="p-3.5 rounded-xl bg-muted/60 border border-border/70 space-y-1">
                <span className="text-[11px] font-medium text-[#5f6368] dark:text-[#9aa0a6] block">
                  {t("account.channel.id")}
                </span>
                <div className="flex items-center justify-between gap-2">
                  <span className="font-mono text-xs text-foreground truncate">
                    {channelId || t("account.channel.loading")}
                  </span>
                  {channelId && (
                    <button
                      type="button"
                      onClick={handleCopyChannelId}
                      className="h-11 w-11 sm:h-7 sm:w-7 rounded-md hover:bg-slate-200 dark:hover:bg-white/[0.08] flex items-center justify-center text-muted-foreground transition-colors cursor-pointer shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50"
                      title={t("account.channel.copyId")}
                      aria-label={t("account.channel.copyId")}
                    >
                      {copiedId ? (
                        <Check weight="bold" className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400" />
                      ) : (
                        <Copy weight="duotone" className="h-3.5 w-3.5" />
                      )}
                    </button>
                  )}
                </div>
              </div>
            </div>

            <div className="flex flex-wrap gap-2.5 pt-3 border-t border-slate-100 dark:border-white/[0.06]">
              <Button
                variant="outline"
                size="sm"
                className="rounded-full text-xs font-medium border border-slate-300 dark:border-white/[0.08] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer flex items-center gap-1.5 h-9 px-4"
                disabled={isSyncing}
                aria-busy={isSyncing}
                onClick={() => void handleSyncNow()}
              >
                <RefreshCw weight="bold" className={cn("h-3.5 w-3.5", isSyncing && "animate-spin")} />
                {isSyncing ? t("account.syncing") : t("account.syncNow")}
              </Button>
              <Button
                variant="outline"
                size="sm"
                className="rounded-full text-xs font-medium border border-slate-300 dark:border-white/[0.08] hover:bg-[#F0F4F9] dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer h-9 px-4"
                onClick={() => void openChannelDialog()}
              >
                {t("account.switchChannel")}
              </Button>
            </div>
          </div>

          {/* Architecture & Shared Channel Tip */}
          <div className="p-4 rounded-2xl bg-muted/60 border border-border/70 flex items-start gap-3 text-xs text-muted-foreground leading-relaxed">
            <Info weight="duotone" className="h-4.5 w-4.5 text-primary shrink-0 mt-0.5" />
            <div className="space-y-1.5">
              <p>
                <Trans
                  t={t}
                  i18nKey="account.architecture"
                  components={{ strong: <strong className="text-foreground" /> }}
                />
              </p>
              <p>
                {t(
                  "account.accounts.sharedChannelTip",
                  "To share one drive across two accounts (e.g. using a Premium account for 4 GB uploads and another account for browsing), make both accounts administrators of the same Telegram channel and bind it via Switch Channel."
                )}
              </p>
            </div>
          </div>
        </div>
      )}

      {/* Select / Bind Storage Channel Dialog */}
      <Dialog open={isDialogOpen} onOpenChange={setIsDialogOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <DialogTitle>
              {t("account.switchDialog.title")}
            </DialogTitle>
            <DialogDescription>
              {t(
                "account.switchDialog.selectDescription",
                "Pick one of your Telegram admin channels or enter a channel ID to share files across accounts."
              )}
            </DialogDescription>
          </DialogHeader>

          <div className="space-y-3">
            <div className="flex gap-2">
              <Input
                value={customChannelInput}
                onChange={(e) => setCustomChannelInput(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" && customChannelInput.trim() && !switchingChannel) {
                    void handleBindChannel(customChannelInput);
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
                className="h-9 text-base md:text-sm rounded-xl"
                disabled={switchingChannel}
              />
              <Button
                type="button"
                size="sm"
                disabled={!customChannelInput.trim() || switchingChannel}
                onClick={() => void handleBindChannel(customChannelInput)}
                className="rounded-lg text-xs font-semibold h-9 px-3.5 shrink-0 cursor-pointer bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] border-0 shadow-xs disabled:opacity-45"
              >
                {switchingChannel ? (
                  <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                ) : (
                  t("storage.channel.connectButton", "Connect")
                )}
              </Button>
            </div>

            {loadingChannels ? (
              <div className="flex items-center gap-2 text-xs text-muted-foreground py-2">
                <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
                {t("storage.channel.loadingList", "Loading your Telegram channels…")}
              </div>
            ) : channelsError ? (
              <div className="flex items-center justify-between gap-3 rounded-xl border border-amber-500/30 bg-amber-50/70 dark:bg-amber-950/20 px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                <span>{channelsError}</span>
                <button
                  type="button"
                  onClick={() => void loadEligibleChannels()}
                  className="font-semibold underline shrink-0 cursor-pointer"
                >
                  {t("storage.channel.retry", "Retry")}
                </button>
              </div>
            ) : eligibleChannels.length > 0 ? (
              <div className="max-h-48 overflow-y-auto rounded-xl border border-border bg-muted/35 p-1.5 space-y-1">
                {eligibleChannels.map((ch) => {
                  const isCurrent = channelId === ch.id;
                  return (
                    <button
                      key={ch.id}
                      type="button"
                      disabled={switchingChannel || isCurrent}
                      onClick={() => void handleBindChannel(ch.id)}
                      className={cn(
                        "w-full text-left text-xs px-2.5 py-2 rounded-lg transition-colors flex items-center justify-between gap-2 cursor-pointer border-0",
                        isCurrent
                          ? "bg-accent text-accent-foreground font-medium"
                          : "bg-transparent hover:bg-muted"
                      )}
                    >
                      <div className="min-w-0">
                        <span className="font-medium truncate block">{ch.title}</span>
                        <span className="text-[11px] opacity-75 font-mono">
                          {ch.id}
                        </span>
                      </div>
                      <span className="text-[11px] font-medium shrink-0 opacity-80">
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

          <DialogFooter className="gap-2 sm:gap-2">
            <Button
              variant="ghost"
              className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
              onClick={() => setIsDialogOpen(false)}
            >
              {t("account.switchDialog.cancel")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
