import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import type { StorageBreakdown } from "@/lib/files/storageBreakdown";
import { formatFileSize } from "@/lib/files/formatSize";

interface SegmentedStorageBarProps {
  breakdown: StorageBreakdown;
  /** "full" shows interactive clickable segments + legend; "compact" renders a thin sidebar bar. */
  variant?: "full" | "compact";
  /** "rail" collapses to 1 column at lg+ (Home sidebar rail); "wide" stays 2 columns on sm+. */
  legendLayout?: "rail" | "wide";
  className?: string;
}

export function SegmentedStorageBar({
  breakdown,
  variant = "full",
  legendLayout = "rail",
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
    <div className={cn("space-y-3.5", className)}>
      {/* Interactive multi-segment horizontal bar */}
      <div
        role="group"
        aria-label={t("home.storage.barLabel", "Storage breakdown by file type")}
        className="flex w-full h-2 rounded-full overflow-hidden bg-muted gap-[2px]"
      >
        {activeSegments.length === 0 ? (
          <div className="h-full w-full bg-border" />
        ) : (
          activeSegments.map((seg) => (
            <button
              key={seg.key}
              type="button"
              onClick={() => navigate(seg.targetPath)}
              aria-label={`${t(seg.labelKey, seg.fallbackLabel)} — ${formatFileSize(seg.bytes)} (${seg.percent}%)`}
              title={`${t(seg.labelKey, seg.fallbackLabel)}: ${formatFileSize(seg.bytes)} (${seg.percent}%)`}
              className={cn(
                "h-full transition-opacity duration-200 hover:opacity-80 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                seg.colorClass
              )}
              style={{ width: `${Math.max(seg.barWidthPercent, 3)}%` }}
            />
          ))
        )}
      </div>

      {/* Category legend rows */}
      <div
        className={cn(
          "grid grid-cols-1 sm:grid-cols-2 gap-x-6 gap-y-0.5",
          legendLayout === "rail" && "lg:grid-cols-1"
        )}
      >
        {(activeSegments.length > 0 ? activeSegments : breakdown.segments.slice(0, 4)).map((seg) => (
          <button
            key={seg.key}
            type="button"
            onClick={() => navigate(seg.targetPath)}
            className="flex items-center justify-between gap-2 py-1.5 px-2 -mx-2 rounded-lg hover:bg-muted transition-colors text-left cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
          >
            <div className="flex items-center gap-2.5 min-w-0">
              <span className={cn("h-2 w-2 rounded-full shrink-0", seg.dotClass)} />
              <span className="text-[13px] font-medium text-foreground truncate">
                {t(seg.labelKey, seg.fallbackLabel)}
              </span>
            </div>
            <div className="flex items-center gap-3 shrink-0 tabular-nums text-xs">
              <span className="text-muted-foreground">{seg.percent}%</span>
              <span className="font-medium text-foreground min-w-[58px] text-right">
                {formatFileSize(seg.bytes)}
              </span>
            </div>
          </button>
        ))}
      </div>
    </div>
  );
}
