import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  createMemoryBackend,
  makeTeleFile,
  resetBackupTestState,
  type MemoryBackend,
} from "./helpers";
import { runBackup } from "../runner";
import { walkSourceFolders } from "../walker";
import { uploadFileToTelegram } from "../../telegram/uploader";
import { enqueueSave } from "../../storage/indexQueue";
import { isIndexReady, waitForIndexReady } from "../../telegram/indexReadiness";
import { deleteMessages } from "../telegramOps";
import { emptyManifest, KEEP_VERSIONS, saveManifest, type ManifestEntryV2 } from "../manifest";
import { useFileStore } from "@/stores/fileStore";
import { useLicenseStore } from "@/stores/licenseStore";
import { useAuthStore } from "@/stores/authStore";

const h = vi.hoisted(() => ({
  backend: null as MemoryBackend | null,
  /** Message ids Telegram reports as existing; null = none. */
  liveIds: null as Set<number> | null,
  platform: "desktop" as "desktop" | "android" | "ios",
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: any[]) => h.backend!.invoke(...args),
}));
vi.mock("../walker", () => ({ walkSourceFolders: vi.fn(), sanitizeFolderSegment: (s: string) => s }));
vi.mock("../../telegram/uploader", () => ({
  uploadFileToTelegram: vi.fn(),
  isHashedUploadResult: (value: any) =>
    Boolean(value) &&
    typeof value === "object" &&
    "message" in value &&
    "hash" in value,
}));
vi.mock("../../telegram/client", () => ({
  getActiveNativeCredentials: () => null,
  getClient: () => ({
    connected: true,
    connect: vi.fn(async () => {}),
    getMessages: vi.fn(async (_peer: unknown, opts?: { ids?: number[] }) =>
      (opts?.ids ?? []).filter((id) => h.liveIds?.has(id)).map((id) => ({ id })),
    ),
    deleteMessages: vi.fn(async () => {}),
  }),
}));
vi.mock("../../secure/vault", () => ({
  getSecret: vi.fn(async (key: string) =>
    key.startsWith("telegram_channel_id") ? "chan_runner" : null,
  ),
  channelIdKey: (phone: string) => `telegram_channel_id_${phone}`,
  VAULT_KEY_CHANNEL_ID: "telegram_channel_id",
}));
vi.mock("../../runtime/bridge", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  isWebRuntime: () => false,
}));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<Record<string, unknown>>()),
  isMobilePlatform: () => h.platform !== "desktop",
  getPlatform: () => h.platform,
}));
vi.mock("../../secure/deviceInfo", () => ({
  detectOS: () => "macos",
  getDeviceName: () => "Test Mac",
}));
vi.mock("../../storage/indexQueue", () => ({
  enqueueSave: vi.fn(async () => {}),
  isChannelQueueRateLimited: vi.fn(() => false),
}));
vi.mock("../../telegram/indexReadiness", () => ({
  isIndexReady: vi.fn(() => true),
  waitForIndexReady: vi.fn(async () => true),
}));
vi.mock("../../storage/metadataStore", () => ({
  reconstructMissingFolders: (files: any[]) => ({ healedFiles: files }),
  resolveChannelInputPeer: async () => ({ id: 1 }),
}));
vi.mock("../../events", () => ({ logEvent: vi.fn() }));
vi.mock("../telegramOps", () => ({ deleteMessages: vi.fn(async () => {}) }));
vi.mock("@/i18n", () => ({ default: { t: (key: string) => key } }));

const walkMock = vi.mocked(walkSourceFolders);
const uploadMock = vi.mocked(uploadFileToTelegram);
const saveMock = vi.mocked(enqueueSave);
const readyMock = vi.mocked(isIndexReady);
const waitReadyMock = vi.mocked(waitForIndexReady);
const deleteMock = vi.mocked(deleteMessages);

const CHANNEL = "chan_runner";
const ROOT = "/root";

