import React from "react";
import { FolderIcon } from "./FolderIcon";
import { cn } from "@/lib/utils";
import { getFileIconType, type FileIconType } from "@/lib/files/fileUtils";

interface FileIconProps {
  name?: string;
  mime: string;
  size?: "sm" | "md" | "lg";
  className?: string;
  bare?: boolean;
}

interface GlyphTheme {
  accent: string;
  accentSoft: string;
  bgClass: string;
  badge: string | null;
}

const GLYPH_THEMES: Record<Exclude<FileIconType, "folder">, GlyphTheme> = {
  pdf: {
    accent: "#dc2626",
    accentSoft: "#fecaca",
    bgClass: "bg-red-50 dark:bg-red-950/30",
    badge: "PDF",
  },
  document: {
    accent: "#0b57d0",
    accentSoft: "#c2e7ff",
    bgClass: "bg-blue-50 dark:bg-blue-950/30",
    badge: "DOC",
  },
  spreadsheet: {
    accent: "#15803d",
    accentSoft: "#bbf7d0",
    bgClass: "bg-emerald-50 dark:bg-emerald-950/30",
    badge: "XLS",
  },
  presentation: {
    accent: "#d97706",
    accentSoft: "#fde68a",
    bgClass: "bg-amber-50 dark:bg-amber-950/30",
    badge: "PPT",
  },
  code: {
    accent: "#0284c7",
    accentSoft: "#bae6fd",
    bgClass: "bg-sky-50 dark:bg-sky-950/30",
    badge: "</>",
  },
  archive: {
    accent: "#c2410c",
    accentSoft: "#fed7aa",
    bgClass: "bg-orange-50 dark:bg-orange-950/30",
    badge: "ZIP",
  },
  image: {
    accent: "#0d9488",
    accentSoft: "#99f6e4",
    bgClass: "bg-teal-50 dark:bg-teal-950/30",
    badge: null,
  },
  video: {
    accent: "#db2777",
    accentSoft: "#fbcfe8",
    bgClass: "bg-pink-50 dark:bg-pink-950/30",
    badge: null,
  },
  audio: {
    accent: "#7c3aed",
    accentSoft: "#ddd6fe",
    bgClass: "bg-violet-50 dark:bg-violet-950/30",
    badge: null,
  },
  file: {
    accent: "#64748b",
    accentSoft: "#cbd5e1",
    bgClass: "bg-slate-100 dark:bg-muted",
    badge: null,
  },
};

