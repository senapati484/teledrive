import { BACKUP_ROOT, BACKUP_ROOT_PREFIX, isBackupItem } from "../backup/visibility";
import type { TeleFile } from "../types";
import { normalizeFolderFullPath, normalizeFolderPath } from "./pathUtils";

const DIRECTORY_MIMES = new Set(["inode/directory", "application/x-directory"]);

function isDirEntry(file: TeleFile): boolean {
  return DIRECTORY_MIMES.has(file.mime);
}

/**
 * Returns every trashed item in the catalog, including deleted backup files
 * and folders so the Trash view always matches the Trash badge count and
 * Empty Trash scope.
 */
export function filterTrashItems(files: readonly TeleFile[]): TeleFile[] {
  return files.filter((file) => Boolean(file.trashed));
}

export interface TrashTreeNode {
  /** Stable unique key for rendering and expand/collapse state. */
  key: string;
  /** Real trashed folder, real trashed file, or virtual original-path group. */
  kind: "folder" | "group" | "file";
  name: string;
  /** Normalized virtual path of this node (e.g. "/Docs" or "/TeleDrive Backups/Win/a.jpg"). */
  path: string;
  /** Underlying catalog item for real trashed files/folders; absent for virtual groups. */
  file?: TeleFile;
  /** Child nodes for folders and virtual path groups. */
  children: TrashTreeNode[];
  /** All real trashed item IDs represented inside this subtree (including self when real). */
  descendantIds: string[];
  /** Number of real trashed files (non-folders) inside this node/subtree. */
  fileCount: number;
  /** Sum of byte sizes of real trashed files inside this node/subtree. */
  totalSize: number;
  /** True when the node lies under the Device Backup namespace. */
  isBackup: boolean;
  /** True for virtual container groups synthesized to show original location of orphaned trashed items. */
  isVirtual: boolean;
}

const nameCollator = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });

function compareNodes(a: TrashTreeNode, b: TrashTreeNode, sortBy: string): number {
  const aIsContainer = a.kind !== "file";
  const bIsContainer = b.kind !== "file";
  if (aIsContainer && !bIsContainer) return -1;
  if (!aIsContainer && bIsContainer) return 1;

  const timeOf = (n: TrashTreeNode) =>
    n.file ? n.file.lastOpenedAt || n.file.uploadedAt || 0 : 0;

  switch (sortBy) {
    case "name_desc":
      return nameCollator.compare(b.name, a.name);
    case "date_asc":
      return timeOf(a) - timeOf(b) || nameCollator.compare(a.name, b.name);
    case "date_desc":
      return timeOf(b) - timeOf(a) || nameCollator.compare(a.name, b.name);
    case "size_asc":
      return a.totalSize - b.totalSize || nameCollator.compare(a.name, b.name);
    case "size_desc":
      return b.totalSize - a.totalSize || nameCollator.compare(a.name, b.name);
    case "name_asc":
    default:
      return nameCollator.compare(a.name, b.name);
  }
}

function getOrCreateGroup(
  containerMap: Map<string, TrashTreeNode>,
  parentChildren: (path: string) => TrashTreeNode[],
  rawPath: string
): TrashTreeNode | null {
  const normalized = normalizeFolderPath(rawPath);
  if (normalized === "/") return null;

  const existing = containerMap.get(normalized);
  if (existing) return existing;

  const segments = normalized.split("/").filter(Boolean);
  let currentPath = "";
  let parentNode: TrashTreeNode | null = null;

  for (const segment of segments) {
    const parentPath = currentPath || "/";
    currentPath = `${currentPath}/${segment}`;
    let node = containerMap.get(currentPath);
    if (!node) {
      node = {
        key: `group:${currentPath}`,
        kind: "group",
        name: segment,
        path: currentPath,
        children: [],
        descendantIds: [],
        fileCount: 0,
        totalSize: 0,
        isBackup: currentPath === BACKUP_ROOT || currentPath.startsWith(BACKUP_ROOT_PREFIX),
        isVirtual: true,
      };
      containerMap.set(currentPath, node);
      const targetList = parentNode ? parentNode.children : parentChildren(parentPath);
      targetList.push(node);
    }
    parentNode = node;
  }

  return parentNode;
}

/**
 * Organizes trashed files and folders into a collapsible tree preserving each
 * item's original virtual folder path.
 *
 * - Real trashed folders hold any trashed descendants underneath them.
 * - Orphaned trashed items whose parent folders are still active (for example,
 *   a single deleted file inside `/TeleDrive Backups/...`) are nested under
 *   virtual container groups so their original location stays obvious.
 */
