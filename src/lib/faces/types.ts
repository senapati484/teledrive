export interface DetectedFace {
  /** Normalized bounding box [0..1] relative to source image width/height. */
  x: number;
  y: number;
  width: number;
  height: number;
  confidence: number;
  eyeDistance?: number;
  /** Optional local quality score [0..1] used to gate kernel updates. */
  qualityScore?: number;
  /** Optional tiny pre-cropped thumbnail data URL (e.g. 96x96 WebP, ~1-3 KB). */
  cropDataUrl?: string;
  /** Optional L2-normalized embedding vector (populated by opt-in Phase 2 model). */
  embedding?: number[];
}

export interface FaceDetectionResult {
  supported: boolean;
  engine: "android-media-facedetector" | "browser-shape-detector" | "none";
  faces: DetectedFace[];
  width?: number;
  height?: number;
  error?: string;
}

/** Resumable 3-stage pipeline modeled after ODFC state tracking. */
export type FaceMediaStage =
  | "pending"
  | "detected"
  | "extracted"
  | "clustered"
  | "skipped";

export interface FaceMediaStatusRecord {
  /** Scoped key: `${channelId}:${fileId}` */
  id: string;
  channelId: string;
  fileId: string;
  messageId: number;
  state: FaceMediaStage;
  faceCount: number;
  detectionTimeMs: number | null;
  extractionTimeMs: number | null;
  clusteringTimeMs: number | null;
  isReclustering: boolean;
  error: string | null;
  updatedAt: number;
}

export interface StoredFaceRecord {
  id: string;
  channelId: string;
  fileId: string;
  messageId: number;
  bbox: {
    x: number;
    y: number;
    width: number;
    height: number;
  };
  confidence: number;
  /** Quality gate score [0..1]; low-quality faces stay browsable without poisoning kernels. */
  qualityScore: number;
  /** Pre-cropped tiny thumbnail (data:image/webp;base64,...) stored strictly locally. */
  faceCrop?: string;
  embedding?: number[];
  kernelId: string | null;
  clusterId: string | null;
  /** True when this face participated in a same-photo cannot-link repel constraint. */
  usedInRepelScore?: boolean;
  indexedAt: number;
}

/**
 * A single sub-prototype (e.g. one lighting/angle/glasses/age appearance)
 * belonging to a `FaceCluster`. Keeping multiple kernels per person avoids
 * dragging a single centroid toward an average mush.
 */
export interface FaceKernel {
  id: string;
  channelId: string;
  clusterId: string;
  centroid: number[];
  size: number;
  avgQuality: number;
  coverFaceId: string | null;
  updatedAt: number;
}

export interface FaceCluster {
  id: string;
  channelId: string;
  name: string;
  /** Representative kernel IDs attached to this person (capped for lightweight RAM). */
  kernelIds: string[];
  /** Legacy/fallback centroid retained for backward compatibility with v1 records. */
  centroid: number[];
  count: number;
  coverFaceId: string | null;
  updatedAt: number;
}

export interface FaceTombstoneRecord {
  id: string;
  channelId: string;
  entityType: "file" | "kernel" | "cluster";
  entityId: string;
  deletedAt: number;
}
