import { describe, expect, it, vi } from "vitest";
import {
  findOverlappingFolder,
  matchesBackupFileFilter,
  MAX_BACKUP_EXCLUDES,
  MAX_BACKUP_FOLDERS,
} from "../backup/sourceFolders";
import { makeTeleFile } from "../backup/__tests__/helpers";
import { parseIndexMessage, serializeChunk } from "../storage/indexFormat";
import {
  getLocalOfflineIds,
  setFileOfflineLocal,
} from "../storage/offlineRegistry";
import { extractChannelIdFromUpdate } from "../sync/realtimeListener";
import {
  canMergeClusters,
  clusterFaceEmbeddings,
  computeCoOccurrencePairs,
  computeFaceQualityScore,
  cosineSimilarity,
  matchClusterForEmbedding,
  MAX_KERNELS_PER_CLUSTER,
  mergeClusterCentroids,
  normalizeVector,
  updateCentroid,
} from "../faces/clustering";
import { auditBackupCoverage } from "../backup/audit";
import { isLowMemoryPressure, subscribeLowMemory, triggerLowMemoryCleanup } from "../runtime/memoryGuard";
import type { BackupManifestV2 } from "../backup/manifest";
import type { FaceCluster, StoredFaceRecord } from "../faces/types";
import fs from "node:fs";

describe("backup rules & overlap checks", () => {
  it("exports unified backup limits matching licenseStore", () => {
    expect(MAX_BACKUP_FOLDERS).toBe(10);
    expect(MAX_BACKUP_EXCLUDES).toBe(30);
  });

  it("filters backup files by content category", () => {
    expect(matchesBackupFileFilter("DCIM/photo.JPG", "media")).toBe(true);
    expect(matchesBackupFileFilter("Movies/clip.mp4", "media")).toBe(true);
    expect(matchesBackupFileFilter("Docs/notes.pdf", "media")).toBe(false);
    expect(matchesBackupFileFilter("Docs/notes.pdf", "documents")).toBe(true);
    expect(matchesBackupFileFilter("DCIM/photo.JPG", "documents")).toBe(false);
    expect(matchesBackupFileFilter("bin/noext", "all")).toBe(true);
    expect(matchesBackupFileFilter("bin/noext", "media")).toBe(false);
  });

  it("detects overlapping Android and Windows backup roots", () => {
    expect(
      findOverlappingFolder(
        ["/storage/emulated/0/Download"],
        "/storage/emulated/0/Download/Telegram",
      ),
    ).toBe("/storage/emulated/0/Download");

    expect(
      findOverlappingFolder(
        ["/storage/emulated/0/Download/Telegram"],
        "/storage/emulated/0/Download",
      ),
    ).toBe("/storage/emulated/0/Download/Telegram");

    expect(
      findOverlappingFolder(["C:\\Users\\Me\\Docs"], "c:/users/me/docs/taxes"),
    ).toBe("C:\\Users\\Me\\Docs");

    expect(
      findOverlappingFolder(
        ["/storage/emulated/0/DCIM/Camera"],
        "/storage/emulated/0/DCIM/Screenshots",
      ),
    ).toBeNull();
  });
});

