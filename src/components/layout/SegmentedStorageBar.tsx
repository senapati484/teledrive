import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { StorageBreakdown } from "@/lib/files/storageBreakdown";
import { formatFileSize } from "@/lib/files/formatSize";

interface SegmentedStorageBarProps {
  breakdown: StorageBreakdown;
  /** "full" shows interactive clickable segments + legend; "compact" renders a thin sidebar bar. */
  variant?: "full" | "compact";
  className?: string;
}

export function SegmentedStorageBar({
  breakdown,
  variant = "full",
  className,
}: SegmentedStorageBarProps) {
  const navigate = useNavigate();
  const { t } = useTranslation("drive");
  const activeSegments = breakdown.segments.filter((s) => s.bytes > 0);

  if (variant === "compact") {
    return (
      <div
        role="img"
        aria-label={t("home.storage.barLabel", "Storage breakdown by file type")}
        className={cn(
          "flex w-full h-1.5 rounded-full overflow-hidden bg-[#e0e2ec] dark:bg-[#161719] gap-[1px]",
          className
        )}
      >
        {activeSegments.length === 0 ? (
          <div className="h-full w-2 rounded-full bg-[#0b57d0] dark:bg-[#a8c7fa]" />
        ) : (
          activeSegments.map((seg) => (
            <div
              key={seg.key}
              className={cn("h-full transition-all duration-300", seg.colorClass)}
              style={{ width: `${Math.max(seg.barWidthPercent, 4)}%` }}
              title={`${t(seg.labelKey, seg.fallbackLabel)}: ${formatFileSize(seg.bytes)} (${seg.percent}%)`}
            />
          ))
        )}
      </div>
    );
  }

  return (
    <div className={cn("space-y-4", className)}>
      {/* Interactive multi-segment horizontal bar */}
      <div
        role="group"
        aria-label={t("home.storage.barLabel", "Storage breakdown by file type")}
        className="flex w-full h-3 rounded-full overflow-hidden bg-[#edf2fc] dark:bg-[#161719] gap-[2px]"
      >
        {activeSegments.length === 0 ? (
          <div className="h-full w-full bg-[#e0e3e7] dark:bg-white/[0.08]" />
        ) : (
          activeSegments.map((seg) => (
            <button
              key={seg.key}
              type="button"
              onClick={() => navigate(seg.targetPath)}
              aria-label={`${t(seg.labelKey, seg.fallbackLabel)} — ${formatFileSize(seg.bytes)} (${seg.percent}%)`}
              title={`${t(seg.labelKey, seg.fallbackLabel)}: ${formatFileSize(seg.bytes)} (${seg.percent}%)`}
              className={cn(
                "h-full transition-all duration-300 hover:opacity-85 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0] dark:focus-visible:ring-[#a8c7fa]",
                seg.colorClass
              )}
              style={{ width: `${Math.max(seg.barWidthPercent, 3)}%` }}
            />
          ))
        )}
      </div>

      {/* Category legend rows */}
      <div className="grid grid-cols-1 sm:grid-cols-2 gap-x-6 gap-y-2">
        {(activeSegments.length > 0 ? activeSegments : breakdown.segments.slice(0, 4)).map((seg) => (
          <button
            key={seg.key}
            type="button"
            onClick={() => navigate(seg.targetPath)}
            className="flex items-center justify-between gap-2 py-1.5 px-2 -mx-2 rounded-xl hover:bg-[#f0f4f9] dark:hover:bg-white/[0.04] transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/60 dark:focus-visible:ring-[#a8c7fa]/60"
          >
            <div className="flex items-center gap-2.5 min-w-0">
              <span className={cn("h-2.5 w-2.5 rounded-full shrink-0", seg.dotClass)} />
              <span className="text-[13px] font-medium text-[#1f1f1f] dark:text-[#e3e3e3] truncate">
                {t(seg.labelKey, seg.fallbackLabel)}
              </span>
            </div>
            <div className="flex items-center gap-3 shrink-0 tabular-nums text-xs">
              <span className="text-[#444746] dark:text-[#8e918f]">{seg.percent}%</span>
              <span className="font-medium text-[#1f1f1f] dark:text-[#e3e3e3] min-w-[58px] text-right">
                {formatFileSize(seg.bytes)}
              </span>
            </div>
          </button>
        ))}
      </div>
    </div>
  );
}
