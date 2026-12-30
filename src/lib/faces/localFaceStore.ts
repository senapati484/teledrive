import { canonicalChannelId } from "../telegram/peerId";
import {
  canMergeClusters,
  clusterFaceEmbeddings,
  computeCoOccurrencePairs,
  mergeClusterCentroids,
} from "./clustering";
import type {
  FaceCluster,
  FaceKernel,
  FaceMediaStage,
  FaceMediaStatusRecord,
  FaceTombstoneRecord,
  StoredFaceRecord,
} from "./types";

const DB_NAME = "teledrive_faces_v1";
const DB_VERSION = 2;
const STORE_FACES = "faces";
const STORE_KERNELS = "kernels";
const STORE_CLUSTERS = "clusters";
const STORE_MEDIA_STATUS = "media_status";
const STORE_TOMBSTONES = "tombstones";

function hasIndexedDb(): boolean {
  return (
    typeof globalThis !== "undefined" &&
    typeof (globalThis as { indexedDB?: IDBFactory }).indexedDB?.open === "function"
  );
}

function mediaStatusKey(channelId: string, fileId: string): string {
  return `${canonicalChannelId(channelId)}:${fileId}`;
}

let cachedFaceDbPromise: Promise<IDBDatabase> | null = null;

function openFaceDb(): Promise<IDBDatabase> {
  if (cachedFaceDbPromise) return cachedFaceDbPromise;
  const factory = (globalThis as { indexedDB: IDBFactory }).indexedDB;
  cachedFaceDbPromise = new Promise<IDBDatabase>((resolve, reject) => {
    const req = factory.open(DB_NAME, DB_VERSION);
    req.onupgradeneeded = () => {
      const db = req.result;
      const tx = req.transaction!;
      if (!db.objectStoreNames.contains(STORE_FACES)) {
        const faces = db.createObjectStore(STORE_FACES, { keyPath: "id" });
        faces.createIndex("by_channel", "channelId", { unique: false });
        faces.createIndex("by_file", "fileId", { unique: false });
        faces.createIndex("by_cluster", "clusterId", { unique: false });
        faces.createIndex("by_kernel", "kernelId", { unique: false });
      } else {
        const faces = tx.objectStore(STORE_FACES);
        if (!faces.indexNames.contains("by_kernel")) {
          faces.createIndex("by_kernel", "kernelId", { unique: false });
        }
      }
      if (!db.objectStoreNames.contains(STORE_KERNELS)) {
        const kernels = db.createObjectStore(STORE_KERNELS, { keyPath: "id" });
        kernels.createIndex("by_channel", "channelId", { unique: false });
        kernels.createIndex("by_cluster", "clusterId", { unique: false });
      }
      if (!db.objectStoreNames.contains(STORE_CLUSTERS)) {
        const clusters = db.createObjectStore(STORE_CLUSTERS, { keyPath: "id" });
        clusters.createIndex("by_channel", "channelId", { unique: false });
      }
      if (!db.objectStoreNames.contains(STORE_MEDIA_STATUS)) {
        const media = db.createObjectStore(STORE_MEDIA_STATUS, { keyPath: "id" });
        media.createIndex("by_channel", "channelId", { unique: false });
        media.createIndex("by_state", "state", { unique: false });
      }
      if (!db.objectStoreNames.contains(STORE_TOMBSTONES)) {
        const tombstones = db.createObjectStore(STORE_TOMBSTONES, { keyPath: "id" });
        tombstones.createIndex("by_channel", "channelId", { unique: false });
      }
    };
    req.onsuccess = () => {
      const db = req.result;
      const reset = () => {
        cachedFaceDbPromise = null;
      };
      db.onversionchange = () => {
        db.close();
        reset();
      };
      db.onclose = reset;
      resolve(db);
    };
    req.onerror = () => {
      cachedFaceDbPromise = null;
      reject(req.error ?? new Error("Failed to open local face database"));
    };
  });
  return cachedFaceDbPromise;
}

function reqToPromise<T>(req: IDBRequest<T>): Promise<T> {
  return new Promise<T>((resolve, reject) => {
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error ?? new Error("IndexedDB request failed"));
  });
}

function waitTx(tx: IDBTransaction): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("Transaction failed"));
    tx.onabort = () => reject(tx.error ?? new Error("Transaction aborted"));
  });
}

/**
 * Local-only face index stored exclusively in device IndexedDB (schema v2:
 * resumable 3-stage media status, quality-gated multi-kernel clusters, tiny
 * local crop cache, and tombstones). Zero data ever leaves this device.
 */
