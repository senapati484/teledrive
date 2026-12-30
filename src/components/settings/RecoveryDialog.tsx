import { useEffect, useMemo, useState } from "react";
import { logger } from "@/lib/logger";
import { useTranslation } from "react-i18next";
import { ArrowCounterClockwise as RotateCcw, CircleNotch as Loader2, Warning as TriangleAlert } from "@phosphor-icons/react";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { formatFileSize } from "@/components/files/FileBrowser";
import { getFileMessageIds } from "@/lib/files/segmentHelpers";
import { useRecoveryStore } from "@/stores/recoveryStore";
import { useFileStore } from "@/stores/fileStore";
import {
  scanIndexHistory,
  mergeIndexFromRecovery,
  type RecoverableFile,
  type RecoveryReport,
} from "@/lib/storage/recovery";
import { toast } from "sonner";

interface Group {
  at: number;
  entries: RecoverableFile[];
}

const DELETED_GROUP_EPOCH = -2;

export default function RecoveryDialog() {
  const { t } = useTranslation("settings");
  const open = useRecoveryStore((s) => s.open);
  const channelId = useRecoveryStore((s) => s.channelId);
  const close = useRecoveryStore((s) => s.close);
  const queueState = useFileStore((s) => s.indexQueueState);
  const retryInSec = useFileStore((s) => s.indexQueueRetryInSec);

  const [loading, setLoading] = useState(false);
  const [restoring, setRestoring] = useState(false);
  const [report, setReport] = useState<RecoveryReport | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [includeDeleted, setIncludeDeleted] = useState(false);

  useEffect(() => {
    if (!open || !channelId) return;
    const controller = new AbortController();
    setLoading(true);
    setReport(null);
    setSelected(new Set());
    setIncludeDeleted(false);

    scanIndexHistory(channelId, controller.signal)
      .then((result) => {
        if (controller.signal.aborted) return;
        setReport(result);
        setSelected(new Set(result.recoverable.map((entry) => entry.file.id)));
      })
      .catch((err) => {
        if (controller.signal.aborted) return;
        logger.error("[RecoveryDialog] Scan failed:", err);
        toast.error(t("storage.recovery.failed"));
      })
      .finally(() => {
        if (!controller.signal.aborted) setLoading(false);
      });

    return () => controller.abort();
  }, [open, channelId, t]);

  const visibleEntries = useMemo<RecoverableFile[]>(() => {
    if (!report) return [];
    const base = report.recoverable;
    if (!includeDeleted || !report.deletedRecoverable?.length) return base;
    return [
      ...base,
      ...report.deletedRecoverable.map((entry) => ({
        ...entry,
        epochAt: DELETED_GROUP_EPOCH,
      })),
    ];
  }, [report, includeDeleted]);

  const groups = useMemo<Group[]>(() => {
    if (visibleEntries.length === 0) return [];
    const byTime = new Map<number, RecoverableFile[]>();
    for (const entry of visibleEntries) {
      const list = byTime.get(entry.epochAt);
      if (list) list.push(entry);
      else byTime.set(entry.epochAt, [entry]);
    }
    return [...byTime.entries()]
      .sort((a, b) => b[0] - a[0])
      .map(([at, entries]) => ({ at, entries }));
  }, [visibleEntries]);

  const toggleFile = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const allRecoveredSelected =
    visibleEntries.length > 0 &&
    visibleEntries.every((entry) => selected.has(entry.file.id));

  const toggleAll = () => {
    if (visibleEntries.length === 0) return;
    setSelected(
      allRecoveredSelected
        ? new Set()
        : new Set(visibleEntries.map((entry) => entry.file.id))
    );
  };

  const toggleGroup = (group: Group) => {
    const ids = group.entries.map((e) => e.file.id);
    setSelected((prev) => {
      const next = new Set(prev);
      const all = ids.every((id) => next.has(id));
      for (const id of ids) {
        if (all) next.delete(id);
        else next.add(id);
      }
      return next;
    });
  };

  const selectedBytes = useMemo(() => {
    let total = 0;
    for (const entry of visibleEntries) {
      if (!selected.has(entry.file.id)) continue;
      const bytes = Number(entry.file.enc?.plainSize ?? entry.file.size);
      if (Number.isFinite(bytes) && bytes > 0) total += bytes;
    }
    return total;
  }, [visibleEntries, selected]);

  const restore = async () => {
    if (!report || !channelId || selected.size === 0) return;
    const chosen = visibleEntries.filter((e) => selected.has(e.file.id));
    const files = chosen.map((e) => e.file);
    const trustedMessageIds = new Set(
      chosen
        .filter((e) => e.epochAt === -1 || e.epochAt === DELETED_GROUP_EPOCH)
        .flatMap((e) => getFileMessageIds(e.file))
        .filter((id) => Number.isFinite(id) && id > 0)
    );
    const clearTombstoneIds = new Set(
      chosen
        .filter((e) => e.epochAt === DELETED_GROUP_EPOCH)
        .flatMap((e) => getFileMessageIds(e.file))
    );
    setRestoring(true);
    try {
      const result = await mergeIndexFromRecovery(channelId, files, {
        trustedMessageIds,
        ...(clearTombstoneIds.size > 0 ? { clearTombstoneIds } : {}),
      });
      if (result.restored === 0 && result.skipped === 0) {
        toast.info(t("storage.recovery.nothingNew"));
      } else if (result.skipped > 0) {
        toast.warning(
          t("storage.recovery.restoredPartial", {
            count: result.restored,
            skipped: result.skipped,
          })
        );
      } else {
        toast.success(
          t("storage.recovery.restored", { count: result.restored })
        );
      }
      close();
    } catch (err: any) {
      logger.error("[RecoveryDialog] Restore failed:", err);
      toast.error(err?.message || t("storage.recovery.failed"));
    } finally {
      setRestoring(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={(next) => (next ? undefined : close())}>
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>{t("storage.recovery.title")}</DialogTitle>
          <DialogDescription>
            {t("storage.recovery.description")}
          </DialogDescription>
        </DialogHeader>

        <div className="flex items-start gap-2 rounded-lg border border-amber-500/30 bg-amber-50 dark:bg-amber-950/30 p-3 text-xs text-amber-800 dark:text-amber-200">
          <TriangleAlert weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
          <span>{t("storage.recovery.warning")}</span>
        </div>

        {loading ? (
          <div
            role="status"
            aria-live="polite"
            className="flex flex-col items-center justify-center gap-2 py-10 text-sm text-slate-500 dark:text-slate-400"
          >
            <span className="flex items-center gap-2">
              <Loader2 weight="bold" className="h-4 w-4 animate-spin" />
              {t("storage.recovery.scanning")}
            </span>
            <span className="max-w-md text-center text-xs">
              {t("storage.recovery.scanningHint")}
            </span>
          </div>
        ) : groups.length === 0 ? (
          <div className="space-y-3 py-6 text-center">
            <p
              role="status"
              aria-live="polite"
              className="text-sm text-slate-500 dark:text-slate-400"
            >
              {t("storage.recovery.empty")}
            </p>
            {(report?.deletedRecoverable?.length ?? 0) > 0 && (
              <Button
                type="button"
                variant="outline"
                size="sm"
                onClick={() => setIncludeDeleted(true)}
              >
                {t("storage.recovery.showDeleted", {
                  count: report?.deletedRecoverable?.length ?? 0,
                  defaultValue: `Show ${report?.deletedRecoverable?.length ?? 0} previously deleted file(s) still in Telegram`,
                })}
              </Button>
            )}
          </div>
        ) : (
          <div
            role="status"
            aria-live="polite"
            className="max-h-[55vh] space-y-4 overflow-y-auto pr-1"
          >
            {report?.truncated && (
              <div className="rounded-lg border border-amber-500/30 bg-amber-50/70 dark:bg-amber-950/20 px-3 py-2 text-xs text-amber-800 dark:text-amber-200">
                {t("storage.recovery.truncatedHint", {
                  defaultValue:
                    "Channel scan reached Telegram's scan or rate-limit window; showing all files discovered so far.",
                })}
              </div>
            )}
            <div className="flex flex-wrap items-center justify-between gap-2 rounded-lg border border-slate-200/70 dark:border-white/[0.08] px-3 py-2">
              <span className="text-xs font-medium text-slate-600 dark:text-slate-300">
                {t("storage.recovery.selectedCount", {
                  selected: selected.size,
                  total: visibleEntries.length,
                })}
                {selectedBytes > 0 ? ` (${formatFileSize(selectedBytes)})` : ""}
              </span>
              <div className="flex items-center gap-1">
                {(report?.deletedRecoverable?.length ?? 0) > 0 && (
                  <Button
                    type="button"
                    variant="ghost"
                    size="sm"
                    className="h-7 px-2 text-xs"
                    onClick={() => setIncludeDeleted((prev) => !prev)}
                  >
                    {includeDeleted
                      ? t("storage.recovery.hideDeleted", {
                          defaultValue: "Hide deleted",
                        })
                      : t("storage.recovery.showDeletedShort", {
                          count: report?.deletedRecoverable?.length ?? 0,
                          defaultValue: `+${report?.deletedRecoverable?.length ?? 0} deleted`,
                        })}
                  </Button>
                )}
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  className="h-7 px-2 text-xs"
                  onClick={toggleAll}
                >
                  {allRecoveredSelected
                    ? t("storage.recovery.selectNone")
                    : t("storage.recovery.selectAll")}
                </Button>
              </div>
            </div>
            {groups.map((group) => {
              const allSelected = group.entries.every((e) =>
                selected.has(e.file.id)
              );
              return (
                <section key={group.at} className="space-y-2">
                  <div className="flex items-center justify-between gap-3">
                    <div className="text-xs font-semibold text-slate-600 dark:text-slate-300">
                      {group.at === DELETED_GROUP_EPOCH
                        ? t("storage.recovery.deletedFiles", {
                            defaultValue: "Previously deleted (still on Telegram)",
                          })
                        : group.at === -1
                          ? t("storage.recovery.channelFiles")
                          : group.at > 0
                            ? new Date(group.at).toLocaleString()
                            : t("storage.recovery.epochUnknown")}
                      <span className="ml-2 font-normal text-slate-400">
                        {t("storage.recovery.filesCount", {
                          count: group.entries.length,
                        })}
                      </span>
                    </div>
                    <Button
                      type="button"
                      variant="ghost"
                      size="sm"
                      className="h-7 px-2 text-xs"
                      onClick={() => toggleGroup(group)}
                    >
                      {allSelected
                        ? t("storage.recovery.selectNone")
                        : t("storage.recovery.selectAll")}
                    </Button>
                  </div>
                  <div className="space-y-1">
                    {group.entries.map((entry) => {
                      const entryBytes = entry.file.enc?.plainSize ?? entry.file.size;
                      const sizeLabel =
                        Number(entryBytes) > 0 ? formatFileSize(entryBytes) : null;
                      return (
                        <label
                          key={entry.file.id}
                          className="flex cursor-pointer items-center gap-2 rounded-lg px-2 py-1.5 hover:bg-slate-100/80 dark:hover:bg-white/[0.05] transition-colors"
                        >
                          <input
                            type="checkbox"
                            className="h-3.5 w-3.5 accent-[#0B57D0]"
                            checked={selected.has(entry.file.id)}
                            onChange={() => toggleFile(entry.file.id)}
                          />
                          <span className="min-w-0 flex-1 truncate text-sm text-slate-700 dark:text-slate-200">
                            {entry.file.name}
                          </span>
                          {sizeLabel && (
                            <span className="shrink-0 text-xs tabular-nums text-slate-500 dark:text-slate-400">
                              {sizeLabel}
                            </span>
                          )}
                          <span className="max-w-[35%] truncate text-xs text-slate-400">
                            {entry.file.folderPath}
                          </span>
                        </label>
                      );
                    })}
                  </div>
                </section>
              );
            })}
          </div>
        )}

        {restoring && queueState === "retrying" && retryInSec > 0 && (
          <p
            role="status"
            aria-live="polite"
            className="text-center text-xs text-amber-700 dark:text-amber-300"
          >
            {t("storage.recovery.rateLimited", { seconds: retryInSec })}
          </p>
        )}

        <DialogFooter>
          <Button
            variant="ghost"
            onClick={close}
            className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
          >
            {t("storage.recovery.cancel")}
          </Button>
          <Button
            onClick={restore}
            disabled={loading || restoring || selected.size === 0}
            className="gap-2 rounded-lg h-9 px-4 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] text-xs font-semibold shadow-xs cursor-pointer border-0 disabled:opacity-45"
          >
            {restoring ? (
              <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
            ) : (
              <RotateCcw weight="bold" className="h-3.5 w-3.5" />
            )}
            {restoring
              ? t("storage.recovery.restoring")
              : t("storage.recovery.restore", { count: selected.size })}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
