/**
 * BackupProgressOverlay — bottom-right toast-style panel that surfaces
 * backup progress regardless of where the user is in the app.
 *
 * Driven by the singleton `useBackupProgressStore`. When a backup is:
 *   - active: shows progress bar + current file + per-file count
 *   - done: shows summary ("3 uploaded, 0 failed") for ~6s then auto-dismisses
 *   - failed: shows error message + a Retry button, stays until dismissed
 *   - cancelled: shows "Cancelled" briefly then auto-dismisses
 *
 * Why a separate component (not just a sonner toast)
 * --------------------------------------------------
 * Sonner toasts are short-lived and don't support progress bars. For a
 * backup that may take many minutes, the user needs a persistent
 * panel that updates as files upload.
 *
 * The overlay is mounted once at the app root (DriveLayout) and
 * conditionally renders based on store state — so it's zero-cost when
 * idle.
 */
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  CheckCircle as CheckCircle2,
  CircleNotch as Loader2,
  Cloud,
  Warning as AlertTriangle,
  WarningCircle as AlertCircle,
  X,
  XCircle,
} from "@phosphor-icons/react";
import { useBackupProgressStore } from "@/stores/backupProgressStore";
import { useFileStore } from "@/stores/fileStore";
import { useTransferStore } from "@/stores/transferStore";
import { cancelBackup } from "@/lib/backup/controller";
import { cn } from "@/lib/utils";
import { formatClock, formatRemaining, useNow } from "@/lib/backup/waitFormat";

const AUTO_DISMISS_MS = 6000;

