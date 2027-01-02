import { lazy, Suspense, useState, useEffect } from "react";
import { logger } from "@/lib/logger";
import { BrowserRouter, Routes, Route, Navigate, useLocation } from "react-router-dom";
import { useAuthStore } from "./stores/authStore";
import { useFileStore } from "./stores/fileStore";
import { CircleNotch as Loader2 } from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { restoreSession } from "./lib/telegram/restoreSession";
import { bootstrapTeleDrive } from "./lib/telegram/bootstrap";
import { Toaster } from "@/components/ui/sonner";
import { invoke } from "@tauri-apps/api/core";
import { logVaultState } from "./lib/runtime/bridge";
// Lazy pages
const HomePage = lazy(() => import("./pages/HomePage"));
const DriveBrowserPage = lazy(() => import("./pages/DriveBrowserPage"));
const GalleryPage = lazy(() => import("./pages/GalleryPage"));
const RecentPage = lazy(() => import("./pages/RecentPage"));
const StarredPage = lazy(() => import("./pages/StarredPage"));
const TrashPage = lazy(() => import("./pages/TrashPage"));
const ArchivedPage = lazy(() => import("./pages/ArchivedPage"));
const SearchPage = lazy(() => import("./pages/SearchPage"));
const BackupsPage = lazy(() => import("./pages/BackupsPage"));
const BackupsFolderPage = lazy(() => import("./pages/BackupsFolderPage"));
const DriveLayout = lazy(() => import("./components/layout/DriveLayout"));
const SettingsPage = lazy(() => import("./pages/SettingsPage"));
const AuthPage = lazy(() => import("./pages/AuthPage"));
const NotFoundPage = lazy(() => import("./pages/NotFoundPage"));
const RemoteSyncOrchestrator = lazy(() => import("./components/RemoteSyncOrchestrator"));
const SyncFolderOrchestrator = lazy(() => import("./components/SyncFolderOrchestrator"));
const TransferNotificationOrchestrator = lazy(() => import("./components/TransferNotificationOrchestrator"));
const StarPromptDialog = lazy(() => import("./components/support/StarPromptDialog"));
const WhatsNewDialog = lazy(() => import("./components/support/WhatsNewDialog"));
import { useSupportStore } from "./stores/supportStore";
import { useEncryptionStore } from "./lib/secure/e2ee";
import { UnlockEncryptionDialog } from "./components/files/UnlockEncryptionDialog";
import { LockScreen } from "./components/auth/LockScreen";
import { useAppLockWatcher } from "./hooks/useAppLockWatcher";
import { startWebdavBridge } from "./lib/webdav/server";
import { useAppLockStore } from "./stores/appLockStore";
import {
  hasCachedFilesHint,
  loadCachedFilesSnapshot,
  setActiveCacheChannelId,
} from "./lib/storage/localIndexCache";
import { listSavedAccounts } from "./lib/telegram/accounts";
import { getStorageChannelId } from "./lib/telegram/channelManager";

// Full-screen spinner fallback
function LoadingFallback() {
  return (
    <div className="flex h-[100dvh] min-h-[100dvh] w-screen items-center justify-center bg-background select-none">
      <Loader2 weight="bold" className="h-8 w-8 animate-spin text-[#0B57D0] dark:text-[#A8C7FA]" />
    </div>
  );
}

// Splash Screen Loader
function SplashLoader({
  status,
  progress,
}: {
  status: string;
  progress?: number;
}) {
  const { t } = useTranslation("drive");
  const hasDeterminate = typeof progress === "number" && progress > 0;

  return (
    <div className="flex h-[100dvh] min-h-[100dvh] w-screen flex-col items-center justify-center bg-background text-foreground gap-4 select-none">
      <div className="flex flex-col items-center gap-4">
        <img
          src="/teledrive.png"
          alt={t("logoAlt")}
          className="h-16 w-16 object-contain shrink-0 drop-shadow-sm"
        />
        <div className="flex items-center gap-2.5 text-[#444746] dark:text-[#C4C7C5] font-medium bg-surface dark:bg-[#111214] border border-slate-200/80 dark:border-white/[0.04] px-5 py-2 rounded-full shadow-xs">
          <Loader2 weight="bold" className="h-4 w-4 animate-spin text-[#0B57D0] dark:text-[#A8C7FA]" />
          <span className="text-xs">{status}</span>
        </div>

        {/* Google style linear progress bar */}
        <div className="w-56 sm:w-64 h-1.5 rounded-full bg-slate-200/80 dark:bg-white/10 overflow-hidden relative shadow-inner">
          {hasDeterminate ? (
            <div
              className="h-full rounded-full bg-[#0B57D0] dark:bg-[#A8C7FA] transition-all duration-300 ease-out"
              style={{ width: `${Math.min(100, Math.max(progress, 8))}%` }}
            />
          ) : (
            <div className="h-full w-2/5 rounded-full bg-[#0B57D0] dark:bg-[#A8C7FA] animate-indeterminate" />
          )}
        </div>
        {hasDeterminate && (
          <span className="text-[11px] font-mono font-medium text-muted-foreground">
            {Math.round(progress)}%
          </span>
        )}
      </div>
    </div>
  );
}

