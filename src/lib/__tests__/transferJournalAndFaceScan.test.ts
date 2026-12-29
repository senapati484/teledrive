import { describe, it, expect, beforeEach } from "vitest";
import {
  clearFinishedJournalEntries,
  getTransferJournal,
  hydrateTransferJournal,
  removeJournalEntry,
  resetTransferJournalForTests,
  syncBackupToJournal,
  syncUploadsToJournal,
} from "../upload/transferJournal";
import {
  clearUploadCheckpoint,
  saveUploadCheckpoint,
} from "../upload/uploadCheckpoints";
import { isPhotoCandidateForFaces } from "../faces/scanController";
import type { TeleFile } from "../types";

function makeTeleFile(overrides: Partial<TeleFile> = {}): TeleFile {
  return {
    id: "f1",
    name: "photo.jpg",
    size: 1024,
    mime: "image/jpeg",
    folderPath: "/",
    messageId: 101,
    channelId: "-100123",
    uploadedAt: Date.now(),
    starred: false,
    trashed: false,
    ...overrides,
  };
}

describe("transferJournal", () => {
  beforeEach(() => {
    resetTransferJournalForTests();
    clearUploadCheckpoint("cp_test_1");
  });

  it("marks active uploads and running backups as interrupted on hydrate after app kill", () => {
    syncUploadsToJournal([
      {
        id: "u1",
        name: "video.mp4",
        size: 50_000_000,
        folderPath: "/Videos",
        progress: 42,
        status: "uploading",
        file: {
          name: "video.mp4",
          size: 50_000_000,
          type: "video/mp4",
          path: "/storage/emulated/0/DCIM/video.mp4",
        },
        checkpointKey: "cp_test_1",
      },
      {
        id: "u2",
        name: "done.png",
        size: 2048,
        folderPath: "/",
        progress: 100,
        status: "done",
      },
    ]);
    saveUploadCheckpoint({
      key: "cp_test_1",
      segmentIndex: 0,
      fileIdStr: "123",
      totalParts: 10,
      completedParts: 4,
      completedSegments: [],
      encrypted: false,
      updatedAt: Date.now(),
    });
    syncBackupToJournal({
      active: true,
      status: "uploading",
      startedAt: 1700000000000,
      finishedAt: null,
      uploaded: 3,
      total: 12,
      currentFile: "/DCIM/IMG_0004.jpg",
      error: null,
      lastResult: null,
      transfer: { sent: 50, total: 100 },
    });

    const hydrated = hydrateTransferJournal();
    const u1 = hydrated.find((e) => e.id === "u1");
    const u2 = hydrated.find((e) => e.id === "u2");
    const bk = hydrated.find((e) => e.kind === "backup");

    expect(u1?.status).toBe("interrupted");
    expect(u1?.progress).toBe(42);
    expect(u1?.hasCheckpoint).toBe(true);
    expect(u1?.sourcePath).toBe("/storage/emulated/0/DCIM/video.mp4");
    expect(u2?.status).toBe("done");
    expect(bk?.status).toBe("interrupted");
    expect(bk?.completedFiles).toBe(3);
    expect(bk?.totalFiles).toBe(12);
  });

  it("removes single entry and clears finished/interrupted entries cleanly", () => {
    syncUploadsToJournal([
      {
        id: "u_done",
        name: "a.jpg",
        size: 10,
        folderPath: "/",
        progress: 100,
        status: "done",
      },
      {
        id: "u_paused",
        name: "b.jpg",
        size: 20,
        folderPath: "/",
        progress: 50,
        status: "paused",
      },
    ]);
    removeJournalEntry("u_done");
    expect(getTransferJournal().map((e) => e.id)).toEqual(["u_paused"]);

    syncUploadsToJournal([
      {
        id: "u_err",
        name: "c.jpg",
        size: 30,
        folderPath: "/",
        progress: 10,
        status: "error",
        error: "timeout",
      },
    ]);
    clearFinishedJournalEntries();
    expect(getTransferJournal().map((e) => e.id)).toEqual(["u_paused"]);
  });
});

describe("isPhotoCandidateForFaces", () => {
  it("selects unencrypted non-trashed raster photos only", () => {
    expect(isPhotoCandidateForFaces(makeTeleFile())).toBe(true);
    expect(isPhotoCandidateForFaces(makeTeleFile({ mime: "image/svg+xml", name: "a.svg" }))).toBe(false);
    expect(isPhotoCandidateForFaces(makeTeleFile({ mime: "video/mp4", name: "v.mp4" }))).toBe(false);
    expect(isPhotoCandidateForFaces(makeTeleFile({ trashed: true }))).toBe(false);
    expect(
      isPhotoCandidateForFaces(makeTeleFile({ enc: { v: 1, s: "salt", plainSize: 100 } })),
    ).toBe(false);
  });
});
