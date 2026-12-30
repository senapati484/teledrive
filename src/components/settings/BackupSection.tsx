/**
 * BackupSection — settings panel for local device backup to Telegram.
 *
 * All users have full backup access (no Pro gate). Settings persist locally
 * via `useLicenseStore`:
 *   - Source folders (auto-saved on pick, overlap-checked)
 *   - Backup rules (All files / Photos & Videos / Documents, Wi-Fi & charging)
 *   - Advanced exclude patterns (collapsible, auto-saved)
 *   - Backup cadence & Run-now trigger (progress lives in BackupProgressOverlay)
 */
import { useEffect, useMemo, useRef, useState } from "react";
import { logger } from "@/lib/logger";
import { Trans, useTranslation } from "react-i18next";
import {
  Clock,
  RefreshCw,
  History,
  ChevronDown,
  ChevronRight,
  Check,
  CheckCircle2,
  FolderPlus,
  X,
  Folder,
  FileX2,
  Plus,
  ArrowRight,
  Shield,
  AlertTriangle,
  Camera,
  Download,
  Image,
  FileText,
  Music,
  Film,
  MessageSquare,
  Send,
  Lightbulb,
  Info,
  Wifi,
  BatteryCharging,
  SlidersHorizontal,
  Bell,
  Search,
} from "lucide-react";
import { Trash2 as AutoDeleteIcon } from "lucide-react";
import { open as tauriOpenDialog } from "@tauri-apps/plugin-dialog";
import { useLicenseStore } from "@/stores/licenseStore";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { getPlatform, isMobilePlatform } from "@/lib/platform";
import { cn, formatDistanceToNow } from "@/lib/utils";
import { useBackupSchedule } from "@/hooks/useBackupSchedule";
import { useBackupFolders } from "@/hooks/useBackupFolders";
import { useBackupRunner } from "@/hooks/useBackupRunner";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import { toast } from "sonner";
import { useNavigate } from "react-router-dom";

import { BACKUP_ON_CHANGE } from "@/lib/backup/scheduler";
import {
  loadManifest,
  onManifestCorruptChange,
  rebuildManifest,
} from "@/lib/backup/manifest";
import { auditBackupCoverage, type BackupCoverageAudit } from "@/lib/backup/audit";
import { useAuthStore } from "@/stores/authStore";
import { useFileStore } from "@/stores/fileStore";
import { getStorageChannelId } from "@/lib/telegram/channelManager";
import { invoke } from "@tauri-apps/api/core";
import { useBackupWatchStatus } from "@/lib/backup/watch";
import { formatClock, formatRemaining, useNow } from "@/lib/backup/waitFormat";
import { isWebRuntime } from "@/lib/runtime/bridge";
import { isBackupRunning } from "@/lib/backup/controller";
import { walkSourceFolders } from "@/lib/backup/walker";
import {
  MAX_BACKUP_EXCLUDES,
  MAX_BACKUP_FOLDERS,
  findOverlappingFolder,
  type BackupFileFilter,
} from "@/lib/backup/sourceFolders";
import {
  hasAndroidBackupStoragePermission,
  requestAndroidBackupStoragePermission,
  subscribeAndroidStoragePermission,
} from "@/lib/backup/androidStorage";
import {
  ANDROID_NOTIFICATION_PERMISSION_EVENT,
  hasAndroidNotificationPermission,
  isAndroidIgnoringBatteryOptimizations,
  requestAndroidIgnoreBatteryOptimizations,
  requestAndroidNotificationPermission,
  subscribeAndroidBatteryOptimization,
} from "@/lib/runtime/androidBackground";

const INTERVAL_PRESETS: Array<{
  value: string;
  labelKey: string;
  minutes: number | null;
}> = [
  { value: "off", labelKey: "backup.cadence.off", minutes: null },
  { value: "on-change", labelKey: "backup.cadence.onChange", minutes: BACKUP_ON_CHANGE },
  { value: "6h", labelKey: "backup.cadence.every6h", minutes: 360 },
  { value: "12h", labelKey: "backup.cadence.every12h", minutes: 720 },
  { value: "24h", labelKey: "backup.cadence.every24h", minutes: 1440 },
];

const FILE_FILTER_OPTIONS: Array<{
  value: BackupFileFilter;
  labelKey: string;
}> = [
  { value: "all", labelKey: "backup.rules.all" },
  { value: "media", labelKey: "backup.rules.media" },
  { value: "documents", labelKey: "backup.rules.documents" },
];

const AUDIT_DISPLAY_LIMIT = 50;

function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return "0 B";
  const units = ["B", "KB", "MB", "GB", "TB"];
  let value = bytes;
  let unitIdx = 0;
  while (value >= 1024 && unitIdx < units.length - 1) {
    value /= 1024;
    unitIdx++;
  }
  return `${value >= 10 || unitIdx === 0 ? value.toFixed(0) : value.toFixed(1)} ${units[unitIdx]}`;
}

