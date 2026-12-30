import { describe, expect, it } from "vitest";
import type { TeleFile } from "../../types";
import { EchoSuppressionRegistry } from "../syncFolder";
import {
  buildSyncPlan,
  shouldHashLocalFile,
  splitRelativePath,
  type LocalSyncFile,
  type SyncManifest,
} from "../syncFolderPlanner";

function makeRemote(overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id: "rem-1",
    name: "report.pdf",
    size: 1000,
    mime: "application/pdf",
    folderPath: "/",
    messageId: 42,
    channelId: "-100123",
    uploadedAt: 1000,
    ...overrides,
  };
}

function makeLocal(overrides: Partial<LocalSyncFile> = {}): LocalSyncFile {
  return {
    absPath: "/Users/alex/TeleDrive/report.pdf",
    relPath: "report.pdf",
    size: 1000,
    mtimeMs: 1000,
    ...overrides,
  };
}

describe("splitRelativePath", () => {
  it("maps root and nested relative paths to TeleDrive folderPaths", () => {
    expect(splitRelativePath("photo.jpg")).toEqual({ folderPath: "/", fileName: "photo.jpg" });
    expect(splitRelativePath("Docs/2026/report.pdf")).toEqual({
      folderPath: "/Docs/2026",
      fileName: "report.pdf",
    });
  });
});