export async function saveFacesForFile(
  channelId: string,
  fileId: string,
  records: StoredFaceRecord[],
  messageId = 0,
): Promise<void> {
  if (!hasIndexedDb()) return;
  const scope = canonicalChannelId(channelId);
  const now = Date.now();
  const db = await openFaceDb();
  {
    const tx = db.transaction([STORE_FACES, STORE_MEDIA_STATUS], "readwrite");
    const store = tx.objectStore(STORE_FACES);
    const statusStore = tx.objectStore(STORE_MEDIA_STATUS);

    const existingKeys = await reqToPromise<IDBValidKey[]>(
      store.index("by_file").getAllKeys(fileId),
    );
    for (const key of existingKeys) {
      store.delete(key);
    }

    let hasAllEmbeddings = records.length > 0;
    for (const rec of records) {
      if (!rec.embedding || rec.embedding.length === 0) hasAllEmbeddings = false;
      store.put({
        ...rec,
        channelId: scope,
        fileId,
        qualityScore: Number.isFinite(rec.qualityScore) ? rec.qualityScore : 0.5,
        kernelId: rec.kernelId ?? null,
      });
    }

    const nextStage: FaceMediaStage =
      records.length === 0
        ? "skipped"
        : hasAllEmbeddings
          ? "extracted"
          : "detected";
    const statusRecord: FaceMediaStatusRecord = {
      id: mediaStatusKey(scope, fileId),
      channelId: scope,
      fileId,
      messageId,
      state: nextStage,
      faceCount: records.length,
      detectionTimeMs: now,
      extractionTimeMs: hasAllEmbeddings ? now : null,
      clusteringTimeMs: null,
      isReclustering: false,
      error: null,
      updatedAt: now,
    };
    statusStore.put(statusRecord);
    await waitTx(tx);
  }
}

export async function upsertMediaStatus(record: FaceMediaStatusRecord): Promise<void> {
  if (!hasIndexedDb()) return;
  const scope = canonicalChannelId(record.channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_MEDIA_STATUS, "readwrite");
    tx.objectStore(STORE_MEDIA_STATUS).put({
      ...record,
      id: mediaStatusKey(scope, record.fileId),
      channelId: scope,
    });
    await waitTx(tx);
  }
}

export async function getMediaStatusesForChannel(
  channelId: string,
  state?: FaceMediaStage,
): Promise<FaceMediaStatusRecord[]> {
  if (!hasIndexedDb()) return [];
  const scope = canonicalChannelId(channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_MEDIA_STATUS, "readonly");
    const all = await reqToPromise<FaceMediaStatusRecord[]>(
      tx.objectStore(STORE_MEDIA_STATUS).index("by_channel").getAll(scope),
    );
    return state ? all.filter((r) => r.state === state) : all;
  }
}

export async function getFacesForChannel(channelId: string): Promise<StoredFaceRecord[]> {
  if (!hasIndexedDb()) return [];
  const scope = canonicalChannelId(channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_FACES, "readonly");
    return await reqToPromise<StoredFaceRecord[]>(
      tx.objectStore(STORE_FACES).index("by_channel").getAll(scope),
    );
  }
}

export async function getKernelsForChannel(channelId: string): Promise<FaceKernel[]> {
  if (!hasIndexedDb()) return [];
  const scope = canonicalChannelId(channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_KERNELS, "readonly");
    return await reqToPromise<FaceKernel[]>(
      tx.objectStore(STORE_KERNELS).index("by_channel").getAll(scope),
    );
  }
}

export async function getClustersForChannel(channelId: string): Promise<FaceCluster[]> {
  if (!hasIndexedDb()) return [];
  const scope = canonicalChannelId(channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_CLUSTERS, "readonly");
    return await reqToPromise<FaceCluster[]>(
      tx.objectStore(STORE_CLUSTERS).index("by_channel").getAll(scope),
    );
  }
}

/**
 * Runs local Stage-3 multi-kernel clustering with same-photo co-occurrence
 * repel over all extracted faces for the channel.
 */
