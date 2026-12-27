import type { DetectedFace, FaceCluster, FaceKernel, StoredFaceRecord } from "./types";

export const DEFAULT_FACE_MATCH_THRESHOLD = 0.55;
export const DEFAULT_KERNEL_SPLIT_THRESHOLD = 0.72;
export const DEFAULT_MIN_QUALITY_SCORE = 0.45;
export const MAX_KERNELS_PER_CLUSTER = 5;

export function cosineSimilarity(a: number[], b: number[]): number {
  if (a.length === 0 || a.length !== b.length) return -1;
  let dot = 0;
  let normA = 0;
  let normB = 0;
  for (let i = 0; i < a.length; i++) {
    dot += a[i] * b[i];
    normA += a[i] * a[i];
    normB += b[i] * b[i];
  }
  if (normA === 0 || normB === 0) return -1;
  return dot / (Math.sqrt(normA) * Math.sqrt(normB));
}

export function normalizeVector(vec: number[]): number[] {
  let norm = 0;
  for (let i = 0; i < vec.length; i++) norm += vec[i] * vec[i];
  const mag = Math.sqrt(norm);
  if (!Number.isFinite(mag) || mag === 0) return vec.slice();
  return vec.map((v) => v / mag);
}

/**
 * Estimates a lightweight [0..1] quality score from detector confidence,
 * face pixel size, and bounding-box geometry. Low-quality faces remain stored
 * for browsing but should not pollute person centroids/kernels.
 */
export function computeFaceQualityScore(
  face: Pick<DetectedFace, "width" | "height" | "confidence" | "eyeDistance">,
  imageWidth = 0,
  imageHeight = 0,
): number {
  const conf = Math.max(0, Math.min(1, Number.isFinite(face.confidence) ? face.confidence : 0));
  const area = Math.max(0, Math.min(1, face.width * face.height));

  // Normalize relative face size: ~4% of frame area already scores high.
  let sizeScore = Math.min(1, area / 0.04);
  if (imageWidth > 0 && imageHeight > 0) {
    const minSidePx = Math.min(face.width * imageWidth, face.height * imageHeight);
    const pxScore = Math.min(1, Math.max(0, (minSidePx - 24) / 72));
    sizeScore = Math.min(sizeScore, pxScore);
  }

  // Penalize extreme clipped aspect ratios (side profiles / edge crops).
  const ratio = face.height > 0 ? face.width / face.height : 0;
  const aspectScore = ratio >= 0.45 && ratio <= 1.35 ? 1 : 0.5;

  const eyeBonus =
    face.eyeDistance !== undefined && face.eyeDistance > 0.02 ? 0.05 : 0;

  const raw = conf * 0.55 + sizeScore * 0.35 + aspectScore * 0.1 + eyeBonus;
  return Math.max(0, Math.min(1, raw));
}

export function coOccurrenceKey(idA: string, idB: string): string {
  return idA < idB ? `${idA}::${idB}` : `${idB}::${idA}`;
}

/**
 * Builds symmetric cannot-link pairs for kernels or clusters appearing in the
 * same photo. Two distinct detections in one image almost never depict the
 * same person (mirrors Google Photos' co-occurrence repel constraint).
 */
export function computeCoOccurrencePairs(
  faces: Array<Pick<StoredFaceRecord, "fileId" | "kernelId" | "clusterId">>,
  scope: "kernel" | "cluster" = "cluster",
): Set<string> {
  const byFile = new Map<string, string[]>();
  for (const face of faces) {
    const id = scope === "kernel" ? face.kernelId : face.clusterId;
    if (!id || !face.fileId) continue;
    const list = byFile.get(face.fileId) ?? [];
    if (!list.includes(id)) list.push(id);
    byFile.set(face.fileId, list);
  }

  const pairs = new Set<string>();
  for (const ids of byFile.values()) {
    if (ids.length < 2) continue;
    for (let i = 0; i < ids.length; i++) {
      for (let j = i + 1; j < ids.length; j++) {
        pairs.add(coOccurrenceKey(ids[i], ids[j]));
      }
    }
  }
  return pairs;
}

export function hasCoOccurrenceConflict(
  candidateGroupId: string,
  otherGroupIdsInSameFile: Iterable<string>,
  repelPairs?: Set<string>,
): boolean {
  for (const other of otherGroupIdsInSameFile) {
    if (!other) continue;
    if (other === candidateGroupId) return true;
    if (repelPairs && repelPairs.has(coOccurrenceKey(candidateGroupId, other))) {
      return true;
    }
  }
  return false;
}

/**
 * Updates a running unit-length centroid when adding one new embedding.
 */