describe("buildSyncPlan", () => {
  const fixedNow = new Date("2026-12-30T10:00:00Z");

  it("queues new local uploads and new remote downloads in two-way mode", () => {
    const plan = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "local-only.txt", absPath: "/root/local-only.txt" })],
      remoteFiles: [makeRemote({ id: "rem-2", name: "remote-only.png", folderPath: "/Photos" })],
      manifest: {},
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(1);
    expect(plan.uploads[0].relPath).toBe("local-only.txt");
    expect(plan.uploads[0].reason).toBe("new-local");

    expect(plan.downloads).toHaveLength(1);
    expect(plan.downloads[0].targetRelPath).toBe("Photos/remote-only.png");
    expect(plan.downloads[0].reason).toBe("new-remote");
  });

  it("never downloads files in upload-only mode", () => {
    const plan = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "notes.md", absPath: "/root/notes.md" })],
      remoteFiles: [makeRemote({ id: "rem-2", name: "remote.png" })],
      manifest: {},
      direction: "upload-only",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(1);
    expect(plan.downloads).toHaveLength(0);
  });

  it("adopts unmanifested matching files instead of re-uploading", () => {
    const plan = buildSyncPlan({
      localFiles: [makeLocal({ size: 2048, hash: "abc" })],
      remoteFiles: [makeRemote({ size: 2048, hash: "abc" })],
      manifest: {},
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.adopted).toHaveLength(1);
    expect(plan.uploads).toHaveLength(0);
    expect(plan.downloads).toHaveLength(0);
    expect(plan.conflicts).toHaveLength(0);
  });

  it("creates a non-destructive remote conflict copy when both sides changed", () => {
    const manifest: SyncManifest = {
      "report.pdf": {
        relPath: "report.pdf",
        size: 1000,
        mtimeMs: 1000,
        hash: "orig",
        remoteId: "rem-1",
        remoteMessageId: 42,
        syncedAt: 1000,
      },
    };

    const plan = buildSyncPlan({
      localFiles: [makeLocal({ size: 1200, mtimeMs: 9000, hash: "local-new" })],
      remoteFiles: [makeRemote({ size: 1300, messageId: 99, hash: "remote-new" })],
      manifest,
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(0);
    expect(plan.conflicts).toHaveLength(1);
    expect(plan.conflicts[0].conflictRelPath).toBe("report (conflict 2026-12-30).pdf");
    expect(plan.downloads).toHaveLength(1);
    expect(plan.downloads[0].targetRelPath).toBe("report (conflict 2026-12-30).pdf");
    expect(plan.downloads[0].reason).toBe("conflict-remote-copy");
  });

  it("uploads local edits and downloads remote edits independently", () => {
    const manifest: SyncManifest = {
      "a.txt": {
        relPath: "a.txt",
        size: 10,
        mtimeMs: 1000,
        remoteId: "rem-a",
        remoteMessageId: 1,
        syncedAt: 1000,
      },
      "b.txt": {
        relPath: "b.txt",
        size: 20,
        mtimeMs: 1000,
        remoteId: "rem-b",
        remoteMessageId: 2,
        syncedAt: 1000,
      },
    };

    const plan = buildSyncPlan({
      localFiles: [
        makeLocal({ relPath: "a.txt", absPath: "/root/a.txt", size: 15, mtimeMs: 5000 }),
        makeLocal({ relPath: "b.txt", absPath: "/root/b.txt", size: 20, mtimeMs: 1000 }),
      ],
      remoteFiles: [
        makeRemote({ id: "rem-a", name: "a.txt", size: 10, messageId: 1 }),
        makeRemote({ id: "rem-b", name: "b.txt", size: 25, messageId: 9 }),
      ],
      manifest,
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads.map((u) => u.relPath)).toEqual(["a.txt"]);
    expect(plan.uploads[0].replacesRemoteId).toBe("rem-a");
    expect(plan.downloads.map((d) => d.targetRelPath)).toEqual(["b.txt"]);
    expect(plan.downloads[0].reason).toBe("modified-remote");
  });

  it("skips previously-synced items deleted on either side (zero auto-delete)", () => {
    const manifest: SyncManifest = {
      "deleted-locally.txt": {
        relPath: "deleted-locally.txt",
        size: 10,
        mtimeMs: 1000,
        remoteId: "rem-1",
        remoteMessageId: 1,
        syncedAt: 1000,
      },
      "deleted-remotely.txt": {
        relPath: "deleted-remotely.txt",
        size: 10,
        mtimeMs: 1000,
        remoteId: "rem-2",
        remoteMessageId: 2,
        syncedAt: 1000,
      },
    };

    const plan = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "deleted-remotely.txt", absPath: "/root/deleted-remotely.txt", size: 10 })],
      remoteFiles: [makeRemote({ id: "rem-1", name: "deleted-locally.txt", size: 10, messageId: 1 })],
      manifest,
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(0);
    expect(plan.downloads).toHaveLength(0);
    expect(plan.skippedDeletes).toBe(2);
  });

  it("suppresses echo events for files just written by the engine", () => {
    const echo = new EchoSuppressionRegistry(5000);
    echo.markWritten("echo.txt", 100, fixedNow.getTime() - 1000);

    const plan = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "echo.txt", absPath: "/root/echo.txt", size: 100 })],
      remoteFiles: [],
      manifest: {},
      direction: "two-way",
      echoRegistry: echo,
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(0);
  });

  it("ignores OS junk, temp files, trashed, archived, and backup entries", () => {
    const plan = buildSyncPlan({
      localFiles: [
        makeLocal({ relPath: ".DS_Store", absPath: "/root/.DS_Store" }),
        makeLocal({ relPath: "file.teledrive-tmp", absPath: "/root/file.teledrive-tmp" }),
      ],
      remoteFiles: [
        makeRemote({ id: "t1", name: "trash.txt", trashed: true }),
        makeRemote({ id: "a1", name: "arch.txt", archived: true }),
        makeRemote({ id: "d1", name: "Docs", mime: "inode/directory" }),
      ],
      manifest: {},
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(0);
    expect(plan.downloads).toHaveLength(0);
  });

  it("propagates deletions to recoverable trash only when syncDeletes is opted in", () => {
    const manifest: SyncManifest = {
      "deleted-locally.txt": {
        relPath: "deleted-locally.txt",
        size: 10,
        mtimeMs: 1000,
        remoteId: "rem-1",
        remoteMessageId: 1,
        syncedAt: 1000,
      },
      "deleted-remotely.txt": {
        relPath: "deleted-remotely.txt",
        size: 10,
        mtimeMs: 1000,
        remoteId: "rem-2",
        remoteMessageId: 2,
        syncedAt: 1000,
      },
    };

    const twoWay = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "deleted-remotely.txt", absPath: "/root/deleted-remotely.txt", size: 10 })],
      remoteFiles: [makeRemote({ id: "rem-1", name: "deleted-locally.txt", size: 10, messageId: 1 })],
      manifest,
      direction: "two-way",
      syncDeletes: true,
      now: fixedNow,
    });

    expect(twoWay.trashRemote.map((t) => t.relPath)).toEqual(["deleted-locally.txt"]);
    expect(twoWay.trashLocal.map((t) => t.relPath)).toEqual(["deleted-remotely.txt"]);
    expect(twoWay.skippedDeletes).toBe(0);

    const uploadOnly = buildSyncPlan({
      localFiles: [makeLocal({ relPath: "deleted-remotely.txt", absPath: "/root/deleted-remotely.txt", size: 10 })],
      remoteFiles: [makeRemote({ id: "rem-1", name: "deleted-locally.txt", size: 10, messageId: 1 })],
      manifest,
      direction: "upload-only",
      syncDeletes: true,
      now: fixedNow,
    });

    expect(uploadOnly.trashRemote.map((t) => t.relPath)).toEqual(["deleted-locally.txt"]);
    expect(uploadOnly.trashLocal).toHaveLength(0);
    expect(uploadOnly.skippedDeletes).toBe(1);
  });

  it("identifies same-size hash candidates accurately", () => {
    const prior = {
      relPath: "a.txt",
      size: 100,
      mtimeMs: 1000,
      hash: "sha-old",
      remoteId: "r1",
      remoteMessageId: 1,
      syncedAt: 1000,
    };

    // Same size + drifted mtime + manifest hash => verify content hash.
    expect(shouldHashLocalFile(makeLocal({ size: 100, mtimeMs: 9000 }), prior, undefined)).toBe(true);
    // Same size + unchanged mtime => skip hashing.
    expect(shouldHashLocalFile(makeLocal({ size: 100, mtimeMs: 1200 }), prior, undefined)).toBe(false);
    // Different size => already dirty, skip hashing.
    expect(shouldHashLocalFile(makeLocal({ size: 101, mtimeMs: 9000 }), prior, undefined)).toBe(false);
    // Unmanifested same-size file vs hashed remote => verify before adopting.
    expect(
      shouldHashLocalFile(makeLocal({ size: 100 }), undefined, makeRemote({ size: 100, hash: "sha-r" }))
    ).toBe(true);
  });

  it("avoids false upload when same-size mtime drift has matching SHA-256", () => {
    const manifest: SyncManifest = {
      "report.pdf": {
        relPath: "report.pdf",
        size: 1000,
        mtimeMs: 1000,
        hash: "same-sha",
        remoteId: "rem-1",
        remoteMessageId: 42,
        syncedAt: 1000,
      },
    };

    const plan = buildSyncPlan({
      localFiles: [makeLocal({ size: 1000, mtimeMs: 99999, hash: "same-sha" })],
      remoteFiles: [makeRemote({ size: 1000, messageId: 42, hash: "same-sha" })],
      manifest,
      direction: "two-way",
      now: fixedNow,
    });

    expect(plan.uploads).toHaveLength(0);
    expect(plan.downloads).toHaveLength(0);
    expect(plan.conflicts).toHaveLength(0);
  });
});
