import {
  BACKUP_ROOT,
  BACKUP_ROOT_PREFIX,
  isBackupItem,
} from "../backup/visibility";
import { fullPathForFolder } from "../storage/metadataStore";
import type { TeleFile } from "../types";
import {
  normalizeFolderFullPath,
  normalizeFolderPath,
  validateFolderName,
} from "./pathUtils";

const DIRECTORY_MIMES = new Set(["inode/directory", "application/x-directory"]);

/** Returns true when a catalog entry represents a virtual folder. */
export function isFolderEntry(file: TeleFile): boolean {
  return DIRECTORY_MIMES.has(file.mime);
}

/** Returns the canonical normalized virtual path for a folder entry. */
export function getFolderFullPath(folder: TeleFile): string {
  return normalizeFolderFullPath(folder.folderPath, folder.name);
}

/** Returns true when `path` equals `parentPath` or lies inside its subtree. */
export function isSameOrDescendantPath(
  path: string,
  parentPath: string
): boolean {
  const normalizedPath = normalizeFolderPath(path);
  const normalizedParentPath = normalizeFolderPath(parentPath);
  if (normalizedParentPath === "/") return true;
  return (
    normalizedPath === normalizedParentPath ||
    normalizedPath.startsWith(`${normalizedParentPath}/`)
  );
}

/** Returns true when a virtual path targets the read-only Backups namespace. */
export function isBackupTargetPath(path: string): boolean {
  const normalized = normalizeFolderPath(path);
  return normalized === BACKUP_ROOT || normalized.startsWith(BACKUP_ROOT_PREFIX);
}

export interface FolderTreeNode {
  id: string;
  name: string;
  path: string;
  parentPath: string;
  children: FolderTreeNode[];
}

/**
 * Builds a sorted, deduplicated hierarchy of active Drive folders (excluding
 * trashed, archived, and read-only backup folders).
 */
export function buildFolderTree(files: readonly TeleFile[]): FolderTreeNode[] {
  const byPath = new Map<string, FolderTreeNode>();

  for (const file of files) {
    if (!isFolderEntry(file) || file.trashed || file.archived || isBackupItem(file)) {
      continue;
    }
    const path = getFolderFullPath(file);
    if (path === "/" || isBackupTargetPath(path)) continue;
    if (!byPath.has(path)) {
      const parentPath = normalizeFolderPath(file.folderPath);
      byPath.set(path, {
        id: file.id,
        name: file.name,
        path,
        parentPath,
        children: [],
      });
    }
  }

  const roots: FolderTreeNode[] = [];
  for (const node of byPath.values()) {
    const parent = node.parentPath !== "/" ? byPath.get(node.parentPath) : undefined;
    if (parent) {
      parent.children.push(node);
    } else {
      roots.push(node);
    }
  }

  const sortRecursive = (nodes: FolderTreeNode[]) => {
    nodes.sort((a, b) =>
      a.name.localeCompare(b.name, undefined, { sensitivity: "base" })
    );
    for (const node of nodes) {
      sortRecursive(node.children);
    }
  };
  sortRecursive(roots);

  return roots;
}

/**
 * Computes invalid folder destination prefixes (any selected folder and its
 * descendants) and the shared direct parent path if all targets live together.
 */
export function getDisallowedMoveTargets(
  files: readonly TeleFile[],
  itemIds: readonly string[]
): {
  disallowedPrefixes: string[];
  currentCommonParent: string | null;
} {
  const idSet = new Set(itemIds);
  const targets = files.filter((f) => idSet.has(f.id));
  const disallowedPrefixes = targets
    .filter(isFolderEntry)
    .map((folder) => getFolderFullPath(folder));

  let currentCommonParent: string | null = null;
  if (targets.length > 0) {
    const firstParent = normalizeFolderPath(targets[0].folderPath);
    const allShareParent = targets.every(
      (item) => normalizeFolderPath(item.folderPath) === firstParent
    );
    if (allShareParent) {
      currentCommonParent = firstParent;
    }
  }

  return { disallowedPrefixes, currentCommonParent };
}

