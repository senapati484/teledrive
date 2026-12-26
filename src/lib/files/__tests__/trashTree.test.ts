import { describe, expect, it } from "vitest";
import type { TeleFile } from "@/lib/types";
import {
  buildTrashTree,
  collectTrashContainerKeys,
  filterTrashItems,
  flattenTrashTree,
} from "../trashTree";

function makeFile(overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id: overrides.id ?? "file-1",
    name: overrides.name ?? "doc.pdf",
    size: overrides.size ?? 1024,
    mime: overrides.mime ?? "application/pdf",
    folderPath: overrides.folderPath ?? "/",
    messageId: overrides.messageId ?? 1,
    channelId: "-100123",
    uploadedAt: overrides.uploadedAt ?? 1_700_000_000_000,
    trashed: overrides.trashed ?? false,
    archived: overrides.archived ?? false,
    starred: overrides.starred ?? false,
  };
}

function makeFolder(overrides: Partial<TeleFile> = {}): TeleFile {
  return makeFile({
    mime: "inode/directory",
    size: 0,
    ...overrides,
  });
}

describe("filterTrashItems (#253)", () => {
  it("includes trashed Device Backup files and folders alongside normal trashed items", () => {
    const items: TeleFile[] = [
      makeFile({ id: "normal-active", folderPath: "/Docs", trashed: false }),
      makeFile({ id: "normal-trash", folderPath: "/Docs", trashed: true }),
      makeFile({
        id: "backup-active",
        name: "keep.png",
        folderPath: "/TeleDrive Backups/TeleDrive Desktop on Windows (windows)",
        trashed: false,
      }),
      makeFile({
        id: "backup-trash",
        name: "deleted.png",
        folderPath: "/TeleDrive Backups/TeleDrive Desktop on Windows (windows)",
        trashed: true,
      }),
      makeFolder({
        id: "backup-folder-trash",
        name: "OldBackup",
        folderPath: "/TeleDrive Backups",
        trashed: true,
      }),
    ];

    const trashed = filterTrashItems(items);
    expect(trashed.map((i) => i.id)).toEqual([
      "normal-trash",
      "backup-trash",
      "backup-folder-trash",
    ]);
  });
});

describe("buildTrashTree (#242 item 2 + #253)", () => {
  it("nests trashed files inside their real trashed parent folder and tracks subtree stats", () => {
    const folder = makeFolder({ id: "f-proj", name: "Project", folderPath: "/", trashed: true });
    const sub = makeFolder({ id: "f-src", name: "src", folderPath: "/Project", trashed: true });
    const a = makeFile({ id: "a", name: "app.ts", folderPath: "/Project/src", size: 300, trashed: true });
    const b = makeFile({ id: "b", name: "README.md", folderPath: "/Project", size: 100, trashed: true });
    const rootFile = makeFile({ id: "r", name: "solo.txt", folderPath: "/", size: 50, trashed: true });

    const roots = buildTrashTree([a, rootFile, sub, b, folder]);
    expect(roots.map((n) => n.name)).toEqual(["Project", "solo.txt"]);

    const projectNode = roots[0];
    expect(projectNode.kind).toBe("folder");
    expect(projectNode.isVirtual).toBe(false);
    expect(projectNode.fileCount).toBe(2);
    expect(projectNode.totalSize).toBe(400);
    expect(new Set(projectNode.descendantIds)).toEqual(new Set(["f-proj", "f-src", "a", "b"]));
    expect(projectNode.children.map((n) => n.name)).toEqual(["src", "README.md"]);
    expect(projectNode.children[0].children.map((n) => n.name)).toEqual(["app.ts"]);
  });

  it("wraps orphaned deleted backup files in virtual original-folder groups", () => {
    const deletedBackupFile = makeFile({
      id: "bk-1",
      name: "photo.jpg",
      folderPath: "/TeleDrive Backups/TeleDrive Desktop on Windows (windows)",
      size: 4096,
      trashed: true,
    });

    const roots = buildTrashTree([deletedBackupFile]);
    expect(roots).toHaveLength(1);
    expect(roots[0].kind).toBe("group");
    expect(roots[0].isVirtual).toBe(true);
    expect(roots[0].name).toBe("TeleDrive Backups");
    expect(roots[0].isBackup).toBe(true);
    expect(roots[0].descendantIds).toEqual(["bk-1"]);
    expect(roots[0].fileCount).toBe(1);
    expect(roots[0].totalSize).toBe(4096);

    const deviceGroup = roots[0].children[0];
    expect(deviceGroup.kind).toBe("group");
    expect(deviceGroup.name).toBe("TeleDrive Desktop on Windows (windows)");
    expect(deviceGroup.isBackup).toBe(true);
    expect(deviceGroup.children[0].file?.id).toBe("bk-1");
    expect(deviceGroup.children[0].isBackup).toBe(true);
  });

  it("flattens expanded and collapsed tree nodes cleanly", () => {
    const folder = makeFolder({ id: "f1", name: "Docs", folderPath: "/", trashed: true });
    const file = makeFile({ id: "a", name: "notes.txt", folderPath: "/Docs", trashed: true });

    const roots = buildTrashTree([folder, file]);
    const containerKeys = collectTrashContainerKeys(roots);
    expect(containerKeys).toEqual(["folder:f1"]);

    const expandedRows = flattenTrashTree(roots, new Set());
    expect(expandedRows.map((r) => `${r.depth}:${r.node.name}`)).toEqual(["0:Docs", "1:notes.txt"]);

    const collapsedRows = flattenTrashTree(roots, new Set(["folder:f1"]));
    expect(collapsedRows.map((r) => `${r.depth}:${r.node.name}`)).toEqual(["0:Docs"]);
  });

  it("supports duplicate trashed folder entries at the same path without losing their IDs", () => {
    const dupA = makeFolder({ id: "dup-a", name: "Photos", folderPath: "/", trashed: true });
    const dupB = makeFolder({ id: "dup-b", name: "Photos", folderPath: "/", trashed: true });
    const pic = makeFile({ id: "pic-1", name: "cat.jpg", folderPath: "/Photos", size: 2048, trashed: true });

    const roots = buildTrashTree([dupA, dupB, pic]);
    expect(roots).toHaveLength(1);
    expect(new Set(roots[0].descendantIds)).toEqual(new Set(["dup-a", "dup-b", "pic-1"]));
  });
});