export function updateCentroid(
  centroid: number[],
  existingCount: number,
  incoming: number[],
  weight = 1,
): number[] {
  if (centroid.length === 0 || existingCount <= 0) {
    return normalizeVector(incoming);
  }
  if (centroid.length !== incoming.length) {
    return normalizeVector(centroid);
  }
  const safeWeight = Number.isFinite(weight) && weight > 0 ? weight : 1;
  const denom = existingCount + safeWeight;
  const combined = centroid.map(
    (v, i) => (v * existingCount + incoming[i] * safeWeight) / denom,
  );
  return normalizeVector(combined);
}

/**
 * Finds the closest matching local cluster for a face embedding above `threshold`.
 * Returns `null` when a new cluster should be created.
 */
export function matchClusterForEmbedding(
  embedding: number[],
  clusters: FaceCluster[],
  threshold = DEFAULT_FACE_MATCH_THRESHOLD,
): FaceCluster | null {
  let best: FaceCluster | null = null;
  let bestScore = threshold;
  for (const cluster of clusters) {
    if (!cluster.centroid.length) continue;
    const score = cosineSimilarity(embedding, cluster.centroid);
    if (score >= bestScore) {
      bestScore = score;
      best = cluster;
    }
  }
  return best;
}

export interface KernelMatchResult {
  kernel: FaceKernel;
  score: number;
}

/**
 * Matches an embedding against multi-prototype kernels while enforcing
 * same-photo cannot-link repel constraints.
 */
export function matchBestKernel(
  embedding: number[],
  kernels: FaceKernel[],
  options: {
    threshold?: number;
    blockedClusterIds?: Iterable<string>;
    blockedKernelIds?: Iterable<string>;
  } = {},
): KernelMatchResult | null {
  const threshold = options.threshold ?? DEFAULT_FACE_MATCH_THRESHOLD;
  const blockedClusters = new Set(options.blockedClusterIds ?? []);
  const blockedKernels = new Set(options.blockedKernelIds ?? []);

  let best: KernelMatchResult | null = null;
  for (const kernel of kernels) {
    if (!kernel.centroid.length) continue;
    if (blockedKernels.has(kernel.id) || blockedClusters.has(kernel.clusterId)) {
      continue;
    }
    const score = cosineSimilarity(embedding, kernel.centroid);
    if (score >= threshold && (!best || score > best.score)) {
      best = { kernel, score };
    }
  }
  return best;
}

/**
 * Computes a merged centroid weighted by each cluster's member count.
 */
export function mergeClusterCentroids(
  target: Pick<FaceCluster, "centroid" | "count">,
  source: Pick<FaceCluster, "centroid" | "count">,
): number[] {
  const total = target.count + source.count;
  if (total <= 0) return normalizeVector(target.centroid);
  if (target.centroid.length !== source.centroid.length) {
    return normalizeVector(target.count >= source.count ? target.centroid : source.centroid);
  }
  const blended = target.centroid.map(
    (v, i) => (v * target.count + source.centroid[i] * source.count) / total,
  );
  return normalizeVector(blended);
}

export function canMergeClusters(
  clusterAId: string,
  clusterBId: string,
  coOccurrencePairs: Set<string>,
): boolean {
  if (!clusterAId || !clusterBId || clusterAId === clusterBId) return false;
  return !coOccurrencePairs.has(coOccurrenceKey(clusterAId, clusterBId));
}

export interface AssignEmbeddingsResult {
  faces: StoredFaceRecord[];
  kernels: FaceKernel[];
  clusters: FaceCluster[];
  assignedCount: number;
}

/**
 * Runs incremental multi-kernel clustering with quality gating and same-photo
 * co-occurrence repel purely in memory (persisted locally by `localFaceStore`).
 */
