import { Outlet, Link, useNavigate, useLocation } from "react-router-dom";
import { logger } from "@/lib/logger";
import React, { useEffect, useMemo, useState, useRef, useCallback } from "react";
import { useTranslation } from "react-i18next";
import {
  HardDrive,
  Clock,
  Star,
  Trash2,
  Settings,
  Lock,
  Menu,
  Loader2,
  Archive,
  AlertTriangle,
  RefreshCw,
  Cloud,
  Shield,
  Sun,
  Moon,
  ChevronLeft,
  FolderUp,
} from "lucide-react";
import { DriveSidebar } from "./DriveSidebar";
import { NewActionButton } from "./NewActionButton";
import { useAuthStore } from "@/stores/authStore";
import { formatAccountInitials, formatAccountLabel } from "@/lib/telegram/accounts";
import { useUIStore } from "@/stores/uiStore";
import { useFileStore } from "@/stores/fileStore";
import { useFileActions } from "@/hooks/useFileActions";
import { useViewportLayout } from "@/hooks/useIsMobile";
import SearchBar from "./SearchBar";
import { Button } from "@/components/ui/button";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Sheet, SheetContent, SheetTrigger } from "@/components/ui/sheet";
import { useAppLockStore } from "@/stores/appLockStore";

import { cn, safeDecodeURIComponent } from "@/lib/utils";
import { retryIndexNow } from "@/lib/telegram/bootstrap";
import { runManualSync } from "@/lib/sync/manualSync";
import { toast } from "sonner";
import { isBackupItem } from "@/lib/backup/visibility";
import { triggerFilePicker, triggerFolderPicker } from "@/lib/upload/fileSelector";
import { collectDroppedFilesAndFolders } from "@/lib/upload/droppedFiles";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import {
  addFilesToUploadQueue,
  enqueueNativePathsForUpload,
  ensureDroppedEmptyFolders,
} from "@/lib/upload/uploadManager";
import { UploadProgressPanel } from "@/components/upload/UploadProgressPanel";
import { BackupProgressOverlay } from "@/components/backup/BackupProgressOverlay";
import { downloadFileFromTelegram } from "@/lib/telegram/downloader";
import { downloadSelectionAsZip } from "@/lib/telegram/zipDownloader";
import { FilePreviewModal } from "@/components/preview/FilePreviewModal";
import RecoveryDialog from "@/components/settings/RecoveryDialog";
import { TeleFile } from "@/lib/types";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";
import { useIsPro } from "@/hooks/useIsPro";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { getModKey } from "@/lib/os";

const DND_PAYLOAD_MIME = "application/x-teledrive-item-ids";

/**
 * Persistent banner shown while discovery cannot verify a complete index.
 * Writes are blocked in this state; the Retry button triggers an immediate
 * discovery attempt instead of waiting for the backoff timer.
 */
const IndexLoadBanner = React.memo(function IndexLoadBanner() {
  const indexLoadState = useFileStore((state) => state.indexLoadState);
  const indexLoadError = useFileStore((state) => state.indexLoadError);
  const hasCachedFiles = useFileStore((state) => state.files.length > 0);
  const [retrying, setRetrying] = useState(false);
  const { t } = useTranslation("messages");

  if (indexLoadState !== "incomplete") return null;

  const reason =
    indexLoadError &&
    ["not_found", "partial_manifest", "timeout", "network"].includes(indexLoadError)
      ? t(`indexLoad.reason.${indexLoadError}`)
      : null;

  return (
    <div
      role="status"
      aria-live="polite"
      className="m-3 md:m-4 mb-0 rounded-2xl border border-amber-300/70 dark:border-amber-800/50 bg-amber-50 dark:bg-amber-950/40 px-4 py-3 flex flex-col sm:flex-row sm:items-center gap-3"
    >
      <div className="flex items-start gap-2.5 flex-1 min-w-0">
        <AlertTriangle className="h-4.5 w-4.5 shrink-0 text-amber-700 dark:text-amber-300 mt-0.5" />
        <div className="min-w-0">
          <p className="text-sm font-semibold text-amber-900 dark:text-amber-100">
            {t("indexLoad.bannerTitle")}
          </p>
          <p className="text-xs text-amber-800/90 dark:text-amber-200/80">
            {hasCachedFiles ? t("indexLoad.bannerBodyCached") : t("indexLoad.bannerBodyEmpty")}
            {reason ? ` ${reason}` : ""}
          </p>
        </div>
      </div>
      <Button
        size="sm"
        variant="outline"
        onClick={() => {
          setRetrying(true);
          retryIndexNow();
          setTimeout(() => setRetrying(false), 2000);
        }}
        className="shrink-0 border-amber-300 dark:border-amber-700 bg-white/70 dark:bg-transparent text-amber-900 dark:text-amber-100 hover:bg-white dark:hover:bg-amber-900/30"
      >
        <RefreshCw className={cn("h-3.5 w-3.5 mr-1.5", retrying && "animate-spin")} />
        {retrying ? t("indexLoad.retrying") : t("indexLoad.retry")}
      </Button>
    </div>
  );
});

