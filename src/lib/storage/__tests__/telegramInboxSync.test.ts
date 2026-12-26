import { beforeEach, describe, expect, it, vi } from "vitest";
import { makeTeleFile } from "../../backup/__tests__/helpers";
import { useBackupProgressStore } from "../../../stores/backupProgressStore";
import { useFileStore } from "../../../stores/fileStore";
import { useUIStore } from "../../../stores/uiStore";
import {
  collectNewExternalTelegramFiles,
  isTeleDriveSystemMessage,
  parseExternalTelegramMessage,
  TELEGRAM_INBOX_FOLDER,
} from "../telegramInboxParser";

const h = vi.hoisted(() => ({
  clientConnected: true,
  clientPresent: true,
  getMessagesCalls: [] as any[],
  messagesPages: [] as any[][],
  addFilesBatchCalls: [] as Array<{ channelId: string; files: any[] }>,
  deletedIds: new Set<number>(),
  uncommitted: false,
  pendingMarker: null as any,
}));

vi.mock("../../telegram/client", () => ({
  getClient: () => {
    if (!h.clientPresent) throw new Error("No client");
    return {
      connected: h.clientConnected,
      getMessages: async (_peer: any, params: any) => {
        h.getMessagesCalls.push(params);
        return h.messagesPages.shift() ?? [];
      },
    };
  },
}));

vi.mock("../metadataStore", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../metadataStore")>();
  return {
    ...actual,
    resolveChannelInputPeer: async () => ({ channelId: "123456" }),
    addFilesBatch: async (channelId: string, files: any[]) => {
      h.addFilesBatchCalls.push({ channelId, files });
      const current = useFileStore.getState().files;
      const byId = new Map(current.map((f) => [f.id, f]));
      for (const f of files) byId.set(f.id, f);
      const next = Array.from(byId.values());
      useFileStore.getState().setFiles(next);
      return next;
    },
  };
});

vi.mock("../tombstones", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../tombstones")>();
  return {
    ...actual,
    getDeletedMessageIds: () => h.deletedIds,
  };
});

vi.mock("../indexQueue", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../indexQueue")>();
  return {
    ...actual,
    hasUncommittedIndexWork: () => h.uncommitted,
  };
});

vi.mock("../pendingIndex", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../pendingIndex")>();
  return {
    ...actual,
    readPendingMarker: () => h.pendingMarker,
  };
});

const {
  readInboxCursor,
  resetInboxCursorsForTests,
  syncTelegramInbox,
  writeInboxCursor,
} = await import("../../sync/telegramInboxSync");

const CHANNEL = "-100123456";

function docMsg(
  id: number,
  fileName: string,
  opts: {
    size?: number;
    mime?: string;
    message?: string;
    date?: number;
    attributes?: any[];
  } = {}
) {
  return {
    id,
    date: opts.date ?? 1735200000,
    message: opts.message ?? "",
    media: {
      document: {
        size: opts.size ?? 2048,
        mimeType: opts.mime ?? "application/pdf",
        attributes:
          opts.attributes ??
          [{ className: "DocumentAttributeFilename", fileName }],
      },
    },
  };
}

function photoMsg(id: number, sizes: any[] = [{ size: 1024 }, { size: 40960 }]) {
  return {
    id,
    date: 1735200000,
    message: "",
    media: {
      photo: { sizes },
    },
  };
}

