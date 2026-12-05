import { describe, expect, it, vi, beforeEach } from "vitest";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";

const state = vi.hoisted(() => ({
  uploadQueue: [] as Array<{ id: string }>,
  downloads: [] as Array<{ id: string }>,
  transferHookCalls: 0,
}));

vi.mock("@/stores/backupProgressStore", () => ({
  useBackupProgressStore: () => ({
    status: "idle",
    total: 0,
    uploaded: 0,
    failed: 0,
    transfer: null,
    waitingUntil: null,
    retry: null,
    finishedAt: null,
    currentFile: null,
    clear: vi.fn(),
  }),
}));

vi.mock("@/stores/fileStore", () => ({
  useFileStore: (selector: (s: { uploadQueue: Array<{ id: string }>; indexQueueRetryInSec: number | null; indexQueueState: string }) => unknown) =>
    selector({
      uploadQueue: state.uploadQueue,
      indexQueueRetryInSec: null,
      indexQueueState: "idle",
    }),
}));

vi.mock("@/stores/transferStore", () => ({
  useTransferStore: (selector: (s: { downloads: Array<{ id: string }> }) => unknown) => {
    state.transferHookCalls += 1;
    return selector({ downloads: state.downloads });
  },
}));

vi.mock("@/lib/backup/controller", () => ({
  cancelBackup: vi.fn(),
}));

vi.mock("@/lib/backup/waitFormat", () => ({
  formatClock: () => "",
  formatRemaining: () => "",
  useNow: () => 0,
}));

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
  }),
  initReactI18next: { type: "3rdParty", init: vi.fn() },
}));

import { BackupProgressOverlay } from "../BackupProgressOverlay";

describe("BackupProgressOverlay hook stability", () => {
  beforeEach(() => {
    state.uploadQueue = [];
    state.downloads = [];
    state.transferHookCalls = 0;
  });

  it("calls the exact same number of store hooks whether uploadQueue is empty or non-empty", () => {
    renderToStaticMarkup(React.createElement(BackupProgressOverlay));
    expect(state.transferHookCalls).toBe(1);

    state.transferHookCalls = 0;
    state.uploadQueue = [{ id: "upload-1" }];
    renderToStaticMarkup(React.createElement(BackupProgressOverlay));
    // Before fix, `||` short-circuited useTransferStore -> 0 calls -> React crash on upload!
    expect(state.transferHookCalls).toBe(1);
  });
});
