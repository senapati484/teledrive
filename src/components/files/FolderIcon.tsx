import React from "react";
import { cn } from "@/lib/utils";

interface FolderIconProps extends React.SVGProps<SVGSVGElement> {
  className?: string;
  size?: "sm" | "md" | "lg";
  /** Renders a calmer open-outline tint for empty folders using the same silhouette family. */
  empty?: boolean;
}

/**
 * Layered macOS Finder / Proton-inspired folder glyph built on `currentColor`.
 * Uses a muted back flap, rounded front pocket, and crisp top edge highlight
 * so folders read with tactile depth at every scale in light and AMOLED dark modes.
 */
export function FolderIcon({
  className,
  size = "md",
  empty = false,
  ...props
}: FolderIconProps) {
  const sizeClasses = {
    sm: "h-4.5 w-4.5",
    md: "h-5 w-5",
    lg: "h-8 w-8",
  };

  if (empty) {
    return (
      <svg
        className={cn(
          "text-muted-foreground shrink-0 transition-transform duration-200 group-hover:scale-105",
          sizeClasses[size],
          className
        )}
        viewBox="0 0 24 24"
        fill="none"
        aria-hidden="true"
        {...props}
      >
        <path
          d="M3.5 7.5A2.5 2.5 0 0 1 6 5h3.1c.6 0 1.18.24 1.6.66l1.14 1.14c.28.28.66.44 1.06.44H18A2.5 2.5 0 0 1 20.5 9.74v7.76A2.5 2.5 0 0 1 18 20H6a2.5 2.5 0 0 1-2.5-2.5v-10Z"
          fill="currentColor"
          fillOpacity="0.14"
          stroke="currentColor"
          strokeWidth="1.5"
          strokeLinejoin="round"
        />
        <path
          d="M3.5 10.5h17"
          stroke="currentColor"
          strokeOpacity="0.35"
          strokeWidth="1.25"
        />
      </svg>
    );
  }

  return (
    <svg
      className={cn(
        "text-primary shrink-0 transition-transform duration-200 group-hover:scale-105",
        sizeClasses[size],
        className
      )}
      viewBox="0 0 24 24"
      fill="none"
      aria-hidden="true"
      {...props}
    >
      {/* Back tab & spine */}
      <path
        d="M3 6.75A2.75 2.75 0 0 1 5.75 4h3.22c.68 0 1.33.27 1.81.75l1.19 1.19c.28.28.66.44 1.06.44h5.22A2.75 2.75 0 0 1 21 9.13v8.12A2.75 2.75 0 0 1 18.25 20H5.75A2.75 2.75 0 0 1 3 17.25V6.75Z"
        fill="currentColor"
        fillOpacity="0.62"
      />
      {/* Layered front pocket */}
      <rect
        x="3"
        y="8.25"
        width="18"
        height="11.75"
        rx="2.6"
        fill="currentColor"
      />
      {/* Subtle top edge specular highlight */}
      <path
        d="M5.5 9.1h13"
        stroke="white"
        strokeOpacity="0.32"
        strokeWidth="0.9"
        strokeLinecap="round"
      />
    </svg>
  );
}
