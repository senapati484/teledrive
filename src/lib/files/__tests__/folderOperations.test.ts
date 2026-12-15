import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import {
  applyFolderRename,
  applyMoveItems,
  buildFolderTree,
  getDisallowedMoveTargets,
  isSameOrDescendantPath,
} from "../folderOperations";
import type { TeleFile } from "../../types";

function makeFolder(
  id: string,
  name: string,
  folderPath = "/",
  overrides: Partial<TeleFile> = {}
): TeleFile {
  return {
    id,
    name,
    size: 0,
    mime: "inode/directory",
    folderPath,
    messageId: 0,
    channelId: "-100123",
    uploadedAt: 1_700_000_000_000,
    starred: false,
    trashed: false,
    ...overrides,
  };
}

function makeFile(
  id: string,
  name: string,
  folderPath = "/",
  overrides: Partial<TeleFile> = {}
): TeleFile {
  return {
    id,
    name,
    size: 1024,
    mime: "text/plain",
    folderPath,
    messageId: 100,
    channelId: "-100123",
    uploadedAt: 1_700_000_000_000,
    starred: false,
    trashed: false,
    ...overrides,
  };
}

describe("buildFolderTree", () => {
  it("builds a sorted hierarchy while excluding trashed, archived, and backup folders", () => {
    const files: TeleFile[] = [
      makeFolder("f_z", "Work", "/"),
      makeFolder("f_a", "Archive", "/"),
      makeFolder("f_sub", "2026", "/Work"),
      makeFolder("f_dup", "Work", "/"),
      makeFolder("f_trashed", "Old", "/", { trashed: true }),
      makeFolder("f_arch", "Cold", "/", { archived: true }),
      makeFolder("f_bak_root", "TeleDrive Backups", "/"),
      makeFolder("f_bak_dev", "Mac", "/TeleDrive Backups"),
    ];

    const tree = buildFolderTree(files);
    expect(tree.map((n) => n.name)).toEqual(["Archive", "Work"]);
    expect(tree[1].children.map((n) => n.path)).toEqual(["/Work/2026"]);
  });
});

describe("getDisallowedMoveTargets", () => {
  it("marks selected folders as disallowed prefixes and detects shared parent", () => {
    const files = [
      makeFolder("f1", "Work", "/"),
      makeFolder("f2", "Sub", "/Work"),
      makeFile("file1", "notes.txt", "/Work"),
      makeFile("file2", "todo.txt", "/Work"),
    ];

    const res = getDisallowedMoveTargets(files, ["f1", "file1"]);
    expect(res.disallowedPrefixes).toEqual(["/Work"]);
    expect(res.currentCommonParent).toBeNull();

    const sameParent = getDisallowedMoveTargets(files, ["file1", "file2"]);
    expect(sameParent.disallowedPrefixes).toEqual([]);
    expect(sameParent.currentCommonParent).toBe("/Work");
  });
});

describe("applyFolderRename", () => {
  it("renames folder and shifts direct and nested children paths", () => {
    const files = [
      makeFolder("f1", "Projects", "/"),
      makeFolder("f2", "Web", "/Projects"),
      makeFile("a", "spec.md", "/Projects"),
      makeFile("b", "app.ts", "/Projects/Web"),
      makeFile("c", "other.txt", "/Other"),
    ];

    const res = applyFolderRename(files, "f1", "Work");
    expect(res.ok).toBe(true);
    if (!res.ok) return;

    expect(res.files.find((f) => f.id === "f1")?.name).toBe("Work");
    expect(res.files.find((f) => f.id === "f2")?.folderPath).toBe("/Work");
    expect(res.files.find((f) => f.id === "a")?.folderPath).toBe("/Work");
    expect(res.files.find((f) => f.id === "b")?.folderPath).toBe("/Work/Web");
    expect(res.files.find((f) => f.id === "c")?.folderPath).toBe("/Other");
  });

  it("rejects renaming into an existing sibling folder name", () => {
    const files = [
      makeFolder("f1", "Drafts", "/"),
      makeFolder("f2", "Final", "/"),
    ];
    const res = applyFolderRename(files, "f1", "Final");
    expect(res).toEqual({ ok: false, reason: "already_exists", name: "Final" });
  });

  it("rejects renaming read-only backup folders", () => {
    const files = [makeFolder("f1", "Mac", "/TeleDrive Backups")];
    const res = applyFolderRename(files, "f1", "Laptop");
    expect(res.ok).toBe(false);
    if (!res.ok) expect(res.reason).toBe("backup_readonly");
  });
});