describe("telegramInboxParser", () => {
  it("ignores TeleDrive index chunks and captioned uploads", () => {
    const idx = {
      id: 1,
      message: "teledrive_index_v2:0:1:abc",
      media: { document: { size: 100, mimeType: "application/octet-stream", attributes: [] } },
    };
    const appFile = docMsg(2, "notes.txt", {
      message: 'teledrive_file:{"folder":"/Docs"}',
    });
    const partFile = docMsg(3, "movie.part001", {
      message: 'teledrive_file_part:{"folder":"/","name":"movie.mp4","seg":1,"totalSegs":2}',
    });

    expect(isTeleDriveSystemMessage(idx)).toBe(true);
    expect(isTeleDriveSystemMessage(appFile)).toBe(true);
    expect(isTeleDriveSystemMessage(partFile)).toBe(true);
    expect(parseExternalTelegramMessage(idx, CHANNEL)).toBeNull();
    expect(parseExternalTelegramMessage(appFile, CHANNEL)).toBeNull();
    expect(parseExternalTelegramMessage(partFile, CHANNEL)).toBeNull();
  });

  it("parses direct documents, videos, voice notes, and photos into /From Telegram", () => {
    const doc = parseExternalTelegramMessage(
      docMsg(10, "folder/report.pdf", { size: 12345, mime: "application/pdf" }),
      CHANNEL
    );
    expect(doc).toMatchObject({
      id: "tg_10",
      name: "folder_report.pdf",
      size: 12345,
      mime: "application/pdf",
      folderPath: TELEGRAM_INBOX_FOLDER,
      messageId: 10,
      channelId: CHANNEL,
    });

    const voice = parseExternalTelegramMessage(
      docMsg(11, "", {
        mime: "audio/ogg",
        attributes: [{ className: "DocumentAttributeAudio", voice: true }],
      }),
      CHANNEL
    );
    expect(voice?.name).toMatch(/^Voice_\d{4}-\d{2}-\d{2}_11\.ogg$/);

    const video = parseExternalTelegramMessage(
      docMsg(12, "", {
        mime: "video/mp4",
        attributes: [{ className: "DocumentAttributeVideo" }],
      }),
      CHANNEL
    );
    expect(video?.name).toMatch(/^Video_\d{4}-\d{2}-\d{2}_12\.mp4$/);

    const photo = parseExternalTelegramMessage(
      photoMsg(13, [{ size: 512 }, { sizes: [1200, 98765] }]),
      CHANNEL
    );
    expect(photo).toMatchObject({
      id: "tg_13",
      size: 98765,
      mime: "image/jpeg",
      folderPath: TELEGRAM_INBOX_FOLDER,
    });
    expect(photo?.name).toMatch(/^Photo_\d{4}-\d{2}-\d{2}_13\.jpg$/);
  });

  it("deduplicates by messageId (including segments and moved/renamed imports) and respects tombstones", () => {
    const existing = [
      makeTeleFile("tg_10", {
        name: "Renamed Report.pdf",
        folderPath: "/Work",
        messageId: 10,
      }),
      makeTeleFile("multi_1", {
        name: "archive.tar",
        messageId: 20,
        segments: [
          { messageId: 20, size: 100 },
          { messageId: 21, size: 100 },
        ],
      }),
    ];
    const result = collectNewExternalTelegramFiles({
      messages: [
        docMsg(10, "report.pdf"),
        docMsg(21, "archive.tar.part2"),
        docMsg(30, "deleted.pdf"),
        docMsg(31, "brand-new.pdf"),
        { id: 32, message: "just a chat note" },
      ],
      existingFiles: existing,
      deletedMessageIds: new Set([30]),
      channelId: CHANNEL,
    });

    expect(result.highestScannedMsgId).toBe(32);
    expect(result.importedFiles.map((f) => f.messageId)).toEqual([31]);
  });
});

describe("syncTelegramInbox", () => {
  beforeEach(() => {
    resetInboxCursorsForTests();
    h.clientConnected = true;
    h.clientPresent = true;
    h.getMessagesCalls = [];
    h.messagesPages = [];
    h.addFilesBatchCalls = [];
    h.deletedIds = new Set();
    h.uncommitted = false;
    h.pendingMarker = null;
    useUIStore.setState({ syncTelegramUploads: true });
    useBackupProgressStore.setState({ active: false, status: "idle" });
    useFileStore.setState({
      files: [],
      indexLoadState: "ready",
      indexLoadError: null,
      bootstrapComplete: true,
      indexQueueState: "idle",
      uploadQueue: [],
    });
  });

  it("imports new external Telegram files, creates /From Telegram folder, and advances cursor", async () => {
    h.messagesPages = [[docMsg(55, "invoice.pdf", { size: 4200 }), photoMsg(56)]];

    const res = await syncTelegramInbox({ channelId: CHANNEL, mode: "manual" });
    expect(res).toEqual({
      imported: 2,
      skipped: false,
      folderPath: TELEGRAM_INBOX_FOLDER,
    });
    expect(h.addFilesBatchCalls).toHaveLength(1);
    const saved = h.addFilesBatchCalls[0].files;
    expect(saved.some((f) => f.mime === "inode/directory" && f.name === "From Telegram")).toBe(true);
    expect(saved.some((f) => f.id === "tg_55")).toBe(true);
    expect(saved.some((f) => f.id === "tg_56")).toBe(true);
    expect(readInboxCursor(CHANNEL)).toBe(56);

    // Subsequent background poll uses minId cursor
    h.messagesPages = [[]];
    await syncTelegramInbox({ channelId: CHANNEL, mode: "background" });
    expect(h.getMessagesCalls[1]).toEqual({ limit: 100, minId: 56 });
  });

  it("skips when toggle is disabled, index is not ready, or local writes are uncommitted", async () => {
    useUIStore.setState({ syncTelegramUploads: false });
    expect(await syncTelegramInbox({ channelId: CHANNEL, mode: "manual" })).toEqual({
      imported: 0,
      skipped: true,
    });
    expect(h.getMessagesCalls).toHaveLength(0);

    useUIStore.setState({ syncTelegramUploads: true });
    useFileStore.setState({ indexLoadState: "incomplete" });
    expect(await syncTelegramInbox({ channelId: CHANNEL, mode: "manual" })).toEqual({
      imported: 0,
      skipped: true,
    });
    expect(h.getMessagesCalls).toHaveLength(0);

    useFileStore.setState({ indexLoadState: "ready" });
    h.uncommitted = true;
    writeInboxCursor(CHANNEL, 10);
    h.messagesPages = [[docMsg(40, "pending.pdf")]];
    expect(await syncTelegramInbox({ channelId: CHANNEL, mode: "manual" })).toEqual({
      imported: 0,
      skipped: true,
    });
    expect(h.addFilesBatchCalls).toHaveLength(0);
    // Cursor must NOT advance when persist is skipped.
    expect(readInboxCursor(CHANNEL)).toBe(10);
  });
});
