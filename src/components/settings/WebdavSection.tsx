import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowsClockwise as RefreshCw,
  ArrowSquareOut as ExternalLink,
  Check,
  Copy,
  Eye,
  EyeSlash as EyeOff,
  HardDrives as HardDrive,
  HardDrives as Server,
  Info,
  Key as KeyRound,
  Warning as AlertTriangle,
} from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import { cn } from "@/lib/utils";
import { logger } from "@/lib/logger";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Button } from "@/components/ui/button";
import {
  getMountStatus,
  getWebdavSettings,
  isWinFspMountSupported,
  regenerateWebdavPassword,
  setWebdavSettings,
  startWebdavMount,
  stopWebdavMount,
  type WebdavMountStatus,
  type WebdavSettingsStatus,
} from "@/lib/webdav/settings";
import SyncFolderCard from "./SyncFolderCard";

type MountGuideTab = "macos" | "windows" | "linux" | "vlc";

const DEFAULT_STATUS: WebdavSettingsStatus = {
  enabled: false,
  running: false,
  port: 8747,
  username: "teledrive",
  password: "",
  url: "",
  error: null,
  mountPoint: "Z:",
  autoMount: false,
};

const DEFAULT_MOUNT_STATUS: WebdavMountStatus = {
  mounted: false,
  mountPoint: null,
  error: null,
  winfspInstalled: false,
};

function detectDesktopGuideTab(): MountGuideTab {
  if (typeof navigator === "undefined") return "macos";
  const ua = navigator.userAgent.toLowerCase();
  if (ua.includes("win")) return "windows";
  if (ua.includes("linux")) return "linux";
  return "macos";
}

