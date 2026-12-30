import { useCallback, useEffect, useRef, useState } from "react";
import type { TeleFile } from "@/lib/types";
import {
  getCachedThumbnailUrl,
  invalidateThumbnailCache,
  requestFileThumbnails,
  subscribeThumbnailCacheClear,
  subscribeThumbnailResolved,
} from "@/lib/files/thumbnails";

/**
 * Shared lazy thumbnail loader reusing TeleDrive's in-memory + disk preview cache.
 * Batches resolved URL updates in a 50ms window to avoid N full re-renders when
 * cached thumbnails burst in simultaneously, and clears React state on low-memory purges.
 */
export function useFileThumbnails(files: TeleFile[]) {
  const [thumbUrls, setThumbUrls] = useState<Record<string, string>>({});
  const [failedThumbSrcs, setFailedThumbSrcs] = useState<Record<string, string>>({});
  const pendingRef = useRef<Record<string, string>>({});
  const flushTimerRef = useRef<number | null>(null);
  const filesByKeyRef = useRef<Map<string, string>>(new Map());

  const scheduleFlush = useCallback((fileId: string, url: string) => {
    pendingRef.current[fileId] = url;
    if (flushTimerRef.current === null) {
      flushTimerRef.current = window.setTimeout(() => {
        flushTimerRef.current = null;
        const batch = pendingRef.current;
        pendingRef.current = {};
        const keys = Object.keys(batch);
        if (keys.length === 0) return;
        setThumbUrls((prev) => {
          let changed = false;
          let next = prev;
          for (const k of keys) {
            if (prev[k] !== batch[k]) {
              if (!changed) {
                next = { ...prev };
                changed = true;
              }
              next[k] = batch[k];
            }
          }
          return next;
        });
      }, 50);
    }
  }, []);

  useEffect(() => {
    const unsubClear = subscribeThumbnailCacheClear(() => {
      pendingRef.current = {};
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
      setThumbUrls({});
      setFailedThumbSrcs({});
    });
    const unsubResolved = subscribeThumbnailResolved((channelId, messageId, url) => {
      const fileId = filesByKeyRef.current.get(`${channelId}:${messageId}`);
      if (fileId) scheduleFlush(fileId, url);
    });
    return () => {
      unsubClear();
      unsubResolved();
      if (flushTimerRef.current !== null) {
        window.clearTimeout(flushTimerRef.current);
        flushTimerRef.current = null;
      }
      pendingRef.current = {};
    };
  }, [scheduleFlush]);

  useEffect(() => {
    const map = new Map<string, string>();
    for (const f of files) {
      if (f.messageId) map.set(`${f.channelId}:${f.messageId}`, f.id);
    }
    filesByKeyRef.current = map;
    if (files.length === 0) return;

    const cancel = requestFileThumbnails(files, scheduleFlush);
    return () => {
      cancel();
    };
  }, [files, scheduleFlush]);

  const getThumbSrc = useCallback(
    (file: TeleFile): string | undefined => {
      const raw = file.thumbnailUrl || thumbUrls[file.id] || getCachedThumbnailUrl(file);
      if (!raw || failedThumbSrcs[file.id] === raw) return undefined;
      return raw;
    },
    [thumbUrls, failedThumbSrcs]
  );

  const handleThumbError = useCallback((file: TeleFile, badSrc: string) => {
    setFailedThumbSrcs((prev) =>
      prev[file.id] === badSrc ? prev : { ...prev, [file.id]: badSrc }
    );
    invalidateThumbnailCache(file);
  }, []);

  return { getThumbSrc, handleThumbError };
}