export function clusterFaceEmbeddings(
  channelId: string,
  existingFaces: StoredFaceRecord[],
  existingKernels: FaceKernel[],
  existingClusters: FaceCluster[],
  options: {
    matchThreshold?: number;
    kernelSplitThreshold?: number;
    minQualityScore?: number;
    maxKernelsPerCluster?: number;
    now?: number;
  } = {},
): AssignEmbeddingsResult {
  const matchThreshold = options.matchThreshold ?? DEFAULT_FACE_MATCH_THRESHOLD;
  const kernelSplitThreshold = options.kernelSplitThreshold ?? DEFAULT_KERNEL_SPLIT_THRESHOLD;
  const minQualityScore = options.minQualityScore ?? DEFAULT_MIN_QUALITY_SCORE;
  const maxKernelsPerCluster = options.maxKernelsPerCluster ?? MAX_KERNELS_PER_CLUSTER;
  const now = options.now ?? Date.now();

  const faces = existingFaces.map((f) => ({ ...f }));
  const kernels = existingKernels.map((k) => ({ ...k, centroid: k.centroid.slice() }));
  const clusters = existingClusters.map((c) => ({
    ...c,
    kernelIds: c.kernelIds.slice(),
    centroid: c.centroid.slice(),
  }));

  const clusterById = new Map(clusters.map((c) => [c.id, c]));
  const kernelsByCluster = new Map<string, FaceKernel[]>();
  for (const k of kernels) {
    const list = kernelsByCluster.get(k.clusterId) ?? [];
    list.push(k);
    kernelsByCluster.set(k.clusterId, list);
  }

  // Track which clusters already appear in each photo for cannot-link repel.
  const clustersInFile = new Map<string, Set<string>>();
  for (const face of faces) {
    if (!face.clusterId) continue;
    const set = clustersInFile.get(face.fileId) ?? new Set<string>();
    set.add(face.clusterId);
    clustersInFile.set(face.fileId, set);
  }

  let seq = 0;
  let assignedCount = 0;
  const nextId = (prefix: string) => `${prefix}_${now.toString(36)}_${(++seq).toString(36)}`;

  for (const face of faces) {
    if (face.clusterId || !face.embedding || face.embedding.length === 0) continue;
    const vec = normalizeVector(face.embedding);
    const quality = Number.isFinite(face.qualityScore) ? face.qualityScore : 0.5;
    const fileClusters = clustersInFile.get(face.fileId) ?? new Set<string>();
    const match = matchBestKernel(vec, kernels, {
      threshold: matchThreshold,
      blockedClusterIds: fileClusters,
    });

    if (fileClusters.size > 0) {
      face.usedInRepelScore = true;
    }

    if (match) {
      const cluster = clusterById.get(match.kernel.clusterId);
      if (cluster) {
        const personKernels = kernelsByCluster.get(cluster.id) ?? [];
        const shouldSpawnSubKernel =
          match.score < kernelSplitThreshold &&
          quality >= minQualityScore &&
          personKernels.length < maxKernelsPerCluster;

        if (shouldSpawnSubKernel) {
          const newKernel: FaceKernel = {
            id: nextId("kern"),
            channelId,
            clusterId: cluster.id,
            centroid: vec,
            size: 1,
            avgQuality: quality,
            coverFaceId: face.id,
            updatedAt: now,
          };
          kernels.push(newKernel);
          personKernels.push(newKernel);
          kernelsByCluster.set(cluster.id, personKernels);
          cluster.kernelIds.push(newKernel.id);
          face.kernelId = newKernel.id;
        } else {
          // Only high-quality faces update kernel centroids to prevent drift.
          if (quality >= minQualityScore) {
            match.kernel.centroid = updateCentroid(
              match.kernel.centroid,
              match.kernel.size,
              vec,
              Math.max(0.25, quality),
            );
            match.kernel.avgQuality =
              (match.kernel.avgQuality * match.kernel.size + quality) /
              (match.kernel.size + 1);
          }
          match.kernel.size += 1;
          match.kernel.updatedAt = now;
          face.kernelId = match.kernel.id;
        }

        cluster.centroid =
          quality >= minQualityScore
            ? updateCentroid(cluster.centroid, cluster.count, vec, Math.max(0.25, quality))
            : cluster.centroid;
        cluster.count += 1;
        cluster.coverFaceId ??= face.id;
        cluster.updatedAt = now;
        face.clusterId = cluster.id;
        fileClusters.add(cluster.id);
        clustersInFile.set(face.fileId, fileClusters);
        assignedCount++;
        continue;
      }
    }

    // Create a new person cluster only when quality passes gate OR no better match exists.
    if (quality < minQualityScore * 0.5) continue;
    const clusterId = nextId("person");
    const kernelId = nextId("kern");
    const newKernel: FaceKernel = {
      id: kernelId,
      channelId,
      clusterId,
      centroid: vec,
      size: 1,
      avgQuality: quality,
      coverFaceId: face.id,
      updatedAt: now,
    };
    const newCluster: FaceCluster = {
      id: clusterId,
      channelId,
      name: "",
      kernelIds: [kernelId],
      centroid: vec,
      count: 1,
      coverFaceId: face.id,
      updatedAt: now,
    };
    kernels.push(newKernel);
    clusters.push(newCluster);
    clusterById.set(clusterId, newCluster);
    kernelsByCluster.set(clusterId, [newKernel]);

    face.kernelId = kernelId;
    face.clusterId = clusterId;
    fileClusters.add(clusterId);
    clustersInFile.set(face.fileId, fileClusters);
    assignedCount++;
  }

  return { faces, kernels, clusters, assignedCount };
}
