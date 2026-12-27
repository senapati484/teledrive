import { getPlatform } from "@/lib/platform";
import { computeFaceQualityScore } from "./clustering";
import type { DetectedFace, FaceDetectionResult } from "./types";
import type { TeleFile } from "@/lib/types";

export function isPhotoCandidateForFaces(file: TeleFile): boolean {
  if (!file.messageId || file.messageId <= 0 || file.trashed) return false;
  if (file.enc && file.enc.v === 1) return false;
  const mime = (file.mime || "").toLowerCase();
  if (mime === "image/svg+xml" || /\.svg$/i.test(file.name)) return false;
  if (/\.(raw|cr2|nef|arw|dng|psd)$/i.test(file.name)) return false;
  if (mime.startsWith("image/")) return true;
  return /\.(jpe?g|png|webp|bmp|avif|gif)$/i.test(file.name);
}

interface AndroidFacesBridge {
  isSupported?: () => boolean;
  detectFacesFromFile?: (absPath: string) => string;
  detectFacesFromFileWithCrops?: (absPath: string) => string;
  detectFacesFromBase64?: (dataUrlOrBase64: string) => string;
}

interface BrowserFaceDetectorLike {
  detect: (
    image: HTMLImageElement | ImageBitmap,
  ) => Promise<Array<{ boundingBox: DOMRectReadOnly }>>;
}

declare global {
  interface Window {
    TeleDriveAndroidFaces?: AndroidFacesBridge;
    FaceDetector?: new (opts?: { fastMode?: boolean; maxDetectedFaces?: number }) => BrowserFaceDetectorLike;
  }
}

function getAndroidFacesBridge(): AndroidFacesBridge | null {
  if (typeof window === "undefined") return null;
  if (getPlatform() !== "android") return null;
  return window.TeleDriveAndroidFaces ?? null;
}

/**
 * Returns true when a strictly on-device face detector is available on this
 * runtime (Android native bridge or browser local Shape Detection API).
 */
export function isLocalFaceDetectionSupported(): boolean {
  const androidBridge = getAndroidFacesBridge();
  if (androidBridge && typeof androidBridge.detectFacesFromFile === "function") {
    try {
      return typeof androidBridge.isSupported === "function"
        ? Boolean(androidBridge.isSupported())
        : true;
    } catch {
      return false;
    }
  }
  return typeof window !== "undefined" && typeof window.FaceDetector === "function";
}

function clamp01(n: number): number {
  if (!Number.isFinite(n)) return 0;
  return Math.max(0, Math.min(1, n));
}

function parseFaces(raw: unknown, imgW = 0, imgH = 0): DetectedFace[] {
  if (!Array.isArray(raw)) return [];
  const parsed: DetectedFace[] = [];
  for (const item of raw) {
    if (!item || typeof item !== "object") continue;
    const r = item as Record<string, unknown>;
    const width = clamp01(Number(r.width));
    const height = clamp01(Number(r.height));
    if (width <= 0 || height <= 0) continue;
    const confidence = clamp01(Number(r.confidence));
    const eyeDistance = Number.isFinite(Number(r.eyeDistance))
      ? Number(r.eyeDistance)
      : undefined;
    const qualityScore = Number.isFinite(Number(r.qualityScore))
      ? clamp01(Number(r.qualityScore))
      : computeFaceQualityScore({ width, height, confidence, eyeDistance }, imgW, imgH);
    const cropDataUrl =
      typeof r.cropDataUrl === "string" && r.cropDataUrl.startsWith("data:image/")
        ? r.cropDataUrl
        : undefined;
    parsed.push({
      x: clamp01(Number(r.x)),
      y: clamp01(Number(r.y)),
      width,
      height,
      confidence,
      qualityScore,
      ...(eyeDistance !== undefined ? { eyeDistance } : {}),
      ...(cropDataUrl ? { cropDataUrl } : {}),
    });
  }
  return parsed;
}

/**
 * Runs 100% local face detection against an already-downloaded file on Android.
 * Never transmits image data or metadata over the network.
 */
