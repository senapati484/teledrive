import { getFileCategory } from "./fileUtils";
import { isBackupItem as checkBackupItem } from "../backup/visibility";
import type { TeleFile } from "@/lib/types";

export { getFileCategory };

export function isBackupItem(file: TeleFile): boolean {
  return checkBackupItem(file);
}