describe("applyMoveItems", () => {
  it("moves multiple files and nested folders into destination cleanly", () => {
    const files = [
      makeFolder("f_dest", "Archive", "/"),
      makeFolder("f_src", "Photos", "/"),
      makeFolder("f_sub", "Trip", "/Photos"),
      makeFile("file1", "pic.jpg", "/Photos/Trip"),
      makeFile("file2", "doc.pdf", "/"),
    ];

    // Both parent folder and child file selected -> child shouldn't double-shift
    const res = applyMoveItems(files, ["f_src", "file1", "file2"], "/Archive");
    expect(res.ok).toBe(true);
    if (!res.ok) return;

    expect(res.files.find((f) => f.id === "f_src")?.folderPath).toBe("/Archive");
    expect(res.files.find((f) => f.id === "f_sub")?.folderPath).toBe("/Archive/Photos");
    expect(res.files.find((f) => f.id === "file1")?.folderPath).toBe("/Archive/Photos/Trip");
    expect(res.files.find((f) => f.id === "file2")?.folderPath).toBe("/Archive");
  });

  it("shifts legacy duplicate folder records to target parent instead of nesting twice", () => {
    const files = [
      makeFolder("f_dest", "Archive", "/"),
      makeFolder("f_src_1", "Photos", "/"),
      makeFolder("f_src_2", "Photos", "/"),
      makeFile("file1", "pic.jpg", "/Photos"),
    ];

    const res = applyMoveItems(files, ["f_src_1"], "/Archive");
    expect(res.ok).toBe(true);
    if (!res.ok) return;

    expect(res.files.find((f) => f.id === "f_src_1")?.folderPath).toBe("/Archive");
    expect(res.files.find((f) => f.id === "f_src_2")?.folderPath).toBe("/Archive");
    expect(res.files.find((f) => f.id === "file1")?.folderPath).toBe("/Archive/Photos");
  });

  it("rejects moving a folder into itself or a descendant", () => {
    const files = [
      makeFolder("f1", "Work", "/"),
      makeFolder("f2", "Sub", "/Work"),
    ];
    const selfMove = applyMoveItems(files, ["f1"], "/Work");
    expect(selfMove).toEqual({ ok: false, reason: "into_itself", name: "Work" });

    const descMove = applyMoveItems(files, ["f1"], "/Work/Sub");
    expect(descMove).toEqual({ ok: false, reason: "into_itself", name: "Work" });
  });

  it("rejects moving a folder when target already contains an active folder with the same name", () => {
    const files = [
      makeFolder("f1", "Notes", "/"),
      makeFolder("f2", "Work", "/"),
      makeFolder("f3", "Notes", "/Work"),
    ];
    const res = applyMoveItems(files, ["f1"], "/Work");
    expect(res).toEqual({ ok: false, reason: "target_conflict", name: "Notes" });
  });

  it("rejects moving backup items or moving into backup paths", () => {
    const files = [
      makeFolder("f_bak", "Mac", "/TeleDrive Backups"),
      makeFile("f_doc", "doc.txt", "/"),
    ];
    expect(applyMoveItems(files, ["f_bak"], "/").ok).toBe(false);
    expect(applyMoveItems(files, ["f_doc"], "/TeleDrive Backups").ok).toBe(false);
  });

  it("does not confuse sibling folders sharing a name prefix (/Work vs /Work2)", () => {
    expect(isSameOrDescendantPath("/Work2", "/Work")).toBe(false);
    expect(isSameOrDescendantPath("/Work2/Sub", "/Work")).toBe(false);
    expect(isSameOrDescendantPath("/Work/Sub", "/Work")).toBe(true);

    const files = [
      makeFolder("f1", "Work", "/"),
      makeFolder("f2", "Work2", "/"),
    ];
    const res = applyMoveItems(files, ["f1"], "/Work2");
    expect(res.ok).toBe(true);
    if (!res.ok) return;
    expect(res.files.find((f) => f.id === "f1")?.folderPath).toBe("/Work2");
  });

  it("handles Unicode NFC/NFD folder names and 1000+ file libraries cleanly", () => {
    const nfdName = "Cafe\u0301"; // decomposed e + combining acute
    const nfcName = "Café";
    const files: TeleFile[] = [
      makeFolder("f_nfc", nfcName, "/"),
      makeFolder("f_other", "Target", "/"),
    ];
    for (let i = 0; i < 1000; i++) {
      const parent = i % 10 === 0 ? `/${nfcName}` : "/Target";
      files.push(makeFile(`file_${i}`, `item_${i}.dat`, parent));
    }

    // Sibling collision must detect NFD vs NFC equivalence
    const renameConflict = applyFolderRename(files, "f_other", nfdName);
    expect(renameConflict).toEqual({
      ok: false,
      reason: "already_exists",
      name: nfcName,
    });

    const start = performance.now();
    const tree = buildFolderTree(files);
    const moved = applyMoveItems(files, ["f_nfc"], "/Target");
    const elapsedMs = performance.now() - start;

    expect(tree.map((n) => n.name)).toEqual([nfcName, "Target"]);
    expect(moved.ok).toBe(true);
    expect(elapsedMs).toBeLessThan(100);
  });
});

function findRepoRoot(startDir: string): string {
  for (const seed of [startDir, process.cwd()]) {
    let dir = path.resolve(seed);
    while (dir) {
      if (fs.existsSync(path.join(dir, "src", "components", "files", "FileBrowser.tsx"))) {
        return dir;
      }
      const parent = path.dirname(dir);
      if (parent === dir) break;
      dir = parent;
    }
  }
  return process.cwd();
}

describe("FileBrowser folder management UI wiring", () => {
  it("wires Move to and New folder controls across desktop, list, bulk bar, and mobile menus", () => {
    const repoRoot = findRepoRoot(fileURLToPath(new URL(".", import.meta.url)));
    const fileBrowserPath = path.join(
      repoRoot,
      "src",
      "components",
      "files",
      "FileBrowser.tsx"
    );
    const src = fs.readFileSync(fileBrowserPath, "utf8");

    expect(src).toContain("<MoveToDialog");
    expect(src).toContain("handleBulkMove");
    expect(src).toContain('t("browser.emptyState.newFolder")');
    expect(src).toContain('t("menu.moveTo")');
    expect(src).toContain("onMoveTo={mode !== \"backups\" ? openMoveDialog : undefined}");
  });
});