export function buildTrashTree(
  trashedItems: readonly TeleFile[],
  sortBy = "name_asc"
): TrashTreeNode[] {
  const roots: TrashTreeNode[] = [];
  const containerMap = new Map<string, TrashTreeNode>();

  const folders: TeleFile[] = [];
  const files: TeleFile[] = [];
  for (const item of trashedItems) {
    if (isDirEntry(item)) {
      folders.push(item);
    } else {
      files.push(item);
    }
  }

  // Sort folders shallow-first so real trashed parents are registered before
  // nested trashed subfolders attach to them.
  folders.sort((a, b) => {
    const pathA = normalizeFolderFullPath(a.folderPath, a.name);
    const pathB = normalizeFolderFullPath(b.folderPath, b.name);
    const depthDiff = pathA.split("/").length - pathB.split("/").length;
    if (depthDiff !== 0) return depthDiff;
    return nameCollator.compare(pathA, pathB);
  });

  const getRootBucket = () => roots;

  for (const folder of folders) {
    const fullPath = normalizeFolderFullPath(folder.folderPath, folder.name);
    const existing = containerMap.get(fullPath);
    if (existing && existing.kind === "folder") {
      // Duplicate folder metadata entry at the same path — keep the first node
      // visible and still track its ID so bulk restore/delete stays accurate.
      existing.descendantIds.push(folder.id);
      continue;
    }

    const folderNode: TrashTreeNode = {
      key: `folder:${folder.id}`,
      kind: "folder",
      name: folder.name,
      path: fullPath,
      file: folder,
      children: existing ? existing.children : [],
      descendantIds: [folder.id],
      fileCount: 0,
      totalSize: 0,
      isBackup: isBackupItem(folder),
      isVirtual: false,
    };

    const parentPath = normalizeFolderPath(folder.folderPath);
    if (parentPath === "/") {
      roots.push(folderNode);
    } else {
      const parent = getOrCreateGroup(containerMap, getRootBucket, parentPath);
      if (parent) {
        parent.children.push(folderNode);
      } else {
        roots.push(folderNode);
      }
    }
    containerMap.set(fullPath, folderNode);
  }

  for (const file of files) {
    const parentPath = normalizeFolderPath(file.folderPath);
    const fullPath = normalizeFolderFullPath(parentPath, file.name);
    const fileNode: TrashTreeNode = {
      key: `file:${file.id}`,
      kind: "file",
      name: file.name,
      path: fullPath,
      file,
      children: [],
      descendantIds: [file.id],
      fileCount: 1,
      totalSize: Math.max(0, Number(file.size) || 0),
      isBackup: isBackupItem(file),
      isVirtual: false,
    };

    if (parentPath === "/") {
      roots.push(fileNode);
    } else {
      const parent = getOrCreateGroup(containerMap, getRootBucket, parentPath);
      if (parent) {
        parent.children.push(fileNode);
      } else {
        roots.push(fileNode);
      }
    }
  }

  const finalize = (nodes: TrashTreeNode[]): { ids: string[]; files: number; size: number } => {
    let totalFiles = 0;
    let totalSize = 0;
    const allIds: string[] = [];

    for (const node of nodes) {
      if (node.kind === "file") {
        totalFiles += 1;
        totalSize += node.totalSize;
        allIds.push(node.file!.id);
        continue;
      }

      const childStats = finalize(node.children);
      node.fileCount = childStats.files;
      node.totalSize = childStats.size;
      const mergedIds = new Set<string>(node.descendantIds);
      for (const id of childStats.ids) mergedIds.add(id);
      node.descendantIds = Array.from(mergedIds);

      totalFiles += node.fileCount;
      totalSize += node.totalSize;
      for (const id of node.descendantIds) allIds.push(id);
    }

    nodes.sort((a, b) => compareNodes(a, b, sortBy));
    return { ids: allIds, files: totalFiles, size: totalSize };
  };

  finalize(roots);
  return roots;
}

/** Collects every collapsible folder/group key in the tree (used for default expansion and Expand All). */
export function collectTrashContainerKeys(nodes: readonly TrashTreeNode[]): string[] {
  const keys: string[] = [];
  const walk = (list: readonly TrashTreeNode[]) => {
    for (const node of list) {
      if (node.kind !== "file") {
        keys.push(node.key);
        if (node.children.length > 0) walk(node.children);
      }
    }
  };
  walk(nodes);
  return keys;
}

/** Flattens visible tree rows according to the set of collapsed container keys. */
export interface FlattenedTrashRow {
  node: TrashTreeNode;
  depth: number;
  expanded: boolean;
}

export function flattenTrashTree(
  roots: readonly TrashTreeNode[],
  collapsedKeys: ReadonlySet<string>
): FlattenedTrashRow[] {
  const rows: FlattenedTrashRow[] = [];
  const walk = (nodes: readonly TrashTreeNode[], depth: number) => {
    for (const node of nodes) {
      const expanded = node.kind === "file" ? false : !collapsedKeys.has(node.key);
      rows.push({ node, depth, expanded });
      if (node.kind !== "file" && expanded && node.children.length > 0) {
        walk(node.children, depth + 1);
      }
    }
  };
  walk(roots, 0);
  return rows;
}
