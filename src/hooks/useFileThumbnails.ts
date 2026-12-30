import { useCallback, useEffect, useState } from "react";
import type { TeleFile } from "@/lib/types";
import {
  getCachedThumbnailUrl,
  invalidateThumbnailCache,
  requestFileThumbnails,
} from "@/lib/files/thumbnails";

/**
 * Shared lazy thumbnail loader reusing TeleDrive's in-memory + disk preview cache.
 * Requests thumbnails only for the passed slice of visible files.
 */
export function useFileThumbnails(files: TeleFile[]) {
  const [thumbUrls, setThumbUrls] = useState<Record<string, string>>({});
  const [failedThumbSrcs, setFailedThumbSrcs] = useState<Record<string, string>>({});

  useEffect(() => {
    if (files.length === 0) return;
    return requestFileThumbnails(files, (fileId, url) => {
      setThumbUrls((prev) => (prev[fileId] === url ? prev : { ...prev, [fileId]: url }));
    });
  }, [files]);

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