function walk(files: Array<{ relPath: string; absPath?: string; size?: number; mtimeMs?: number }>, overrides: Record<string, unknown> = {}) {
  return {
    files: files.map((f) => ({
      absPath: f.absPath ?? `${ROOT}/${f.relPath}`,
      relPath: f.relPath,
      size: f.size ?? 10,
      mtimeMs: f.mtimeMs ?? 1000,
    })),
    roots: [{ path: ROOT, status: "ok", skipped: 0 }],
    cancelled: false,
    complete: true,
    errors: [],
    ...overrides,
  } as any;
}

async function seed(entries: Record<string, ManifestEntryV2>, extra: Record<string, unknown> = {}) {
  const manifest = {
    ...emptyManifest(CHANNEL),
    deviceName: "Test Mac",
    deviceOs: "macos",
    entries,
    ...extra,
  };
  manifest.generation = await saveManifest(CHANNEL, manifest as any);
  return manifest;
}

beforeEach(() => {
  resetBackupTestState();
  h.liveIds = null;
  h.platform = "desktop";
  vi.unstubAllGlobals();
  h.backend = createMemoryBackend();
  walkMock.mockReset();
  uploadMock.mockReset();
  saveMock.mockReset();
  saveMock.mockResolvedValue(undefined as any);
  readyMock.mockReset();
  readyMock.mockReturnValue(true);
  waitReadyMock.mockReset();
  waitReadyMock.mockResolvedValue(true);
  deleteMock.mockReset();
  deleteMock.mockResolvedValue(undefined as any);
  useAuthStore.setState({ phoneNumber: "+111", isAuthenticated: true });
  useLicenseStore.setState({
    backupFolders: { paths: [ROOT], excludes: [] },
    autoDeleteAfterBackup: false,
    license: {
      id: "local",
      plan: "PRO",
      purchasedAt: null,
      expiresAt: null,
      scheduledBackupIntervalMinutes: 60,
    },
  });
  uploadMock.mockImplementation(async () => ({ id: ++uploadId } as any));
});

let uploadId = 0;
beforeEach(() => {
  uploadId = 0;
});