export default function WebdavSection() {
  const { t } = useTranslation("settings");
  const showWinFspMount = isWinFspMountSupported();
  const [status, setStatus] = useState<WebdavSettingsStatus>(DEFAULT_STATUS);
  const [port, setPort] = useState("8747");
  const [username, setUsername] = useState("teledrive");
  const [password, setPassword] = useState("");
  const [mountPoint, setMountPoint] = useState("Z:");
  const [autoMount, setAutoMount] = useState(false);
  const [mountStatus, setMountStatus] = useState<WebdavMountStatus>(DEFAULT_MOUNT_STATUS);
  const [showPassword, setShowPassword] = useState(false);
  const [isLoading, setIsLoading] = useState(true);
  const [isSaving, setIsSaving] = useState(false);
  const [isMounting, setIsMounting] = useState(false);
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [guideTab, setGuideTab] = useState<MountGuideTab>(() => detectDesktopGuideTab());
  const copyTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const applyStatus = useCallback((next: WebdavSettingsStatus) => {
    setStatus(next);
    setPort(String(next.port));
    setUsername(next.username);
    setPassword(next.password);
    if (next.mountPoint) setMountPoint(next.mountPoint);
    if (typeof next.autoMount === "boolean") setAutoMount(next.autoMount);
  }, []);

  const refreshMountStatus = useCallback(async () => {
    if (!showWinFspMount) return;
    try {
      const ms = await getMountStatus();
      setMountStatus(ms);
    } catch (err) {
      logger.warn("[webdav] Failed to get mount status:", err);
    }
  }, [showWinFspMount]);

  useEffect(() => {
    let active = true;
    void (async () => {
      try {
        const next = await getWebdavSettings();
        if (active) {
          applyStatus(next);
          if (showWinFspMount) {
            const ms = await getMountStatus();
            if (active) setMountStatus(ms);
          }
        }
      } catch (err) {
        logger.warn("[webdav] Failed to load settings:", err);
      } finally {
        if (active) setIsLoading(false);
      }
    })();
    return () => {
      active = false;
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
    };
  }, [applyStatus, showWinFspMount]);

  const effectivePort = useMemo(() => {
    const parsed = Number(port.trim());
    return Number.isInteger(parsed) && parsed >= 1 && parsed <= 65535
      ? parsed
      : status.port;
  }, [port, status.port]);

  const displayUrl = status.url || `http://127.0.0.1:${effectivePort}/`;
  const linuxDavUrl = `dav://127.0.0.1:${effectivePort}/`;

  const hasUnsavedChanges = useMemo(() => {
    if (isLoading) return false;
    return (
      port.trim() !== String(status.port) ||
      (username.trim() || "teledrive") !== status.username ||
      password !== status.password
    );
  }, [isLoading, password, port, status.password, status.port, status.username, username]);

  const save = useCallback(
    async (
      overrides: Partial<{ enabled: boolean; autoMount: boolean; mountPoint: string }> = {}
    ) => {
      if (isSaving) return;
      const parsedPort = Number(port.trim());
      if (!Number.isInteger(parsedPort) || parsedPort < 1 || parsedPort > 65535) {
        toast.error(t("webdav.toasts.invalidPort", "Port must be between 1 and 65535."));
        return;
      }
      const cleanUsername = username.trim() || "teledrive";
      if (cleanUsername.includes(":") || /[\u0000-\u001f\u007f]/.test(cleanUsername)) {
        toast.error(
          t("webdav.toasts.invalidUsername", "Username cannot contain ':' or control characters.")
        );
        return;
      }
      if (password.length > 0 && password.length < 12) {
        toast.error(
          t(
            "webdav.toasts.weakPassword",
            "Password must be at least 12 characters (or leave blank to auto-generate)."
          )
        );
        return;
      }
      setIsSaving(true);
      try {
        const effectiveAutoMount = overrides.autoMount ?? autoMount;
        const effectiveMountPoint = (overrides.mountPoint ?? mountPoint).trim().toUpperCase();
        const next = await setWebdavSettings({
          enabled: overrides.enabled ?? status.enabled,
          port: parsedPort,
          username: cleanUsername,
          password,
          ...(showWinFspMount
            ? {
                mountPoint: effectiveMountPoint,
                autoMount: effectiveAutoMount,
              }
            : {}),
        });
        applyStatus(next);
        if (showWinFspMount) {
          await refreshMountStatus();
        }
        if (next.error) {
          toast.error(next.error);
        } else if (next.running) {
          toast.success(
            t("webdav.toasts.started", "WebDAV server is running at {{url}}", {
              url: next.url,
            })
          );
        } else {
          toast.success(t("webdav.toasts.stopped", "WebDAV server stopped."));
        }
      } catch (err) {
        logger.error("[webdav] Failed to apply settings:", err);
        toast.error(
          t("webdav.toasts.saveFailed", "Could not update the WebDAV server.")
        );
      } finally {
        setIsSaving(false);
      }
    },
    [
      applyStatus,
      autoMount,
      isSaving,
      mountPoint,
      password,
      port,
      refreshMountStatus,
      showWinFspMount,
      status.enabled,
      t,
      username,
    ]
  );

  const handleMount = async () => {
    if (!showWinFspMount || isMounting) return;
    setIsMounting(true);
    try {
      const ms = await startWebdavMount(mountPoint.trim().toUpperCase());
      setMountStatus(ms);
      if (ms.mounted) {
        toast.success(
          t("webdav.mount.statusMounted", "Mounted ({{point}})", {
            point: ms.mountPoint || mountPoint,
          })
        );
      }
    } catch (err) {
      logger.error("[webdav] Failed to mount drive:", err);
      toast.error(err instanceof Error ? err.message : String(err));
      await refreshMountStatus();
    } finally {
      setIsMounting(false);
    }
  };

  const handleUnmount = async () => {
    if (!showWinFspMount || isMounting) return;
    setIsMounting(true);
    try {
      const ms = await stopWebdavMount();
      setMountStatus(ms);
      toast.success(t("webdav.mount.statusUnmounted", "Not Mounted"));
    } catch (err) {
      logger.error("[webdav] Failed to unmount drive:", err);
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setIsMounting(false);
    }
  };

  const handleToggle = () => void save({ enabled: !status.enabled });

  const handleRegenerate = async () => {
    if (isSaving) return;
    setIsSaving(true);
    try {
      const next = await regenerateWebdavPassword();
      applyStatus(next);
      toast.success(t("webdav.toasts.passwordRegenerated", "New WebDAV password generated."));
    } catch (err) {
      logger.error("[webdav] Failed to regenerate password:", err);
      toast.error(t("webdav.toasts.passwordFailed", "Could not generate a new password."));
    } finally {
      setIsSaving(false);
    }
  };

  const handleCopy = useCallback(async (key: string, value: string) => {
    if (!value) return;
    try {
      await navigator.clipboard.writeText(value);
      setCopiedKey(key);
      if (copyTimerRef.current) clearTimeout(copyTimerRef.current);
      copyTimerRef.current = setTimeout(() => setCopiedKey(null), 1500);
    } catch {
      // Clipboard permission can be denied; fields remain selectable.
    }
  }, []);

  const guideTabs: { id: MountGuideTab; label: string }[] = [
    { id: "macos", label: "macOS" },
    { id: "windows", label: "Windows" },
    { id: "linux", label: "Linux" },
    { id: "vlc", label: "VLC" },
  ];

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          {t("webdav.title", "Network Drive (WebDAV)")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t(
            "webdav.description",
            "Expose your TeleDrive as a local WebDAV drive you can mount in Finder, File Explorer, Nautilus, or VLC."
          )}
        </p>
      </div>

      {/* Local Sync Folder (Zero-Driver Native FS Foundation) */}
      <SyncFolderCard />

      {/* Main Server Card */}
      <div className="p-4 sm:p-6 border border-border rounded-2xl bg-card shadow-xs space-y-5">
        <div className="flex items-center justify-between gap-4">
          <div className="flex items-start gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-primary flex items-center justify-center shrink-0 mt-0.5">
              <Server weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <div className="space-y-1 min-w-0">
              <div className="flex items-center gap-2 flex-wrap">
                <span className="text-sm font-semibold text-foreground">
                  {t("webdav.enable.title", "Enable local WebDAV server")}
                </span>
                <span
                  className={cn(
                    "inline-flex items-center gap-1.5 text-[11px] font-semibold px-2.5 py-0.5 rounded-full",
                    status.running
                      ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                      : "bg-slate-100 dark:bg-white/[0.06] text-muted-foreground"
                  )}
                >
                  <span
                    aria-hidden="true"
                    className={cn(
                      "h-1.5 w-1.5 rounded-full",
                      status.running
                        ? "bg-emerald-600 dark:bg-emerald-400"
                        : "bg-slate-400 dark:bg-slate-500"
                    )}
                  />
                  {status.running
                    ? t("webdav.status.running", "Running")
                    : t("webdav.status.stopped", "Stopped")}
                </span>
              </div>
              <p className="text-xs text-muted-foreground leading-relaxed">
                {t(
                  "webdav.enable.description",
                  "Runs only while TeleDrive is open. Binds to 127.0.0.1 and requires HTTP Basic auth."
                )}
              </p>
            </div>
          </div>

          {isLoading ? (
            <div className="h-6 w-11 shrink-0 rounded-full bg-slate-200 dark:bg-white/10 animate-pulse" />
          ) : (
            <button
              type="button"
              role="switch"
              aria-checked={status.enabled}
              aria-label={t("webdav.enable.title", "Enable local WebDAV server")}
              disabled={isSaving}
              onClick={handleToggle}
              className={cn(
                "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-card disabled:opacity-60 disabled:cursor-not-allowed",
                status.enabled ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/20"
              )}
            >
              <span
                className={cn(
                  "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out",
                  status.enabled ? "translate-x-5" : "translate-x-0"
                )}
              />
            </button>
          )}
        </div>

        {status.error ? (
          <div
            role="alert"
            className="select-text flex items-start gap-2 rounded-xl border border-amber-500/30 bg-amber-500/10 px-3.5 py-2.5 text-xs text-amber-800 dark:text-amber-300"
          >
            <AlertTriangle weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
            <span>{status.error}</span>
          </div>
        ) : null}

        {/* Mount URL + Quick Copy */}
        <div className="space-y-1.5 pt-4 border-t border-slate-100 dark:border-white/[0.06]">
          <Label htmlFor="webdav-mount-url">{t("webdav.mountUrl", "Mount URL")}</Label>
          <div className="flex items-center gap-2">
            <Input
              id="webdav-mount-url"
              readOnly
              value={displayUrl}
              className="font-mono select-text h-9"
            />
            <Button
              type="button"
              variant="outline"
              size="icon"
              onClick={() => void handleCopy("url", displayUrl)}
              disabled={!displayUrl}
              aria-label={t("webdav.actions.copyUrl", "Copy URL")}
              title={t("webdav.actions.copyUrl", "Copy URL")}
              className="h-10 w-10 sm:h-9 sm:w-9 shrink-0 rounded-xl cursor-pointer"
            >
              {copiedKey === "url" ? (
                <Check weight="bold" className="h-4 w-4 text-emerald-700 dark:text-emerald-300" />
              ) : (
                <Copy weight="duotone" className="h-4 w-4" />
              )}
            </Button>
          </div>
        </div>

        {/* Credentials Grid */}
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="webdav-port">{t("webdav.fields.port", "Port")}</Label>
            <Input
              id="webdav-port"
              inputMode="numeric"
              value={port}
              disabled={isSaving}
              className="font-mono tabular-nums h-9"
              onChange={(event) => setPort(event.target.value.replace(/[^\d]/g, ""))}
            />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="webdav-username">{t("webdav.fields.username", "Username")}</Label>
            <div className="flex items-center gap-2">
              <Input
                id="webdav-username"
                value={username}
                autoComplete="off"
                disabled={isSaving}
                className="h-9"
                onChange={(event) => setUsername(event.target.value)}
              />
              <Button
                type="button"
                variant="outline"
                size="icon"
                onClick={() => void handleCopy("username", username.trim() || "teledrive")}
                aria-label={t("webdav.actions.copyUsername", "Copy username")}
                title={t("webdav.actions.copyUsername", "Copy username")}
                className="h-10 w-10 sm:h-9 sm:w-9 shrink-0 rounded-xl cursor-pointer"
              >
                {copiedKey === "username" ? (
                  <Check weight="bold" className="h-4 w-4 text-emerald-700 dark:text-emerald-300" />
                ) : (
                  <Copy weight="duotone" className="h-4 w-4" />
                )}
              </Button>
            </div>
          </div>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="webdav-password">{t("webdav.fields.password", "Password")}</Label>
          <div className="flex items-center gap-2">
            <div className="relative flex-1 min-w-0">
              <Input
                id="webdav-password"
                type={showPassword ? "text" : "password"}
                value={password}
                autoComplete="new-password"
                disabled={isSaving}
                className="pr-10 font-mono h-9"
                onChange={(event) => setPassword(event.target.value)}
              />
              <button
                type="button"
                onClick={() => setShowPassword((value) => !value)}
                className="absolute right-1 top-1/2 -translate-y-1/2 h-8 w-8 flex items-center justify-center rounded-lg text-muted-foreground hover:bg-muted hover:text-foreground cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50"
                aria-label={t("webdav.fields.togglePassword", "Show or hide password")}
                title={t("webdav.fields.togglePassword", "Show or hide password")}
              >
                {showPassword ? <EyeOff weight="duotone" className="h-4 w-4" /> : <Eye weight="duotone" className="h-4 w-4" />}
              </button>
            </div>
            <Button
              type="button"
              variant="outline"
              size="icon"
              disabled={!password}
              onClick={() => void handleCopy("password", password)}
              aria-label={t("webdav.actions.copyPassword", "Copy password")}
              title={t("webdav.actions.copyPassword", "Copy password")}
              className="h-10 w-10 sm:h-9 sm:w-9 shrink-0 rounded-xl cursor-pointer"
            >
              {copiedKey === "password" ? (
                <Check weight="bold" className="h-4 w-4 text-emerald-700 dark:text-emerald-300" />
              ) : (
                <Copy weight="duotone" className="h-4 w-4" />
              )}
            </Button>
            <Button
              type="button"
              variant="outline"
              size="icon"
              disabled={isSaving}
              onClick={() => void handleRegenerate()}
              aria-label={t("webdav.fields.regenerate", "Generate a new password")}
              title={t("webdav.fields.regenerate", "Generate a new password")}
              className="h-10 w-10 sm:h-9 sm:w-9 shrink-0 rounded-xl cursor-pointer"
            >
              <KeyRound weight="duotone" className="h-4 w-4" />
            </Button>
          </div>
          <p className="text-[11px] text-muted-foreground">
            {t(
              "webdav.fields.passwordHint",
              "An empty password is replaced with a random 24-character password the first time the server starts."
            )}
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-3 pt-1">
          <Button
            type="button"
            variant={hasUnsavedChanges ? "default" : "outline"}
            disabled={isSaving || isLoading}
            onClick={() => void save()}
            className={cn(
              "rounded-full h-9 px-4 text-xs font-semibold gap-2 cursor-pointer",
              hasUnsavedChanges &&
                "bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] border-0"
            )}
          >
            <RefreshCw weight="bold" className={cn("h-3.5 w-3.5", isSaving && "animate-spin")} />
            {hasUnsavedChanges && status.running
              ? t("webdav.actions.applyAndRestart", "Apply & restart")
              : t("webdav.actions.apply", "Apply")}
          </Button>
          {hasUnsavedChanges && (
            <span className="inline-flex items-center text-[11px] font-medium px-2.5 py-1 rounded-full bg-amber-500/15 text-amber-800 dark:text-amber-300">
              {t("webdav.status.unsaved", "Unsaved changes")}
            </span>
          )}
        </div>

        {/* OS-aware Quick Mount Guide */}
        <div className="rounded-xl border border-border/70 bg-muted/60 p-4 space-y-3">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <span className="text-xs font-semibold text-foreground">
              {t("webdav.guide.title", "How to connect")}
            </span>
            <div
              role="tablist"
              aria-label={t("webdav.guide.title", "How to connect")}
              className="flex flex-wrap gap-1"
            >
              {guideTabs.map((tab) => {
                const active = guideTab === tab.id;
                return (
                  <button
                    key={tab.id}
                    type="button"
                    role="tab"
                    aria-selected={active}
                    onClick={() => setGuideTab(tab.id)}
                    className={cn(
                      "px-3 py-1.5 sm:px-2.5 sm:py-1 rounded-full text-[11px] font-medium transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50",
                      active
                        ? "bg-[#C2E7FF] dark:bg-[#004A77] text-accent-foreground font-semibold"
                        : "text-muted-foreground hover:bg-slate-200/70 dark:hover:bg-white/[0.08]"
                    )}
                  >
                    {tab.label}
                  </button>
                );
              })}
            </div>
          </div>

          {guideTab === "macos" && (
            <p className="text-xs text-muted-foreground leading-relaxed select-text">
              {t(
                "webdav.guide.macos",
                "In Finder, press Cmd+K (Connect to Server), paste the Mount URL above, and sign in with your username and password."
              )}
            </p>
          )}
          {guideTab === "windows" && (
            <p className="text-xs text-muted-foreground leading-relaxed select-text">
              {t(
                "webdav.guide.windows",
                "Use RaiDrive, NetDrive, or rclone mount with WinFsp, then enter the Mount URL, username, and password."
              )}
            </p>
          )}
          {guideTab === "linux" && (
            <div className="space-y-2">
              <p className="text-xs text-muted-foreground leading-relaxed select-text">
                {t(
                  "webdav.guide.linux",
                  "Open the dav:// address in Files/Nautilus or Dolphin, or mount it from a terminal:"
                )}
              </p>
              <div className="flex items-center gap-2">
                <code className="flex-1 min-w-0 truncate rounded-lg bg-white dark:bg-[#111214] border border-slate-200/80 dark:border-white/[0.08] px-2.5 py-1.5 text-[11px] font-mono text-foreground select-text">
                  gio mount {linuxDavUrl}
                </code>
                <Button
                  type="button"
                  variant="outline"
                  size="icon"
                  onClick={() => void handleCopy("linux", `gio mount ${linuxDavUrl}`)}
                  aria-label={t("webdav.guide.copyCommand", "Copy command")}
                  title={t("webdav.guide.copyCommand", "Copy command")}
                  className="h-8 w-8 shrink-0 rounded-lg cursor-pointer"
                >
                  {copiedKey === "linux" ? (
                    <Check weight="bold" className="h-3.5 w-3.5 text-emerald-700 dark:text-emerald-300" />
                  ) : (
                    <Copy weight="duotone" className="h-3.5 w-3.5" />
                  )}
                </Button>
              </div>
            </div>
          )}
          {guideTab === "vlc" && (
            <p className="text-xs text-muted-foreground leading-relaxed select-text">
              {t(
                "webdav.guide.vlc",
                "Open Network Stream (Cmd+N or Ctrl+N) in VLC, paste the Mount URL (or open any mounted file), and enter your username and password."
              )}
            </p>
          )}
        </div>
      </div>

      {/* Security Callout */}
      <div className="select-text p-4 rounded-2xl border border-border/70 bg-muted/60 text-xs text-muted-foreground leading-relaxed flex items-start gap-3">
        <Info weight="duotone" className="h-4.5 w-4.5 text-primary shrink-0 mt-0.5" />
        <div className="space-y-1">
          <p className="font-semibold text-foreground">
            {t("webdav.security.title", "Security notes")}
          </p>
          <p>
            {t(
              "webdav.security.body",
              "The server listens on 127.0.0.1 only and rejects browser-originated requests. Traffic between the mount client and TeleDrive is plain HTTP on the loopback interface; do not forward the port or bind it to a LAN address."
            )}
          </p>
        </div>
      </div>
      {/* Windows Automount with WinFsp (Windows desktop only) */}
      {showWinFspMount ? (
        <div className="p-4 sm:p-6 border border-border rounded-2xl bg-card text-card-foreground shadow-xs space-y-5">
          <div className="flex items-center justify-between gap-4">
            <div className="flex items-start gap-3 min-w-0">
              <div className="h-9 w-9 rounded-xl bg-primary/10 text-primary flex items-center justify-center shrink-0 mt-0.5">
                <HardDrive weight="duotone" className="h-4.5 w-4.5" />
              </div>
              <div className="space-y-0.5">
                <div className="text-sm font-semibold text-foreground">
                  {t("webdav.mount.title", "Windows Drive Mount (WinFsp)")}
                </div>
                <p className="text-xs text-muted-foreground leading-relaxed">
                  {t(
                    "webdav.mount.description",
                    "Mount TeleDrive directly as a Windows drive letter using WinFsp."
                  )}
                </p>
              </div>
            </div>
            <span
              className={cn(
                "text-xs font-medium px-2.5 py-1 rounded-full shrink-0",
                mountStatus.mounted
                  ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
                  : "bg-muted text-muted-foreground"
              )}
            >
              {mountStatus.mounted
                ? t("webdav.mount.statusMounted", "Mounted ({{point}})", {
                    point: mountStatus.mountPoint || mountPoint,
                  })
                : t("webdav.mount.statusUnmounted", "Not Mounted")}
            </span>
          </div>

          {!mountStatus.winfspInstalled ? (
            <div className="flex items-start gap-2.5 rounded-xl border border-amber-500/30 bg-amber-500/10 p-3 text-xs text-amber-800 dark:text-amber-200">
              <AlertTriangle weight="duotone" className="h-4 w-4 shrink-0 mt-0.5 text-amber-600 dark:text-amber-400" />
              <div className="space-y-1">
                <p className="font-semibold">
                  {t("webdav.mount.winfspMissingTitle", "WinFsp is not installed")}
                </p>
                <p className="text-amber-700 dark:text-amber-300">
                  {t(
                    "webdav.mount.winfspMissingDesc",
                    "WinFsp is required to mount TeleDrive as a native Windows drive. Please download and install WinFsp from https://winfsp.dev/ and restart TeleDrive."
                  )}
                </p>
                <a
                  href="https://winfsp.dev/"
                  target="_blank"
                  rel="noreferrer"
                  className="inline-flex items-center gap-1 font-medium underline underline-offset-2 hover:opacity-80 mt-1"
                >
                  <span>{t("webdav.mount.downloadWinFsp", "Download WinFsp")}</span>
                  <ExternalLink weight="duotone" className="h-3 w-3" />
                </a>
              </div>
            </div>
          ) : null}

          <div className="grid gap-4 sm:grid-cols-2">
            <div className="space-y-1.5">
              <Label htmlFor="webdav-mount-point">
                {t("webdav.mount.driveLetter", "Drive Letter")}
              </Label>
              <Input
                id="webdav-mount-point"
                value={mountPoint}
                disabled={isSaving || isMounting || mountStatus.mounted}
                placeholder="Z:"
                maxLength={3}
                onChange={(e) => {
                  let val = e.target.value.toUpperCase();
                  if (val.length === 1 && /[A-Z]/.test(val)) {
                    val = `${val}:`;
                  }
                  setMountPoint(val);
                }}
              />
              <p className="text-[11px] text-muted-foreground">
                {t(
                  "webdav.mount.driveLetterHint",
                  "Assigned Windows drive letter (e.g. Z:, Y:, X:)."
                )}
              </p>
            </div>

            <div className="flex items-center justify-between p-3 border border-border rounded-xl bg-muted/40">
              <div className="space-y-0.5 pr-2">
                <Label className="text-xs font-semibold cursor-pointer" htmlFor="webdav-auto-mount">
                  {t("webdav.mount.autoMountTitle", "Auto-mount on startup")}
                </Label>
                <p className="text-[11px] text-muted-foreground">
                  {t(
                    "webdav.mount.autoMountDesc",
                    "Automatically mount drive on Windows startup."
                  )}
                </p>
              </div>
              <button
                id="webdav-auto-mount"
                type="button"
                role="switch"
                aria-checked={autoMount}
                disabled={isSaving || !mountStatus.winfspInstalled}
                onClick={() => {
                  const next = !autoMount;
                  setAutoMount(next);
                  void save({ autoMount: next });
                }}
                className={cn(
                  "relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-hidden focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-50 disabled:cursor-not-allowed",
                  autoMount ? "bg-primary" : "bg-muted-foreground/30"
                )}
              >
                <span
                  className={cn(
                    "pointer-events-none inline-block h-4 w-4 transform rounded-full bg-background shadow-sm ring-0 transition duration-200 ease-in-out",
                    autoMount ? "translate-x-4" : "translate-x-0"
                  )}
                />
              </button>
            </div>
          </div>

          {mountStatus.error ? (
            <div className="flex items-start gap-2 rounded-xl border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive">
              <AlertTriangle weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
              <span>{mountStatus.error}</span>
            </div>
          ) : null}

          <div className="flex items-center gap-3">
            {mountStatus.mounted ? (
              <Button
                type="button"
                variant="outline"
                disabled={isMounting}
                onClick={() => void handleUnmount()}
                className="text-destructive border-destructive/30 hover:bg-destructive/10"
              >
                <HardDrive weight="duotone" className="h-4 w-4 mr-2" />
                {t("webdav.mount.unmount", "Unmount Drive")}
              </Button>
            ) : (
              <Button
                type="button"
                variant="outline"
                disabled={isMounting || !status.running || !mountStatus.winfspInstalled}
                onClick={() => void handleMount()}
              >
                <HardDrive weight="duotone" className="h-4 w-4 mr-2" />
                {t("webdav.mount.mountNow", "Mount Drive ({{point}})", {
                  point: mountPoint,
                })}
              </Button>
            )}

            {!status.running && mountStatus.winfspInstalled ? (
              <span className="text-xs text-muted-foreground">
                {t(
                  "webdav.mount.startServerFirst",
                  "Enable WebDAV server above to mount drive."
                )}
              </span>
            ) : null}
          </div>
        </div>
      ) : null}
    </div>
  );
}