const IndexQueuePill = React.memo(function IndexQueuePill() {
  const isSyncing = useFileStore((state) => state.isSyncing);
  const indexQueueState = useFileStore((state) => state.indexQueueState);
  const indexQueueRetryInSec = useFileStore((state) => state.indexQueueRetryInSec);
  const indexQueueError = useFileStore((state) => state.indexQueueError);
  const { t } = useTranslation("drive");

  if (
    indexQueueState !== "failed" &&
    indexQueueState !== "retrying" &&
    (!isSyncing || indexQueueState !== "saving") &&
    indexQueueState !== "syncing-remote" &&
    indexQueueState !== "backup-running"
  ) {
    return null;
  }

  return (
    <div
      role="status"
      aria-live="polite"
      title={
        indexQueueState === "failed"
          ? indexQueueError ?? t("indexQueue.saveFailedTitle")
          : indexQueueState === "retrying" && indexQueueError
          ? indexQueueError
          : indexQueueState === "syncing-remote"
          ? t("indexQueue.liveSyncTitle")
          : indexQueueState === "backup-running"
          ? t("indexQueue.backupSnapshotTitle")
          : undefined
      }
      className={cn(
        "flex items-center gap-1 sm:gap-1.5 px-2 sm:px-3 py-1 sm:py-1.5 rounded-full select-none animate-in fade-in duration-200 border text-xs shrink-0",
        indexQueueState === "failed"
          ? "bg-amber-50 dark:bg-amber-950/40 border-amber-300 dark:border-amber-700/50 text-amber-800 dark:text-amber-200"
          : indexQueueState === "syncing-remote" || indexQueueState === "backup-running"
          ? "bg-emerald-50 dark:bg-emerald-950/30 border-emerald-300 dark:border-emerald-800/50 text-emerald-800 dark:text-emerald-200"
          : "bg-[#edf2fc] dark:bg-[#161719] border-transparent text-[#444746] dark:text-[#c4c7c5]"
      )}
    >
      {indexQueueState === "failed" ? (
        <AlertTriangle className="h-3.5 w-3.5 shrink-0" />
      ) : indexQueueState === "syncing-remote" ? (
        <Cloud className="h-3.5 w-3.5 shrink-0" />
      ) : indexQueueState === "backup-running" ? (
        <Shield className="h-3.5 w-3.5 shrink-0" />
      ) : (
        <Loader2 className="h-3.5 w-3.5 animate-spin text-[#0b57d0] shrink-0" />
      )}
      <span className="text-[11px] font-semibold hidden sm:inline">
        {indexQueueState === "failed"
          ? t("indexQueue.saveFailed")
          : indexQueueState === "retrying" && indexQueueRetryInSec > 0
          ? t("indexQueue.retryingIn", { seconds: indexQueueRetryInSec })
          : indexQueueState === "syncing-remote"
          ? t("indexQueue.synced")
          : indexQueueState === "backup-running"
          ? t("indexQueue.backupInProgress")
          : t("indexQueue.syncing")}
      </span>
      {indexQueueState === "failed" && (
        <button
          type="button"
          onClick={() => {
            const fn = (window as any).__teledriveRetryIndex;
            const phone = useAuthStore.getState().phoneNumber;
            if (typeof fn === "function") {
              import("@/lib/secure/vault").then(({ getSecret, channelIdKey, VAULT_KEY_CHANNEL_ID }) =>
                (phone ? getSecret(channelIdKey(phone)) : Promise.resolve(null))
                  .then((cid) => cid || getSecret(VAULT_KEY_CHANNEL_ID))
                  .then((cid) => {
                    if (cid) fn(cid);
                  })
                  .catch(() => {})
              );
            }
          }}
          className="ml-1 inline-flex items-center gap-1 px-1.5 py-0.5 rounded bg-amber-200/80 dark:bg-amber-900/40 text-amber-900 dark:text-amber-100 text-[11px] font-semibold uppercase tracking-wide cursor-pointer"
        >
          <RefreshCw className="h-3 w-3" />
          {t("indexQueue.retry")}
        </button>
      )}
    </div>
  );
});