describe("backup runner", () => {
  it("keeps going when one file's folder path is too long", async () => {
    walkMock.mockResolvedValue(
      walk([
        { relPath: "ok1.txt" },
        { relPath: `${"x".repeat(950)}/f.txt` },
        { relPath: "ok2.txt" },
      ]),
    );

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.filesUploaded).toBe(2);
    expect(result.filesFailed).toBe(1);
    expect(result.status).toBe("partial");
    expect(uploadMock).toHaveBeenCalledTimes(2);
  });

  it("replaces a changed file without leaving a duplicate", async () => {
    await seed({
      [`${ROOT}/a.txt`]: {
        mtimeMs: 1,
        size: 10,
        messageId: 10,
        folderPath: "/TeleDrive Backups/Test Mac/root",
        uploadedAt: new Date(1).toISOString(),
      },
    });
    useFileStore.setState({
      files: [
        makeTeleFile("backup_10", {
          name: "a.txt",
          size: 10,
          messageId: 10,
          folderPath: "/TeleDrive Backups/Test Mac/root",
        }),
      ],
    });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 20, mtimeMs: 2 }]));
    uploadMock.mockResolvedValue({ id: 20 } as any);

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.status).toBe("success");
    const backupFiles = useFileStore
      .getState()
      .files.filter((f) => f.messageId === 10 || f.messageId === 20);
    expect(backupFiles.map((f) => f.messageId)).toEqual([20]);
    // The previous upload is kept as a restorable version, not deleted.
    expect(deleteMock).not.toHaveBeenCalled();
    const loaded = await h.backend!.invoke("load_backup_manifest", { channelId: CHANNEL });
    const entry = JSON.parse(loaded.base).entries[`${ROOT}/a.txt`];
    expect(entry.messageId).toBe(20);
    expect(entry.versions.map((v: { messageId: number }) => v.messageId)).toEqual([10]);
  });

  it(`keeps the newest ${KEEP_VERSIONS} versions and deletes older ones`, async () => {
    const versions = Array.from({ length: KEEP_VERSIONS }, (_, i) => ({
      messageId: 9 - i,
      size: 10,
      uploadedAt: new Date(9 - i).toISOString(),
    }));
    await seed({
      [`${ROOT}/a.txt`]: {
        mtimeMs: 1,
        size: 10,
        messageId: 10,
        folderPath: "/TeleDrive Backups/Test Mac/root",
        uploadedAt: new Date(10).toISOString(),
        versions,
      },
    });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 20, mtimeMs: 2 }]));
    uploadMock.mockResolvedValue({ id: 20 } as any);

    await runBackup({ triggeredBy: "manual" });

    const expired = versions[KEEP_VERSIONS - 1].messageId;
    expect(deleteMock).toHaveBeenCalledWith(CHANNEL, [expired]);
    const loaded = await h.backend!.invoke("load_backup_manifest", { channelId: CHANNEL });
    const entry = JSON.parse(loaded.base).entries[`${ROOT}/a.txt`];
    expect(entry.versions.map((v: { messageId: number }) => v.messageId)).toEqual(
      [10, ...versions.slice(0, KEEP_VERSIONS - 1).map((v) => v.messageId)],
    );
    expect(entry.previousMessageIds).toBeUndefined();
  });

  it("does not delete expired versions when the final index save fails", async () => {
    const versions = Array.from({ length: KEEP_VERSIONS }, (_, i) => ({
      messageId: 9 - i,
      size: 10,
      uploadedAt: new Date(9 - i).toISOString(),
    }));
    await seed({
      [`${ROOT}/a.txt`]: {
        mtimeMs: 1,
        size: 10,
        messageId: 10,
        folderPath: "/TeleDrive Backups/Test Mac/root",
        uploadedAt: new Date(1).toISOString(),
        versions,
      },
    });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 20, mtimeMs: 2 }]));
    uploadMock.mockResolvedValue({ id: 20 } as any);
    saveMock.mockRejectedValueOnce(new Error("network down"));

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.filesUploaded).toBe(1);
    expect(deleteMock).not.toHaveBeenCalled();
    const loaded = await h.backend!.invoke("load_backup_manifest", {
      channelId: CHANNEL,
    });
    expect(JSON.parse(loaded.base).entries[`${ROOT}/a.txt`].previousMessageIds).toEqual([
      versions[KEEP_VERSIONS - 1].messageId,
    ]);
  });

  it("re-links a file already in the channel instead of uploading it again", async () => {
    // Empty manifest: a reinstall or a rebuilt record.
    h.backend!.hashFile = vi.fn(async () => "same-hash");
    useFileStore.setState({
      files: [
        makeTeleFile("backup_10", {
          name: "a.txt",
          size: 10,
          messageId: 10,
          folderPath: "/TeleDrive Backups/Test Mac (macos)/root",
          channelId: CHANNEL,
          uploadedAt: 1,
          hash: "same-hash",
        }),
      ],
    });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 10, mtimeMs: 5000 }]));

    const result = await runBackup({ triggeredBy: "manual" });

    expect(uploadMock).not.toHaveBeenCalled();
    expect(result.filesSkipped).toBe(1);
    const loaded = await h.backend!.invoke("load_backup_manifest", { channelId: CHANNEL });
    const entry = JSON.parse(loaded.base).entries[`${ROOT}/a.txt`];
    expect(entry).toMatchObject({ messageId: 10, mtimeMs: 5000, hash: "same-hash" });
  });

  it("uploads when the copy in the channel has different content", async () => {
    h.backend!.hashFile = vi.fn(async () => "local-hash");
    useFileStore.setState({
      files: [
        makeTeleFile("backup_10", {
          name: "a.txt",
          size: 10,
          messageId: 10,
          folderPath: "/TeleDrive Backups/Test Mac (macos)/root",
          channelId: CHANNEL,
          uploadedAt: Date.now(),
          hash: "remote-hash",
        }),
      ],
    });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 10 }]));

    await runBackup({ triggeredBy: "manual" });

    expect(uploadMock).toHaveBeenCalledTimes(1);
  });

  it("keeps uploading into the device folder the manifest already uses", async () => {
    await seed({
      [`${ROOT}/old.txt`]: {
        mtimeMs: 1000,
        size: 10,
        messageId: 10,
        folderPath: "/TeleDrive Backups/Old Name (macos)/root",
        uploadedAt: new Date(1).toISOString(),
      },
    });
    walkMock.mockResolvedValue(walk([{ relPath: "old.txt" }, { relPath: "new.txt" }]));

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.deviceRoot).toBe("/TeleDrive Backups/Old Name (macos)");
    expect(uploadMock.mock.calls[0][4]).toBe("/TeleDrive Backups/Old Name (macos)/root");
  });

  it("pauses on a long FLOOD_WAIT and retries the same file", async () => {
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt" }, { relPath: "b.txt" }]));
    let calls = 0;
    uploadMock.mockImplementation(async () => {
      calls++;
      if (calls === 1) throw new Error("[upload] Failed after 5 attempts: A wait of 1 seconds is required");
      return { id: 100 + calls } as any;
    });

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.status).toBe("success");
    expect(result.filesUploaded).toBe(2);
    expect(result.filesFailed).toBe(0);
    expect(uploadMock.mock.calls.map((c) => c[1])).toEqual(["a.txt", "a.txt", "b.txt"]);
  }, 15_000);

  it("cancels between files and leaves old messages alone", async () => {
    const controller = new AbortController();
    walkMock.mockResolvedValue(
      walk([{ relPath: "a.txt" }, { relPath: "b.txt" }, { relPath: "c.txt" }]),
    );
    uploadMock.mockImplementation(async () => {
      const id = ++uploadId;
      if (id === 2) controller.abort();
      return { id } as any;
    });

    const result = await runBackup({
      triggeredBy: "manual",
      signal: controller.signal,
    });

    expect(result.status).toBe("cancelled");
    expect(result.filesUploaded).toBe(2);
    expect(deleteMock).not.toHaveBeenCalled();
  });

  it("adopts an upload left by a crash instead of re-uploading", async () => {
    await seed({}, { lastAttemptAt: Date.now() - 60_000 });
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt", size: 10, mtimeMs: 5 }]));
    const folderPath = "/TeleDrive Backups/Test Mac (macos)/root";
    useFileStore.setState({
      files: [
        makeTeleFile("recovered_77", {
          name: "a.txt",
          size: 10,
          messageId: 77,
          folderPath,
          uploadedAt: Date.now() - 10_000,
          channelId: CHANNEL,
        }),
      ],
    });

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.filesUploaded).toBe(0);
    expect(result.filesSkipped).toBe(1);
    expect(uploadMock).not.toHaveBeenCalled();
    const loaded = await h.backend!.invoke("load_backup_manifest", {
      channelId: CHANNEL,
    });
    expect(JSON.parse(loaded.base).entries[`${ROOT}/a.txt`].messageId).toBe(77);
  });

  it("reports failure without uploading when the index is not ready", async () => {
    walkMock.mockResolvedValue(walk([{ relPath: "a.txt" }]));
    waitReadyMock.mockResolvedValue(false);

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.status).toBe("failed");
    expect(result.filesUploaded).toBe(0);
    expect(uploadMock).not.toHaveBeenCalled();
  });

  it("reports partial when a root is missing", async () => {
    walkMock.mockResolvedValue(
      walk([{ relPath: "a.txt" }], {
        roots: [
          { path: ROOT, status: "ok", skipped: 0 },
          { path: "/missing", status: "missing", skipped: 0 },
        ],
        complete: false,
      }),
    );

    const result = await runBackup({ triggeredBy: "manual" });

    expect(result.status).toBe("partial");
    expect(result.missingFolders).toEqual(["/missing"]);
    expect(result.filesUploaded).toBe(1);
  });

  it("sweeps every prior id only when referenced nowhere", async () => {
    await seed({
      [`${ROOT}/a.txt`]: {
        mtimeMs: 1,
        size: 10,
        messageId: 20,
        folderPath: "/TeleDrive Backups/Test Mac/root",
        uploadedAt: new Date(1).toISOString(),
        previousMessageIds: [10, 11],
      },
      [`${ROOT}/b.txt`]: {
        mtimeMs: 1,
        size: 10,
        messageId: 30,
        folderPath: "/TeleDrive Backups/Test Mac/root",
        uploadedAt: new Date(1).toISOString(),
      },
    }, { garbage: [{ messageId: 12, folderPath: "/", since: 1 }] });
    useFileStore.setState({
      files: [
        makeTeleFile("backup_20", { messageId: 20, name: "a.txt", folderPath: "/TeleDrive Backups/Test Mac/root" }),
        makeTeleFile("backup_30", { messageId: 30, name: "b.txt", folderPath: "/TeleDrive Backups/Test Mac/root" }),
        makeTeleFile("backup_11", { messageId: 11, name: "old.txt", folderPath: "/TeleDrive Backups/Test Mac/root" }),
      ],
    });
    walkMock.mockResolvedValue(
      walk([
        { relPath: "a.txt", mtimeMs: 1, size: 10 },
        { relPath: "b.txt", mtimeMs: 1, size: 10 },
      ]),
    );

    await runBackup({ triggeredBy: "manual" });

    const deleted = deleteMock.mock.calls.flatMap((call) => call[1] as number[]);
    expect(deleted.sort((a, b) => a - b)).toEqual([10, 12]);
  });

  describe("delete from disk after backup", () => {
    const FOLDER = "/TeleDrive Backups/Test Mac/root";
    const deleteCalls = () =>
      vi
        .mocked(h.backend!.invoke)
        .mock.calls.filter(([command]) => command === "delete_backed_up_files");

    async function seedBackedUp() {
      await seed({
        [`${ROOT}/same.txt`]: { mtimeMs: 1000, size: 10, messageId: 10, folderPath: FOLDER, uploadedAt: new Date(1).toISOString() },
        [`${ROOT}/edited.txt`]: { mtimeMs: 1, size: 10, messageId: 11, folderPath: FOLDER, uploadedAt: new Date(1).toISOString() },
        [`${ROOT}/gone.txt`]: { mtimeMs: 1000, size: 10, messageId: 12, folderPath: FOLDER, uploadedAt: new Date(1).toISOString() },
      });
      useFileStore.setState({
        files: [10, 11, 12].map((id) =>
          makeTeleFile(`backup_${id}`, { messageId: id, channelId: CHANNEL, folderPath: FOLDER }),
        ),
      });
      walkMock.mockResolvedValue(
        walk([
          { relPath: "same.txt" },
          { relPath: "edited.txt", mtimeMs: 2000 }, // changed: uploaded this run as id 1
          { relPath: "gone.txt" },
          { relPath: "new.txt" }, // new: uploaded this run as id 2
        ]),
      );
    }

    it("is off by default", async () => {
      await seedBackedUp();
      h.liveIds = new Set([1, 2, 10, 11, 12]);

      const result = await runBackup({ triggeredBy: "manual" });

      expect(result.filesDeleted).toBe(0);
      expect(deleteCalls()).toHaveLength(0);
    });

    it("deletes only files whose current content is confirmed in Telegram", async () => {
      useLicenseStore.setState({ autoDeleteAfterBackup: true });
      await seedBackedUp();
      // Message 12 no longer exists in the channel.
      h.liveIds = new Set([1, 2, 10, 11]);

      const result = await runBackup({ triggeredBy: "manual" });

      const [[, args]] = deleteCalls() as unknown as [[string, { roots: string[]; files: { path: string }[] }]];
      expect(args.roots).toEqual([ROOT]);
      expect(args.files.map((f) => f.path).sort()).toEqual(
        [`${ROOT}/edited.txt`, `${ROOT}/new.txt`, `${ROOT}/same.txt`],
      );
      expect(result.filesDeleted).toBe(3);
    });

    it("deletes nothing when the index could not be saved to Telegram", async () => {
      useLicenseStore.setState({ autoDeleteAfterBackup: true });
      await seedBackedUp();
      h.liveIds = new Set([1, 2, 10, 11, 12]);
      saveMock.mockRejectedValue(new Error("network down"));

      const result = await runBackup({ triggeredBy: "manual" });

      expect(deleteCalls()).toHaveLength(0);
      expect(result.filesDeleted).toBe(0);
    });

    it("deletes nothing when Telegram cannot confirm the copies", async () => {
      useLicenseStore.setState({ autoDeleteAfterBackup: true });
      await seedBackedUp();
      h.liveIds = null;

      await runBackup({ triggeredBy: "manual" });

      expect(deleteCalls()).toHaveLength(0);
    });
  });

  describe("walk failure diagnostics and Android storage access", () => {
    it("surfaces permission error details when every configured folder is unreadable", async () => {
      walkMock.mockResolvedValue(
        walk([], {
          roots: [{ path: ROOT, status: "unreadable", skipped: 0 }],
          complete: false,
          errors: [{ path: ROOT, code: "permission_denied" }],
        }),
      );

      const result = await runBackup({ triggeredBy: "manual" });

      expect(result.status).toBe("failed");
      expect(result.missingFolders).toEqual([ROOT]);
      expect(result.error).toBe("messages:backup.errors.permissionDenied");
    });

    it("fails fast on Android when shared storage access has not been granted", async () => {
      h.platform = "android";
      vi.stubGlobal("window", {
        TeleDriveAndroidStorage: {
          hasBackupStoragePermission: () => false,
        },
      });
      useLicenseStore.setState({
        backupFolders: { paths: ["/storage/emulated/0/DCIM/Camera"], excludes: [] },
      });

      const result = await runBackup({ triggeredBy: "manual" });

      expect(result.status).toBe("failed");
      expect(result.error).toBe("messages:backup.errors.androidStoragePermission");
      expect(result.missingFolders).toEqual(["/storage/emulated/0/DCIM/Camera"]);
      expect(walkMock).not.toHaveBeenCalled();
    });

    it("proceeds with folder walk on Android once storage access is granted", async () => {
      h.platform = "android";
      vi.stubGlobal("window", {
        TeleDriveAndroidStorage: {
          hasBackupStoragePermission: () => true,
        },
      });
      const androidFolder = "/storage/emulated/0/DCIM/Camera";
      useLicenseStore.setState({
        backupFolders: { paths: [androidFolder], excludes: [] },
      });
      walkMock.mockResolvedValue({
        files: [
          {
            absPath: `${androidFolder}/IMG_001.jpg`,
            relPath: "IMG_001.jpg",
            size: 1024,
            mtimeMs: 1000,
          },
        ],
        roots: [{ path: androidFolder, status: "ok", skipped: 0 }],
        cancelled: false,
        complete: true,
        errors: [],
      } as any);

      const result = await runBackup({ triggeredBy: "manual" });

      expect(walkMock).toHaveBeenCalledTimes(1);
      expect(result.status).toBe("success");
      expect(result.filesUploaded).toBe(1);
    });
  });
});
