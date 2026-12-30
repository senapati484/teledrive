import { describe, expect, it } from "vitest";
import type { TeleFile } from "@/lib/types";
import {
  buildGalleryAlbums,
  computeFolderItemCounts,
  computeStorageBreakdown,
  groupMediaByDate,
} from "../storageBreakdown";

function makeFile(overrides: Partial<TeleFile>): TeleFile {
  return {
    id: overrides.id ?? "f1",
    name: overrides.name ?? "file.bin",
    size: overrides.size ?? 100,
    mime: overrides.mime ?? "application/octet-stream",
    folderPath: overrides.folderPath ?? "/",
    messageId: overrides.messageId ?? 1,
    channelId: overrides.channelId ?? "100",
    uploadedAt: overrides.uploadedAt ?? 0,
    ...overrides,
  };
}

describe("storageBreakdown helpers", () => {
  it("computes single-pass storage breakdown excluding folders and trash", () => {
    const files: TeleFile[] = [
      makeFile({ id: "dir", name: "Photos", mime: "inode/directory", size: 0 }),
      makeFile({ id: "v1", name: "clip.mp4", mime: "video/mp4", size: 700 }),
      makeFile({ id: "p1", name: "pic.jpg", mime: "image/jpeg", size: 200 }),
      makeFile({ id: "d1", name: "doc.pdf", mime: "application/pdf", size: 100 }),
      makeFile({ id: "t1", name: "trash.mp4", mime: "video/mp4", size: 9999, trashed: true }),
    ];

    const breakdown = computeStorageBreakdown(files);
    expect(breakdown.totalBytes).toBe(1000);
    expect(breakdown.totalFiles).toBe(3);

    const videos = breakdown.segments.find((s) => s.key === "videos")!;
    const photos = breakdown.segments.find((s) => s.key === "photos")!;
    const docs = breakdown.segments.find((s) => s.key === "documents")!;
    expect(videos.percent).toBe(70);
    expect(photos.percent).toBe(20);
    expect(docs.percent).toBe(10);
  });

  it("counts direct non-trashed items per folder path", () => {
    const files: TeleFile[] = [
      makeFile({ id: "1", folderPath: "/Work" }),
      makeFile({ id: "2", folderPath: "/Work" }),
      makeFile({ id: "3", folderPath: "/Work/Sub" }),
      makeFile({ id: "4", folderPath: "/Work", trashed: true }),
      makeFile({ id: "5", folderPath: "/" }),
    ];
    const counts = computeFolderItemCounts(files);
    expect(counts.get("/Work")).toBe(2);
    expect(counts.get("/Work/Sub")).toBe(1);
    expect(counts.get("/")).toBe(1);
  });

  it("groups media into Today, Yesterday, This week, Month Year, and Earlier", () => {
    const now = new Date(2026, 11, 30, 14, 0, 0).getTime();
    const today = new Date(2026, 11, 30, 9, 0, 0).getTime();
    const yesterday = new Date(2026, 11, 29, 10, 0, 0).getTime();
    const threeDaysAgo = new Date(2026, 11, 27, 10, 0, 0).getTime();
    const olderMonth = new Date(2026, 9, 5, 10, 0, 0).getTime();

    const groups = groupMediaByDate(
      [
        makeFile({ id: "a", name: "a.jpg", mime: "image/jpeg", uploadedAt: today }),
        makeFile({ id: "b", name: "b.jpg", mime: "image/jpeg", uploadedAt: yesterday }),
        makeFile({ id: "c", name: "c.jpg", mime: "image/jpeg", uploadedAt: threeDaysAgo }),
        makeFile({ id: "d", name: "d.jpg", mime: "image/jpeg", uploadedAt: olderMonth }),
        makeFile({ id: "e", name: "e.jpg", mime: "image/jpeg", uploadedAt: 0 }),
      ],
      { nowMs: now, locale: "en-US" }
    );

    expect(groups.map((g) => g.label)).toEqual([
      "Today",
      "Yesterday",
      "This week",
      "October 2026",
      "Earlier",
    ]);
  });

  it("builds smart and folder albums without duplicating /From Telegram", () => {
    const albums = buildGalleryAlbums([
      makeFile({ id: "v", name: "movie.mp4", mime: "video/mp4", folderPath: "/Trips", uploadedAt: 50 }),
      makeFile({ id: "s", name: "Screenshot_1.png", mime: "image/png", folderPath: "/", starred: true, uploadedAt: 40 }),
      makeFile({ id: "tg", name: "chat.jpg", mime: "image/jpeg", folderPath: "/From Telegram", uploadedAt: 30 }),
    ]);

    expect(albums.map((a) => a.id)).toEqual([
      "smart:favorites",
      "smart:videos",
      "smart:screenshots",
      "smart:from-telegram",
      "folder:/Trips",
      "folder:/",
    ]);
  });
});
