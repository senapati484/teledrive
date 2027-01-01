import React, { useState } from "react";
import { useNavigate } from "react-router-dom";
import { useTranslation } from "react-i18next";
import {
  ArrowsClockwise,
  DownloadSimple,
  GearSix,
  SignOut,
  WifiSlash,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import { retryIndexNow } from "@/lib/telegram/bootstrap";
import { restoreSession } from "@/lib/telegram/restoreSession";
import { cn } from "@/lib/utils";
import { useAuthStore } from "@/stores/authStore";

/**
 * Compact native recovery surface shown when boot restore cannot reach Telegram
 * after Direct TCP and automatic WSS `/apiws` fallback attempts.
 * Replaces legacy runtime engine fallback with explicit, safe recovery actions.
 */
export const ConnectionRecoveryBanner = React.memo(function ConnectionRecoveryBanner() {
  const { t } = useTranslation("auth");
  const lastRestoreError = useAuthStore((s) => s.lastRestoreError);
  const setLastRestoreError = useAuthStore((s) => s.setLastRestoreError);
  const logout = useAuthStore((s) => s.logout);
  const navigate = useNavigate();
  const [retrying, setRetrying] = useState(false);
  const [exporting, setExporting] = useState(false);

  if (!lastRestoreError) return null;

  const handleRetry = async () => {
    if (retrying) return;
    setRetrying(true);
    try {
      const ok = await restoreSession();
      if (ok) {
        setLastRestoreError(null);
        retryIndexNow();
        toast.success(t("recovery.reconnected", "Reconnected to Telegram."));
      }
    } finally {
      setRetrying(false);
    }
  };

  const handleExportDiagnostics = async () => {
    if (exporting || !isTauriRuntime()) return;
    setExporting(true);
    try {
      const { save: tauriSaveDialog } = await import("@tauri-apps/plugin-dialog");
      const targetPath = await tauriSaveDialog({
        defaultPath: "teledrive-diagnostics.txt",
        filters: [{ name: "Text Log", extensions: ["txt", "log"] }],
      });
      if (!targetPath) return;
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("export_diagnostics", {
        targetPath,
        extraSummary: `recovery_banner: ${lastRestoreError}`,
      });
      toast.success(
        t("recovery.diagnosticsSaved", "Diagnostics saved (secrets redacted).")
      );
    } catch (err) {
      toast.error(
        err instanceof Error
          ? err.message
          : t("recovery.diagnosticsFailed", "Could not export diagnostics.")
      );
    } finally {
      setExporting(false);
    }
  };

  const handleSignInAgain = async () => {
    const [
      { hasActiveTransfersInFlight },
      { logoutTelegram },
      { useFileStore },
      { useEncryptionStore },
      { resetCachedPremiumStatus },
      { clearThumbnailMemoryCache },
    ] = await Promise.all([
      import("@/lib/telegram/accounts"),
      import("@/lib/telegram/logout"),
      import("@/stores/fileStore"),
      import("@/lib/secure/e2ee"),
      import("@/lib/telegram/sessionState"),
      import("@/lib/files/thumbnails"),
    ]);
    if (hasActiveTransfersInFlight()) {
      toast.warning(
        t(
          "recovery.transfersInFlight",
          "Wait for active uploads, downloads, or backups to finish before signing out."
        )
      );
      return;
    }
    await logoutTelegram().catch(() => {});
    if (isTauriRuntime()) {
      const { invoke } = await import("@tauri-apps/api/core");
      await invoke("clear_session").catch(() => {});
    }
    resetCachedPremiumStatus();
    clearThumbnailMemoryCache();
    useEncryptionStore.getState().resetSessionOnLogout();
    useFileStore.getState().resetForAccountSwitch();
    logout();
    navigate("/auth");
  };

  return (
    <div
      role="alert"
      aria-live="polite"
      className="m-3 md:m-4 mb-0 rounded-2xl border border-rose-300/70 dark:border-rose-900/60 bg-rose-50 dark:bg-rose-950/35 px-4 py-3 flex flex-col gap-3"
    >
      <div className="flex items-start gap-2.5 min-w-0">
        <WifiSlash
          weight="duotone"
          className="h-4.5 w-4.5 shrink-0 text-rose-700 dark:text-rose-300 mt-0.5"
        />
        <div className="min-w-0 space-y-0.5">
          <p className="text-sm font-semibold text-rose-900 dark:text-rose-100">
            {t("recovery.title", "Could not connect to Telegram")}
          </p>
          <p className="text-xs text-rose-800/90 dark:text-rose-200/80 break-words">
            {t(
              "recovery.body",
              "Direct TCP and WSS fallback failed. Retry, configure a proxy, export redacted diagnostics, or sign in again."
            )}
          </p>
        </div>
      </div>

      <div className="flex flex-wrap items-center gap-2">
        <Button
          size="sm"
          variant="outline"
          disabled={retrying}
          onClick={() => void handleRetry()}
          className="border-rose-300 dark:border-rose-800 bg-white/80 dark:bg-transparent text-rose-900 dark:text-rose-100"
        >
          <ArrowsClockwise
            weight="bold"
            className={cn("h-3.5 w-3.5 mr-1.5", retrying && "animate-spin")}
          />
          {retrying
            ? t("recovery.retrying", "Retrying…")
            : t("recovery.retry", "Retry Route")}
        </Button>

        <Button
          size="sm"
          variant="outline"
          onClick={() => navigate("/settings?section=network")}
          className="border-rose-300 dark:border-rose-800 bg-white/80 dark:bg-transparent text-rose-900 dark:text-rose-100"
        >
          <GearSix weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
          {t("recovery.networkProxy", "Network & Proxy")}
        </Button>

        {isTauriRuntime() && (
          <Button
            size="sm"
            variant="outline"
            disabled={exporting}
            onClick={() => void handleExportDiagnostics()}
            className="border-rose-300 dark:border-rose-800 bg-white/80 dark:bg-transparent text-rose-900 dark:text-rose-100"
          >
            <DownloadSimple weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
            {exporting
              ? t("recovery.exporting", "Exporting…")
              : t("recovery.exportDiagnostics", "Export Diagnostics")}
          </Button>
        )}

        <Button
          size="sm"
          variant="ghost"
          onClick={() => void handleSignInAgain()}
          className="text-rose-800 dark:text-rose-200 hover:bg-rose-100 dark:hover:bg-rose-900/40"
        >
          <SignOut weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
          {t("recovery.signInAgain", "Sign in Again")}
        </Button>
      </div>
    </div>
  );
});