export function BackupProgressOverlay() {
  const status = useBackupProgressStore((s) => s.status);
  const phase = useBackupProgressStore((s) => s.phase);
  const finishedAt = useBackupProgressStore((s) => s.finishedAt);
  const uploaded = useBackupProgressStore((s) => s.uploaded);
  const total = useBackupProgressStore((s) => s.total);
  const currentFile = useBackupProgressStore((s) => s.currentFile);
  const rawTransfer = useBackupProgressStore((s) => s.transfer);
  const lastResult = useBackupProgressStore((s) => s.lastResult);
  const error = useBackupProgressStore((s) => s.error);
  const waitingUntil = useBackupProgressStore((s) => s.waitingUntil);
  const retry = useBackupProgressStore((s) => s.retry);
  const clear = useBackupProgressStore((s) => s.clear);
  const catalogRetrySec = useFileStore((s) => s.indexQueueRetryInSec);
  const catalogRetrying = useFileStore((s) => s.indexQueueState === "retrying");
  const hasActiveUploads = useFileStore((s) => s.uploadQueue.length > 0);
  const hasActiveDownloads = useTransferStore((s) => s.downloads.length > 0);
  const hasActiveTransfers = hasActiveUploads || hasActiveDownloads;
  const { t } = useTranslation("drive");
  const now = useNow(waitingUntil !== null || retry !== null);

  // Track the last "done/failed/cancelled" timestamp so we can auto-
  // dismiss the panel after AUTO_DISMISS_MS. The store doesn't own
  // this — we hold it locally because it's purely a UI concern.
  const [dismissAfter, setDismissAfter] = useState<number | null>(null);

  useEffect(() => {
    if (status === "done" || status === "cancelled") {
      setDismissAfter(Date.now() + AUTO_DISMISS_MS);
    } else if (status === "failed") {
      setDismissAfter(null); // sticky until user dismisses
    } else {
      setDismissAfter(null);
    }
  }, [status, finishedAt]);

  useEffect(() => {
    if (dismissAfter === null) return;
    const remaining = dismissAfter - Date.now();
    if (remaining <= 0) {
      clear();
      return;
    }
    const timer = setTimeout(() => clear(), remaining);
    return () => clearTimeout(timer);
  }, [dismissAfter, clear]);

  // Idle: render nothing.
  if (status === "idle") return null;

  const transfer = status === "uploading" ? rawTransfer : null;
  const fileFraction =
    transfer && transfer.total > 0
      ? Math.min(1, Math.max(0, transfer.sent / transfer.total))
      : 0;
  const percent =
    total > 0
      ? Math.min(100, Math.round(((uploaded + fileFraction) / total) * 100))
      : transfer && transfer.total > 0
        ? Math.min(100, Math.floor(fileFraction * 100))
        : 0;

  const isActive = status === "walking" || status === "uploading";

  const isPartial =
    status === "done" && lastResult?.status === "partial";

  const title = isActive
    ? status === "walking"
      ? t(`backup.phase.${phase ?? "scanning"}`)
      : t("backup.backingUp", { uploaded, total })
    : status === "done"
      ? isPartial
        ? t("backup.partial")
        : lastResult && lastResult.filesUploaded > 0
          ? t("backup.completeUploaded", { count: lastResult.filesUploaded })
          : t("backup.completeNothingChanged")
      : status === "cancelled"
        ? t("backup.cancelled")
        : t("backup.failed");

  const sublabel = (() => {
    if (isActive) {
      if (catalogRetrying && (phase === "saving" || !transfer)) {
        return t("backup.catalogRetry", { remaining: formatRemaining(catalogRetrySec * 1000) });
      }
      // Retry state takes priority over the current-file label — when a
      // chunk is in a FLOOD_WAIT backoff the user wants to know WHY the
      // counter is frozen ("Retrying 3/5 — waiting 30s for rate limit"),
      // not the long path of the file they're stuck on.
      if (waitingUntil !== null) {
        return t("backup.waitingTelegram", {
          time: formatClock(waitingUntil),
          remaining: formatRemaining(waitingUntil - now),
        });
      }
      if (retry) {
        const waitSec = Math.max(1, Math.ceil((retry.until - now) / 1000));
        if (retry.floodSeconds != null) {
          return t("backup.retryRateLimit", { attempt: retry.attempt, maxAttempts: retry.maxAttempts, seconds: waitSec });
        }
        return t("backup.retryNetwork", { attempt: retry.attempt, maxAttempts: retry.maxAttempts, seconds: waitSec });
      }
      if (transfer) {
        return t("backup.fileTransfer", { percent });
      }
      if (status === "walking") {
        if (phase === "comparing" && total > 0) {
          return t("backup.comparingProgress", { processed: uploaded, total });
        }
        return phase === "scanning" ? t("backup.readingFolders") : "";
      }
      return "";
    }
    if (status === "done" && lastResult) {
      const parts: string[] = [];
      if (lastResult.filesUploaded > 0) parts.push(t("backup.summaryUploaded", { count: lastResult.filesUploaded }));
      if (lastResult.filesSkipped > 0) parts.push(t("backup.summaryUnchanged", { count: lastResult.filesSkipped }));
      if (lastResult.filesFailed > 0) parts.push(t("backup.summaryFailed", { count: lastResult.filesFailed }));
      if (lastResult.filesDeleted > 0) parts.push(t("backup.summaryDeleted", { count: lastResult.filesDeleted }));
      if (lastResult.missingRoots.length > 0) {
        parts.push(t("backup.summaryMissing", { count: lastResult.missingRoots.length }));
      }
      return parts.join(" · ");
    }
    if (status === "failed" && error) return error;
    if (status === "cancelled") return t("backup.resumeAnytime");
    return "";
  })();

  // Visual tone per status
  const tone =
    status === "failed"
      ? "border-rose-300 dark:border-rose-800 bg-rose-50/95 dark:bg-rose-950/70"
      : status === "cancelled"
        ? "border-border bg-card"
        : isPartial
        ? "border-amber-300 dark:border-amber-800 bg-amber-50/95 dark:bg-amber-950/70"
        : status === "done"
          ? "border-emerald-300 dark:border-emerald-800 bg-emerald-50/95 dark:bg-emerald-950/70"
          : "border-border bg-card";

  const iconColor =
    status === "failed"
      ? "text-rose-600 dark:text-rose-400"
      : isPartial
        ? "text-amber-600 dark:text-amber-400"
        : status === "done"
          ? "text-emerald-600 dark:text-emerald-400"
          : status === "cancelled"
          ? "text-slate-500 dark:text-slate-400"
          : "text-[#0B57D0] dark:text-[#A8C7FA]";

  return (
    <div
      className={cn(
        "fixed right-[max(0.75rem,var(--safe-area-right,0px))] md:right-6 z-50 w-[360px] max-w-[calc(100vw-24px)] animate-in slide-in-from-bottom-4 fade-in duration-300 select-none",
        hasActiveTransfers
          ? "bottom-[calc(var(--mobile-dock-clearance)+4.75rem)] md:bottom-[max(5.25rem,calc(var(--safe-area-bottom,0px)+4.5rem))]"
          : "bottom-[calc(var(--mobile-dock-clearance)+12px)] md:bottom-[max(1.5rem,var(--safe-area-bottom,0px))]"
      )}
      role="status"
      aria-live="polite"
    >
      <div
        className={cn(
          "rounded-2xl shadow-xl border overflow-hidden",
          tone,
        )}
      >
        {/* Header strip */}
        <div className="flex items-center gap-3 px-4 py-3">
          <div className={cn("shrink-0", iconColor)}>
            {isActive ? (
              status === "walking" ? (
                <Loader2 weight="bold" className="h-5 w-5 animate-spin" />
              ) : (
                <Cloud weight="duotone" className="h-5 w-5 animate-pulse" />
              )
            ) : isPartial ? (
              <AlertTriangle weight="duotone" className="h-5 w-5" />
            ) : status === "done" ? (
              <CheckCircle2 weight="duotone" className="h-5 w-5" />
            ) : status === "cancelled" ? (
              <XCircle weight="duotone" className="h-5 w-5" />
            ) : (
              <AlertCircle weight="duotone" className="h-5 w-5" />
            )}
          </div>
          <div className="flex-1 min-w-0">
            <p className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3] truncate">
              {title}
            </p>
            {isActive && currentFile && (
              <p className="text-xs mt-0.5 truncate" title={currentFile}>
                {truncateMid(currentFile, 56)}
              </p>
            )}
            {sublabel && (
              <p
                className={cn(
                  "text-xs mt-0.5 truncate",
                  status === "failed"
                    ? "text-rose-700/80 dark:text-rose-300/80"
                    : status === "done"
                      ? "text-emerald-700/80 dark:text-emerald-300/80"
                      : "text-[#444746] dark:text-[#C4C7C5]",
                )}
                title={sublabel}
              >
                {sublabel}
              </p>
            )}
          </div>
          {/* Close button */}
          <button
            type="button"
            onClick={() => clear()}
            className="relative h-9 w-9 sm:h-7 sm:w-7 before:content-[''] before:absolute before:-inset-1 sm:before:hidden rounded-full hover:bg-[#F0F4F9] dark:hover:bg-white/[0.08] flex items-center justify-center text-[#444746] dark:text-[#C4C7C5] hover:text-[#1F1F1F] dark:hover:text-[#E3E3E3] shrink-0 transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
            aria-label={t("backup.dismiss")}
          >
            <X weight="bold" className="h-4 w-4" />
          </button>
        </div>

        {/* Progress bar (only while active) */}
        {isActive && (
          <div className="px-4 pb-3">
            <div className="h-1.5 rounded-full bg-slate-200 dark:bg-[#161719] overflow-hidden">
              {total > 0 ? (
                <div
                  className="h-full bg-[#0B57D0] dark:bg-[#A8C7FA] transition-all duration-300 ease-out"
                  style={{ width: `${percent}%` }}
                />
              ) : (
                <div className="h-full w-1/3 bg-[#0B57D0] dark:bg-[#A8C7FA] animate-indeterminate" />
              )}
            </div>
            <div className="flex items-center justify-between mt-1.5">
              {total > 0 ? (
                <p className="text-[11px] font-medium uppercase tracking-wider text-[#747775] dark:text-[#8E918F] tabular-nums">
                  {percent}%
                </p>
              ) : (
                <span />
              )}
              <button
                type="button"
                onClick={() => cancelBackup()}
                className="text-[11px] font-semibold uppercase tracking-wider text-rose-700 dark:text-rose-400 hover:underline cursor-pointer py-1"
              >
                {t("backup.cancel")}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

/** Truncate a path in the middle: /Users/me/very/long/.../file.pdf */
function truncateMid(s: string, max: number): string {
  if (s.length <= max) return s;
  const half = Math.floor((max - 1) / 2);
  return s.slice(0, half) + "…" + s.slice(s.length - half);
}