export async function clusterExtractedFacesForChannel(
  channelId: string,
  options?: { matchThreshold?: number; minQualityScore?: number },
): Promise<{ assignedCount: number; clusterCount: number }> {
  if (!hasIndexedDb()) return { assignedCount: 0, clusterCount: 0 };
  const scope = canonicalChannelId(channelId);
  const now = Date.now();
  const db = await openFaceDb();
  {
    const tx = db.transaction(
      [STORE_FACES, STORE_KERNELS, STORE_CLUSTERS, STORE_MEDIA_STATUS],
      "readwrite",
    );
    const faceStore = tx.objectStore(STORE_FACES);
    const kernelStore = tx.objectStore(STORE_KERNELS);
    const clusterStore = tx.objectStore(STORE_CLUSTERS);
    const statusStore = tx.objectStore(STORE_MEDIA_STATUS);

    const [faces, kernels, clusters, statuses] = await Promise.all([
      reqToPromise<StoredFaceRecord[]>(faceStore.index("by_channel").getAll(scope)),
      reqToPromise<FaceKernel[]>(kernelStore.index("by_channel").getAll(scope)),
      reqToPromise<FaceCluster[]>(clusterStore.index("by_channel").getAll(scope)),
      reqToPromise<FaceMediaStatusRecord[]>(statusStore.index("by_channel").getAll(scope)),
    ]);

    const result = clusterFaceEmbeddings(scope, faces, kernels, clusters, {
      ...options,
      now,
    });

    for (const face of result.faces) faceStore.put(face);
    for (const kernel of result.kernels) kernelStore.put(kernel);
    for (const cluster of result.clusters) clusterStore.put(cluster);

    const clusteredFiles = new Set(
      result.faces.filter((f) => f.clusterId).map((f) => f.fileId),
    );
    for (const status of statuses) {
      if (clusteredFiles.has(status.fileId) && status.state !== "clustered") {
        statusStore.put({
          ...status,
          state: "clustered",
          clusteringTimeMs: now,
          isReclustering: false,
          updatedAt: now,
        });
      }
    }

    await waitTx(tx);
    return {
      assignedCount: result.assignedCount,
      clusterCount: result.clusters.length,
    };
  }
}

export async function renameLocalCluster(clusterId: string, name: string): Promise<void> {
  if (!hasIndexedDb()) return;
  const db = await openFaceDb();
  {
    const tx = db.transaction(STORE_CLUSTERS, "readwrite");
    const store = tx.objectStore(STORE_CLUSTERS);
    const cluster = await reqToPromise<FaceCluster | undefined>(store.get(clusterId));
    if (cluster) {
      store.put({ ...cluster, name: name.trim(), updatedAt: Date.now() });
    }
    await waitTx(tx);
  }
}

/**
 * Merges two local person clusters, moving all faces and prototype kernels.
 * Rejects merges that violate same-photo cannot-link repel unless `force: true`.
 */
export async function mergeLocalClusters(
  targetClusterId: string,
  sourceClusterId: string,
  options: { force?: boolean } = {},
): Promise<{ merged: boolean; reason?: "co_occurrence_conflict" | "missing_cluster" }> {
  if (!hasIndexedDb() || targetClusterId === sourceClusterId) {
    return { merged: false, reason: "missing_cluster" };
  }
  const now = Date.now();
  const db = await openFaceDb();
  {
    const tx = db.transaction(
      [STORE_CLUSTERS, STORE_KERNELS, STORE_FACES, STORE_TOMBSTONES],
      "readwrite",
    );
    const clusterStore = tx.objectStore(STORE_CLUSTERS);
    const kernelStore = tx.objectStore(STORE_KERNELS);
    const faceStore = tx.objectStore(STORE_FACES);
    const tombstoneStore = tx.objectStore(STORE_TOMBSTONES);

    const target = await reqToPromise<FaceCluster | undefined>(clusterStore.get(targetClusterId));
    const source = await reqToPromise<FaceCluster | undefined>(clusterStore.get(sourceClusterId));
    if (!target || !source) {
      return { merged: false, reason: "missing_cluster" };
    }

    if (!options.force) {
      const channelFaces = await reqToPromise<StoredFaceRecord[]>(
        faceStore.index("by_channel").getAll(target.channelId),
      );
      const repelPairs = computeCoOccurrencePairs(channelFaces, "cluster");
      if (!canMergeClusters(targetClusterId, sourceClusterId, repelPairs)) {
        return { merged: false, reason: "co_occurrence_conflict" };
      }
    }

    const [sourceFaces, sourceKernels] = await Promise.all([
      reqToPromise<StoredFaceRecord[]>(faceStore.index("by_cluster").getAll(sourceClusterId)),
      reqToPromise<FaceKernel[]>(kernelStore.index("by_cluster").getAll(sourceClusterId)),
    ]);

    for (const face of sourceFaces) {
      faceStore.put({ ...face, clusterId: targetClusterId });
    }
    for (const kernel of sourceKernels) {
      kernelStore.put({ ...kernel, clusterId: targetClusterId, updatedAt: now });
    }

    const mergedKernelIds = [
      ...new Set([
        ...(target.kernelIds ?? []),
        ...(source.kernelIds ?? []),
        ...sourceKernels.map((k) => k.id),
      ]),
    ];

    clusterStore.put({
      ...target,
      kernelIds: mergedKernelIds,
      centroid: mergeClusterCentroids(target, source),
      count: target.count + source.count,
      coverFaceId: target.coverFaceId ?? source.coverFaceId,
      updatedAt: now,
    });
    clusterStore.delete(sourceClusterId);
    const tombstone: FaceTombstoneRecord = {
      id: `tomb_cluster_${sourceClusterId}`,
      channelId: target.channelId,
      entityType: "cluster",
      entityId: sourceClusterId,
      deletedAt: now,
    };
    tombstoneStore.put(tombstone);

    await waitTx(tx);
    return { merged: true };
  }
}