export function detectFacesInLocalFile(
  absPath: string,
  options: { includeCrops?: boolean } = {},
): FaceDetectionResult {
  const bridge = getAndroidFacesBridge();
  if (!bridge || typeof bridge.detectFacesFromFile !== "function") {
    return { supported: false, engine: "none", faces: [] };
  }
  try {
    const raw =
      options.includeCrops && typeof bridge.detectFacesFromFileWithCrops === "function"
        ? bridge.detectFacesFromFileWithCrops(absPath)
        : bridge.detectFacesFromFile(absPath);
    const parsed = JSON.parse(raw) as {
      supported?: boolean;
      faces?: unknown;
      width?: number;
      height?: number;
      error?: string;
    };
    return {
      supported: Boolean(parsed?.supported),
      engine: "android-media-facedetector",
      faces: parseFaces(parsed?.faces, parsed?.width ?? 0, parsed?.height ?? 0),
      width: parsed?.width,
      height: parsed?.height,
      error: parsed?.error,
    };
  } catch (err) {
    return {
      supported: true,
      engine: "android-media-facedetector",
      faces: [],
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

/**
 * Runs 100% on-device face detection against a base64/data-URL thumbnail
 * (used to index already-uploaded Telegram photos with minimal RAM and zero
 * cloud AI calls).
 */
export function detectFacesInBase64(dataUrlOrBase64: string): FaceDetectionResult {
  const bridge = getAndroidFacesBridge();
  if (!bridge || typeof bridge.detectFacesFromBase64 !== "function") {
    return { supported: false, engine: "none", faces: [] };
  }
  try {
    const raw = bridge.detectFacesFromBase64(dataUrlOrBase64);
    const parsed = JSON.parse(raw) as {
      supported?: boolean;
      faces?: unknown;
      width?: number;
      height?: number;
      error?: string;
    };
    return {
      supported: Boolean(parsed?.supported),
      engine: "android-media-facedetector",
      faces: parseFaces(parsed?.faces, parsed?.width ?? 0, parsed?.height ?? 0),
      width: parsed?.width,
      height: parsed?.height,
      error: parsed?.error,
    };
  } catch (err) {
    return {
      supported: true,
      engine: "android-media-facedetector",
      faces: [],
      error: err instanceof Error ? err.message : String(err),
    };
  }
}

/**
 * Generates a tiny 96x96 WebP crop on-device for fast People grid rendering.
 */
function buildLocalWebpCrop(
  image: HTMLImageElement | ImageBitmap,
  xNorm: number,
  yNorm: number,
  wNorm: number,
  hNorm: number,
  imgW: number,
  imgH: number,
): string | undefined {
  if (typeof document === "undefined") return undefined;
  try {
    const canvas = document.createElement("canvas");
    canvas.width = 96;
    canvas.height = 96;
    const ctx = canvas.getContext("2d");
    if (!ctx) return undefined;
    const sx = Math.max(0, Math.floor(xNorm * imgW));
    const sy = Math.max(0, Math.floor(yNorm * imgH));
    const sw = Math.max(1, Math.min(imgW - sx, Math.floor(wNorm * imgW)));
    const sh = Math.max(1, Math.min(imgH - sy, Math.floor(hNorm * imgH)));
    ctx.drawImage(image, sx, sy, sw, sh, 0, 0, 96, 96);
    const url = canvas.toDataURL("image/webp", 0.7);
    return url.startsWith("data:image/") ? url : undefined;
  } catch {
    return undefined;
  }
}

/**
 * Runs local on-device face detection using the browser Shape Detection API
 * when supported by the runtime (e.g. Chromium WebView). Zero network traffic.
 */
export async function detectFacesInImageElement(
  image: HTMLImageElement | ImageBitmap,
  options: { includeCrops?: boolean } = {},
): Promise<FaceDetectionResult> {
  if (typeof window === "undefined" || typeof window.FaceDetector !== "function") {
    return { supported: false, engine: "none", faces: [] };
  }
  const width = "naturalWidth" in image ? image.naturalWidth : image.width;
  const height = "naturalHeight" in image ? image.naturalHeight : image.height;
  if (!width || !height) {
    return { supported: true, engine: "browser-shape-detector", faces: [] };
  }
  try {
    const detector = new window.FaceDetector({ fastMode: true, maxDetectedFaces: 12 });
    const detected = await detector.detect(image);
    const faces: DetectedFace[] = detected.map((d) => {
      const x = clamp01(d.boundingBox.x / width);
      const y = clamp01(d.boundingBox.y / height);
      const w = clamp01(d.boundingBox.width / width);
      const h = clamp01(d.boundingBox.height / height);
      const qualityScore = computeFaceQualityScore(
        { width: w, height: h, confidence: 1 },
        width,
        height,
      );
      return {
        x,
        y,
        width: w,
        height: h,
        confidence: 1,
        qualityScore,
        ...(options.includeCrops
          ? { cropDataUrl: buildLocalWebpCrop(image, x, y, w, h, width, height) }
          : {}),
      };
    });
    return {
      supported: true,
      engine: "browser-shape-detector",
      faces,
      width,
      height,
    };
  } catch (err) {
    return {
      supported: true,
      engine: "browser-shape-detector",
      faces: [],
      error: err instanceof Error ? err.message : String(err),
    };
  }
}