// Protected Route Guard
function ProtectedRoute({ children }: { children: React.ReactNode }) {
  const isAuthenticated = useAuthStore((state) => state.isAuthenticated);
  return isAuthenticated ? <>{children}</> : <Navigate to="/auth" replace />;
}

// Guest/Auth Route Guard (allows /auth?addAccount=1 while signed in to add another account)
function GuestRoute({ children }: { children: React.ReactNode }) {
  const isAuthenticated = useAuthStore((state) => state.isAuthenticated);
  const location = useLocation();
  const isAddAccount = new URLSearchParams(location.search).get("addAccount") === "1";
  return !isAuthenticated || isAddAccount ? (
    <>{children}</>
  ) : (
    <Navigate to="/drive/home" replace />
  );
}

import { useTheme } from "./hooks/useTheme";

function App() {
  useTheme(); // Initialize theme logic
  useAppLockWatcher(); // Inactivity, blur, and Cmd+L hotkey watcher
  const [isRestoring, setIsRestoring] = useState(true);
  const [splashProgress, setSplashProgress] = useState(20);
  const isAuthenticated = useAuthStore((state) => state.isAuthenticated);
  const { t } = useTranslation("drive");
  const [status, setStatus] = useState(() => t("splash.connecting"));

  useEffect(() => {
    useSupportStore.getState().initFirstLaunch();
    // Register the WebDAV request bridge once; the listener stays alive for
    // the whole session so enabling the server never races the first request.
    void startWebdavBridge();
    void useEncryptionStore.getState().initFromVault();
    const lockInitPromise = useAppLockStore.getState().init();
    let active = true;
    async function initSession() {
      try {
        await lockInitPromise.catch(() => {});
        setSplashProgress(25);
        // Fast local check across saved accounts (desktop, mobile, and web):
        const savedAccounts = await listSavedAccounts();
        const activeAccount =
          savedAccounts.accounts.find((a) => a.id === savedAccounts.activeAccountId) ??
          savedAccounts.accounts[0] ??
          null;
        let sessionString: string | null = activeAccount?.session ?? null;
        let phoneNumber: string = activeAccount?.phone ?? "";

        if (!sessionString) {
          const stored = await invoke<{ session: string | null; phone: string | null }>(
            "load_session"
          ).catch(() => ({ session: null, phone: null }));
          sessionString = stored?.session ?? null;
          phoneNumber = stored?.phone ?? "";
        }

        if (sessionString && active) {
          // Pre-authenticate the user immediately so route guards resolve and layouts mount
          useAuthStore.getState().setSession(sessionString, phoneNumber, {
            accountId: activeAccount?.id ?? (phoneNumber.trim() || null),
            displayName: activeAccount?.displayName ?? null,
            username: activeAccount?.username ?? null,
            isPremium: Boolean(activeAccount?.isPremium),
          });
          setSplashProgress(45);
          setStatus(t("splash.restoringSession", "Restoring session..."));

          const storedChannelId = await getStorageChannelId(phoneNumber);
          if (storedChannelId) {
            setActiveCacheChannelId(storedChannelId);
          }
          const hasCacheHint = hasCachedFilesHint(storedChannelId);

          // Hydrate large-drive IndexedDB snapshot before revealing DriveLayout
          // (~2-5ms local read) so there is zero empty-folder flash on restart.
          if (hasCacheHint && useFileStore.getState().files.length === 0) {
            const cachedSnapshot = await loadCachedFilesSnapshot(storedChannelId).catch(() => []);
            if (active && cachedSnapshot.length > 0) {
              setSplashProgress(65);
              useFileStore.getState().hydrateCachedFiles(cachedSnapshot);
            }
          }

          const hasHydratedFiles = useFileStore.getState().files.length > 0;
          if (hasHydratedFiles || hasCacheHint) {
            setSplashProgress(100);
            setIsRestoring(false);
          }

          // Trigger Telegram connection and remote sync without keeping the
          // splash screen blocked on full multi-chunk index downloads.
          (async () => {
            useFileStore.getState().setSyncing(true);
            try {
              if (active) {
                setSplashProgress(80);
                setStatus(t("splash.connecting", "Connecting to Telegram..."));
              }
              const restored = await restoreSession();
              if (active && restored) {
                // Auth confirmed — show DriveLayout skeleton immediately while
                // bootstrapTeleDrive fetches and decodes the remote index.
                setSplashProgress(100);
                setIsRestoring(false);
                await bootstrapTeleDrive(undefined, phoneNumber);
              }
            } catch (err) {
              logger.error("Background session restoration/bootstrap failed:", err);
            } finally {
              // Always clear isSyncing even if this effect unmounted (e.g.
              // React StrictMode double-mount), or remote sync stays blocked.
              useFileStore.getState().setSyncing(false);
              if (active) {
                setSplashProgress(100);
                setIsRestoring(false);
              }
            }
          })();
        } else {
          // No stored session, go to login page (bypass splash loader)
          if (active) {
            setSplashProgress(100);
            setIsRestoring(false);
          }
        }
      } catch (err: any) {
        logger.error("Failed to restore session on app launch:", err);
        await logVaultState(
          `BOOTSTRAP_ERR: ${err?.message || JSON.stringify(err)}\nStack: ${err?.stack || "no_stack"}`
        );
        if (active) {
          setSplashProgress(100);
          setIsRestoring(false);
        }
      }
    }
    initSession();
    return () => {
      active = false;
    };
  }, []);

  if (isRestoring) {
    return <SplashLoader status={status} progress={splashProgress} />;
  }

  return (
    <BrowserRouter>
      <Suspense fallback={<LoadingFallback />}>
        <Routes>
          {/* Redirect root to /drive */}
          <Route path="/" element={<Navigate to="/drive/home" replace />} />

          {/* Guest routes (Auth) */}
          <Route
            path="/auth"
            element={
              <GuestRoute>
                <AuthPage />
              </GuestRoute>
            }
          />

          {/* Protected routes */}
          <Route
            path="/drive"
            element={
              <ProtectedRoute>
                <DriveLayout />
              </ProtectedRoute>
            }
          >
            <Route index element={<Navigate to="home" replace />} />
            <Route path="home" element={<HomePage />} />
            <Route path="my-drive" element={<DriveBrowserPage root />} />
            <Route path="gallery" element={<GalleryPage />} />
            <Route path="recent" element={<RecentPage />} />
            <Route path="starred" element={<StarredPage />} />
            <Route path="trash" element={<TrashPage />} />
            <Route path="archived" element={<ArchivedPage />} />
            <Route path="search" element={<SearchPage />} />
            <Route path="folder/*" element={<DriveBrowserPage />} />
            {/* Device-backup entry points — available to all users. */}
            <Route path="backups" element={<BackupsPage />} />
            <Route path="backups/folder/*" element={<BackupsFolderPage />} />
          </Route>

          {/* Settings protected route */}
          <Route
            path="/settings"
            element={
              <ProtectedRoute>
                <SettingsPage />
              </ProtectedRoute>
            }
          />

          {/* Catch-all */}
          <Route path="*" element={<NotFoundPage />} />
        </Routes>
      </Suspense>
      {/* Live multi-device sync coordinator. Headless component
          that runs only while authenticated + bootstrapped. */}
      <Suspense fallback={null}>
        <RemoteSyncOrchestrator />
        <SyncFolderOrchestrator />
        <TransferNotificationOrchestrator />
      </Suspense>
      {/* Support & update dialogs */}
      {isAuthenticated && (
        <Suspense fallback={null}>
          <StarPromptDialog />
          <WhatsNewDialog />
        </Suspense>
      )}
      <UnlockEncryptionDialog />
      <LockScreen />
      <Toaster />
    </BrowserRouter>
  );
}

export default App;
