import { FolderOpen } from "lucide-react";
import { FolderIcon } from "@/components/files/FolderIcon";
import { cn } from "@/lib/utils";

/**
 * Shared horizontal Drive folder pill surface classes so Home and FileBrowser
 * folder tiles match pixel-for-pixel in height, padding, radius, and tone.
 */
export const FOLDER_CARD_BASE_CLASS =
  "group relative flex flex-row items-center gap-2 min-h-[58px] pl-3 pr-1.5 py-2.5 rounded-xl transition-[background-color,border-color,box-shadow,opacity] duration-150 ease-out cursor-pointer select-none border border-transparent hover:border-border focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring";

interface FolderCardContentProps {
  name: string;
  itemCount: number;
  itemCountLabel: string;
  isSelected?: boolean;
}

/**
 * Shared interior for horizontal Drive folder cards used on Home and FileBrowser.
 */
export function FolderCardContent({
  name,
  itemCount,
  itemCountLabel,
  isSelected = false,
}: FolderCardContentProps) {
  return (
    <div className="flex items-center gap-2.5 sm:gap-3 min-w-0 flex-1 pointer-events-none">
      {itemCount > 0 ? (
        <FolderIcon
          size="sm"
          className={cn(
            "h-5 w-5 shrink-0 transition-transform duration-200 group-hover:scale-105",
            isSelected
              ? "text-accent-foreground dark:text-accent-foreground"
              : "text-primary dark:text-primary"
          )}
        />
      ) : (
        <FolderOpen
          className={cn(
            "h-5 w-5 shrink-0 transition-transform duration-200 group-hover:scale-105",
            isSelected ? "text-accent-foreground" : "text-muted-foreground"
          )}
        />
      )}
      <div className="min-w-0 flex-1">
        <span className="block text-[13px] sm:text-sm font-medium truncate leading-tight">
          {name}
        </span>
        <span
          className={cn(
            "block text-[11px] tabular-nums leading-tight mt-0.5 truncate",
            isSelected ? "text-accent-foreground/80" : "text-muted-foreground"
          )}
        >
          {itemCountLabel}
        </span>
      </div>
    </div>
  );
}
