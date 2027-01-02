import { useState, useEffect, useMemo, useCallback } from "react";
import { logger } from "@/lib/logger";
import { useTranslation } from "react-i18next";
import { useFileStore } from "@/stores/fileStore";
import { useTransferStore } from "@/stores/transferStore";
import {
  ArrowsClockwise as RefreshCw,
  CaretDown as ChevronDown,
  CaretUp as ChevronUp,
  CheckCircle as CheckCircle2,
  CircleNotch as Loader2,
  ClockCounterClockwise as History,
  DownloadSimple as Download,
  Pause,
  Play,
  UploadSimple as Upload,
  Warning as AlertTriangle,
  X,
  XCircle,
} from "@phosphor-icons/react";
import { cn } from "@/lib/utils";
import { Progress } from "@/components/ui/progress";
import {
  cancelUploadItem,
  enqueueNativePathsForUpload,
  pauseAllUploads,
  pauseUploadItem,
  resumeAllUploads,
  resumeUploadItem,
  retryAllFailedUploads,
  retryUploadItem,
} from "@/lib/upload/uploadManager";
import {
  clearFinishedJournalEntries,
  getTransferJournal,
  removeJournalEntry,
  type TransferJournalEntry,
} from "@/lib/upload/transferJournal";
import {
  cancelDownload,
  downloadFileFromTelegram,
  pauseDownload,
  resumeDownload,
} from "@/lib/telegram/downloader";
import { getPlatform } from "@/lib/platform";
import {
  isAndroidIgnoringBatteryOptimizations,
  requestAndroidIgnoreBatteryOptimizations,
  subscribeAndroidBatteryOptimization,
} from "@/lib/runtime/androidBackground";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${Math.max(0, bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(0)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatEta(seconds: number): string {
  if (seconds < 60) return `${seconds}s`;
  const m = Math.floor(seconds / 60);
  const s = seconds % 60;
  return s > 0 ? `${m}m ${s}s` : `${m}m`;
}

function CircularProgress({ value }: { value: number }) {
  const radius = 7;
  const circumference = 2 * Math.PI * radius;
  const strokeDashoffset = circumference - (value / 100) * circumference;

  return (
    <svg className="h-4.5 w-4.5 transform -rotate-90 shrink-0">
      <circle
        cx="9"
        cy="9"
        r={radius}
        className="stroke-slate-200 dark:stroke-slate-800"
        strokeWidth="2"
        fill="transparent"
      />
      <circle
        cx="9"
        cy="9"
        r={radius}
        className="stroke-brand-500 transition-all duration-300"
        strokeWidth="2"
        fill="transparent"
        strokeDasharray={circumference}
        strokeDashoffset={strokeDashoffset}
        strokeLinecap="round"
      />
    </svg>
  );
}

export function UploadProgressPanel() {
  const uploadQueue = useFileStore((state) => state.uploadQueue);
  const removeFromQueue = useFileStore((state) => state.removeFromQueue);
  const downloads = useTransferStore((state) => state.downloads);
  const removeDownload = useTransferStore((state) => state.removeDownload);
  const clearFinishedDownloads = useTransferStore(
    (state) => state.clearFinishedDownloads
  );
  const isAndroid = getPlatform() === "android";
  const [isMinimized, setIsMinimized] = useState(() => isAndroid);
  const [isVisible, setIsVisible] = useState(false);
  const [journal, setJournal] = useState<TransferJournalEntry[]>(() =>
    getTransferJournal(),
  );
  const [showHistory, setShowHistory] = useState(false);
  const [androidBatteryUnrestricted, setAndroidBatteryUnrestricted] = useState(() =>
    isAndroidIgnoringBatteryOptimizations()
  );
  const { t } = useTranslation("drive");

  const refreshJournal = useCallback(() => {
    setJournal(getTransferJournal());
  }, []);

  useEffect(() => {
    if (!isAndroid) return;
    setAndroidBatteryUnrestricted(isAndroidIgnoringBatteryOptimizations());
    return subscribeAndroidBatteryOptimization((ignoring) => {
      setAndroidBatteryUnrestricted(ignoring);
    });
  }, [isAndroid]);

  const uploadQueueSignature = useMemo(
    () => uploadQueue.map((item) => `${item.id}:${item.status}`).join("|"),
    [uploadQueue]
  );
  const downloadsSignature = useMemo(
    () => downloads.map((item) => `${item.id}:${item.status}`).join("|"),
    [downloads]
  );

  useEffect(() => {
    refreshJournal();
    if (uploadQueue.length > 0 || downloads.length > 0) {
      setIsVisible(true);
    }
    // Intentionally depend on ID+status signatures instead of full arrays so
    // 120ms progress ticks never re-parse localStorage checkpoints.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [uploadQueueSignature, downloadsSignature, refreshJournal]);

  const stats = useMemo(() => {
    let uploadingCount = 0;
    let uploadPendingCount = 0;
    let uploadPausedCount = 0;
    let uploadDone = 0;
    let uploadError = 0;
    let uploadCancelled = 0;
    let progressSum = 0;

    const uploadingRows: typeof uploadQueue = [];
    const pausedRows: typeof uploadQueue = [];
    const errorRows: typeof uploadQueue = [];
    const pendingRows: typeof uploadQueue = [];
    const doneRows: typeof uploadQueue = [];

    for (let i = 0; i < uploadQueue.length; i++) {
      const item = uploadQueue[i];
      if (item.status === "done") {
        uploadDone++;
        progressSum += 100;
        doneRows.push(item);
      } else {
        progressSum += item.progress;
        if (item.status === "uploading") {
          uploadingCount++;
          uploadingRows.push(item);
        } else if (item.status === "pending") {
          uploadPendingCount++;
          pendingRows.push(item);
        } else if (item.status === "paused") {
          uploadPausedCount++;
          pausedRows.push(item);
        } else if (item.status === "error") {
          uploadError++;
          errorRows.push(item);
        } else if (item.status === "cancelled") {
          uploadCancelled++;
        }
      }
    }

    let downloadActiveCount = 0;
    let downloadPausedCount = 0;
    let downloadDone = 0;
    let downloadError = 0;
    let downloadCancelled = 0;

    for (let i = 0; i < downloads.length; i++) {
      const item = downloads[i];
      if (item.status === "done") {
        downloadDone++;
        progressSum += 100;
      } else {
        progressSum += item.progress;
        if (item.status === "downloading" || item.status === "saving") {
          downloadActiveCount++;
        } else if (item.status === "paused") {
          downloadPausedCount++;
        } else if (item.status === "error") {
          downloadError++;
        } else if (item.status === "cancelled") {
          downloadCancelled++;
        }
      }
    }

    const totalCount = uploadQueue.length + downloads.length;
    const activeCount = uploadingCount + downloadActiveCount;
    const pausedCount = uploadPausedCount + downloadPausedCount;
    const doneCount = uploadDone + downloadDone;
    const errorCount = uploadError + downloadError;
    const hasActiveDownloads = downloadActiveCount + downloadPausedCount > 0;
    const isAllFinished =
      pausedCount === 0 &&
      uploadPendingCount === 0 &&
      activeCount === 0 &&
      doneCount + errorCount + uploadCancelled + downloadCancelled === totalCount;
    const overallProgressPercent = totalCount > 0 ? Math.round(progressSum / totalCount) : 0;

    const MAX_VISIBLE_UPLOAD_ROWS = 60;
    const prioritized = [
      ...uploadingRows,
      ...pausedRows,
      ...errorRows,
      ...pendingRows,
      ...doneRows,
    ];
    const visibleUploads = prioritized.slice(0, MAX_VISIBLE_UPLOAD_ROWS);
    const hiddenUploadCount = Math.max(0, prioritized.length - visibleUploads.length);

    return {
      uploadingCount,
      uploadPendingCount,
      uploadPausedCount,
      uploadDone,
      uploadError,
      activeCount,
      pausedCount,
      doneCount,
      errorCount,
      totalCount,
      hasActiveDownloads,
      isAllFinished,
      overallProgressPercent,
      visibleUploads,
      hiddenUploadCount,
    };
  }, [uploadQueue, downloads]);

  const { interruptedEntries, historyEntries } = useMemo(() => {
    const activeIds = new Set<string>();
    for (let i = 0; i < uploadQueue.length; i++) activeIds.add(uploadQueue[i].id);
    for (let i = 0; i < downloads.length; i++) activeIds.add(downloads[i].id);
    const interrupted: typeof journal = [];
    const history: typeof journal = [];
    for (let i = 0; i < journal.length; i++) {
      const entry = journal[i];
      if (!activeIds.has(entry.id)) {
        history.push(entry);
        if (entry.status === "interrupted") interrupted.push(entry);
      }
    }
    return { interruptedEntries: interrupted, historyEntries: history };
  }, [journal, uploadQueue, downloads]);

  useEffect(() => {
    if (interruptedEntries.length > 0) {
      setIsVisible(true);
    }
  }, [interruptedEntries.length]);

  if (
    !isVisible ||
    (uploadQueue.length === 0 &&
      downloads.length === 0 &&
      interruptedEntries.length === 0 &&
      (!showHistory || historyEntries.length === 0))
  ) {
    return null;
  }

  const {
    uploadingCount,
    uploadPendingCount,
    uploadPausedCount,
    uploadDone,
    uploadError,
    activeCount,
    pausedCount,
    doneCount,
    errorCount,
    totalCount,
    hasActiveDownloads,
    isAllFinished,
    overallProgressPercent,
    visibleUploads,
    hiddenUploadCount,
  } = stats;

  const handleClose = () => {
    const hasActive =
      activeCount > 0 ||
      uploadPendingCount > 0 ||
      hasActiveDownloads ||
      uploadPausedCount > 0;
    // Clear only finished items so active/paused uploads never lose their UI,
    // abort controllers, or Android/iOS lazy file handles.
    useFileStore.getState().clearFinishedUploads();
    clearFinishedDownloads();
    setShowHistory(false);
    if (!hasActive) setIsVisible(false);
  };

  return (
    <div
      role="region"
      aria-label={t("transfers.panelLabel", "File transfers")}
      aria-live="polite"
      className={cn(
        "fixed z-50 flex flex-col bg-card border border-border shadow-2xl rounded-2xl overflow-hidden transition-[transform,opacity,height,box-shadow] duration-300 transform select-none",
        isMinimized
          ? "bottom-[calc(var(--mobile-dock-clearance)+12px)] md:bottom-[max(1.5rem,var(--safe-area-bottom,0px))] h-12 left-3 right-3 md:left-auto md:right-6 md:w-88"
          : "bottom-[calc(var(--mobile-dock-clearance)+12px)] md:bottom-[max(1.5rem,var(--safe-area-bottom,0px))] h-[min(22rem,calc(100dvh-10rem))] md:h-[min(24rem,calc(100dvh-6rem))] left-3 right-3 md:left-auto md:right-6 md:w-88"
      )}
    >
      <div
        className="flex items-center justify-between px-3.5 sm:px-4 py-2.5 sm:py-3 bg-muted text-foreground select-none cursor-pointer border-b border-border/80"
        onClick={() => setIsMinimized(!isMinimized)}
      >
        <div className="flex items-center gap-2.5 min-w-0">
          {isAllFinished ? (
            errorCount > 0 ? (
              <XCircle weight="duotone" className="h-4.5 w-4.5 text-red-500 shrink-0" />
            ) : (
              <CheckCircle2 weight="duotone" className="h-4.5 w-4.5 text-emerald-600 dark:text-emerald-400 shrink-0" />
            )
          ) : activeCount === 0 && pausedCount > 0 ? (
            <Pause weight="fill" className="h-4.5 w-4.5 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
          ) : isMinimized ? (
            <CircularProgress value={overallProgressPercent} />
          ) : (
            <Loader2 weight="bold" className="h-4.5 w-4.5 text-[#0b57d0] dark:text-[#a8c7fa] animate-spin shrink-0" />
          )}
          <span className="text-xs font-medium truncate pr-2 tabular-nums">
            {activeCount > 0 || uploadPendingCount > 0
              ? totalCount > 1
                ? uploadQueue.length > 0 && downloads.length === 0
                  ? t("transfers.batchActive", {
                      done: doneCount,
                      total: totalCount,
                      percent: overallProgressPercent,
                      defaultValue: `Uploading {{done}}/{{total}} ({{percent}}%)`,
                    })
                  : downloads.length > 0 && uploadQueue.length === 0
                    ? t("transfers.batchDownloading", {
                        done: doneCount,
                        total: totalCount,
                        percent: overallProgressPercent,
                        defaultValue: `Downloading {{done}}/{{total}} ({{percent}}%)`,
                      })
                    : t("transfers.batchTransferring", {
                        done: doneCount,
                        total: totalCount,
                        percent: overallProgressPercent,
                        defaultValue: `Transferring {{done}}/{{total}} ({{percent}}%)`,
                      })
                : t("transfers.active", { count: Math.max(1, activeCount) })
              : pausedCount > 0
                ? t("transfers.pausedSummary", {
                    count: pausedCount,
                    defaultValue: `${pausedCount} transfer${pausedCount === 1 ? "" : "s"} paused`,
                  })
                : errorCount > 0
                  ? t("transfers.failed", { count: errorCount })
                  : interruptedEntries.length > 0 && totalCount === 0
                    ? t("transfers.interruptedSummary", {
                        count: interruptedEntries.length,
                        defaultValue: `${interruptedEntries.length} interrupted transfer${interruptedEntries.length === 1 ? "" : "s"}`,
                      })
                    : totalCount === 0
                      ? t("transfers.historyTitle", "Transfer history")
                      : t("transfers.complete", { count: doneCount })}
          </span>
        </div>

        <div
          className="flex items-center gap-1"
          onClick={(e) => e.stopPropagation()}
        >
          {historyEntries.length > 0 && (
            <button
              type="button"
              onClick={() => {
                setShowHistory((prev) => !prev);
                setIsMinimized(false);
              }}
              className={cn(
                "h-8 w-8 sm:h-7 sm:w-7 flex items-center justify-center rounded-full transition-colors cursor-pointer border-0 bg-transparent",
                showHistory
                  ? "text-[#0b57d0] dark:text-[#a8c7fa] bg-[#c2e7ff]/40 dark:bg-[#004a77]/40"
                  : "text-[#444746] hover:text-[#1f1f1f] dark:text-[#c4c7c5] dark:hover:text-white hover:bg-slate-200/60 dark:hover:bg-white/[0.08]",
              )}
              title={t("transfers.historyTitle", "Transfer history")}
              aria-label={t("transfers.historyTitle", "Transfer history")}
            >
              <History weight="duotone" className="h-3.5 w-3.5" />
            </button>
          )}
          <button
            type="button"
            onClick={() => setIsMinimized(!isMinimized)}
            className="h-8 w-8 sm:h-7 sm:w-7 flex items-center justify-center text-[#444746] hover:text-[#1f1f1f] dark:text-[#c4c7c5] dark:hover:text-white hover:bg-slate-200/60 dark:hover:bg-white/[0.08] rounded-full transition-colors cursor-pointer border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
            title={isMinimized ? t("upload.expand") : t("upload.collapse")}
            aria-label={isMinimized ? t("upload.expand") : t("upload.collapse")}
            aria-expanded={!isMinimized}
          >
            {isMinimized ? (
              <ChevronUp weight="bold" className="h-4 w-4" />
            ) : (
              <ChevronDown weight="bold" className="h-4 w-4" />
            )}
          </button>
          <button
            type="button"
            onClick={handleClose}
            className="h-8 w-8 sm:h-7 sm:w-7 flex items-center justify-center text-[#444746] hover:text-[#1f1f1f] dark:text-[#c4c7c5] dark:hover:text-white hover:bg-slate-200/60 dark:hover:bg-white/[0.08] rounded-full transition-colors cursor-pointer border-0 bg-transparent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
            title={t("upload.close")}
            aria-label={t("upload.close")}
          >
            <X weight="bold" className="h-4 w-4" />
          </button>
        </div>
      </div>

      {!isMinimized && (
        <div className="flex flex-col flex-1 min-h-0 overflow-y-auto divide-y divide-border/50 bg-card">
          {isAndroid && !androidBatteryUnrestricted && activeCount > 0 && (
            <div className="flex items-center justify-between gap-2 px-3.5 py-2 bg-amber-50/90 dark:bg-amber-950/30 text-[11px] text-amber-900 dark:text-amber-200">
              <span className="truncate">
                {t("transfers.androidBatteryHint", "Enable unrestricted battery so transfers keep running when minimized")}
              </span>
              <button
                type="button"
                onClick={() => {
                  const res = requestAndroidIgnoreBatteryOptimizations();
                  if (res === "granted") setAndroidBatteryUnrestricted(true);
                }}
                className="shrink-0 font-semibold underline cursor-pointer bg-transparent border-0 text-amber-800 dark:text-amber-100"
              >
                {t("transfers.androidAllow", "Allow")}
              </button>
            </div>
          )}
          {downloads.length > 0 && (
            <div className="px-3.5 pt-2.5 pb-1 text-[11px] font-semibold uppercase tracking-wide text-[#747775] dark:text-[#8e918f]">
              {t("transfers.downloads")}
            </div>
          )}
          {downloads.map((item) => {
            const isActive =
              item.status === "downloading" ||
              item.status === "paused" ||
              item.status === "saving";
            return (
              <div
                key={item.id}
                className="relative flex flex-col gap-1.5 p-3.5 hover:bg-muted/60 transition-colors"
              >
                <div className="flex items-center justify-between gap-3">
                  <div className="flex items-center gap-2.5 min-w-0">
                    <Download weight="duotone" className="h-3.5 w-3.5 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
                    <span className="text-xs font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate pr-2">
                      {item.name}
                    </span>
                  </div>

                  <div
                    className="flex items-center gap-2 shrink-0"
                    onClick={(e) => e.stopPropagation()}
                  >
                    {item.status === "done" && (
                      <CheckCircle2 weight="duotone" className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
                    )}
                    {item.status === "error" && (
                      <span title={item.error}>
                        <XCircle weight="duotone" className="h-4 w-4 text-red-500" />
                      </span>
                    )}
                    {(item.status === "downloading" ||
                      item.status === "paused") && (
                      <span className="text-[11px] font-semibold text-[#0b57d0] dark:text-[#a8c7fa] tabular-nums">
                        {item.progress}%
                      </span>
                    )}

                    {item.status === "error" && item.messageId > 0 && (
                      <button
                        onClick={() => {
                          removeDownload(item.id);
                          void downloadFileFromTelegram(
                            item.channelId,
                            item.messageId,
                            item.name,
                            undefined,
                            item.segments || item.enc || item.plainSize !== undefined
                              ? {
                                  segments: item.segments,
                                  enc: item.enc,
                                  plainSize: item.plainSize,
                                }
                              : undefined
                          ).catch((err) => logger.error(err));
                        }}
                        className="text-[#0b57d0] dark:text-[#a8c7fa] hover:text-[#0842a0] dark:hover:text-[#d3e3fd] p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                        title={t("transfers.retry")}
                        aria-label={t("transfers.retry")}
                      >
                        <RefreshCw weight="bold" className="h-3.5 w-3.5" />
                      </button>
                    )}

                    {(item.status === "downloading" ||
                      item.status === "paused") &&
                      item.supportsPause !== false && (
                      <button
                        onClick={() =>
                          item.status === "paused"
                            ? resumeDownload(item.id)
                            : pauseDownload(item.id)
                        }
                        className="text-[#0b57d0] dark:text-[#a8c7fa] hover:text-[#0842a0] dark:hover:text-[#d3e3fd] p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                        title={
                          item.status === "paused"
                            ? t("transfers.resume")
                            : t("transfers.pause")
                        }
                        aria-label={
                          item.status === "paused"
                            ? t("transfers.resume")
                            : t("transfers.pause")
                        }
                      >
                        {item.status === "paused" ? (
                          <Play weight="fill" className="h-3.5 w-3.5" />
                        ) : (
                          <Pause weight="fill" className="h-3.5 w-3.5" />
                        )}
                      </button>
                    )}

                    {isActive && (
                      <button
                        onClick={() => cancelDownload(item.id)}
                        className="text-[#747775] hover:text-[#1f1f1f] dark:hover:text-white p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                        title={t("transfers.cancel")}
                        aria-label={t("transfers.cancel")}
                      >
                        <X weight="bold" className="h-3.5 w-3.5" />
                      </button>
                    )}

                    {!isActive && (
                      <button
                        onClick={() => removeDownload(item.id)}
                        className="text-[#747775] hover:text-[#1f1f1f] dark:hover:text-white p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                        title={t("transfers.remove")}
                        aria-label={t("transfers.remove")}
                      >
                        <X weight="bold" className="h-3.5 w-3.5" />
                      </button>
                    )}
                  </div>
                </div>

                <div className="flex items-center justify-between text-[11px] text-[#444746] dark:text-[#8e918f] tabular-nums">
                  <span>
                    {item.receivedBytes > 0 && item.size > 0 ? (
                      <>
                        {formatBytes(item.receivedBytes)}
                        <span className="text-[#c4c7c5] dark:text-[#5f6368] mx-1">/</span>
                        {formatBytes(item.size)}
                      </>
                    ) : item.size > 0 ? (
                      formatBytes(item.size)
                    ) : (
                      t(
                        item.status === "paused"
                          ? "transfers.paused"
                          : item.status === "done"
                            ? "transfers.done"
                            : item.status === "error"
                              ? "transfers.failedStatus"
                              : item.status === "cancelled"
                                ? "transfers.cancelled"
                                : "transfers.downloading"
                      )
                    )}
                  </span>
                  {item.status === "downloading" && (
                    <span className="flex items-center gap-1.5 text-[#0b57d0] dark:text-[#a8c7fa] text-[11px] font-medium">
                      {item.speed !== undefined && (
                        <span>{formatBytes(item.speed)}/s</span>
                      )}
                      {item.speed !== undefined && item.eta !== undefined && (
                        <span className="text-[#747775] dark:text-[#5f6368]">·</span>
                      )}
                      {item.eta !== undefined && (
                        <span className="text-[#444746] dark:text-[#8e918f]">
                          {formatEta(item.eta)} left
                        </span>
                      )}
                    </span>
                  )}
                </div>

                {(item.status === "downloading" ||
                  item.status === "paused" ||
                  item.status === "saving") && (
                  <Progress
                    value={item.progress}
                    className="h-1 bg-slate-100 dark:bg-[#161719] text-[#0b57d0] [&>div]:bg-[#0b57d0] dark:[&>div]:bg-[#a8c7fa] rounded-full"
                  />
                )}
                {item.status === "error" && item.error && (
                  <p
                    role="alert"
                    title={item.error}
                    className="text-[11px] text-rose-700 dark:text-rose-400 truncate select-text"
                  >
                    {item.error}
                  </p>
                )}
              </div>
            );
          })}

          {uploadQueue.length > 0 && (() => {
            const canPauseAll = uploadingCount + uploadPendingCount > 0;
            const canResumeAll = uploadPausedCount > 0;
            return (
              <>
                <div className="px-3.5 pt-2.5 pb-1.5 flex items-center justify-between gap-2 flex-wrap">
                  <span className="text-[11px] font-semibold uppercase tracking-wide text-[#747775] dark:text-[#8e918f]">
                    {uploadQueue.length > 1
                      ? t("transfers.uploadsBatchHeader", {
                          done: uploadDone,
                          total: uploadQueue.length,
                          defaultValue: `Uploads (${uploadDone}/${uploadQueue.length})`,
                        })
                      : t("transfers.uploads")}
                  </span>
                  <div className="flex items-center gap-2.5">
                    {canPauseAll && (
                      <button
                        type="button"
                        onClick={() => pauseAllUploads()}
                        className="inline-flex items-center gap-1 text-[11px] font-semibold text-[#0b57d0] dark:text-[#a8c7fa] hover:underline cursor-pointer bg-transparent border-0 p-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 rounded"
                      >
                        <Pause weight="fill" className="h-3 w-3" />
                        <span>{t("upload.pauseAll", "Pause all")}</span>
                      </button>
                    )}
                    {canResumeAll && (
                      <button
                        type="button"
                        onClick={() => resumeAllUploads()}
                        className="inline-flex items-center gap-1 text-[11px] font-semibold text-[#0b57d0] dark:text-[#a8c7fa] hover:underline cursor-pointer bg-transparent border-0 p-0 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 rounded"
                      >
                        <Play weight="fill" className="h-3 w-3" />
                        <span>{t("upload.resumeAll", "Resume all")}</span>
                      </button>
                    )}
                    {uploadError > 0 && (
                      <button
                        type="button"
                        onClick={() => retryAllFailedUploads()}
                        className="inline-flex items-center gap-1 text-[11px] font-semibold text-[#0b57d0] dark:text-[#a8c7fa] hover:underline cursor-pointer bg-transparent border-0 p-0"
                      >
                        <RefreshCw weight="bold" className="h-3 w-3" />
                        <span>
                          {t("upload.retryAllFailed", {
                            count: uploadError,
                            defaultValue: `Retry failed (${uploadError})`,
                          })}
                        </span>
                      </button>
                    )}
                  </div>
                </div>
                {uploadQueue.length > 1 && uploadingCount > 0 && (
                  <div className="px-3.5 pb-2 border-b border-slate-100 dark:border-white/[0.03]">
                    <Progress
                      value={overallProgressPercent}
                      className="h-1 bg-slate-100 dark:bg-[#161719] text-[#0b57d0] [&>div]:bg-[#0b57d0] dark:[&>div]:bg-[#a8c7fa] rounded-full"
                    />
                  </div>
                )}
                {visibleUploads.map((item) => {
                  const isActiveOrQueued =
                    item.status === "uploading" ||
                    item.status === "pending" ||
                    item.status === "paused";
                  return (
                    <div
                      key={item.id}
                      className="relative flex flex-col gap-1.5 p-3.5 hover:bg-muted/60 transition-colors"
                    >
                      <div className="flex items-center justify-between gap-3">
                        <div className="flex items-center gap-2.5 min-w-0">
                          <Upload weight="duotone" className="h-3.5 w-3.5 text-[#0b57d0] dark:text-[#a8c7fa] shrink-0" />
                          <div className="min-w-0">
                            <span className="block text-xs font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate pr-2">
                              {item.name}
                            </span>
                            {item.folderPath && item.folderPath !== "/" && (
                              <span className="block text-[11px] text-[#747775] dark:text-[#8e918f] truncate pr-2">
                                {item.folderPath}
                              </span>
                            )}
                          </div>
                        </div>

                        <div
                          className="flex items-center gap-1 shrink-0"
                          onClick={(e) => e.stopPropagation()}
                        >
                          {item.status === "done" && (
                            <CheckCircle2 weight="duotone" className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
                          )}
                          {item.status === "error" && (
                            <span title={item.error}>
                              <XCircle weight="duotone" className="h-4 w-4 text-red-500" />
                            </span>
                          )}
                          {(item.status === "uploading" || item.status === "paused") && (
                            <span className="text-[11px] font-semibold text-[#0b57d0] dark:text-[#a8c7fa] mr-1 tabular-nums">
                              {item.progress}%
                            </span>
                          )}
                          {item.status === "pending" && (
                            <span className="text-[11px] text-[#444746] dark:text-[#c4c7c5] font-medium bg-[#f0f4f9] dark:bg-[#161719] border dark:border-white/[0.04] px-2 py-0.5 rounded-full mr-1">
                              {t("upload.queued")}
                            </span>
                          )}

                          {item.status === "error" && (
                            <button
                              type="button"
                              onClick={() => retryUploadItem(item.id)}
                              className="text-[#0b57d0] dark:text-[#a8c7fa] hover:text-[#0842a0] dark:hover:text-[#d3e3fd] p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                              title={t("upload.retry")}
                              aria-label={t("upload.retry")}
                            >
                              <RefreshCw weight="bold" className="h-3.5 w-3.5" />
                            </button>
                          )}

                          {isActiveOrQueued && (
                            <button
                              type="button"
                              onClick={() =>
                                item.status === "paused"
                                  ? resumeUploadItem(item.id)
                                  : pauseUploadItem(item.id)
                              }
                              className="text-[#0b57d0] dark:text-[#a8c7fa] hover:text-[#0842a0] dark:hover:text-[#d3e3fd] p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                              title={
                                item.status === "paused"
                                  ? t("upload.resume", "Resume upload")
                                  : t("upload.pause", "Pause upload")
                              }
                              aria-label={
                                item.status === "paused"
                                  ? t("upload.resume", "Resume upload")
                                  : t("upload.pause", "Pause upload")
                              }
                            >
                              {item.status === "paused" ? (
                                <Play weight="fill" className="h-3.5 w-3.5" />
                              ) : (
                                <Pause weight="fill" className="h-3.5 w-3.5" />
                              )}
                            </button>
                          )}

                          {isActiveOrQueued ? (
                            <button
                              type="button"
                              onClick={() => cancelUploadItem(item.id)}
                              className="text-[#747775] hover:text-[#1f1f1f] dark:hover:text-white p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                              title={t("upload.cancel", "Cancel upload")}
                              aria-label={t("upload.cancel", "Cancel upload")}
                            >
                              <X weight="bold" className="h-3.5 w-3.5" />
                            </button>
                          ) : (
                            <button
                              type="button"
                              onClick={() => removeFromQueue(item.id)}
                              className="text-[#747775] hover:text-[#1f1f1f] dark:hover:text-white p-1 rounded-full cursor-pointer min-h-[32px] min-w-[32px] sm:min-h-[28px] sm:min-w-[28px] flex items-center justify-center focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
                              title={t("upload.remove") || "Remove"}
                              aria-label={t("upload.remove") || "Remove"}
                            >
                              <X weight="bold" className="h-3.5 w-3.5" />
                            </button>
                          )}
                        </div>
                      </div>

                      <div className="flex items-center justify-between text-[11px] text-[#444746] dark:text-[#8e918f] tabular-nums">
                        {(item.status === "uploading" || item.status === "paused") &&
                        item.uploadedBytes !== undefined &&
                        item.uploadedBytes > 0 &&
                        item.size > 0 ? (
                          <span>
                            {formatBytes(item.uploadedBytes)}
                            <span className="text-[#c4c7c5] dark:text-[#5f6368] mx-1">/</span>
                            {formatBytes(item.size)}
                          </span>
                        ) : item.size < 0 ? (
                          <span>{t("upload.preparing", "Preparing…")}</span>
                        ) : (
                          <span>{formatBytes(item.size)}</span>
                        )}
                        {item.status === "paused" && (
                          <span className="text-[11px] font-medium text-[#747775] dark:text-[#8e918f]">
                            {t("upload.paused", "Paused")}
                          </span>
                        )}
                        {item.status === "uploading" && (
                          <span className="flex items-center gap-1.5 text-[#0b57d0] dark:text-[#a8c7fa] text-[11px] font-medium">
                            {item.speed !== undefined && (
                              <span>{formatBytes(item.speed)}/s</span>
                            )}
                            {item.speed !== undefined && item.eta !== undefined && (
                              <span className="text-[#747775] dark:text-[#5f6368]">·</span>
                            )}
                            {item.eta !== undefined && (
                              <span className="text-[#444746] dark:text-[#8e918f]">
                                {formatEta(item.eta)} left
                              </span>
                            )}
                          </span>
                        )}
                      </div>

                      {(item.status === "uploading" || item.status === "paused") && (
                        <Progress
                          value={item.progress}
                          className="h-1 bg-slate-100 dark:bg-[#161719] text-[#0b57d0] [&>div]:bg-[#0b57d0] dark:[&>div]:bg-[#a8c7fa] rounded-full"
                        />
                      )}
                      {item.status === "error" && item.error && (
                        <p
                          role="alert"
                          title={item.error}
                          className="text-[11px] text-rose-700 dark:text-rose-400 truncate select-text"
                        >
                          {item.error}
                        </p>
                      )}
                    </div>
                  );
                })}
                {hiddenUploadCount > 0 && (
                  <div className="px-3.5 py-2 text-[11px] text-center text-[#747775] dark:text-[#8e918f] bg-[#f8fafd]/60 dark:bg-[#161719]/40">
                    {t("transfers.moreItems", {
                      count: hiddenUploadCount,
                      defaultValue: `+${hiddenUploadCount} more items in queue`,
                    })}
                  </div>
                )}
              </>
            );
          })()}

          {(interruptedEntries.length > 0 || (showHistory && historyEntries.length > 0)) && (
            <>
              <div className="flex items-center justify-between px-3.5 pt-2.5 pb-1">
                <span className="text-[11px] font-semibold uppercase tracking-wide text-[#747775] dark:text-[#8e918f] flex items-center gap-1.5">
                  <AlertTriangle weight="duotone" className="h-3 w-3 text-amber-500" />
                  {interruptedEntries.length > 0 && !showHistory
                    ? t("transfers.interruptedTitle", "Interrupted")
                    : t("transfers.historyTitle", "Transfer history")}
                </span>
                <button
                  type="button"
                  onClick={() => {
                    clearFinishedJournalEntries();
                    refreshJournal();
                    if (uploadQueue.length === 0 && downloads.length === 0) {
                      setIsVisible(false);
                    }
                  }}
                  className="text-[11px] font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:underline bg-transparent border-0 cursor-pointer"
                >
                  {t("transfers.clearHistory", "Clear")}
                </button>
              </div>
              {(showHistory ? historyEntries : interruptedEntries).slice(0, 20).map((entry) => (
                <div
                  key={entry.id}
                  className="flex flex-col gap-1 px-3.5 py-2.5 hover:bg-muted/60 transition-colors"
                >
                  <div className="flex items-center justify-between gap-2">
                    <div className="flex items-center gap-2 min-w-0">
                      {entry.status === "done" ? (
                        <CheckCircle2 weight="duotone" className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400 shrink-0" />
                      ) : entry.status === "interrupted" ? (
                        <AlertTriangle weight="duotone" className="h-3.5 w-3.5 text-amber-500 shrink-0" />
                      ) : (
                        <XCircle weight="duotone" className="h-3.5 w-3.5 text-red-500 shrink-0" />
                      )}
                      <span className="text-xs font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                        {entry.name}
                      </span>
                    </div>
                    <div className="flex items-center gap-1 shrink-0">
                      {(entry.status === "interrupted" || entry.status === "error") &&
                        entry.kind === "upload" &&
                        entry.sourcePath && (
                          <button
                            type="button"
                            onClick={() => {
                              removeJournalEntry(entry.id);
                              refreshJournal();
                              void enqueueNativePathsForUpload(
                                [entry.sourcePath!],
                                entry.folderPath || "/",
                              );
                            }}
                            className="h-7 px-2 rounded-full text-[11px] font-medium text-[#0b57d0] dark:text-[#a8c7fa] hover:bg-[#c2e7ff]/30 dark:hover:bg-[#004a77]/30 bg-transparent border-0 cursor-pointer inline-flex items-center gap-1"
                            title={t("upload.resume", "Resume upload")}
                          >
                            <RefreshCw weight="bold" className="h-3 w-3" />
                            <span>{t("upload.resumeShort", "Resume")}</span>
                          </button>
                        )}
                      <button
                        type="button"
                        onClick={() => {
                          removeJournalEntry(entry.id);
                          refreshJournal();
                        }}
                        className="h-7 w-7 rounded-full flex items-center justify-center text-[#747775] hover:text-[#1f1f1f] dark:hover:text-white bg-transparent border-0 cursor-pointer"
                        title={t("upload.remove", "Remove")}
                        aria-label={t("upload.remove", "Remove")}
                      >
                        <X weight="bold" className="h-3.5 w-3.5" />
                      </button>
                    </div>
                  </div>
                  <div className="flex items-center justify-between gap-2 text-[11px] text-[#747775] dark:text-[#8e918f] tabular-nums">
                    <span className="truncate">
                      {entry.kind === "backup"
                        ? `${entry.completedFiles ?? 0}/${entry.totalFiles ?? 0} files`
                        : `${formatBytes(entry.size)} · ${entry.progress}%`}
                      {entry.hasCheckpoint ? " · checkpoint saved" : ""}
                    </span>
                    <span className="shrink-0 capitalize">{entry.status}</span>
                  </div>
                </div>
              ))}
            </>
          )}
        </div>
      )}
    </div>
  );
}