/**
 * Deletes a file's local face records, logs a tombstone, and cleans up empty
 * kernels or clusters (mirrors Google Photos' `odfc_tombstone_log` cleanup).
 */
export async function deleteFileFromLocalFaceIndex(
  channelId: string,
  fileId: string,
): Promise<void> {
  if (!hasIndexedDb()) return;
  const scope = canonicalChannelId(channelId);
  const now = Date.now();
  const db = await openFaceDb();
  {
    const tx = db.transaction(
      [STORE_FACES, STORE_KERNELS, STORE_CLUSTERS, STORE_MEDIA_STATUS, STORE_TOMBSTONES],
      "readwrite",
    );
    const faceStore = tx.objectStore(STORE_FACES);
    const kernelStore = tx.objectStore(STORE_KERNELS);
    const clusterStore = tx.objectStore(STORE_CLUSTERS);
    const statusStore = tx.objectStore(STORE_MEDIA_STATUS);
    const tombstoneStore = tx.objectStore(STORE_TOMBSTONES);

    const fileFaces = await reqToPromise<StoredFaceRecord[]>(
      faceStore.index("by_file").getAll(fileId),
    );
    const affectedKernels = new Set<string>();
    const affectedClusters = new Set<string>();
    for (const face of fileFaces) {
      if (face.kernelId) affectedKernels.add(face.kernelId);
      if (face.clusterId) affectedClusters.add(face.clusterId);
      faceStore.delete(face.id);
    }

    statusStore.delete(mediaStatusKey(scope, fileId));
    tombstoneStore.put({
      id: `tomb_file_${scope}_${fileId}`,
      channelId: scope,
      entityType: "file",
      entityId: fileId,
      deletedAt: now,
    } satisfies FaceTombstoneRecord);

    for (const kernelId of affectedKernels) {
      const remaining = await reqToPromise<StoredFaceRecord[]>(
        faceStore.index("by_kernel").getAll(kernelId),
      );
      if (remaining.length === 0) {
        kernelStore.delete(kernelId);
        tombstoneStore.put({
          id: `tomb_kernel_${kernelId}`,
          channelId: scope,
          entityType: "kernel",
          entityId: kernelId,
          deletedAt: now,
        } satisfies FaceTombstoneRecord);
      } else {
        const k = await reqToPromise<FaceKernel | undefined>(kernelStore.get(kernelId));
        if (k) {
          kernelStore.put({
            ...k,
            size: remaining.length,
            coverFaceId: remaining[0].id,
            updatedAt: now,
          });
        }
      }
    }

    for (const clusterId of affectedClusters) {
      const remaining = await reqToPromise<StoredFaceRecord[]>(
        faceStore.index("by_cluster").getAll(clusterId),
      );
      if (remaining.length === 0) {
        clusterStore.delete(clusterId);
      } else {
        const c = await reqToPromise<FaceCluster | undefined>(clusterStore.get(clusterId));
        if (c) {
          const liveKernelIds = [
            ...new Set(remaining.map((f) => f.kernelId).filter((id): id is string => Boolean(id))),
          ];
          clusterStore.put({
            ...c,
            kernelIds: liveKernelIds,
            count: remaining.length,
            coverFaceId: remaining[0].id,
            updatedAt: now,
          });
        }
      }
    }

    await waitTx(tx);
  }
}

export async function clearLocalFaceIndex(channelId: string): Promise<void> {
  if (!hasIndexedDb()) return;
  const scope = canonicalChannelId(channelId);
  const db = await openFaceDb();
  {
    const tx = db.transaction(
      [STORE_FACES, STORE_KERNELS, STORE_CLUSTERS, STORE_MEDIA_STATUS, STORE_TOMBSTONES],
      "readwrite",
    );
    for (const storeName of [
      STORE_FACES,
      STORE_KERNELS,
      STORE_CLUSTERS,
      STORE_MEDIA_STATUS,
      STORE_TOMBSTONES,
    ]) {
      const store = tx.objectStore(storeName);
      const keys = await reqToPromise<IDBValidKey[]>(
        store.index("by_channel").getAllKeys(scope),
      );
      for (const key of keys) store.delete(key);
    }
    await waitTx(tx);
  }
}