export type RenameResult =
  | {
      ok: true;
      files: TeleFile[];
      renamedFrom: string;
      cleanName: string;
      isFolderRename: boolean;
    }
  | {
      ok: false;
      reason:
        | "not_found"
        | "empty"
        | "slash"
        | "backup_readonly"
        | "already_exists"
        | "no_change";
      name?: string;
    };

/** Pure catalog transformation for renaming a file or folder (shifting descendants). */
export function applyFolderRename(
  allFiles: readonly TeleFile[],
  fileId: string,
  rawNewName: string
): RenameResult {
  const trimmed = rawNewName.trim();
  if (!trimmed) {
    return { ok: false, reason: "empty" };
  }

  const fileToRename = allFiles.find((f) => f.id === fileId);
  if (!fileToRename) {
    return { ok: false, reason: "not_found" };
  }
  if (isBackupItem(fileToRename)) {
    return { ok: false, reason: "backup_readonly", name: fileToRename.name };
  }

  const isFolderRename = isFolderEntry(fileToRename);
  let oldPath = "";
  let newPath = "";
  let cleanNewName = trimmed.normalize("NFC");

  if (isFolderRename) {
    const validation = validateFolderName(rawNewName);
    if (!validation.ok) {
      return { ok: false, reason: validation.reason === "slash" ? "slash" : "empty" };
    }
    cleanNewName = validation.name;
    oldPath = fullPathForFolder(fileToRename);
    newPath = normalizeFolderFullPath(fileToRename.folderPath, cleanNewName);

    if (cleanNewName === fileToRename.name && oldPath === newPath) {
      return { ok: false, reason: "no_change" };
    }

    if (isBackupTargetPath(newPath)) {
      return { ok: false, reason: "backup_readonly", name: cleanNewName };
    }

    const collision = allFiles.some(
      (f) =>
        f.id !== fileId &&
        !f.trashed &&
        !f.archived &&
        isFolderEntry(f) &&
        fullPathForFolder(f) !== oldPath &&
        fullPathForFolder(f) === newPath
    );
    if (collision) {
      return { ok: false, reason: "already_exists", name: cleanNewName };
    }
  } else if (cleanNewName === fileToRename.name) {
    return { ok: false, reason: "no_change" };
  }

  const updatedFiles = allFiles.map((f) => {
    if (isFolderRename) {
      if (isFolderEntry(f) && fullPathForFolder(f) === oldPath) {
        return { ...f, name: cleanNewName };
      }
      const currentPath = normalizeFolderPath(f.folderPath);
      if (currentPath === oldPath) {
        return { ...f, folderPath: newPath };
      }
      if (currentPath.startsWith(`${oldPath}/`)) {
        return { ...f, folderPath: `${newPath}${currentPath.substring(oldPath.length)}` };
      }
      return f;
    }
    if (f.id === fileId) {
      return { ...f, name: cleanNewName };
    }
    return f;
  });

  return {
    ok: true,
    files: updatedFiles,
    renamedFrom: fileToRename.name,
    cleanName: cleanNewName,
    isFolderRename,
  };
}

export type MoveItemsResult =
  | {
      ok: true;
      files: TeleFile[];
      movedCount: number;
      targetPath: string;
    }
  | {
      ok: false;
      reason:
        | "nothing_to_move"
        | "destination_missing"
        | "backup_readonly"
        | "into_itself"
        | "target_conflict"
        | "already_in_folder";
      name?: string;
    };

/**
 * Pure catalog transformation for moving files and/or folders into `targetFolderPath`.
 * Prevents moving into self/descendants, colliding with existing sibling folders,
 * mutating read-only backup paths, or nesting duplicate folder records.
 */
