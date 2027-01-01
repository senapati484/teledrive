import { clearThumbnailMemoryCache } from "../files/thumbnails";
import { clearNativeSearchIndex } from "../search/nativeSearch";
import { useFileStore } from "../../stores/fileStore";

export const LOW_MEMORY_EVENT = "teledrive:low-memory";

type LowMemoryListener = (level: number) => void;

const listeners = new Set<LowMemoryListener>();
let initialized = false;
let lastPressureAt = 0;

/**
 * Returns true if the OS reported low memory within the last 15 seconds.
 * Background workers (e.g. local face scanning) pause automatically.
 */
export function isLowMemoryPressure(windowMs = 15_000): boolean {
  if (lastPressureAt <= 0) return false;
  return Date.now() - lastPressureAt < windowMs;
}

export function subscribeLowMemory(listener: LowMemoryListener): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function triggerLowMemoryCleanup(level = 80): void {
  lastPressureAt = Date.now();
  clearThumbnailMemoryCache();
  useFileStore.getState().clearSnapshots();
  void clearNativeSearchIndex();
  for (const listener of listeners) {
    try {
      listener(level);
    } catch {
      /* ignore listener errors during memory pressure */
    }
  }
}

/**
 * Attaches the global listener for Android `onTrimMemory` / `onLowMemory`
 * events so TeleDrive immediately sheds thumbnail and transient buffers.
 */
export function initMemoryGuard(): () => void {
  if (typeof window === "undefined" || initialized) {
    return () => {};
  }
  initialized = true;
  const onEvent = (evt: Event) => {
    const level = Number((evt as CustomEvent<{ level?: number }>).detail?.level ?? 80);
    triggerLowMemoryCleanup(Number.isFinite(level) ? level : 80);
  };
  window.addEventListener(LOW_MEMORY_EVENT, onEvent);
  return () => {
    window.removeEventListener(LOW_MEMORY_EVENT, onEvent);
    initialized = false;
  };
}