export default function DriveLayout() {
  const navigate = useNavigate();
  const location = useLocation();
  const { isCompact: isMobile, isTouchInput } = useViewportLayout();
  const { t } = useTranslation("drive");
  const appLockEnabled = useAppLockStore((s) => s.enabled);
  const lockNow = useAppLockStore((s) => s.lockNow);
  const phoneNumber = useAuthStore((state) => state.phoneNumber);
  const activeAccountId = useAuthStore((state) => state.activeAccountId);
  const displayName = useAuthStore((state) => state.displayName);
  const username = useAuthStore((state) => state.username);
  const modKey = useMemo(() => getModKey(), []);
  
  const {
    moveMultipleFilesOrFolders,
    moveMultipleToTrash,
    archiveMultiple,
    starMultiple,
  } = useFileActions();

  const [previewFile, setPreviewFile] = useState<TeleFile | null>(null);
  const [previewInitialEditMode, setPreviewInitialEditMode] = useState(false);
  const [shortcutsOpen, setShortcutsOpen] = useState(false);
  const [mobileActionsOpen, setMobileActionsOpen] = useState(false);
  const [isOnline, setIsOnline] = useState(navigator.onLine);
  const [mobileSearchOpen, setMobileSearchOpen] = useState(false);
  
  const [isDragging, setIsDragging] = useState(false);
  const [sidebarDragOverPath, setSidebarDragOverPath] = useState<string | null>(null);
  const dragCounter = useRef(0);

  useEffect(() => {
    const handleOnline = () => setIsOnline(true);
    const handleOffline = () => setIsOnline(false);
    window.addEventListener("online", handleOnline);
    window.addEventListener("offline", handleOffline);
    return () => {
      window.removeEventListener("online", handleOnline);
      window.removeEventListener("offline", handleOffline);
    };
  }, []);

  const actionableSidebarPaths = useMemo(
    () => new Set(["/drive/my-drive", "/drive/starred", "/drive/archived", "/drive/trash"]),
    [],
  );

  const handleSidebarDragOver = useCallback((e: React.DragEvent, path: string) => {
    if (actionableSidebarPaths.has(path)) {
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
    }
  }, [actionableSidebarPaths]);

  const handleSidebarDragEnter = useCallback((e: React.DragEvent, path: string) => {
    if (actionableSidebarPaths.has(path)) {
      e.preventDefault();
      setSidebarDragOverPath(path);
    }
  }, [actionableSidebarPaths]);

  const handleSidebarDragLeave = useCallback((e: React.DragEvent) => {
    // Only clear highlight when actually leaving the sidebar item (not entering a child)
    if (e.currentTarget.contains(e.relatedTarget as Node)) return;
    setSidebarDragOverPath(null);
  }, []);

  const handleSidebarDrop = useCallback(async (e: React.DragEvent, path: string) => {
    e.preventDefault();
    setSidebarDragOverPath(null);

    let fileIds = useFileStore.getState().draggedItemIds;
    if (!fileIds || fileIds.length === 0) {
      try {
        const raw = e.dataTransfer.getData(DND_PAYLOAD_MIME) || e.dataTransfer.getData("text/plain");
        if (raw) {
          const parsed = JSON.parse(raw);
          if (Array.isArray(parsed) && parsed.every((id) => typeof id === "string")) {
            fileIds = parsed;
          }
        }
      } catch {
        fileIds = [];
      }
    }

    useFileStore.getState().clearDraggedItemIds();

    if (!fileIds || fileIds.length === 0) return;

    if (path === "/drive/my-drive") {
      await moveMultipleFilesOrFolders(fileIds, "/");
    } else if (path === "/drive/starred") {
      await starMultiple(fileIds);
    } else if (path === "/drive/trash") {
      await moveMultipleToTrash(fileIds);
    } else if (path === "/drive/archived") {
      await archiveMultiple(fileIds);
    }

    useFileStore.getState().clearSelection();
  }, [actionableSidebarPaths, archiveMultiple, moveMultipleFilesOrFolders, moveMultipleToTrash, starMultiple]);

  // Pull-to-refresh & left-edge sidebar swipe states
  const [pullProgress, setPullProgress] = useState(0);
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [sidebarDragProgress, setSidebarDragProgress] = useState<number | null>(null);
  const touchStartRef = useRef(0);
  const edgeSwipeRef = useRef<{
    mode: "none" | "opening" | "closing";
    startX: number;
    startY: number;
    startTime: number;
    committed: boolean;
  }>({ mode: "none", startX: 0, startY: 0, startTime: 0, committed: false });
  const SIDEBAR_EDGE_PX = 28;
  const SIDEBAR_DRAWER_WIDTH = 280;

  // Intercept browser/webview back button (popstate)
  useEffect(() => {
    const handlePopState = () => {
      // If any modal is active, close them and consume the back action
      if (shortcutsOpen || mobileActionsOpen || previewFile) {
        setShortcutsOpen(false);
        setMobileActionsOpen(false);
        setPreviewFile(null);
      }
    };

    window.addEventListener("popstate", handlePopState);
    return () => {
      window.removeEventListener("popstate", handlePopState);
    };
  }, [shortcutsOpen, mobileActionsOpen, previewFile]);

  // Hook up keyboard shortcuts
  useKeyboardShortcuts({
    onToggleHelp: () => {
      setShortcutsOpen((prev) => {
        const next = !prev;
        if (next) {
          window.history.pushState({ modal: "shortcuts" }, "");
        }
        return next;
      });
    },
  });

  // Register upload, download, preview, and refresh listeners
  // Drag and drop handlers
  const handleDragEnter = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    dragCounter.current++;
    // Only show upload overlay for actual OS file drags, not internal TeleDrive item moves
    const hasOsFiles = e.dataTransfer.items && Array.from(e.dataTransfer.items).some(item => item.kind === "file");
    if (hasOsFiles) {
      setIsDragging(true);
    }
  };

  const handleDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    dragCounter.current--;
    if (dragCounter.current === 0) {
      setIsDragging(false);
    }
  };

  const handleDragOver = (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    // Show "move" cursor (no "+" badge on macOS) for internal TeleDrive drags.
    // Show "copy" cursor ("+" badge) for OS file uploads — that's the correct UX.
    const isInternalDrag = useFileStore.getState().draggedItemIds.length > 0;
    e.dataTransfer.dropEffect = isInternalDrag ? "move" : "copy";
  };

  const dropBaseFolderOverride = useMemo(
    () =>
      location.pathname === "/drive/my-drive" ||
      location.pathname.startsWith("/drive/folder/")
        ? undefined
        : "/",
    [location.pathname]
  );
  const dropBaseFolderRef = useRef<string | undefined>(dropBaseFolderOverride);
  dropBaseFolderRef.current = dropBaseFolderOverride;

  const handleDrop = async (e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    setIsDragging(false);
    dragCounter.current = 0;

    // Capture webkitGetAsEntry synchronously before any await clears DataTransferItemList.
    const dropPromise = collectDroppedFilesAndFolders(e.dataTransfer);
    const { files: droppedFiles, emptyFolderPaths } = await dropPromise;
    const baseOverride = dropBaseFolderRef.current;

    if (emptyFolderPaths.length > 0) {
      await ensureDroppedEmptyFolders(emptyFolderPaths, baseOverride).catch((err) => {
        logger.warn("[DnD] Failed to create empty dropped folders:", err);
      });
    }
    if (droppedFiles.length > 0) {
      addFilesToUploadQueue(droppedFiles, baseOverride);
    }
  };

  // Native desktop drag-and-drop via Tauri window events (`dragDropEnabled: true`).
  // Essential on Windows WebView2 where HTML5 DataTransfer often leaves dropped
  // Explorer folders empty or omits nested directories.
  useEffect(() => {
    if (!isTauriRuntime() || isMobile) return;
    let cancelled = false;
    let unlisten: (() => void) | undefined;

    void import("@tauri-apps/api/window")
      .then(({ getCurrentWindow }) =>
        getCurrentWindow().onDragDropEvent((event) => {
          if (cancelled) return;
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setIsDragging(true);
            return;
          }
          if (payload.type === "leave") {
            setIsDragging(false);
            return;
          }
          if (payload.type === "drop") {
            setIsDragging(false);
            dragCounter.current = 0;
            if (Array.isArray(payload.paths) && payload.paths.length > 0) {
              void enqueueNativePathsForUpload(
                payload.paths,
                dropBaseFolderRef.current
              );
            }
          }
        })
      )
      .then((fn) => {
        if (cancelled) {
          fn();
        } else {
          unlisten = fn;
        }
      })
      .catch((err) => {
        logger.debug("[DnD] Native window dragDrop listener unavailable:", err);
      });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, [isMobile]);


  useEffect(() => {
    const handleUploadTrigger = () => {
      triggerFilePicker();
    };

    const handleFolderUploadTrigger = () => {
      triggerFolderPicker();
    };

    const handleDownloadTrigger = (e: Event) => {
      const file = (e as CustomEvent).detail as TeleFile;
      if (!file) return;
      const isDir =
        file.mime === "inode/directory" || file.mime === "application/x-directory";
      if (isDir) {
        const allFiles = useFileStore.getState().files;
        downloadSelectionAsZip(allFiles, [file]).catch((err) => {
          logger.error("Folder ZIP download failed:", err);
        });
        return;
      }
      downloadFileFromTelegram(file.channelId, file.messageId, file.name, undefined, {
        segments: file.segments,
        enc: file.enc,
        plainSize: file.enc?.plainSize ?? file.size,
      }).catch((err) => {
        logger.error("Download failed:", err);
      });
    };

    const handlePreviewTrigger = (e: Event) => {
      const file = (e as CustomEvent).detail as TeleFile;
      if (file) {
        setPreviewInitialEditMode(false);
        setPreviewFile(file);
        window.history.pushState({ modal: "preview" }, "");
      }
    };

    const handleEditTrigger = (e: Event) => {
      const file = (e as CustomEvent).detail as TeleFile;
      if (file) {
        setPreviewInitialEditMode(true);
        setPreviewFile(file);
        window.history.pushState({ modal: "preview" }, "");
      }
    };

    const handleRefreshFiles = async () => {
      try {
        const result = await runManualSync({ phoneNumber });
        if (result.status === "synced") {
          toast.success(t("indexQueue.synced", "Synced"));
        } else if (result.status === "incomplete") {
          toast.warning(
            t(
              "messages:indexLoad.bannerTitle",
              "Drive index temporarily unavailable"
            )
          );
        }
      } catch (err) {
        logger.error("Refresh failed:", err);
        toast.error(
          err instanceof Error
            ? err.message
            : t("settings:account.toasts.syncFailed", "Sync failed")
        );
      }
    };

    const handleInternalSidebarDrop = async (e: Event) => {
      const detail = (e as CustomEvent<{ target: string; fileIds: string[] }>).detail;
      if (!detail?.target || !Array.isArray(detail.fileIds) || detail.fileIds.length === 0) return;

      if (detail.target === "/drive/my-drive") {
        await moveMultipleFilesOrFolders(detail.fileIds, "/");
      } else if (detail.target === "/drive/starred") {
        await starMultiple(detail.fileIds);
      } else if (detail.target === "/drive/trash") {
        await moveMultipleToTrash(detail.fileIds);
      } else if (detail.target === "/drive/archived") {
        await archiveMultiple(detail.fileIds);
      }

      useFileStore.getState().clearSelection();
    };

    window.addEventListener("teledrive-trigger-upload", handleUploadTrigger);
    window.addEventListener("teledrive-trigger-folder-upload", handleFolderUploadTrigger);
    window.addEventListener("teledrive-download-file", handleDownloadTrigger);
    window.addEventListener("teledrive-preview-file", handlePreviewTrigger);
    window.addEventListener("teledrive-edit-file", handleEditTrigger);
    window.addEventListener("teledrive-refresh-files", handleRefreshFiles);
    window.addEventListener("teledrive-sidebar-drop-action", handleInternalSidebarDrop);
    
    return () => {
      window.removeEventListener("teledrive-trigger-upload", handleUploadTrigger);
      window.removeEventListener("teledrive-trigger-folder-upload", handleFolderUploadTrigger);
      window.removeEventListener("teledrive-download-file", handleDownloadTrigger);
      window.removeEventListener("teledrive-preview-file", handlePreviewTrigger);
      window.removeEventListener("teledrive-edit-file", handleEditTrigger);
      window.removeEventListener("teledrive-refresh-files", handleRefreshFiles);
      window.removeEventListener("teledrive-sidebar-drop-action", handleInternalSidebarDrop);
    };
  }, [archiveMultiple, moveMultipleFilesOrFolders, moveMultipleToTrash, phoneNumber, starMultiple]);

  const handleTouchStart = (e: React.TouchEvent) => {
    if (e.touches.length === 1 && isMobile && !sidebarOpen && e.touches[0].clientX <= SIDEBAR_EDGE_PX) {
      edgeSwipeRef.current = {
        mode: "opening",
        startX: e.touches[0].clientX,
        startY: e.touches[0].clientY,
        startTime: Date.now(),
        committed: false,
      };
      touchStartRef.current = 0;
      return;
    }
    edgeSwipeRef.current.mode = "none";
    const main = e.currentTarget;
    if (main.scrollTop === 0) {
      touchStartRef.current = e.touches[0].clientY;
    } else {
      touchStartRef.current = 0;
    }
  };

  const handleTouchMove = (e: React.TouchEvent) => {
    const swipe = edgeSwipeRef.current;
    if (swipe.mode === "opening" && e.touches.length === 1) {
      const dx = e.touches[0].clientX - swipe.startX;
      const dy = e.touches[0].clientY - swipe.startY;
      if (!swipe.committed) {
        if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) {
          swipe.mode = "none";
          return;
        }
        if (dx > 8 && Math.abs(dx) > Math.abs(dy) * 1.15) {
          swipe.committed = true;
        } else {
          return;
        }
      }
      if (e.cancelable) e.preventDefault();
      const progress = Math.max(0, Math.min(1, dx / SIDEBAR_DRAWER_WIDTH));
      setSidebarDragProgress(progress);
      return;
    }

    if (touchStartRef.current === 0 || isRefreshing) return;
    const currentY = e.touches[0].clientY;
    const deltaY = currentY - touchStartRef.current;
    
    if (deltaY > 0) {
      const progress = Math.min(Math.round((deltaY / 120) * 100), 100);
      setPullProgress(progress);
      
      if (deltaY > 10) {
        if (e.cancelable) e.preventDefault();
      }
    }
  };

  const handleTouchEnd = async (e: React.TouchEvent) => {
    const swipe = edgeSwipeRef.current;
    if (swipe.mode === "opening") {
      const committed = swipe.committed;
      swipe.mode = "none";
      swipe.committed = false;
      setSidebarDragProgress(null);
      if (committed) {
        const endX = e.changedTouches?.[0]?.clientX ?? swipe.startX;
        const dx = endX - swipe.startX;
        const dt = Math.max(1, Date.now() - swipe.startTime);
        const velocity = dx / dt;
        if (dx > SIDEBAR_DRAWER_WIDTH * 0.3 || velocity > 0.35) {
          setSidebarOpen(true);
        }
      }
      return;
    }

    if (touchStartRef.current === 0 || isRefreshing) return;
    touchStartRef.current = 0;
    
    if (pullProgress >= 80) {
      setIsRefreshing(true);
      setPullProgress(100);
      try {
        const result = await runManualSync({ phoneNumber });
        if (result.status === "synced") {
          toast.success(t("indexQueue.synced", "Synced"));
        } else if (result.status === "incomplete") {
          toast.warning(
            t(
              "messages:indexLoad.bannerTitle",
              "Drive index temporarily unavailable"
            )
          );
        }
      } catch (err) {
        logger.error("Failed to refresh:", err);
        toast.error(
          err instanceof Error
            ? err.message
            : t("settings:account.toasts.syncFailed", "Sync failed")
        );
      } finally {
        setIsRefreshing(false);
        setPullProgress(0);
      }
    } else {
      setPullProgress(0);
    }
  };

  const sidebarOpen = useUIStore((state) => state.sidebarOpen);
  const setSidebarOpen = useUIStore((state) => state.setSidebarOpen);

  const files = useFileStore((state) => state.files);
  const draggedItemIds = useFileStore((state) => state.draggedItemIds);

  useEffect(() => {
    if (draggedItemIds.length === 0) {
      setSidebarDragOverPath(null);
    }
  }, [draggedItemIds]);

  // Only sum active (non-trashed) file sizes; guard against NaN from BigInt
  const safeSize = (raw: unknown): number => {
    const n = Number(raw);
    return isFinite(n) && n >= 0 ? n : 0;
  };
  // Memoize the storage footer sum. Was running an O(N) filter + reduce on
  // every DriveLayout render (which is every `files` change — including
  // unrelated mutations like selection toggles and queue countdowns).
  const totalSizeBytes = useMemo(() => {
    let total = 0;
    for (const f of files) {
      if (!f.trashed && f.mime !== "inode/directory") {
        total += safeSize(f.size);
      }
    }
    return total;
  }, [files]);

  const formatBytes = (bytes: number) => {
    if (!bytes || !isFinite(bytes) || bytes <= 0) return "0 Bytes";
    const k = 1024;
    const sizes = ["Bytes", "KB", "MB", "GB", "TB"];
    const i = Math.min(Math.floor(Math.log(bytes) / Math.log(k)), sizes.length - 1);
    return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + " " + sizes[i];
  };

  const formattedUsedSize = formatBytes(totalSizeBytes);

  // Pro-only features (Backups sidebar entry, brand text) flip reactively
  // on plan changes. The selector hook re-renders the layout whenever the
  // Razorpay webhook succeeds and `plan` flips from FREE → PRO.
  const isPro = useIsPro();

  const accountInitials = useMemo(
    () =>
      formatAccountInitials({
        displayName,
        username,
        phone: phoneNumber || "",
      }),
    [displayName, username, phoneNumber]
  );

  const accountLabel = useMemo(
    () =>
      phoneNumber || displayName || username
        ? formatAccountLabel({
            id: activeAccountId || phoneNumber || "account",
            displayName: displayName ?? undefined,
            username: username ?? undefined,
            phone: phoneNumber || "",
          })
        : t("header.settings"),
    [activeAccountId, displayName, username, phoneNumber, t]
  );

  const { archivedCount, starredCount, trashCount, totalCount, backupCount } = useMemo(() => {
    let archived = 0;
    let starred = 0;
    let trash = 0;
    let total = 0;
    let backup = 0;

    for (const file of files) {
      if (file.trashed) {
        trash += 1;
        continue;
      }

      if (file.archived) {
        archived += 1;
        continue;
      }

      if (isBackupItem(file)) {
        // Mirror the badge semantics used by the other sidebar entries:
        // count non-trashed backup files. Folder entries inside the
        // backup namespace are included so the badge reflects the
        // total navigable count, matching the way My Drive counts
        // its subfolders + files together.
        backup += 1;
        continue;
      }

      total += 1;
      if (file.starred) starred += 1;
    }

    return {
      archivedCount: archived,
      starredCount: starred,
      trashCount: trash,
      totalCount: total,
      backupCount: backup,
    };
  }, [files]);

  const navItems = useMemo(() => {
    const items: Array<{
      label: string;
      icon: typeof HardDrive;
      path: string;
      badge: number | null;
      dropTarget: string | null;
    }> = [
      { label: t("nav.myDrive"),  icon: HardDrive, path: "/drive/my-drive",  badge: totalCount, dropTarget: "nav:/drive/my-drive" },
      { label: t("nav.recent"),   icon: Clock,      path: "/drive/recent", dropTarget: null, badge: null },
      { label: t("nav.starred"),  icon: Star,       path: "/drive/starred",   badge: starredCount, dropTarget: "nav:/drive/starred" },
      { label: t("nav.archived"), icon: Archive,    path: "/drive/archived",  badge: archivedCount, dropTarget: "nav:/drive/archived" },
      { label: t("nav.trash"),    icon: Trash2,     path: "/drive/trash",     badge: trashCount, dropTarget: "nav:/drive/trash" },
    ];
    // Device-backup entry is Pro-only — fully hidden for FREE users
    // (per the project decision: Pro features are not visible in the
    // frontend for free users, not just gated with an upgrade banner).
    // The route itself is also guarded by RequirePro in App.tsx so a
    // direct URL still redirects to /drive/my-drive.
    // Sits at the bottom of the personal-drive group so it reads as a
    // sibling section rather than primary navigation. No dropTarget —
    // backups are read-only, so internal drag-to-sidebar moves don't
    // apply. The mobile bottom nav (lines below) reuses this array.
    if (isPro) {
      items.push({ label: t("nav.backups"), icon: Shield, path: "/drive/backups", badge: backupCount, dropTarget: null });
    }
    return items;
  }, [archivedCount, starredCount, totalCount, trashCount, backupCount, isPro, t]);

  const mobileNavTabs = useMemo(() => {
    const tabs = [
      { label: t("nav.myDrive"), icon: HardDrive, path: "/drive/my-drive" },
    ];
    if (isPro) {
      tabs.push({ label: t("nav.backups"), icon: Shield, path: "/drive/backups" });
    }
    tabs.push(
      { label: t("nav.starred"), icon: Star, path: "/drive/starred" },
      { label: t("nav.recent"), icon: Clock, path: "/drive/recent" },
      { label: t("nav.settings"), icon: Settings, path: "/settings" },
    );
    return tabs;
  }, [isPro, t]);

  // Derive the current page label for the mobile header title
  const currentPageTitle = useMemo(() => {
    const path = location.pathname;
    if (path.startsWith("/drive/folder/")) {
      const parts = path.split("/").filter(Boolean);
      return safeDecodeURIComponent(parts[parts.length - 1] || t("nav.myDrive"));
    }
    if (path === "/drive/my-drive") return t("nav.myDrive");
    if (path === "/drive/starred") return t("nav.starred");
    if (path === "/drive/recent") return t("nav.recent");
    if (path === "/drive/archived") return t("nav.archived");
    if (path === "/drive/trash") return t("nav.trash");
    if (path.startsWith("/drive/backups")) return t("nav.backups");
    if (path.startsWith("/settings")) return t("nav.settings");
    return "TeleDrive";
  }, [location.pathname, t]);

  const theme = useUIStore((state) => state.theme);
  const setTheme = useUIStore((state) => state.setTheme);

  return (
    <div
      onDragEnter={handleDragEnter}
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      className="flex flex-col h-[100dvh] min-h-[100dvh] overflow-hidden bg-background text-foreground relative overscroll-none"
    >
      {/* Drag & Drop full screen overlay: Google Drive styled */}
      {isDragging && (
      <div className="absolute inset-0 z-50 flex flex-col items-center justify-center bg-[#edf2fc]/95 dark:bg-surface/95 border-2 border-dashed border-[#0b57d0] m-4 rounded-3xl animate-in fade-in zoom-in-95 duration-200 select-none pointer-events-none">
          <div className="flex flex-col items-center gap-4 text-[#0b57d0] dark:text-[#a8c7fa]">
            <div className="p-5 rounded-full bg-white dark:bg-card shadow-lg border border-slate-200/80 dark:border-white/[0.04] transition-transform duration-300 scale-105">
              <FolderUp className="h-10 w-10 text-[#0b57d0] dark:text-[#a8c7fa]" />
            </div>
            <h2 className="text-2xl font-bold tracking-tight text-[#1f1f1f] dark:text-[#e3e3e3]">
              {t("dropOverlay.titleWithFolders", "Drop files or folders to upload")}
            </h2>
            <p className="text-sm font-medium text-[#444746] dark:text-[#c4c7c5]">{t("dropOverlay.description")}</p>
          </div>
        </div>
      )}
      
      {/* Topbar: Mobile Google Drive Search Pill & Desktop Workspace App Bar */}
      {isMobile ? (
        <header className="relative z-40 flex items-center pl-[max(0.625rem,var(--safe-area-left,0px))] pr-[max(0.625rem,var(--safe-area-right,0px))] sm:px-3 h-[calc(3.75rem+var(--safe-area-top,0px))] pt-[var(--safe-area-top,0px)] pb-1.5 shrink-0 bg-background select-none">
          {mobileSearchOpen ? (
            <div className="flex-1 flex items-center gap-2 animate-in fade-in duration-150">
              <Button
                variant="ghost"
                size="icon"
                onClick={() => setMobileSearchOpen(false)}
                aria-label={t("search.close", "Close search")}
                className="h-10 w-10 shrink-0 rounded-full hover:bg-muted text-muted-foreground cursor-pointer"
              >
                <ChevronLeft className="h-5 w-5" />
              </Button>
              <div className="flex-1">
                <SearchBar autoFocus onBlur={() => {}} />
              </div>
            </div>
          ) : (
            <div className="w-full flex items-center gap-1.5 sm:gap-2">
              {/* Google Drive Mobile Floating Search Bar */}
              <div className="flex-1 min-w-0 flex items-center gap-1 sm:gap-2 h-12 px-1.5 sm:px-2.5 rounded-full bg-[#f0f4f9] dark:bg-[#1a1b1e] border border-slate-200/80 dark:border-white/[0.08] shadow-xs">
                <Sheet open={sidebarOpen} onOpenChange={setSidebarOpen}>
                  <SheetTrigger asChild>
                    <button
                      type="button"
                      aria-label={t("nav.myDrive") ?? "Menu"}
                      className="h-10 w-10 rounded-full flex items-center justify-center text-[#444746] dark:text-[#c4c7c5] hover:bg-black/5 dark:hover:bg-white/5 active:scale-95 transition-all cursor-pointer shrink-0"
                    >
                      <Menu className="h-5 w-5" />
                    </button>
                  </SheetTrigger>
                  <SheetContent
                    side="left"
                    showCloseButton={false}
                    onTouchStart={(e) => {
                      if (e.touches.length !== 1) return;
                      edgeSwipeRef.current = {
                        mode: "closing",
                        startX: e.touches[0].clientX,
                        startY: e.touches[0].clientY,
                        startTime: Date.now(),
                        committed: false,
                      };
                    }}
                    onTouchMove={(e) => {
                      const swipe = edgeSwipeRef.current;
                      if (swipe.mode !== "closing" || e.touches.length !== 1) return;
                      const dx = e.touches[0].clientX - swipe.startX;
                      const dy = e.touches[0].clientY - swipe.startY;
                      if (!swipe.committed) {
                        if (Math.abs(dy) > 10 && Math.abs(dy) > Math.abs(dx)) {
                          swipe.mode = "none";
                          return;
                        }
                        if (dx < -8 && Math.abs(dx) > Math.abs(dy) * 1.15) {
                          swipe.committed = true;
                        } else {
                          return;
                        }
                      }
                      const clamped = Math.max(-SIDEBAR_DRAWER_WIDTH, Math.min(0, dx));
                      e.currentTarget.style.transition = "none";
                      e.currentTarget.style.transform = `translate3d(${clamped}px, 0, 0)`;
                    }}
                    onTouchEnd={(e) => {
                      const swipe = edgeSwipeRef.current;
                      if (swipe.mode !== "closing") return;
                      const committed = swipe.committed;
                      swipe.mode = "none";
                      swipe.committed = false;
                      e.currentTarget.style.transition = "";
                      e.currentTarget.style.transform = "";
                      if (committed) {
                        const endX = e.changedTouches?.[0]?.clientX ?? swipe.startX;
                        const dx = endX - swipe.startX;
                        const dt = Math.max(1, Date.now() - swipe.startTime);
                        const velocity = dx / dt;
                        if (dx < -SIDEBAR_DRAWER_WIDTH * 0.25 || velocity < -0.35) {
                          setSidebarOpen(false);
                        }
                      }
                    }}
                    className="w-[280px] max-w-[82vw] p-0 pt-[var(--safe-area-top,0px)] bg-background flex flex-col border-r border-slate-200/60 dark:border-white/[0.04]"
                  >
                    <div className="px-5 py-3.5 flex items-center justify-between border-b border-slate-200/50 dark:border-white/[0.04]">
                      <div className="flex items-center gap-2.5">
                        <img
                          src="/teledrive.png"
                          alt={t("logoAlt")}
                          className="h-8 w-8 object-contain shrink-0"
                        />
                        <span className="text-xl font-bold tracking-tight text-foreground">
                          TeleDrive
                        </span>
                      </div>
                    </div>
                    <DriveSidebar
                      navItems={navItems}
                      formattedUsedSize={formattedUsedSize}
                      isMobile={isMobile}
                      isTouchInput={isTouchInput}
                      setSidebarOpen={setSidebarOpen}
                      draggedItemIds={draggedItemIds}
                      actionableSidebarPaths={actionableSidebarPaths}
                      sidebarDragOverPath={sidebarDragOverPath}
                      setSidebarDragOverPath={setSidebarDragOverPath}
                      handleSidebarDragOver={handleSidebarDragOver}
                      handleSidebarDragEnter={handleSidebarDragEnter}
                      handleSidebarDragLeave={handleSidebarDragLeave}
                      handleSidebarDrop={handleSidebarDrop}
                    />
                  </SheetContent>
                </Sheet>

                {/* Search / Page Title Trigger */}
                <button
                  type="button"
                  onClick={() => setMobileSearchOpen(true)}
                  className="flex-1 min-w-0 flex items-center text-left text-xs sm:text-sm text-[#444746] dark:text-[#8e918f] font-normal truncate cursor-pointer select-none"
                >
                  <span className="truncate">
                    {location.pathname.startsWith("/drive/folder/") ||
                    location.pathname.startsWith("/drive/backups")
                      ? currentPageTitle
                      : t("search.placeholder", "Search in Drive")}
                  </span>
                </button>

                {/* Index Queue state pill */}
                <IndexQueuePill />

                {/* Theme toggle */}
                <button
                  type="button"
                  onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
                  className="h-10 w-10 rounded-full flex items-center justify-center text-[#444746] dark:text-[#c4c7c5] hover:bg-black/5 dark:hover:bg-white/5 active:scale-95 transition-all cursor-pointer shrink-0"
                  title={theme === "dark" ? t("header.switchToLight") : t("header.switchToDark")}
                  aria-label={theme === "dark" ? t("header.switchToLight") : t("header.switchToDark")}
                >
                  {theme === "dark" ? <Sun className="h-4.5 w-4.5" /> : <Moon className="h-4.5 w-4.5" />}
                </button>

                {/* User avatar */}
                <button
                  type="button"
                  onClick={() => navigate("/settings")}
                  title={accountLabel}
                  aria-label={accountLabel}
                  className="rounded-full shrink-0 mr-0.5 cursor-pointer active:scale-95 transition-all focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-1 focus-visible:ring-offset-background"
                >
                  <Avatar className="h-8.5 w-8.5 border border-border">
                    <AvatarFallback className="bg-gradient-to-tr from-[#0b57d0] to-[#1a73e8] text-white font-semibold text-[11px] select-none">
                      {accountInitials}
                    </AvatarFallback>
                  </Avatar>
                </button>
              </div>
            </div>
          )}
        </header>
      ) : (
        /* Desktop & Tablet Topbar */
        <header className="relative z-40 grid grid-cols-[minmax(var(--sidebar-width),1fr)_minmax(0,42rem)_minmax(var(--sidebar-width),1fr)] items-center gap-3 pl-[var(--safe-area-left,0px)] pr-[var(--safe-area-right,0px)] h-[calc(4rem+var(--safe-area-top,0px))] pt-[var(--safe-area-top,0px)] shrink-0 bg-background border-b md:border-b-0 border-slate-200/60 dark:border-white/[0.08] select-none">
          <div className="px-4 flex items-center min-w-0">
            <Link to="/drive/my-drive" className="flex items-center gap-2.5 group shrink-0">
              <img
                src="/teledrive.png"
                alt={t("logoAlt")}
                className="h-8 w-8 object-contain shrink-0 transition-transform duration-200 group-hover:scale-105"
              />
              <span className="hidden sm:inline-block text-xl font-semibold tracking-tight text-foreground">
                TeleDrive
              </span>
            </Link>
          </div>

          <div className="w-full min-w-0">
            <SearchBar />
          </div>

          <div className="pr-3 lg:pr-4 flex items-center justify-end gap-2 lg:gap-2.5 min-w-0">
            <IndexQueuePill />

            <Button
              variant="ghost"
              size="icon"
              onClick={() => setTheme(theme === "dark" ? "light" : "dark")}
              className="h-10 w-10 rounded-full hover:bg-muted text-muted-foreground cursor-pointer outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-1 focus-visible:ring-offset-background"
              title={theme === "dark" ? t("header.switchToLight") : t("header.switchToDark")}
              aria-label={theme === "dark" ? t("header.switchToLight") : t("header.switchToDark")}
            >
              {theme === "dark" ? <Sun className="h-5 w-5" /> : <Moon className="h-5 w-5" />}
            </Button>

            {appLockEnabled && (
              <Button
                variant="ghost"
                size="icon"
                onClick={lockNow}
                className="h-10 w-10 rounded-full hover:bg-muted text-muted-foreground flex cursor-pointer outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-1 focus-visible:ring-offset-background"
                title={`${t("header.lock", "Lock TeleDrive")} (${modKey}+L)`}
                aria-label={`${t("header.lock", "Lock TeleDrive")} (${modKey}+L)`}
              >
                <Lock className="h-5 w-5" />
              </Button>
            )}

            <Button
              variant="ghost"
              size="icon"
              onClick={() => navigate("/settings")}
              className="h-10 w-10 rounded-full hover:bg-muted text-muted-foreground flex cursor-pointer outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-1 focus-visible:ring-offset-background"
              title={t("header.settings")}
              aria-label={t("header.settings")}
            >
              <Settings className="h-5 w-5" />
            </Button>

            <button
              type="button"
              onClick={() => navigate("/settings")}
              title={accountLabel}
              aria-label={accountLabel}
              className="rounded-full shrink-0 cursor-pointer hover:opacity-90 transition-opacity outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-1 focus-visible:ring-offset-background"
            >
              <Avatar className="h-9 w-9 border border-border">
                <AvatarFallback className="bg-gradient-to-tr from-[#0b57d0] to-[#1a73e8] text-white font-semibold text-xs select-none">
                  {accountInitials}
                </AvatarFallback>
              </Avatar>
            </button>
          </div>
        </header>
      )}

      {/* Offline banner */}
      {!isOnline && (
        <div className="bg-amber-500 text-white text-xs font-semibold py-1.5 px-4 flex items-center justify-center gap-2 select-none animate-fade-in shrink-0">
          <svg className="h-4 w-4 animate-pulse" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth="2">
            <path strokeLinecap="round" strokeLinejoin="round" d="M18.364 5.636a9 9 0 010 12.728m0 0l-2.829-2.829m2.829 2.829L21 21M15.536 8.464a5 5 0 010 7.072m0 0l-2.829-2.829m-4.243 2.829a4.978 4.978 0 01-1.414-3.536 4.978 4.978 0 011.414-3.536m0 0L8.464 8.464" />
          </svg>
          <span>{t("offlineBanner")}</span>
        </div>
      )}

      {/* Main shell: Google Drive Canvas + Surface sheet */}
      <div className="flex flex-1 overflow-hidden bg-background">
        {/* Sidebar (Desktop) */}
        {!isMobile && (
          <aside className="w-[var(--sidebar-width)] bg-background shrink-0 z-10 flex flex-col">
            <DriveSidebar
              navItems={navItems}
              formattedUsedSize={formattedUsedSize}
              isMobile={isMobile}
              isTouchInput={isTouchInput}
              setSidebarOpen={setSidebarOpen}
              draggedItemIds={draggedItemIds}
              actionableSidebarPaths={actionableSidebarPaths}
              sidebarDragOverPath={sidebarDragOverPath}
              setSidebarDragOverPath={setSidebarDragOverPath}
              handleSidebarDragOver={handleSidebarDragOver}
              handleSidebarDragEnter={handleSidebarDragEnter}
              handleSidebarDragLeave={handleSidebarDragLeave}
              handleSidebarDrop={handleSidebarDrop}
            />
          </aside>
        )}

        {/* Main Content Area: Google Drive Rounded Surface Sheet Container */}
        <main
          onTouchStart={handleTouchStart}
          onTouchMove={handleTouchMove}
          onTouchEnd={handleTouchEnd}
          className="flex-1 min-w-0 overflow-y-auto overflow-x-hidden bg-surface dark:bg-surface md:mr-3 md:mb-3 lg:mr-4 lg:mb-4 md:rounded-[20px] md:border md:border-slate-200/60 md:dark:border-white/[0.08] md:shadow-xs border-0 pb-[calc(var(--mobile-nav-height)+var(--safe-area-bottom,0px)+4.5rem)] md:pb-[var(--safe-area-bottom,0px)] relative z-10"
        >
          <IndexLoadBanner />
          {/* Mobile FAB */}
          {isMobile && <NewActionButton isFab />}
          {/* Pull to refresh spinner */}
          {(pullProgress > 0 || isRefreshing) && (
            <div
              className="absolute left-1/2 -translate-x-1/2 z-50 flex items-center justify-center bg-white dark:bg-[#141518] border border-slate-200 dark:border-white/[0.06] shadow-md rounded-full transition-all"
              style={{
                top: `${12 + (pullProgress / 100) * 32}px`,
                width: "36px",
                height: "36px",
                opacity: pullProgress / 100,
                transform: `translate(-50%, 0) rotate(${pullProgress * 3.6}deg)`,
              }}
            >
              <Loader2 className={cn("h-4.5 w-4.5 text-brand-500", isRefreshing && "animate-spin")} />
            </div>
          )}
          <div className="animate-slide-up-fade min-h-full w-full min-w-0">
            <Outlet />
          </div>
        </main>
      </div>

      {/* Bottom Nav (Mobile): Material You 3 Google Drive pattern */}
      {isMobile && (
        <nav className="fixed bottom-0 left-0 right-0 h-[calc(var(--mobile-nav-height)+var(--safe-area-bottom,0px))] border-t border-slate-200/80 dark:border-white/[0.08] bg-background flex items-center justify-around z-40 pl-[var(--safe-area-left,0px)] pr-[var(--safe-area-right,0px)] pb-[var(--safe-area-bottom,0px)] pt-0.5 sm:pt-1 select-none">
          {mobileNavTabs.map((item) => {
            const Icon = item.icon;
            const isActive =
              location.pathname === item.path ||
              (item.path === "/drive/my-drive" && location.pathname.startsWith("/drive/folder/")) ||
              (item.path === "/drive/backups" && location.pathname.startsWith("/drive/backups"));
            return (
              <Link
                key={item.label}
                to={item.path}
                className={cn(
                  "flex flex-col items-center justify-center flex-1 max-w-[76px] min-w-0 h-full transition-colors cursor-pointer",
                  isActive
                    ? "text-[#0b57d0] dark:text-[#a8c7fa] font-semibold"
                    : "text-[#444746] dark:text-[#c4c7c5]"
                )}
              >
                <div
                  className={cn(
                    "px-2.5 sm:px-4.5 py-0.5 sm:py-1 rounded-full mb-0.5 transition-all duration-200 relative flex items-center justify-center",
                    isActive && "bg-[#c2e7ff] dark:bg-[#004a77]"
                  )}
                >
                  <Icon className="h-4.5 w-4.5 sm:h-5 sm:w-5" />
                </div>
                <span className="text-[11px] font-medium tracking-tight truncate max-w-[68px] text-center">
                  {item.label}
                </span>
              </Link>
            );
          })}
        </nav>
      )}
      <FilePreviewModal
        file={previewFile}
        initialEditMode={previewInitialEditMode}
        onFileUpdate={(updated) => setPreviewFile(updated)}
        onClose={() => {
          setPreviewFile(null);
          setPreviewInitialEditMode(false);
          if (window.history.state?.modal === "preview") {
            window.history.back();
          }
        }}
      />
      <UploadProgressPanel />
      <BackupProgressOverlay />

      {/* Keyboard Shortcuts Dialog */}
      <Dialog open={shortcutsOpen} onOpenChange={(open) => {
        setShortcutsOpen(open);
        if (!open && window.history.state?.modal === "shortcuts") {
          window.history.back();
        }
      }}>
        <DialogContent className="max-w-lg">
          <DialogHeader>
            <DialogTitle>
              {t("shortcuts.title")}
            </DialogTitle>
          </DialogHeader>
          <div className="grid grid-cols-1 sm:grid-cols-2 gap-6 pt-1 select-none">
            <div>
              <h4 className="text-xs font-semibold text-slate-500 dark:text-slate-400 uppercase tracking-wider mb-3">{t("shortcuts.navigationGroup")}</h4>
              <div className="space-y-3">
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.focusSearch")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">{t("shortcuts.focusSearchKeys", { modKey })}</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.clearSelection")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">Esc</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.scrollToTop")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">g g</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.scrollToBottom")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">g l</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.showHelp")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">?</kbd>
                </div>
              </div>
            </div>

            <div>
              <h4 className="text-xs font-semibold text-slate-500 dark:text-slate-400 uppercase tracking-wider mb-3">{t("shortcuts.selectionGroup")}</h4>
              <div className="space-y-3">
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.selectAll")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">{modKey}A</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.moveToTrash")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">Del / Backspace</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.rename")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">F2</kbd>
                </div>
                <div className="flex justify-between items-center text-xs">
                  <span className="text-slate-700 dark:text-slate-300">{t("shortcuts.download")}</span>
                  <kbd className="px-2 py-0.5 bg-slate-100 dark:bg-white/[0.06] border border-slate-200 dark:border-white/[0.08] rounded-md text-[11px] font-mono font-semibold text-slate-800 dark:text-slate-200 shadow-xs">{modKey}D</kbd>
                </div>
              </div>
            </div>
          </div>
        </DialogContent>
      </Dialog>
      <RecoveryDialog />
      {isMobile && !sidebarOpen && sidebarDragProgress !== null && (
        <div
          aria-hidden="true"
          className="fixed inset-0 z-50 pointer-events-none"
        >
          <div
            className="absolute inset-0 bg-black"
            style={{ opacity: sidebarDragProgress * 0.45 }}
          />
          <div
            className="absolute top-0 bottom-0 left-0 w-[280px] max-w-[82vw] bg-background border-r border-slate-200/60 dark:border-white/[0.06] shadow-2xl pt-[var(--safe-area-top,0px)] flex flex-col will-change-transform"
            style={{
              transform: `translate3d(${(sidebarDragProgress - 1) * SIDEBAR_DRAWER_WIDTH}px, 0, 0)`,
            }}
          >
            <div className="px-5 py-3.5 flex items-center gap-2.5 border-b border-slate-200/50 dark:border-white/[0.04]">
              <img
                src="/teledrive.png"
                alt={t("logoAlt")}
                className="h-8 w-8 object-contain shrink-0"
              />
              <span className="text-xl font-bold tracking-tight text-foreground">
                TeleDrive
              </span>
            </div>
            <DriveSidebar
              navItems={navItems}
              formattedUsedSize={formattedUsedSize}
              isMobile={isMobile}
              isTouchInput={isTouchInput}
              setSidebarOpen={setSidebarOpen}
              draggedItemIds={draggedItemIds}
              actionableSidebarPaths={actionableSidebarPaths}
              sidebarDragOverPath={sidebarDragOverPath}
              setSidebarDragOverPath={setSidebarDragOverPath}
              handleSidebarDragOver={handleSidebarDragOver}
              handleSidebarDragEnter={handleSidebarDragEnter}
              handleSidebarDragLeave={handleSidebarDragLeave}
              handleSidebarDrop={handleSidebarDrop}
            />
          </div>
        </div>
      )}
    </div>
  );
}