export function applyMoveItems(
  files: readonly TeleFile[],
  fileIds: readonly string[],
  targetFolderPath: string
): MoveItemsResult {
  if (fileIds.length === 0) {
    return { ok: false, reason: "nothing_to_move" };
  }

  const normalizedTargetPath = normalizeFolderPath(targetFolderPath);
  if (isBackupTargetPath(normalizedTargetPath)) {
    return { ok: false, reason: "backup_readonly" };
  }

  const selectedIdSet = new Set(fileIds);
  const selectedFiles = files.filter((f) => selectedIdSet.has(f.id));
  if (selectedFiles.length === 0) {
    return { ok: false, reason: "nothing_to_move" };
  }

  const backupTarget = selectedFiles.find(isBackupItem);
  if (backupTarget) {
    return { ok: false, reason: "backup_readonly", name: backupTarget.name };
  }

  if (normalizedTargetPath !== "/") {
    const targetFolderExists = files.some(
      (f) =>
        isFolderEntry(f) &&
        !f.trashed &&
        !f.archived &&
        getFolderFullPath(f) === normalizedTargetPath
    );
    if (!targetFolderExists) {
      return { ok: false, reason: "destination_missing" };
    }
  }

  const selectedFolders = selectedFiles.filter(isFolderEntry);
  const selectedFolderPaths = selectedFolders.map((folder) => ({
    folder,
    fullPath: getFolderFullPath(folder),
  }));

  for (const { folder, fullPath } of selectedFolderPaths) {
    if (isSameOrDescendantPath(normalizedTargetPath, fullPath)) {
      return { ok: false, reason: "into_itself", name: folder.name };
    }
  }

  const rootSelectedIds = new Set<string>();
  for (const file of selectedFiles) {
    const filePath = isFolderEntry(file)
      ? getFolderFullPath(file)
      : normalizeFolderPath(file.folderPath);
    const isCoveredBySelectedParent = selectedFolderPaths.some(
      ({ folder, fullPath }) =>
        folder.id !== file.id && isSameOrDescendantPath(filePath, fullPath)
    );
    if (!isCoveredBySelectedParent) {
      rootSelectedIds.add(file.id);
    }
  }

  const movedRootFolders = selectedFolders
    .filter((folder) => rootSelectedIds.has(folder.id))
    .map((folder) => {
      const oldFullPath = getFolderFullPath(folder);
      const newFullPath = normalizeFolderFullPath(normalizedTargetPath, folder.name);
      return { folder, oldFullPath, newFullPath };
    });

  // Reject moving a folder into a parent that already has an active folder of the same name.
  const movingRootPaths = new Set(movedRootFolders.map((m) => m.oldFullPath));
  for (const { folder, oldFullPath, newFullPath } of movedRootFolders) {
    if (normalizeFolderPath(folder.folderPath) === normalizedTargetPath) {
      continue;
    }
    const conflictsWithExisting = files.some((f) => {
      if (!isFolderEntry(f) || f.trashed || f.archived || isBackupItem(f)) {
        return false;
      }
      const existingPath = getFolderFullPath(f);
      if (existingPath !== newFullPath) return false;
      for (const movedOld of movingRootPaths) {
        if (isSameOrDescendantPath(existingPath, movedOld)) return false;
      }
      return existingPath !== oldFullPath;
    });
    if (conflictsWithExisting) {
      return { ok: false, reason: "target_conflict", name: folder.name };
    }
  }

  const updatedFiles = files.map((f) => {
    if (rootSelectedIds.has(f.id)) {
      if (normalizeFolderPath(f.folderPath) === normalizedTargetPath) return f;
      return { ...f, folderPath: normalizedTargetPath };
    }

    for (const { oldFullPath, newFullPath } of movedRootFolders) {
      // Shift any duplicate legacy folder entry sharing oldFullPath to the new parent.
      if (isFolderEntry(f) && fullPathForFolder(f) === oldFullPath) {
        if (normalizeFolderPath(f.folderPath) === normalizedTargetPath) return f;
        return { ...f, folderPath: normalizedTargetPath };
      }
      const currentPath = normalizeFolderPath(f.folderPath);
      if (currentPath === oldFullPath) {
        return { ...f, folderPath: newFullPath };
      }
      if (currentPath.startsWith(`${oldFullPath}/`)) {
        return {
          ...f,
          folderPath: `${newFullPath}${currentPath.substring(oldFullPath.length)}`,
        };
      }
    }

    return f;
  });

  const hasChanges = updatedFiles.some((file, index) => file !== files[index]);
  if (!hasChanges) {
    return { ok: false, reason: "already_in_folder" };
  }

  return {
    ok: true,
    files: updatedFiles,
    movedCount: selectedFiles.length,
    targetPath: normalizedTargetPath,
  };
}
