/**
 * BackupsFolderPage — nested route under /drive/backups/folder/*.
 *
 * Mirrors DriveBrowserPage's shape but keeps the user inside the Backups
 * view rather than letting the URL slingshot them into My Drive.
 *
 * URL convention: the wildcard after `/drive/backups/folder/` carries
 * the path RELATIVE to BACKUP_ROOT — e.g. `/drive/backups/folder/Mac
 * (macOS)/Documents` means folderPath = `/TeleDrive Backups/Mac
 * (macOS)/Documents`. This keeps URLs readable (no doubled `TeleDrive
 * Backups` segment) and matches the breadcrumbs / handleItemDoubleClick
 * contract used elsewhere in FileBrowser.
 *
 * URL tampering (a hand-crafted URL pointing outside the backup
 * namespace) is contained by `isUnderBackupRoot`: any non-backup path
 * is normalised back to the Backups root instead of rendering private
 * user folders here.
 */
import { useParams } from "react-router-dom";
import { FileBrowser } from "@/components/files/FileBrowser";
import { BACKUP_ROOT, BACKUP_ROOT_PREFIX, isUnderBackupRoot } from "@/lib/backup/visibility";
import { normalizeFolderPath } from "@/lib/utils";

export default function BackupsFolderPage() {
  const { "*": subPath } = useParams();
  const normalizedSub = normalizeFolderPath(subPath);
  const candidate = normalizedSub === "/" ? BACKUP_ROOT : `${BACKUP_ROOT_PREFIX}${normalizedSub.slice(1)}`;
  const folderPath = isUnderBackupRoot(candidate) ? candidate : BACKUP_ROOT;

  return <FileBrowser folderPath={folderPath} mode="backups" />;
}