export default function BackupSection() {
  const { t } = useTranslation("settings");
  const navigate = useNavigate();
  const isMobile = isMobilePlatform();
  const isAndroid = getPlatform() === "android";

  const {
    intervalMinutes,
    lastBackupAt,
    lastAttemptAt,
    lastResult: persistedResult,
    isRunning: scheduleIsRunning,
    setIntervalMinutes,
  } = useBackupSchedule();
  const {
    paths,
    excludes,
    isSaving,
    addFolder,
    removeFolder,
    addExclude,
    removeExclude,
  } = useBackupFolders();
  const {
    isRunning: runnerIsRunning,
    runNow: runRunnerNow,
    cancel,
  } = useBackupRunner();

  const backupRules = useLicenseStore((s) => s.backupRules);
  const setBackupRules = useLicenseStore((s) => s.setBackupRules);
  const autoDelete = useLicenseStore((s) => s.autoDeleteAfterBackup);
  const setAutoDelete = useLicenseStore((s) => s.setAutoDeleteAfterBackup);

  const liveResult = useBackupProgressStore((s) => s.lastResult);
  const backupError = useBackupProgressStore((s) => s.error);
  const waitingUntil = useBackupProgressStore((s) => s.waitingUntil);
  const now = useNow(waitingUntil !== null);
  const watchStatus = useBackupWatchStatus();

  const [autoDeleteConfirmOpen, setAutoDeleteConfirmOpen] = useState(false);
  const [corruptChannel, setCorruptChannel] = useState<string | null>(null);
  const [rebuilding, setRebuilding] = useState(false);
  const [excludeDraft, setExcludeDraft] = useState("");
  const [excludesOpen, setExcludesOpen] = useState(() => excludes.length > 0);
  const [pendingInterval, setPendingInterval] = useState<string | null>(null);
  const [folderDialogOpen, setFolderDialogOpen] = useState(false);
  const [manualFolderInput, setManualFolderInput] = useState("");
  const [previewing, setPreviewing] = useState(false);
  const [preview, setPreview] = useState<BackupCoverageAudit | null>(null);
  const [showMissingList, setShowMissingList] = useState(false);
  const [showDuplicateList, setShowDuplicateList] = useState(false);
  const [showRemovedList, setShowRemovedList] = useState(false);
  const previewAbortRef = useRef<AbortController | null>(null);

  const [androidStorageGranted, setAndroidStorageGranted] = useState<boolean>(() =>
    hasAndroidBackupStoragePermission(),
  );
  const [androidBatteryUnrestricted, setAndroidBatteryUnrestricted] = useState<boolean>(() =>
    isAndroidIgnoringBatteryOptimizations(),
  );
  const [androidNotifGranted, setAndroidNotifGranted] = useState<boolean>(() =>
    hasAndroidNotificationPermission(),
  );
  const pendingSyncAfterPermissionRef = useRef(false);

  useEffect(
    () =>
      onManifestCorruptChange((channelId, quarantineKey) => {
        setCorruptChannel((current) =>
          quarantineKey !== null ? channelId : current === channelId ? null : current,
        );
      }),
    [],
  );

  useEffect(() => {
    if (excludes.length > 0) setExcludesOpen(true);
  }, [excludes.length]);

  useEffect(() => {
    return () => {
      previewAbortRef.current?.abort();
    };
  }, []);

  useEffect(() => {
    setPreview(null);
  }, [paths, excludes, backupRules.fileFilter]);

  useEffect(() => {
    if (!isAndroid) return;
    setAndroidBatteryUnrestricted(isAndroidIgnoringBatteryOptimizations());
    setAndroidNotifGranted(hasAndroidNotificationPermission());
    const unsubBattery = subscribeAndroidBatteryOptimization((ignoring) => {
      setAndroidBatteryUnrestricted(ignoring);
    });
    const onNotifChange = (evt: Event) => {
      const granted = Boolean((evt as CustomEvent<{ granted?: boolean }>).detail?.granted);
      setAndroidNotifGranted(granted);
    };
    window.addEventListener(ANDROID_NOTIFICATION_PERMISSION_EVENT, onNotifChange);
    const handlePermissionUpdate = (granted: boolean) => {
      setAndroidStorageGranted(granted);
      if (granted && pendingSyncAfterPermissionRef.current) {
        pendingSyncAfterPermissionRef.current = false;
        if (
          useLicenseStore.getState().backupFolders.paths.length > 0 &&
          !isBackupRunning()
        ) {
          void runRunnerNow();
        }
      }
    };
    handlePermissionUpdate(hasAndroidBackupStoragePermission());
    const unsubStorage = subscribeAndroidStoragePermission(handlePermissionUpdate);
    return () => {
      unsubStorage();
      unsubBattery();
      window.removeEventListener(ANDROID_NOTIFICATION_PERMISSION_EVENT, onNotifChange);
    };
  }, [isAndroid, runRunnerNow]);

  const MOBILE_FOLDER_PRESETS = useMemo(
    () => [
      { label: t("backup.folders.dialog.camera"), path: "/storage/emulated/0/DCIM/Camera", icon: Camera },
      { label: t("backup.folders.dialog.downloads"), path: "/storage/emulated/0/Download", icon: Download },
      { label: t("backup.folders.dialog.pictures"), path: "/storage/emulated/0/Pictures", icon: Image },
      { label: t("backup.folders.dialog.documents"), path: "/storage/emulated/0/Documents", icon: FileText },
      { label: t("backup.folders.dialog.music"), path: "/storage/emulated/0/Music", icon: Music },
      { label: t("backup.folders.dialog.movies"), path: "/storage/emulated/0/Movies", icon: Film },
      { label: t("backup.folders.dialog.whatsapp"), path: "/storage/emulated/0/Android/media/com.whatsapp/WhatsApp/Media", icon: MessageSquare },
      { label: t("backup.folders.dialog.telegram"), path: "/storage/emulated/0/Download/Telegram", icon: Send },
    ],
    [t],
  );

  async function handleRebuildManifest() {
    if (!corruptChannel) return;
    setRebuilding(true);
    try {
      await rebuildManifest(corruptChannel);
      toast.success(t("backup.rebuildManifestDone"));
      void runRunnerNow();
    } catch (err) {
      logger.warn("[BackupSection] manifest rebuild failed:", err);
      toast.error(t("backup.rebuildManifestFailed"));
    } finally {
      setRebuilding(false);
    }
  }

  const runCounts = liveResult
    ? {
        uploaded: liveResult.filesUploaded,
        skipped: liveResult.filesSkipped,
        failed: liveResult.filesFailed,
      }
    : persistedResult
      ? {
          uploaded: persistedResult.uploaded,
          skipped: persistedResult.skipped,
          failed: persistedResult.failed,
        }
      : null;
  const runStatus = liveResult?.status ?? persistedResult?.status ?? null;
  const missingRoots =
    liveResult?.missingRoots ?? persistedResult?.missingRoots ?? [];

  const isRunning = scheduleIsRunning || runnerIsRunning;
  const currentPreset =
    INTERVAL_PRESETS.find((p) => p.minutes === intervalMinutes)?.value ?? "off";
  const needsAndroidReadiness =
    isAndroid && (!androidStorageGranted || !androidBatteryUnrestricted || !androidNotifGranted);

  async function handleChange(value: string) {
    const preset = INTERVAL_PRESETS.find((p) => p.value === value);
    if (!preset) return;
    setPendingInterval(value);
    try {
      await setIntervalMinutes(preset.minutes);
    } catch (err) {
      logger.warn("[BackupSection] setIntervalMinutes failed:", err);
    } finally {
      setPendingInterval(null);
    }
  }

  function addFolderValidated(candidate: string): boolean {
    const trimmed = candidate.trim();
    if (!trimmed) {
      toast.error(t("backup.folders.dialog.invalidPath"));
      return false;
    }
    if (paths.length >= MAX_BACKUP_FOLDERS) {
      toast.warning(t("backup.toasts.maxFolders", { count: MAX_BACKUP_FOLDERS }));
      return false;
    }
    if (paths.includes(trimmed)) return true;
    const overlap = findOverlappingFolder(paths, trimmed);
    if (overlap) {
      toast.warning(t("backup.toasts.folderOverlap", { path: overlap }));
      return false;
    }
    addFolder(trimmed);
    return true;
  }

  async function handleAddFolder() {
    if (isWebRuntime()) {
      toast.info(t("backup.toasts.appRequired"));
      return;
    }
    if (paths.length >= MAX_BACKUP_FOLDERS) {
      toast.warning(t("backup.toasts.maxFolders", { count: MAX_BACKUP_FOLDERS }));
      return;
    }

    if (isMobile) {
      setFolderDialogOpen(true);
      return;
    }

    try {
      const selected = await tauriOpenDialog({
        directory: true,
        multiple: false,
        title: t("backup.folders.pickerTitle"),
      });
      if (!selected || typeof selected !== "string") return;
      addFolderValidated(selected);
    } catch (err) {
      logger.warn("[BackupSection] native folder picker failed, falling back to manual dialog:", err);
      setFolderDialogOpen(true);
    }
  }

  function handleConfirmManualFolder(folderPathToUse?: string) {
    const ok = addFolderValidated(folderPathToUse ?? manualFolderInput);
    if (!ok) return;
    setManualFolderInput("");
    setFolderDialogOpen(false);
  }

  function handleAddExclude() {
    if (excludes.length >= MAX_BACKUP_EXCLUDES) {
      toast.warning(t("backup.toasts.maxExcludes", { count: MAX_BACKUP_EXCLUDES }));
      return;
    }
    addExclude(excludeDraft);
    setExcludeDraft("");
  }

  function handleGrantAndroidStorage() {
    const outcome = requestAndroidBackupStoragePermission();
    if (outcome === "granted") {
      setAndroidStorageGranted(true);
      return;
    }
    if (outcome !== "unsupported") {
      toast.info(
        outcome === "settings_opened"
          ? t("backup.androidPermission.settingsOpened")
          : t("backup.androidPermission.prompted"),
      );
    }
  }

  async function handlePreviewFolders() {
    if (isWebRuntime()) {
      toast.info(t("backup.toasts.appRequired"));
      return;
    }
    if (paths.length === 0) {
      toast.warning(t("backup.toasts.noFolders"));
      return;
    }
    if (isAndroid && !hasAndroidBackupStoragePermission()) {
      handleGrantAndroidStorage();
      return;
    }
    previewAbortRef.current?.abort();
    const controller = new AbortController();
    previewAbortRef.current = controller;
    setPreviewing(true);
    try {
      const walk = await walkSourceFolders({ paths, excludes }, { signal: controller.signal });
      if (controller.signal.aborted || walk.cancelled) return;

      const phone = useAuthStore.getState().phoneNumber;
      const channelId = (await getStorageChannelId(phone).catch(() => null)) ?? null;
      const manifest = channelId ? await loadManifest(channelId).catch(() => null) : null;
      const remoteFiles = useFileStore.getState().files;

      const audit = await auditBackupCoverage({
        roots: paths,
        rootStatuses: walk.roots,
        walkedFiles: walk.files,
        remoteFiles,
        manifest,
        channelId,
        fileFilter: backupRules.fileFilter,
        hashFile: async (absPath) => {
          try {
            return await invoke<string>("hash_file", { path: absPath });
          } catch {
            return null;
          }
        },
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;

      setPreview(audit);
      setShowMissingList(audit.missingCount > 0 && audit.missingCount <= 25);
      setShowDuplicateList(false);
      setShowRemovedList(false);
    } catch (err) {
      logger.warn("[BackupSection] preview scan failed:", err);
      toast.error(t("backup.preview.failed"));
    } finally {
      if (previewAbortRef.current === controller) {
        previewAbortRef.current = null;
        setPreviewing(false);
      }
    }
  }

  async function handleRunNow() {
    if (paths.length === 0) {
      toast.warning(t("backup.toasts.noFolders"));
      return;
    }
    if (isAndroid && !hasAndroidBackupStoragePermission()) {
      const outcome = requestAndroidBackupStoragePermission();
      if (outcome === "granted") {
        setAndroidStorageGranted(true);
      } else if (outcome !== "unsupported") {
        pendingSyncAfterPermissionRef.current = true;
        toast.info(
          outcome === "settings_opened"
            ? t("backup.androidPermission.settingsOpened")
            : t("backup.androidPermission.prompted"),
        );
        return;
      }
    }
    try {
      await runRunnerNow();
    } catch (err) {
      logger.warn("[BackupSection] runNow failed:", err);
    }
  }

  const lastBackupLabel = lastBackupAt
    ? t("backup.lastBackupAgo", { time: formatDistanceToNow(lastBackupAt) })
    : t("backup.never");
  const lastAttemptLabel = lastAttemptAt
    ? t("backup.lastAttemptAgo", { time: formatDistanceToNow(lastAttemptAt) })
    : null;
  const currentLabelKey =
    INTERVAL_PRESETS.find((p) => p.value === currentPreset)?.labelKey ?? "backup.cadence.off";

  return (
    <div className="space-y-6 select-none">
      <div>
        <h3 className="text-base font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
          {t("backup.title")}
        </h3>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5] mt-1">
          {isMobile ? t("backup.descriptionMobile") : t("backup.description")}
        </p>
      </div>

      {/* Unified Android Readiness Card (replaces duplicated per-card warnings) */}
      {needsAndroidReadiness && (
        <div
          role="alert"
          className="p-4 rounded-2xl border border-amber-300/70 bg-amber-50/90 dark:border-amber-700/50 dark:bg-amber-950/30 space-y-3"
        >
          <div className="flex items-start gap-2.5">
            <AlertTriangle className="h-4 w-4 text-amber-600 dark:text-amber-400 shrink-0 mt-0.5" />
            <div className="space-y-0.5">
              <p className="text-sm font-semibold text-amber-900 dark:text-amber-200">
                {t("backup.androidReadiness.title")}
              </p>
              <p className="text-xs text-amber-800/90 dark:text-amber-300/90 leading-relaxed">
                {t("backup.androidReadiness.description")}
              </p>
            </div>
          </div>
          <div className="space-y-2 pl-6">
            <div className="flex items-center justify-between gap-3 text-xs">
              <span className="flex items-center gap-2 text-amber-900 dark:text-amber-100">
                {androidStorageGranted ? (
                  <CheckCircle2 className="h-4 w-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
                ) : (
                  <Shield className="h-4 w-4 text-amber-600 dark:text-amber-400 shrink-0" />
                )}
                {t("backup.androidReadiness.storage")}
              </span>
              {androidStorageGranted ? (
                <span className="text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                  {t("backup.androidReadiness.ready")}
                </span>
              ) : (
                <Button
                  type="button"
                  size="sm"
                  onClick={handleGrantAndroidStorage}
                  className="rounded-full text-xs font-medium bg-amber-600 hover:bg-amber-700 text-white h-8 px-3.5 cursor-pointer"
                >
                  {t("backup.androidReadiness.grant")}
                </Button>
              )}
            </div>
            <div className="flex items-center justify-between gap-3 text-xs">
              <span className="flex items-center gap-2 text-amber-900 dark:text-amber-100">
                {androidBatteryUnrestricted ? (
                  <CheckCircle2 className="h-4 w-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
                ) : (
                  <BatteryCharging className="h-4 w-4 text-amber-600 dark:text-amber-400 shrink-0" />
                )}
                {t("backup.androidReadiness.battery")}
              </span>
              {androidBatteryUnrestricted ? (
                <span className="text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                  {t("backup.androidReadiness.ready")}
                </span>
              ) : (
                <Button
                  type="button"
                  size="sm"
                  onClick={() => {
                    const outcome = requestAndroidIgnoreBatteryOptimizations();
                    if (outcome === "granted") setAndroidBatteryUnrestricted(true);
                  }}
                  className="rounded-full text-xs font-medium bg-amber-600 hover:bg-amber-700 text-white h-8 px-3.5 cursor-pointer"
                >
                  {t("backup.androidReadiness.grant")}
                </Button>
              )}
            </div>
            <div className="flex items-center justify-between gap-3 text-xs">
              <span className="flex items-center gap-2 text-amber-900 dark:text-amber-100">
                {androidNotifGranted ? (
                  <CheckCircle2 className="h-4 w-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
                ) : (
                  <Bell className="h-4 w-4 text-amber-600 dark:text-amber-400 shrink-0" />
                )}
                {t("backup.androidReadiness.notifications")}
              </span>
              {androidNotifGranted ? (
                <span className="text-[11px] font-medium text-emerald-700 dark:text-emerald-300">
                  {t("backup.androidReadiness.ready")}
                </span>
              ) : (
                <Button
                  type="button"
                  size="sm"
                  onClick={() => {
                    const outcome = requestAndroidNotificationPermission();
                    if (outcome === "granted") setAndroidNotifGranted(true);
                  }}
                  className="rounded-full text-xs font-medium bg-amber-600 hover:bg-amber-700 text-white h-8 px-3.5 cursor-pointer"
                >
                  {t("backup.androidReadiness.grant")}
                </Button>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Backup vs Sync explainer */}
      <div className="flex items-start gap-3 p-4 rounded-2xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06] text-xs text-[#444746] dark:text-[#C4C7C5]">
        <Info className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
        <div className="space-y-0.5 leading-relaxed">
          <p className="font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
            {t("backup.explainer.title")}
          </p>
          <p>
            <Trans
              t={t}
              i18nKey="backup.explainer.body"
              components={{
                strong: <strong className="text-[#1F1F1F] dark:text-[#E3E3E3]" />,
                code: (
                  <code className="text-[11px] bg-white/70 dark:bg-white/[0.06] px-1.5 py-0.5 rounded border border-slate-200/60 dark:border-white/[0.06]" />
                ),
              }}
            />
          </p>
        </div>
      </div>

      {/* Source folders Card */}
      <div
        id="backup-folders"
        className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-4 shadow-xs"
      >
        <div className="flex items-start gap-3.5">
          <div className="h-10 w-10 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border border-[#0B57D0]/20 dark:border-[#1a73e8]/20 flex items-center justify-center text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5">
            <Folder className="h-5 w-5" />
          </div>
          <div className="flex-1 min-w-0 space-y-3">
            <div className="flex items-center gap-2 flex-wrap">
              <h4 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("backup.folders.title")}
              </h4>
              <span className="text-xs font-medium px-2 py-0.5 rounded-full bg-slate-100 dark:bg-[#060709] border border-transparent dark:border-white/[0.06] text-[#444746] dark:text-[#C4C7C5]">
                {paths.length}/{MAX_BACKUP_FOLDERS}
              </span>
              {isSaving && (
                <span className="text-[11px] text-[#747775] dark:text-[#8E918F] italic">
                  {t("backup.folders.saving")}
                </span>
              )}
            </div>
            <p className="text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
              {t("backup.folders.description")}
            </p>
            {paths.length === 0 ? (
              <p className="text-xs text-[#747775] dark:text-[#8E918F] italic py-1">
                {t("backup.folders.empty")}
              </p>
            ) : (
              <ul className="space-y-2">
                {paths.map((p) => {
                  const stats = preview?.byRoot[p];
                  const isMissing = stats?.status === "missing" || stats?.status === "unreadable";
                  return (
                    <li
                      key={p}
                      className="flex items-center gap-2.5 px-3.5 py-2.5 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06] text-xs"
                    >
                      <Folder
                        className={cn(
                          "h-4 w-4 shrink-0",
                          isMissing
                            ? "text-amber-600 dark:text-amber-400"
                            : "text-[#0B57D0] dark:text-[#8ab4f8]",
                        )}
                      />
                      <div className="flex-1 min-w-0">
                        <div
                          className="truncate font-mono text-[11px] text-[#1F1F1F] dark:text-[#E3E3E3]"
                          title={p}
                        >
                          {p}
                        </div>
                        {stats && (
                          <div
                            className={cn(
                              "text-[11px] mt-0.5",
                              isMissing
                                ? "text-amber-700 dark:text-amber-300"
                                : "text-[#747775] dark:text-[#9aa0a6]",
                            )}
                          >
                            {isMissing
                              ? t("backup.preview.missing")
                              : (
                                  <>
                                    {t("backup.preview.folderCount", {
                                      count: stats.count,
                                      size: formatBytes(stats.bytes),
                                    })}
                                    {stats.missingCount > 0 && (
                                      <span className="ml-1.5 text-amber-700 dark:text-amber-300 font-medium">
                                        · {t("backup.preview.folderMissing", { count: stats.missingCount })}
                                      </span>
                                    )}
                                  </>
                                )}
                          </div>
                        )}
                      </div>
                      <button
                        type="button"
                        onClick={() => removeFolder(p)}
                        className="h-11 w-11 sm:h-6 sm:w-6 rounded-full hover:bg-rose-50 dark:hover:bg-rose-950/40 flex items-center justify-center text-[#747775] hover:text-rose-600 transition-colors cursor-pointer shrink-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-rose-500/45"
                        aria-label={t("backup.remove", { item: p })}
                      >
                        <X className="h-3.5 w-3.5" />
                      </button>
                    </li>
                  );
                })}
              </ul>
            )}

            <div className="flex items-center gap-2 flex-wrap">
              <Button
                size="sm"
                variant="outline"
                onClick={handleAddFolder}
                disabled={paths.length >= MAX_BACKUP_FOLDERS}
                className="rounded-full text-xs font-medium border-slate-300 dark:border-white/[0.08] hover:bg-slate-100 dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer h-9 px-4"
              >
                <FolderPlus className="h-3.5 w-3.5 mr-1.5 text-[#0B57D0] dark:text-[#8ab4f8]" />
                {t("backup.folders.add")}
              </Button>
              {paths.length > 0 && !isWebRuntime() && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => void handlePreviewFolders()}
                  disabled={previewing || isRunning}
                  className="rounded-full text-xs font-medium text-[#0B57D0] dark:text-[#8ab4f8] hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer h-9 px-3.5"
                >
                  <Search className={cn("h-3.5 w-3.5 mr-1.5", previewing && "animate-pulse")} />
                  {previewing ? t("backup.preview.scanning") : t("backup.preview.button")}
                </Button>
              )}
              {!isMobile && (
                <button
                  type="button"
                  onClick={() => setFolderDialogOpen(true)}
                  disabled={paths.length >= MAX_BACKUP_FOLDERS}
                  className="text-xs text-[#0B57D0] dark:text-[#8ab4f8] hover:underline px-2 py-1"
                >
                  {t("backup.folders.enterManually")}
                </button>
              )}
            </div>
            {preview && (
              <div className="space-y-2.5 pt-1">
                <div className="flex flex-wrap items-center gap-2 text-[11px]">
                  <span className="font-medium text-[#444746] dark:text-[#C4C7C5]">
                    {t("backup.preview.summary", {
                      count: preview.totalCount,
                      size: formatBytes(preview.totalBytes),
                    })}
                  </span>
                  <span className="px-2 py-0.5 rounded-full bg-emerald-50 dark:bg-emerald-950/40 text-emerald-700 dark:text-emerald-300 border border-emerald-200/60 dark:border-emerald-700/40 font-medium">
                    {t("backup.preview.backedUpPill", { count: preview.backedUpCount })}
                  </span>
                  {preview.duplicateCount > 0 && (
                    <span className="px-2 py-0.5 rounded-full bg-blue-50 dark:bg-[#004A77]/30 text-[#0B57D0] dark:text-[#8ab4f8] border border-blue-200/60 dark:border-[#1a73e8]/30 font-medium">
                      {t("backup.preview.duplicatesPill", { count: preview.duplicateCount })}
                    </span>
                  )}
                  {preview.missingCount > 0 && (
                    <span className="px-2 py-0.5 rounded-full bg-amber-50 dark:bg-amber-950/40 text-amber-800 dark:text-amber-200 border border-amber-300/60 dark:border-amber-700/40 font-medium">
                      {t("backup.preview.missingPill", { count: preview.missingCount })}
                    </span>
                  )}
                </div>

                {preview.missingCount > 0 && (
                  <div className="rounded-xl border border-amber-300/60 bg-amber-50/70 dark:border-amber-700/40 dark:bg-amber-950/20 p-3 space-y-2 text-xs">
                    <div className="flex items-center justify-between gap-2 flex-wrap">
                      <button
                        type="button"
                        onClick={() => setShowMissingList((v) => !v)}
                        className="flex items-center gap-1.5 font-semibold text-amber-900 dark:text-amber-200 cursor-pointer"
                      >
                        {showMissingList ? (
                          <ChevronDown className="h-3.5 w-3.5" />
                        ) : (
                          <ChevronRight className="h-3.5 w-3.5" />
                        )}
                        {t("backup.preview.missingListTitle", { count: preview.missingCount })}
                      </button>
                      <Button
                        size="sm"
                        onClick={() => void handleRunNow()}
                        disabled={isRunning}
                        className="rounded-full h-7 px-3 text-[11px] font-medium bg-amber-600 hover:bg-amber-700 text-white cursor-pointer"
                      >
                        {t("backup.preview.backupMissingNow")}
                      </Button>
                    </div>
                    {showMissingList && (
                      <ul className="max-h-48 overflow-y-auto space-y-1 text-[11px] font-mono text-amber-950 dark:text-amber-100">
                        {preview.missing.slice(0, AUDIT_DISPLAY_LIMIT).map((item) => (
                          <li key={item.absPath} className="flex items-center justify-between gap-2">
                            <span className="truncate" title={item.absPath}>
                              {item.relPath || item.fileName}
                            </span>
                            <span className="text-[10px] opacity-75 shrink-0">
                              {formatBytes(item.size)}
                            </span>
                          </li>
                        ))}
                        {preview.missing.length > AUDIT_DISPLAY_LIMIT && (
                          <li className="italic opacity-80">
                            {t("backup.preview.moreItems", {
                              count: preview.missing.length - AUDIT_DISPLAY_LIMIT,
                            })}
                          </li>
                        )}
                      </ul>
                    )}
                  </div>
                )}

                {preview.duplicateCount > 0 && (
                  <div className="rounded-xl border border-blue-200/70 bg-blue-50/60 dark:border-[#1a73e8]/30 dark:bg-[#004A77]/20 p-3 space-y-2 text-xs">
                    <button
                      type="button"
                      onClick={() => setShowDuplicateList((v) => !v)}
                      className="flex items-center gap-1.5 font-semibold text-[#0B57D0] dark:text-[#8ab4f8] cursor-pointer"
                    >
                      {showDuplicateList ? (
                        <ChevronDown className="h-3.5 w-3.5" />
                      ) : (
                        <ChevronRight className="h-3.5 w-3.5" />
                      )}
                      {t("backup.preview.duplicateListTitle", { count: preview.duplicateCount })}
                    </button>
                    {showDuplicateList && (
                      <ul className="max-h-40 overflow-y-auto space-y-1 text-[11px] font-mono text-slate-700 dark:text-slate-200">
                        {preview.duplicates.slice(0, AUDIT_DISPLAY_LIMIT).map((item) => (
                          <li key={item.absPath} className="truncate" title={`${item.absPath} → ${item.existingLocation}`}>
                            {item.fileName} → {item.existingLocation}
                          </li>
                        ))}
                        {preview.duplicates.length > AUDIT_DISPLAY_LIMIT && (
                          <li className="italic opacity-80">
                            {t("backup.preview.moreItems", {
                              count: preview.duplicates.length - AUDIT_DISPLAY_LIMIT,
                            })}
                          </li>
                        )}
                      </ul>
                    )}
                  </div>
                )}

                {preview.removedFromDisk.length > 0 && (
                  <div className="rounded-xl border border-slate-200/80 bg-slate-50 dark:border-white/[0.06] dark:bg-[#060709] p-3 space-y-2 text-xs">
                    <button
                      type="button"
                      onClick={() => setShowRemovedList((v) => !v)}
                      className="flex items-center gap-1.5 font-medium text-[#444746] dark:text-[#C4C7C5] cursor-pointer"
                    >
                      {showRemovedList ? (
                        <ChevronDown className="h-3.5 w-3.5" />
                      ) : (
                        <ChevronRight className="h-3.5 w-3.5" />
                      )}
                      {t("backup.preview.removedListTitle", { count: preview.removedFromDisk.length })}
                    </button>
                    {showRemovedList && (
                      <ul className="max-h-32 overflow-y-auto space-y-1 text-[11px] font-mono text-[#747775] dark:text-[#9aa0a6]">
                        {preview.removedFromDisk.slice(0, AUDIT_DISPLAY_LIMIT).map((p) => (
                          <li key={p} className="truncate" title={p}>
                            {p}
                          </li>
                        ))}
                        {preview.removedFromDisk.length > AUDIT_DISPLAY_LIMIT && (
                          <li className="italic">
                            {t("backup.preview.moreItems", {
                              count: preview.removedFromDisk.length - AUDIT_DISPLAY_LIMIT,
                            })}
                          </li>
                        )}
                      </ul>
                    )}
                  </div>
                )}
              </div>
            )}

            <Dialog open={folderDialogOpen} onOpenChange={setFolderDialogOpen}>
              <DialogContent className="max-w-md">
                <DialogHeader>
                  <DialogTitle>{t("backup.folders.dialog.title")}</DialogTitle>
                  <DialogDescription>{t("backup.folders.dialog.description")}</DialogDescription>
                </DialogHeader>

                {isMobile && (
                  <div className="space-y-2 mt-2">
                    <span className="text-xs font-medium text-[#444746] dark:text-[#C4C7C5]">
                      {t("backup.folders.dialog.presets")}
                    </span>
                    <div className="grid grid-cols-2 gap-2">
                      {MOBILE_FOLDER_PRESETS.map((preset) => {
                        const Icon = preset.icon;
                        const isAdded = paths.includes(preset.path);
                        const overlaps = !isAdded && Boolean(findOverlappingFolder(paths, preset.path));
                        return (
                          <button
                            key={preset.path}
                            type="button"
                            disabled={isAdded || overlaps}
                            onClick={() => handleConfirmManualFolder(preset.path)}
                            className={cn(
                              "flex items-center gap-2 p-2 rounded-xl border text-xs text-left transition-all",
                              isAdded || overlaps
                                ? "opacity-50 cursor-not-allowed bg-slate-50 dark:bg-white/[0.02] border-slate-200/40 dark:border-white/[0.04]"
                                : "hover:bg-slate-50 dark:hover:bg-white/[0.04] border-slate-200/80 dark:border-white/[0.08] active:scale-[0.98]",
                            )}
                          >
                            <Icon className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0" />
                            <div className="min-w-0 flex-1 truncate">
                              <div className="font-medium text-[#1F1F1F] dark:text-[#E3E3E3] truncate">
                                {preset.label}
                              </div>
                              <div className="text-[11px] text-[#747775] dark:text-[#8E918F] truncate font-mono">
                                {preset.path.split("/").slice(-2).join("/")}
                              </div>
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}

                <div className="space-y-2">
                  <label className="text-xs font-medium text-[#444746] dark:text-[#C4C7C5]">
                    {t("backup.folders.dialog.customPath")}
                  </label>
                  <Input
                    value={manualFolderInput}
                    onChange={(e) => setManualFolderInput(e.target.value)}
                    placeholder={t("backup.folders.dialog.pathPlaceholder")}
                    className="text-xs font-mono h-10 rounded-xl bg-slate-50/70 dark:bg-[#060709] border-slate-200/90 dark:border-white/[0.09] focus-visible:border-[#0b57d0] dark:focus-visible:border-[#a8c7fa] focus-visible:ring-2 focus-visible:ring-[#0b57d0]/18 dark:focus-visible:ring-[#a8c7fa]/20"
                    onKeyDown={(e) => {
                      if (e.key === "Enter") {
                        e.preventDefault();
                        handleConfirmManualFolder();
                      }
                    }}
                  />
                </div>

                <DialogFooter className="flex gap-2 justify-end">
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => {
                      setFolderDialogOpen(false);
                      setManualFolderInput("");
                    }}
                    className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
                  >
                    {t("backup.folders.dialog.cancel")}
                  </Button>
                  <Button
                    size="sm"
                    onClick={() => handleConfirmManualFolder()}
                    disabled={!manualFolderInput.trim()}
                    className="rounded-lg h-9 px-4 text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] border-0 shadow-xs cursor-pointer disabled:opacity-45"
                  >
                    {t("backup.folders.dialog.add")}
                  </Button>
                </DialogFooter>
              </DialogContent>
            </Dialog>
          </div>
        </div>
      </div>

      {/* Backup rules Card (Content filter + Wi-Fi + Charging) */}
      <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-4 shadow-xs">
        <div className="flex items-start gap-3.5">
          <div className="h-10 w-10 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border border-[#0B57D0]/20 dark:border-[#1a73e8]/20 flex items-center justify-center text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5">
            <SlidersHorizontal className="h-5 w-5" />
          </div>
          <div className="flex-1 min-w-0 space-y-4">
            <div className="space-y-1">
              <h4 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("backup.rules.title")}
              </h4>
              <p className="text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
                {t("backup.rules.description")}
              </p>
            </div>

            <div className="space-y-2">
              <p className="text-xs font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("backup.rules.filterLabel")}
              </p>
              <div className="flex flex-wrap gap-2">
                {FILE_FILTER_OPTIONS.map((opt) => {
                  const active = backupRules.fileFilter === opt.value;
                  return (
                    <button
                      key={opt.value}
                      type="button"
                      onClick={() => setBackupRules({ fileFilter: opt.value })}
                      className={cn(
                        "h-9 px-3.5 rounded-full text-xs font-medium border transition-colors cursor-pointer",
                        active
                          ? "bg-[#0B57D0] text-white border-[#0B57D0] dark:bg-[#a8c7fa] dark:text-[#003258] dark:border-[#a8c7fa]"
                          : "bg-transparent text-slate-700 dark:text-slate-200 border-slate-300 dark:border-white/[0.1] hover:bg-slate-100 dark:hover:bg-white/[0.06]",
                      )}
                    >
                      {t(opt.labelKey)}
                    </button>
                  );
                })}
              </div>
            </div>

            <div className="space-y-3 pt-1">
              {isMobile && (
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-start gap-2.5 min-w-0">
                    <Wifi className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
                    <div>
                      <p id="backup-wifi-label" className="text-xs font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                        {t("backup.rules.wifiOnly")}
                      </p>
                      <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
                        {t("backup.rules.wifiOnlyHint")}
                      </p>
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={backupRules.wifiOnly}
                    aria-labelledby="backup-wifi-label"
                    onClick={() => setBackupRules({ wifiOnly: !backupRules.wifiOnly })}
                    className={cn(
                      "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]",
                      backupRules.wifiOnly ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/[0.15]",
                    )}
                  >
                    <span
                      className={cn(
                        "inline-block h-5 w-5 rounded-full bg-white shadow transition-transform",
                        backupRules.wifiOnly ? "translate-x-5" : "translate-x-0.5",
                      )}
                    />
                  </button>
                </div>
              )}

              <div className="flex items-center justify-between gap-3">
                <div className="flex items-start gap-2.5 min-w-0">
                  <BatteryCharging className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5" />
                  <div>
                    <p id="backup-charging-label" className="text-xs font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                      {t("backup.rules.chargingOnly")}
                    </p>
                    <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6]">
                      {t("backup.rules.chargingOnlyHint")}
                    </p>
                  </div>
                </div>
                <button
                  type="button"
                  role="switch"
                  aria-checked={backupRules.chargingOnly}
                  aria-labelledby="backup-charging-label"
                  onClick={() => setBackupRules({ chargingOnly: !backupRules.chargingOnly })}
                  className={cn(
                    "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]",
                    backupRules.chargingOnly ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/[0.15]",
                  )}
                >
                  <span
                    className={cn(
                      "inline-block h-5 w-5 rounded-full bg-white shadow transition-transform",
                      backupRules.chargingOnly ? "translate-x-5" : "translate-x-0.5",
                    )}
                  />
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>

      {/* Collapsible Exclude patterns Card */}
      <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-4 shadow-xs">
        <button
          type="button"
          onClick={() => setExcludesOpen((open) => !open)}
          className="w-full flex items-center gap-3.5 text-left cursor-pointer"
          aria-expanded={excludesOpen}
        >
          <div className="h-10 w-10 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border border-[#0B57D0]/20 dark:border-[#1a73e8]/20 flex items-center justify-center text-[#0B57D0] dark:text-[#8ab4f8] shrink-0">
            <FileX2 className="h-5 w-5" />
          </div>
          <div className="flex-1 min-w-0 flex items-center gap-2 flex-wrap">
            <h4 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {t("backup.excludes.advanced")}
            </h4>
            <span className="text-xs font-medium px-2 py-0.5 rounded-full bg-slate-100 dark:bg-[#060709] border border-transparent dark:border-white/[0.06] text-[#444746] dark:text-[#C4C7C5]">
              {excludes.length}/{MAX_BACKUP_EXCLUDES}
            </span>
          </div>
          {excludesOpen ? (
            <ChevronDown className="h-4 w-4 text-[#747775] shrink-0" />
          ) : (
            <ChevronRight className="h-4 w-4 text-[#747775] shrink-0" />
          )}
        </button>

        {excludesOpen && (
          <div className="space-y-3 pl-[54px]">
            <p className="text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
              <Trans
                t={t}
                i18nKey="backup.excludes.description"
                components={{
                  code: (
                    <code className="text-[11px] bg-slate-100 dark:bg-[#060709] px-1.5 py-0.5 rounded border border-slate-200/60 dark:border-white/[0.06]" />
                  ),
                }}
              />
            </p>
            {excludes.length === 0 ? (
              <p className="text-xs text-[#747775] dark:text-[#8E918F] italic py-1">
                {t("backup.excludes.empty")}
              </p>
            ) : (
              <ul className="space-y-1.5">
                {excludes.map((p) => (
                  <li
                    key={p}
                    className="flex items-center gap-2 px-3 py-1.5 rounded-xl bg-slate-50 dark:bg-[#060709] border border-slate-200/70 dark:border-white/[0.06] text-xs"
                  >
                    <span
                      className="flex-1 truncate font-mono text-[11px] text-[#1F1F1F] dark:text-[#E3E3E3]"
                      title={p}
                    >
                      {p}
                    </span>
                    <button
                      type="button"
                      onClick={() => removeExclude(p)}
                      className="h-11 w-11 sm:h-6 sm:w-6 rounded-full hover:bg-rose-50 dark:hover:bg-rose-950/40 flex items-center justify-center text-[#747775] hover:text-rose-600 transition-colors cursor-pointer shrink-0"
                      aria-label={t("backup.remove", { item: p })}
                    >
                      <X className="h-3.5 w-3.5" />
                    </button>
                  </li>
                ))}
              </ul>
            )}
            <div className="flex items-center gap-2 pt-1">
              <Input
                value={excludeDraft}
                onChange={(e) => setExcludeDraft(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") {
                    e.preventDefault();
                    handleAddExclude();
                  }
                }}
                placeholder={t("backup.excludes.placeholder")}
                disabled={excludes.length >= MAX_BACKUP_EXCLUDES}
                inputMode="text"
                autoComplete="off"
                enterKeyHint="done"
                className="h-9 text-xs font-mono rounded-xl flex-1 bg-slate-50 dark:bg-[#060709] border-slate-300 dark:border-white/[0.08] focus:bg-white dark:focus:bg-[#0a0b0d]"
              />
              <Button
                size="sm"
                variant="outline"
                onClick={handleAddExclude}
                disabled={
                  excludes.length >= MAX_BACKUP_EXCLUDES ||
                  excludeDraft.trim().length === 0
                }
                className="rounded-full text-xs font-medium border-slate-300 dark:border-white/[0.08] hover:bg-slate-100 dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer h-9 px-3.5"
              >
                <Plus className="h-3.5 w-3.5 mr-1" />
                {t("backup.excludes.add")}
              </Button>
            </div>
          </div>
        )}
      </div>

      {/* Delete-after-backup Card (desktop only) */}
      {!isWebRuntime() && !isMobile && (
        <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-4 shadow-xs">
          <div className="flex items-start gap-3.5">
            <div
              className={cn(
                "h-10 w-10 rounded-full border flex items-center justify-center shrink-0 mt-0.5",
                autoDelete
                  ? "bg-rose-100 dark:bg-rose-950/40 border-rose-300/60 dark:border-rose-700/40 text-rose-600 dark:text-rose-400"
                  : "bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border-[#0B57D0]/20 dark:border-[#1a73e8]/20 text-[#0B57D0] dark:text-[#8ab4f8]",
              )}
            >
              <AutoDeleteIcon className="h-5 w-5" />
            </div>
            <div className="flex-1 min-w-0 space-y-2">
              <div className="flex items-center justify-between gap-3">
                <h4
                  id="backup-auto-delete-label"
                  className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]"
                >
                  {t("backup.autoDelete.title")}
                </h4>
                <button
                  type="button"
                  role="switch"
                  aria-checked={autoDelete}
                  aria-labelledby="backup-auto-delete-label"
                  onClick={() => (autoDelete ? setAutoDelete(false) : setAutoDeleteConfirmOpen(true))}
                  className={cn(
                    "relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]",
                    autoDelete ? "bg-rose-600" : "bg-slate-300 dark:bg-white/[0.15]",
                  )}
                >
                  <span
                    className={cn(
                      "inline-block h-5 w-5 rounded-full bg-white shadow transition-transform",
                      autoDelete ? "translate-x-5" : "translate-x-0.5",
                    )}
                  />
                </button>
              </div>
              <p className="text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
                {t("backup.autoDelete.description")}
              </p>
              {autoDelete && (
                <p role="status" className="text-[11px] font-medium text-rose-600 dark:text-rose-400">
                  {t("backup.autoDelete.activeWarning")}
                </p>
              )}
            </div>
          </div>
          <Dialog open={autoDeleteConfirmOpen} onOpenChange={setAutoDeleteConfirmOpen}>
            <DialogContent className="max-w-md">
              <DialogHeader>
                <DialogTitle>{t("backup.autoDelete.confirmTitle")}</DialogTitle>
                <DialogDescription>{t("backup.autoDelete.confirmBody")}</DialogDescription>
              </DialogHeader>
              {paths.length > 0 && (
                <ul className="space-y-1 text-[11px] font-mono text-[#1F1F1F] dark:text-[#E3E3E3]">
                  {paths.map((p) => (
                    <li
                      key={p}
                      className="truncate rounded-lg bg-slate-50 dark:bg-[#060709] px-2.5 py-1.5 border border-slate-200/70 dark:border-white/[0.06]"
                      title={p}
                    >
                      {p}
                    </li>
                  ))}
                </ul>
              )}
              <DialogFooter className="flex gap-2 justify-end">
                <Button
                  variant="ghost"
                  size="sm"
                  onClick={() => setAutoDeleteConfirmOpen(false)}
                  className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
                >
                  {t("backup.autoDelete.cancel")}
                </Button>
                <Button
                  size="sm"
                  onClick={() => {
                    setAutoDelete(true);
                    setAutoDeleteConfirmOpen(false);
                  }}
                  className="rounded-lg h-9 px-4 text-xs font-semibold bg-red-600 hover:bg-red-700 text-white shadow-xs cursor-pointer border-0"
                >
                  {t("backup.autoDelete.confirm")}
                </Button>
              </DialogFooter>
            </DialogContent>
          </Dialog>
        </div>
      )}

      {/* Cadence Card */}
      <div className="p-4 sm:p-6 bg-white dark:bg-[#0c0d0f] border border-slate-200/90 dark:border-white/[0.06] rounded-2xl space-y-5 shadow-xs">
        <div className="flex items-start gap-3.5">
          <div className="h-10 w-10 rounded-full bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 border border-[#0B57D0]/20 dark:border-[#1a73e8]/20 flex items-center justify-center text-[#0B57D0] dark:text-[#8ab4f8] shrink-0 mt-0.5">
            <Clock className="h-5 w-5" />
          </div>
          <div className="flex-1 min-w-0 space-y-2">
            <div className="flex items-center gap-2 flex-wrap">
              <h4 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("backup.cadence.title")}
              </h4>
              {intervalMinutes !== null && (
                <span className="bg-blue-50 dark:bg-[#004A77]/30 text-[#0B57D0] dark:text-[#8ab4f8] border border-blue-200/60 dark:border-[#1a73e8]/30 font-medium text-[11px] px-2.5 py-0.5 rounded-full">
                  {t("backup.cadence.active")}
                </span>
              )}
            </div>
            <p className="text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
              {t("backup.cadence.description")}
            </p>
            {isMobile && intervalMinutes !== null && intervalMinutes > 0 && (
              <p className="text-[11px] text-[#747775] dark:text-[#9aa0a6] leading-relaxed">
                {t("backup.mobileScheduleHint")}
              </p>
            )}
            <div className="pt-1">
              <DropdownMenu>
                <DropdownMenuTrigger asChild>
                  <Button
                    variant="outline"
                    disabled={pendingInterval !== null}
                    className="w-full sm:w-56 rounded-full h-10 text-xs font-medium justify-between border-slate-300 dark:border-white/[0.08] hover:bg-slate-100 dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer"
                  >
                    <span className="flex items-center gap-2">
                      <Clock className="h-4 w-4 text-[#747775] dark:text-[#9aa0a6]" />
                      {t(currentLabelKey)}
                    </span>
                    <ChevronDown className="h-4 w-4 text-[#747775] dark:text-[#9aa0a6]" />
                  </Button>
                </DropdownMenuTrigger>
                <DropdownMenuContent
                  align="start"
                  className="w-56 rounded-2xl bg-white dark:bg-[#0d0e11] border-slate-200 dark:border-white/[0.08] p-1.5 shadow-lg"
                >
                  {INTERVAL_PRESETS.filter(
                    (p) => p.minutes !== BACKUP_ON_CHANGE || (!isWebRuntime() && !isMobile),
                  ).map((p) => {
                    const isCurrent = p.value === currentPreset;
                    return (
                      <DropdownMenuItem
                        key={p.value}
                        onSelect={() => handleChange(p.value)}
                        className="rounded-xl text-xs font-medium cursor-pointer dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200"
                      >
                        <span className="flex-1">{t(p.labelKey)}</span>
                        {isCurrent && (
                          <Check className="h-4 w-4 text-[#0B57D0] dark:text-[#8ab4f8]" />
                        )}
                      </DropdownMenuItem>
                    );
                  })}
                </DropdownMenuContent>
              </DropdownMenu>
            </div>
          </div>
        </div>

        {/* Last run + Run now / Cancel */}
        <div className="flex items-center justify-between flex-wrap gap-3 pt-4 border-t border-slate-200/80 dark:border-white/[0.06]">
          <div className="flex flex-col gap-0.5 text-xs text-[#747775] dark:text-[#9aa0a6] min-w-0">
            <div className="flex items-center gap-2">
              <History className="h-3.5 w-3.5 shrink-0" />
              <span>
                <span className="font-medium text-[#1F1F1F] dark:text-[#E3E3E3]">
                  {t("backup.lastBackup")}
                </span>{" "}
                {lastBackupLabel}
              </span>
            </div>
            {lastAttemptLabel && runStatus && (
              <div className="pl-5 text-[11px]">
                {t("backup.lastAttempt")} {lastAttemptLabel} ·{" "}
                <span
                  className={
                    runStatus === "failed"
                      ? "text-rose-600 dark:text-rose-400"
                      : runStatus === "cancelled"
                        ? "text-slate-500"
                        : "text-[#444746] dark:text-[#C4C7C5]"
                  }
                >
                  {t(`backup.runStatus.${runStatus}`)}
                </span>
              </div>
            )}
            {runCounts && (
              <div className="pl-5 text-[11px]">
                {runCounts.uploaded > 0 && (
                  <span>{t("backup.lastResult.uploaded", { count: runCounts.uploaded })}</span>
                )}
                {runCounts.skipped > 0 && (
                  <span>{t("backup.lastResult.unchanged", { count: runCounts.skipped })}</span>
                )}
                {runCounts.failed > 0 && (
                  <span className="text-amber-600 dark:text-amber-400">
                    {t("backup.lastResult.failed", { count: runCounts.failed })}
                  </span>
                )}
                {(liveResult?.filesDeleted ?? 0) > 0 && (
                  <span className="text-rose-600 dark:text-rose-400">
                    {" · "}
                    {t("backup.lastResult.deleted", { count: liveResult!.filesDeleted })}
                  </span>
                )}
              </div>
            )}
            {!isRunning && backupError && (
              <div role="alert" className="pl-5 text-[11px] text-rose-600 dark:text-rose-400">
                {backupError}
              </div>
            )}
            {missingRoots.length > 0 && (
              <div
                role="alert"
                className="mt-1 ml-5 flex flex-wrap items-center gap-2 rounded-xl border border-amber-300/60 bg-amber-50/80 dark:border-amber-700/40 dark:bg-amber-950/30 px-2.5 py-1.5 text-[11px] text-amber-800 dark:text-amber-200"
              >
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                <span>{t("backup.missingRoots", { count: missingRoots.length })}</span>
                <button
                  type="button"
                  onClick={() =>
                    document
                      .getElementById("backup-folders")
                      ?.scrollIntoView({ behavior: "smooth", block: "center" })
                  }
                  className="font-semibold underline underline-offset-2 hover:no-underline"
                >
                  {t("backup.editFolders")}
                </button>
              </div>
            )}
            {corruptChannel && (
              <div
                role="alert"
                className="mt-1 ml-5 flex flex-wrap items-center gap-2 rounded-xl border border-rose-300/60 bg-rose-50/80 dark:border-rose-700/40 dark:bg-rose-950/30 px-2.5 py-1.5 text-[11px] text-rose-800 dark:text-rose-200"
              >
                <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                <span>{t("backup.manifestCorrupt")}</span>
                <button
                  type="button"
                  disabled={rebuilding || isRunning}
                  onClick={() => void handleRebuildManifest()}
                  className="font-semibold underline underline-offset-2 hover:no-underline cursor-pointer disabled:cursor-default disabled:opacity-50"
                >
                  {t("backup.rebuildManifest")}
                </button>
              </div>
            )}
            {watchStatus.state !== "off" &&
              watchStatus.state !== "active" &&
              watchStatus.state !== "starting" && (
                <div
                  role="alert"
                  className="mt-1 ml-5 flex flex-wrap items-center gap-2 rounded-xl border border-amber-300/60 bg-amber-50/80 dark:border-amber-700/40 dark:bg-amber-950/30 px-2.5 py-1.5 text-[11px] text-amber-800 dark:text-amber-200"
                >
                  <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
                  <span>
                    {watchStatus.state === "error"
                      ? t("backup.watch.error")
                      : t("backup.watch.degraded", { count: watchStatus.unwatched.length })}
                  </span>
                </div>
              )}
            {!isRunning && watchStatus.nextRetryAt !== null && (
              <div className="pl-5 text-[11px] text-amber-700 dark:text-amber-300">
                {t("backup.watch.nextRetry", { time: formatClock(watchStatus.nextRetryAt) })}
              </div>
            )}
            {isRunning && waitingUntil !== null && (
              <div role="status" className="pl-5 text-[11px] text-amber-700 dark:text-amber-300 font-medium">
                {t("backup.waitingTelegram", {
                  time: formatClock(waitingUntil),
                  remaining: formatRemaining(waitingUntil - now),
                })}
              </div>
            )}
            {isRunning && waitingUntil === null && (
              <div className="pl-5 text-[11px] text-[#0B57D0] dark:text-[#8ab4f8] font-medium">
                {t("backup.progressHint")}
              </div>
            )}
          </div>
          <div className="flex items-center gap-2">
            {isRunning && (
              <Button
                size="sm"
                variant="ghost"
                onClick={cancel}
                className="rounded-full text-xs font-medium h-9 px-4 text-rose-600 dark:text-rose-400 hover:bg-rose-50 dark:hover:bg-rose-950/30"
              >
                {t("backup.cancel")}
              </Button>
            )}
            <Button
              size="sm"
              variant="outline"
              className="rounded-full text-xs font-medium border-slate-300 dark:border-white/[0.08] hover:bg-slate-100 dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer h-9 px-4 disabled:opacity-50"
              onClick={handleRunNow}
              disabled={isRunning || paths.length === 0}
            >
              {isRunning ? (
                <>
                  <RefreshCw className="h-3.5 w-3.5 mr-1.5 animate-spin text-[#0B57D0] dark:text-[#8ab4f8]" />
                  {t("backup.running")}
                </>
              ) : (
                <>
                  <RefreshCw className="h-3.5 w-3.5 mr-1.5 text-[#0B57D0] dark:text-[#8ab4f8]" />
                  {t("backup.runNow")}
                </>
              )}
            </Button>
          </div>
        </div>
      </div>

      {/* Footer explainer callout */}
      <div className="flex items-start sm:items-center gap-3.5 justify-between flex-wrap p-4 rounded-2xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
        <div className="flex items-start gap-2.5 flex-1 min-w-[220px]">
          <Lightbulb className="h-4 w-4 text-amber-500 dark:text-amber-400 shrink-0 mt-0.5" />
          <span>
            <Trans t={t} i18nKey="backup.howItWorks" components={{ strong: <strong /> }} />
          </span>
        </div>
        <Button
          size="sm"
          variant="outline"
          onClick={() => navigate("/drive/backups")}
          className="rounded-full text-xs font-medium border-slate-300 dark:border-white/[0.08] hover:bg-slate-100 dark:hover:bg-white/[0.06] text-slate-700 dark:text-slate-200 cursor-pointer h-9 px-4 shrink-0"
        >
          <Shield className="h-3.5 w-3.5 mr-1.5 text-[#0B57D0] dark:text-[#8ab4f8]" />
          {t("backup.viewBackups")}
          <ArrowRight className="h-3.5 w-3.5 ml-1.5" />
        </Button>
      </div>
    </div>
  );
}