function LayeredDocumentGlyph({
  type,
  className,
  compact,
}: {
  type: Exclude<FileIconType, "folder">;
  className?: string;
  compact: boolean;
}) {
  const theme = GLYPH_THEMES[type];

  return (
    <svg
      viewBox="0 0 32 32"
      fill="none"
      aria-hidden="true"
      className={cn("shrink-0", className)}
    >
      {/* Document sheet body */}
      <path
        d="M7 4.75A2.75 2.75 0 0 1 9.75 2h9.17c.73 0 1.43.29 1.94.8l4.34 4.34c.51.51.8 1.21.8 1.94v18.17A2.75 2.75 0 0 1 23.25 30H9.75A2.75 2.75 0 0 1 7 27.25V4.75Z"
        fill="currentColor"
        className="text-white dark:text-[#1c1f24]"
        stroke={theme.accent}
        strokeOpacity="0.45"
        strokeWidth="1.35"
      />
      {/* Folded top-right dog-ear */}
      <path
        d="M19 2.3V7a2 2 0 0 0 2 2h4.7L19 2.3Z"
        fill={theme.accentSoft}
        fillOpacity="0.85"
      />

      {/* Type-specific center motif */}
      {type === "image" ? (
        <>
          <circle cx="13" cy="14.5" r="2.1" fill={theme.accent} fillOpacity="0.75" />
          <path
            d="M10.5 23.5l4.2-4.8 3 3.2 2.4-2.5 2.9 4.1h-12.5Z"
            fill={theme.accent}
            fillOpacity="0.82"
          />
        </>
      ) : type === "video" ? (
        <>
          <circle cx="16.5" cy="18.2" r="5.6" fill={theme.accent} fillOpacity="0.14" />
          <path d="M14.8 15.2l5 3-5 3v-6Z" fill={theme.accent} />
        </>
      ) : type === "audio" ? (
        <g stroke={theme.accent} strokeWidth="2.1" strokeLinecap="round">
          <path d="M11.5 18.5v2" />
          <path d="M14.8 14.5v9.5" />
          <path d="M18.2 16v6.5" />
          <path d="M21.5 17.5v3.5" />
        </g>
      ) : type === "spreadsheet" ? (
        <g fill={theme.accent} fillOpacity="0.75">
          <rect x="11" y="13" width="4.8" height="2.6" rx="0.7" />
          <rect x="17" y="13" width="4.8" height="2.6" rx="0.7" fillOpacity="0.45" />
          <rect x="11" y="16.8" width="4.8" height="2.6" rx="0.7" fillOpacity="0.45" />
          <rect x="17" y="16.8" width="4.8" height="2.6" rx="0.7" fillOpacity="0.3" />
        </g>
      ) : type === "archive" ? (
        <g fill={theme.accent}>
          <rect x="15.1" y="5.5" width="2.8" height="2" rx="0.5" fillOpacity="0.7" />
          <rect x="13.5" y="8.5" width="2.8" height="2" rx="0.5" fillOpacity="0.7" />
          <rect x="15.1" y="11.5" width="2.8" height="2" rx="0.5" fillOpacity="0.7" />
          <rect x="13.9" y="14.5" width="4.6" height="4.4" rx="1.2" fillOpacity="0.9" />
        </g>
      ) : (
        <g stroke={theme.accent} strokeOpacity="0.38" strokeWidth="1.7" strokeLinecap="round">
          <path d="M11.5 13h8" />
          <path d="M11.5 16.5h10" />
          {!theme.badge && <path d="M11.5 20h6.5" />}
        </g>
      )}

      {/* Color-coded format pill on md/lg */}
      {!compact && theme.badge && (
        <>
          <rect
            x="9.5"
            y="20.4"
            width="13.5"
            height="6.2"
            rx="2"
            fill={theme.accent}
          />
          <text
            x="16.25"
            y="25.0"
            textAnchor="middle"
            fill="#ffffff"
            fontSize="4.6"
            fontWeight="700"
            fontFamily="Inter, ui-sans-serif, system-ui, sans-serif"
            letterSpacing="0.03em"
          >
            {theme.badge}
          </text>
        </>
      )}

      {/* Crisp bottom accent bar at tiny sm list scale */}
      {compact && theme.badge && (
        <rect x="10.5" y="21.5" width="11.5" height="3.2" rx="1.4" fill={theme.accent} />
      )}
    </svg>
  );
}

export const FileIcon = React.memo(function FileIcon({
  name = "",
  mime,
  size = "md",
  className,
  bare = false,
}: FileIconProps) {
  const sizeClasses = {
    sm: "h-5 w-5",
    md: "h-8 w-8",
    lg: "h-10 w-10",
  };

  if (mime === "inode/directory" || mime === "application/x-directory") {
    return <FolderIcon size={size} className={className} />;
  }

  const iconType = getFileIconType(name, mime);
  if (iconType === "folder") {
    return <FolderIcon size={size} className={className} />;
  }

  const theme = GLYPH_THEMES[iconType];

  if (bare || size === "sm") {
    return (
      <LayeredDocumentGlyph
        type={iconType}
        compact={size === "sm"}
        className={cn(sizeClasses[size], className)}
      />
    );
  }

  return (
    <div
      className={cn(
        "flex items-center justify-center rounded-xl transition-colors duration-150 shrink-0",
        size === "lg" ? "p-2.5" : "p-2",
        theme.bgClass,
        className
      )}
    >
      <LayeredDocumentGlyph type={iconType} compact={false} className={sizeClasses[size]} />
    </div>
  );
});