describe("local-only offline flag", () => {
  it("strips offline flag during index serialization and legacy parsing", () => {
    const file = makeTeleFile("f1", { messageId: 10, offline: true, starred: true });
    const text = serializeChunk({
      teledrive_index: true,
      version: 3,
      chunkIndex: 0,
      totalChunks: 1,
      files: [file],
    });
    const parsed = parseIndexMessage({ id: 100, text });
    expect(parsed).not.toBeNull();
    expect(parsed!.files[0].starred).toBe(true);
    expect(parsed!.files[0].offline).toBeUndefined();

    // Legacy uncompressed index message carrying offline: true
    const legacy = JSON.stringify({
      teledrive_index: true,
      version: 2,
      chunkIndex: 0,
      totalChunks: 1,
      files: [file],
    });
    const parsedLegacy = parseIndexMessage({ id: 101, text: legacy });
    expect(parsedLegacy!.files[0].offline).toBeUndefined();
  });

  it("persists local offline IDs scoped to canonical channel ID", () => {
    const store = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (k: string) => store.get(k) ?? null,
      setItem: (k: string, v: string) => void store.set(k, v),
      removeItem: (k: string) => void store.delete(k),
    });
    try {
      setFileOfflineLocal("999111", "file_a", true);
      expect(getLocalOfflineIds("-100999111").has("file_a")).toBe(true);
      setFileOfflineLocal("-100999111", "file_a", false);
      expect(getLocalOfflineIds("999111").size).toBe(0);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe("realtime MTProto update extraction", () => {
  it("extracts raw channel IDs from relevant channel updates", () => {
    expect(
      extractChannelIdFromUpdate({
        className: "UpdateNewChannelMessage",
        message: { peerId: { channelId: 123456 } },
      }),
    ).toBe("123456");
    expect(
      extractChannelIdFromUpdate({
        className: "UpdateEditChannelMessage",
        message: { peerId: { channelId: "7890" } },
      }),
    ).toBe("7890");
    expect(
      extractChannelIdFromUpdate({
        className: "UpdateDeleteChannelMessages",
        channelId: 555,
      }),
    ).toBe("555");
    expect(
      extractChannelIdFromUpdate({
        className: "UpdateChannelTooLong",
        channelId: 444,
      }),
    ).toBe("444");
    expect(
      extractChannelIdFromUpdate({ className: "UpdateUserTyping", userId: 1 }),
    ).toBeNull();
  });
});

describe("local face clustering math", () => {
  it("normalizes, matches, updates, and merges unit centroids", () => {
    const a = normalizeVector([3, 4]);
    const b = normalizeVector([3, 3.9]);
    const c = normalizeVector([-1, 0]);
    expect(cosineSimilarity(a, b)).toBeGreaterThan(0.99);
    expect(cosineSimilarity(a, c)).toBeLessThan(0);

    const cluster1: FaceCluster = {
      id: "c1",
      channelId: "-1001",
      name: "Person 1",
      kernelIds: ["k1"],
      centroid: a,
      count: 2,
      coverFaceId: "f1",
      updatedAt: 0,
    };
    const cluster2: FaceCluster = {
      id: "c2",
      channelId: "-1001",
      name: "Person 2",
      kernelIds: ["k2"],
      centroid: c,
      count: 1,
      coverFaceId: "f2",
      updatedAt: 0,
    };

    expect(matchClusterForEmbedding(b, [cluster1, cluster2], 0.55)?.id).toBe("c1");
    expect(matchClusterForEmbedding(normalizeVector([0, 1]), [cluster1, cluster2], 0.9)).toBeNull();

    const updated = updateCentroid(a, 2, b);
    expect(cosineSimilarity(updated, a)).toBeGreaterThan(0.99);

    const merged = mergeClusterCentroids(cluster1, cluster2);
    expect(merged.length).toBe(2);
    expect(Math.hypot(merged[0], merged[1])).toBeCloseTo(1, 5);
  });

  it("gates low-quality faces and enforces same-photo repel + multi-kernel prototypes", () => {
    const goodScore = computeFaceQualityScore(
      { width: 0.25, height: 0.3, confidence: 0.9, eyeDistance: 0.08 },
      1000,
      1000,
    );
    const tinyBadScore = computeFaceQualityScore(
      { width: 0.02, height: 0.02, confidence: 0.3 },
      1000,
      1000,
    );
    expect(goodScore).toBeGreaterThan(0.8);
    expect(tinyBadScore).toBeLessThan(0.3);

    const makeFace = (
      id: string,
      fileId: string,
      vec: number[],
      qualityScore = 0.85,
    ): StoredFaceRecord => ({
      id,
      channelId: "-1001",
      fileId,
      messageId: 1,
      bbox: { x: 0.1, y: 0.1, width: 0.2, height: 0.2 },
      confidence: 0.9,
      qualityScore,
      embedding: normalizeVector(vec),
      kernelId: null,
      clusterId: null,
      indexedAt: 1,
    });

    // f1 & f2 are nearly identical embeddings but appear in the SAME photo:
    // co-occurrence repel MUST put them into two distinct clusters.
    // f3 matches Person 1 at moderate similarity (between 0.55 and 0.72)
    // and high quality -> spawns a 2nd sub-kernel under Person 1!
    // f4 is low quality (0.30) -> must NOT shift kernel centroid.
    const f1 = makeFace("f1", "img_group", [1, 0, 0]);
    const f2 = makeFace("f2", "img_group", [0.99, 0.05, 0]);
    const f3 = makeFace("f3", "img_angle", [0.65, 0, 0.76]);
    const f4 = makeFace("f4", "img_blurry", [0.9, 0.43, 0], 0.3);

    const res = clusterFaceEmbeddings("-1001", [f1, f2, f3, f4], [], [], {
      matchThreshold: 0.55,
      kernelSplitThreshold: 0.72,
      minQualityScore: 0.45,
      maxKernelsPerCluster: MAX_KERNELS_PER_CLUSTER,
      now: 1000,
    });

    const byId = new Map(res.faces.map((f) => [f.id, f]));
    expect(byId.get("f1")?.clusterId).toBeTruthy();
    expect(byId.get("f2")?.clusterId).toBeTruthy();
    expect(byId.get("f1")?.clusterId).not.toBe(byId.get("f2")?.clusterId);
    expect(byId.get("f2")?.usedInRepelScore).toBe(true);

    // f3 attaches to f1's person cluster with a distinct second kernel
    expect(byId.get("f3")?.clusterId).toBe(byId.get("f1")?.clusterId);
    expect(byId.get("f3")?.kernelId).not.toBe(byId.get("f1")?.kernelId);

    const c1 = res.clusters.find((c) => c.id === byId.get("f1")?.clusterId)!;
    expect(c1.kernelIds.length).toBe(2);

    // Merge guard blocks merging clusters seen together in img_group
    const pairs = computeCoOccurrencePairs(res.faces, "cluster");
    expect(
      canMergeClusters(byId.get("f1")!.clusterId!, byId.get("f2")!.clusterId!, pairs),
    ).toBe(false);

    // Low-quality f4 was assigned without shifting f1's original kernel centroid
    const k1 = res.kernels.find((k) => k.id === byId.get("f1")?.kernelId)!;
    expect(k1.centroid[0]).toBeCloseTo(1, 5);
  });
});

describe("Bengali (bn) locale integrity", () => {
  it("contains valid JSON for every English namespace", () => {
    const localesUrl = new URL("../../i18n/locales/", import.meta.url);
    const enFiles = fs.readdirSync(new URL("en/", localesUrl)).filter((f) => f.endsWith(".json")).sort();
    const bnFiles = fs.readdirSync(new URL("bn/", localesUrl)).filter((f) => f.endsWith(".json")).sort();
    expect(bnFiles).toEqual(enFiles);
    for (const file of bnFiles) {
      const content = fs.readFileSync(new URL(`bn/${file}`, localesUrl), "utf8");
      expect(() => JSON.parse(content)).not.toThrow();
    }
  });
});

describe("backup missing-file audit & cross-drive dedupe", () => {
  it("classifies backed-up, cross-drive SHA-256 duplicates, missing, and removed files", async () => {
    const channelId = "-100777";
    const remoteBacked = makeTeleFile("r1", {
      channelId,
      messageId: 10,
      name: "already.jpg",
      folderPath: "/TeleDrive Backups/Phone/Camera",
      size: 1000,
    });
    const remoteInMyDrive = makeTeleFile("r2", {
      channelId,
      messageId: 11,
      name: "vacation.jpg",
      folderPath: "/MyPhotos",
      size: 2000,
      hash: "sha_dup_2000",
    });

    const manifest: BackupManifestV2 = {
      version: 2,
      generation: 1,
      channelId,
      deviceName: "Phone",
      deviceOs: "android",
      lastAttemptAt: null,
      lastSuccessAt: null,
      lastResult: null,
      garbage: [],
      entries: {
        "/storage/emulated/0/DCIM/Camera/already.jpg": {
          mtimeMs: 100,
          size: 1000,
          messageId: 10,
          folderPath: "/TeleDrive Backups/Phone/Camera",
          uploadedAt: new Date(100).toISOString(),
        },
        "/storage/emulated/0/DCIM/Camera/deleted_from_phone.jpg": {
          mtimeMs: 100,
          size: 500,
          messageId: 9,
          folderPath: "/TeleDrive Backups/Phone/Camera",
          uploadedAt: new Date(100).toISOString(),
        },
      },
    };

    const audit = await auditBackupCoverage({
      roots: ["/storage/emulated/0/DCIM/Camera"],
      rootStatuses: [{ path: "/storage/emulated/0/DCIM/Camera", status: "ok" }],
      walkedFiles: [
        { absPath: "/storage/emulated/0/DCIM/Camera/already.jpg", relPath: "already.jpg", size: 1000, mtimeMs: 100 },
        { absPath: "/storage/emulated/0/DCIM/Camera/copy_in_camera.jpg", relPath: "copy_in_camera.jpg", size: 2000, mtimeMs: 200 },
        { absPath: "/storage/emulated/0/DCIM/Camera/missing_1.jpg", relPath: "missing_1.jpg", size: 3000, mtimeMs: 300 },
      ],
      remoteFiles: [remoteBacked, remoteInMyDrive],
      manifest,
      channelId,
      fileFilter: "media",
      hashFile: async (p) => (p.endsWith("copy_in_camera.jpg") ? "sha_dup_2000" : null),
    });

    expect(audit.totalCount).toBe(3);
    expect(audit.backedUpCount).toBe(1);
    expect(audit.duplicateCount).toBe(1);
    expect(audit.duplicates[0].existingLocation).toBe("/MyPhotos/vacation.jpg");
    expect(audit.missingCount).toBe(1);
    expect(audit.missing[0].fileName).toBe("missing_1.jpg");
    expect(audit.removedFromDisk).toEqual(["/storage/emulated/0/DCIM/Camera/deleted_from_phone.jpg"]);
  });
});

describe("low-memory pressure guard", () => {
  it("notifies subscribers and tracks active memory pressure window", () => {
    let receivedLevel = 0;
    const unsub = subscribeLowMemory((lvl) => {
      receivedLevel = lvl;
    });
    try {
      triggerLowMemoryCleanup(15);
      expect(receivedLevel).toBe(15);
      expect(isLowMemoryPressure()).toBe(true);
    } finally {
      unsub();
    }
  });
});
