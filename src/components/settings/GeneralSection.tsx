import { useCallback, useEffect, useState } from "react";
import {
  BatteryCharging,
  Bell,
  BellRing,
  CheckCircle2,
  Minimize2,
  Power,
  Send,
  ShieldAlert,
  SlidersHorizontal,
} from "lucide-react";
import { Trans, useTranslation } from "react-i18next";
import { toast } from "sonner";
import { cn } from "@/lib/utils";
import { logger } from "@/lib/logger";
import { isTauriRuntime } from "@/lib/runtime/bridge";
import { Button } from "@/components/ui/button";
import {
  getDesktopStartupSettings,
  isDesktopStartupSupported,
  setLaunchAtLogin,
  setStartMinimizedToTray,
  type DesktopStartupState,
} from "@/lib/runtime/desktopStartup";
import {
  hasAndroidNotificationPermission,
  isAndroidBackgroundSupported,
  isAndroidIgnoringBatteryOptimizations,
  requestAndroidIgnoreBatteryOptimizations,
  requestAndroidNotificationPermission,
  subscribeAndroidBatteryOptimization,
} from "@/lib/runtime/androidBackground";
import {
  getNotificationPreferences,
  getOsNotificationPermission,
  requestOsNotificationPermission,
  sendOsNotification,
  setNotificationPreferences,
  subscribeNotificationPreferences,
  subscribeOsNotificationPermissionChanges,
  type NotificationPreferences,
  type OsNotificationPermission,
} from "@/lib/runtime/osNotifications";

interface SettingsSwitchProps {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onToggle: () => void;
}

function SettingsSwitch({
  checked,
  label,
  disabled,
  onToggle,
}: SettingsSwitchProps) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={onToggle}
      className={cn(
        "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-2 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-white dark:focus-visible:ring-offset-[#0c0d0f] disabled:opacity-60 disabled:cursor-not-allowed",
        checked ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/20",
      )}
    >
      <span
        className={cn(
          "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out",
          checked ? "translate-x-5" : "translate-x-0",
        )}
      />
    </button>
  );
}

export default function GeneralSection() {
  const { t } = useTranslation("settings");
  const isAndroid = isAndroidBackgroundSupported();
  const showDesktopStartup = isDesktopStartupSupported();

  const [androidBatteryUnrestricted, setAndroidBatteryUnrestricted] =
    useState<boolean>(() => isAndroidIgnoringBatteryOptimizations());
  const [androidNotificationsAllowed, setAndroidNotificationsAllowed] =
    useState<boolean>(() => hasAndroidNotificationPermission());

  const [notifPermission, setNotifPermission] =
    useState<OsNotificationPermission>("prompt");
  const [notifPrefs, setNotifPrefs] = useState<NotificationPreferences>(() =>
    getNotificationPreferences(),
  );
  const [testingNotification, setTestingNotification] = useState(false);

  const [state, setState] = useState<DesktopStartupState>({
    supported: true,
    launchAtLogin: false,
    startMinimizedToTray: false,
  });
  const [isLoading, setIsLoading] = useState(showDesktopStartup);
  const [savingKey, setSavingKey] = useState<
    "launchAtLogin" | "startMinimizedToTray" | null
  >(null);

  const refreshNotificationPermission = useCallback(async () => {
    const status = await getOsNotificationPermission();
    setNotifPermission(status);
    if (isAndroid) {
      setAndroidNotificationsAllowed(hasAndroidNotificationPermission());
    }
  }, [isAndroid]);

  const syncSettings = useCallback(async (showSpinner = false) => {
    if (!showDesktopStartup) return;
    if (showSpinner) setIsLoading(true);
    try {
      const next = await getDesktopStartupSettings();
      setState(next);
    } catch (err) {
      logger.warn("Failed to load desktop startup settings:", err);
    } finally {
      if (showSpinner) setIsLoading(false);
    }
  }, [showDesktopStartup]);

  useEffect(() => {
    void refreshNotificationPermission();
    const unsubPrefs = subscribeNotificationPreferences(setNotifPrefs);
    const unsubPerm = subscribeOsNotificationPermissionChanges(() => {
      void refreshNotificationPermission();
    });
    return () => {
      unsubPrefs();
      unsubPerm();
    };
  }, [refreshNotificationPermission]);

  useEffect(() => {
    if (!isAndroid) return;
    setAndroidBatteryUnrestricted(isAndroidIgnoringBatteryOptimizations());
    setAndroidNotificationsAllowed(hasAndroidNotificationPermission());
    return subscribeAndroidBatteryOptimization((ignoring) => {
      setAndroidBatteryUnrestricted(ignoring);
      setAndroidNotificationsAllowed(hasAndroidNotificationPermission());
      void refreshNotificationPermission();
    });
  }, [isAndroid, refreshNotificationPermission]);

  useEffect(() => {
    if (!showDesktopStartup) return;
    void syncSettings(true);

    // Re-query the OS startup entry whenever Settings regains focus so changes
    // made in Task Manager / macOS Login Items / desktop autostart are reflected live.
    const handleRefresh = () => {
      if (typeof document !== "undefined" && document.hidden) return;
      void syncSettings(false);
    };

    window.addEventListener("focus", handleRefresh);
    document.addEventListener("visibilitychange", handleRefresh);

    let unlistenFocus: (() => void) | null = null;
    let cancelled = false;
    if (isTauriRuntime()) {
      void import("@tauri-apps/api/window")
        .then(({ getCurrentWindow }) =>
          getCurrentWindow().onFocusChanged(({ payload: focused }) => {
            if (focused) void syncSettings(false);
          }),
        )
        .then((unlisten) => {
          if (cancelled) unlisten();
          else unlistenFocus = unlisten;
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      window.removeEventListener("focus", handleRefresh);
      document.removeEventListener("visibilitychange", handleRefresh);
      if (unlistenFocus) unlistenFocus();
    };
  }, [showDesktopStartup, syncSettings]);

  const handleRequestBatteryUnrestricted = () => {
    const outcome = requestAndroidIgnoreBatteryOptimizations();
    if (outcome === "granted") {
      setAndroidBatteryUnrestricted(true);
      toast.success(
        t(
          "general.android.batteryGrantedToast",
          "Unrestricted background execution is already enabled.",
        ),
      );
      return;
    }
    if (outcome === "settings_opened") {
      toast.info(
        t(
          "general.android.batterySettingsOpened",
          "Allow TeleDrive to run in the background without battery restrictions.",
        ),
      );
    }
  };

  const handleRequestNotifications = async () => {
    if (isAndroid) {
      const outcome = requestAndroidNotificationPermission();
      if (outcome === "granted") {
        setAndroidNotificationsAllowed(true);
        setNotifPermission("granted");
        return;
      }
      if (outcome === "settings_opened") {
        toast.info(
          t(
            "general.notifications.settingsOpenedToast",
            "Open system settings to enable notifications for TeleDrive.",
          ),
        );
        return;
      }
    }
    const res = await requestOsNotificationPermission();
    setNotifPermission(res);
    if (res === "denied") {
      toast.error(
        t(
          "general.notifications.permissionDeniedToast",
          "Notifications are blocked in your system settings.",
        ),
      );
    }
  };

  const handleSendTestNotification = async () => {
    if (testingNotification) return;
    setTestingNotification(true);
    try {
      const sent = await sendOsNotification({
        title: "TeleDrive",
        body: t(
          "general.notifications.testBody",
          "System notifications are active on this device.",
        ),
        force: true,
      });
      await refreshNotificationPermission();
      if (sent) {
        toast.success(
          t(
            "general.notifications.testSent",
            "Test notification sent to your device.",
          ),
        );
      } else {
        toast.error(
          t(
            "general.notifications.testFailed",
            "Could not send test notification. Check system notification permissions.",
          ),
        );
      }
    } finally {
      setTestingNotification(false);
    }
  };

  const handleToggleLaunchAtLogin = async () => {
    if (isLoading || savingKey !== null) return;
    const nextEnabled = !state.launchAtLogin;
    setSavingKey("launchAtLogin");
    try {
      const updated = await setLaunchAtLogin(nextEnabled);
      setState(updated);
      toast.success(
        updated.launchAtLogin
          ? t(
              "general.toasts.launchAtLoginEnabled",
              "TeleDrive will launch automatically at login.",
            )
          : t(
              "general.toasts.launchAtLoginDisabled",
              "Removed TeleDrive from login startup.",
            ),
      );
    } catch (err) {
      logger.error("Failed to toggle launch at login:", err);
      toast.error(
        t(
          "general.toasts.launchAtLoginFailed",
          "Could not update launch at login setting.",
        ),
      );
      await syncSettings(false);
    } finally {
      setSavingKey(null);
    }
  };

  const handleToggleStartMinimized = async () => {
    if (isLoading || savingKey !== null) return;
    const nextEnabled = !state.startMinimizedToTray;
    setSavingKey("startMinimizedToTray");
    try {
      const updated = await setStartMinimizedToTray(nextEnabled);
      setState(updated);
      toast.success(
        updated.startMinimizedToTray
          ? t(
              "general.toasts.startMinimizedEnabled",
              "TeleDrive will start minimized in the system tray.",
            )
          : t(
              "general.toasts.startMinimizedDisabled",
              "TeleDrive will open the main window on startup.",
            ),
      );
    } catch (err) {
      logger.error("Failed to toggle start minimized to tray:", err);
      toast.error(
        t(
          "general.toasts.startMinimizedFailed",
          "Could not update startup window setting.",
        ),
      );
      await syncSettings(false);
    } finally {
      setSavingKey(null);
    }
  };

  const descriptionText = isAndroid
    ? t(
        "general.android.description",
        "Keep uploads, downloads, and device backups running reliably in the background.",
      )
    : showDesktopStartup
      ? t(
          "general.description",
          "Configure how TeleDrive starts with your computer, sends notifications, and runs in the system tray.",
        )
      : t(
          "general.notifications.sectionDescription",
          "Configure system notifications for transfers and device backups.",
        );

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3] flex items-center gap-2">
          <SlidersHorizontal className="h-5 w-5 text-[#0B57D0] dark:text-[#8ab4f8]" />
          <span>{t("general.title", "General")}</span>
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {descriptionText}
        </p>
      </div>

      {/* Desktop Startup & Tray Card */}
      {showDesktopStartup && (
        <div className="p-4 sm:p-6 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5">
          <div>
            <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {t("general.startup.title", "Startup & System Tray")}
            </h3>
            <p className="text-xs text-[#747775] dark:text-[#8E918F] mt-0.5">
              {t(
                "general.startup.description",
                "Control login autostart and background tray behavior independently.",
              )}
            </p>
          </div>

          <div className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
            {/* Launch at login */}
            <div className="pb-4 flex items-center justify-between gap-4">
              <div className="flex items-start gap-3 min-w-0">
                <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0 mt-0.5">
                  <Power className="h-4.5 w-4.5" />
                </div>
                <div className="space-y-0.5">
                  <div className="text-sm font-semibold text-slate-900 dark:text-white">
                    {t("general.startup.launchAtLogin.title", "Launch at login")}
                  </div>
                  <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                    {t(
                      "general.startup.launchAtLogin.description",
                      "Automatically start TeleDrive when you sign in so scheduled device backups and folder sync stay active.",
                    )}
                  </p>
                </div>
              </div>

              {isLoading ? (
                <div className="h-6 w-11 shrink-0 rounded-full bg-slate-200 dark:bg-white/10 animate-pulse" />
              ) : (
                <SettingsSwitch
                  checked={state.launchAtLogin}
                  label={t(
                    "general.startup.launchAtLogin.title",
                    "Launch at login",
                  )}
                  disabled={savingKey !== null}
                  onToggle={() => void handleToggleLaunchAtLogin()}
                />
              )}
            </div>

            {/* Start minimized to tray */}
            <div className="pt-4 flex items-center justify-between gap-4">
              <div className="flex items-start gap-3 min-w-0">
                <div className="h-9 w-9 rounded-xl bg-slate-100 dark:bg-white/[0.06] text-slate-600 dark:text-slate-300 flex items-center justify-center shrink-0 mt-0.5">
                  <Minimize2 className="h-4.5 w-4.5" />
                </div>
                <div className="space-y-0.5">
                  <div className="text-sm font-semibold text-slate-900 dark:text-white">
                    {t(
                      "general.startup.startMinimized.title",
                      "Start minimized to tray",
                    )}
                  </div>
                  <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                    {t(
                      "general.startup.startMinimized.description",
                      "Keep the main window hidden in the system tray when TeleDrive launches instead of interrupting your desktop.",
                    )}
                  </p>
                </div>
              </div>

              {isLoading ? (
                <div className="h-6 w-11 shrink-0 rounded-full bg-slate-200 dark:bg-white/10 animate-pulse" />
              ) : (
                <SettingsSwitch
                  checked={state.startMinimizedToTray}
                  label={t(
                    "general.startup.startMinimized.title",
                    "Start minimized to tray",
                  )}
                  disabled={savingKey !== null}
                  onToggle={() => void handleToggleStartMinimized()}
                />
              )}
            </div>
          </div>
        </div>
      )}

      {/* Android Background Execution & Battery Card */}
      {isAndroid && (
        <div className="p-5 sm:p-6 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5">
          <div>
            <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
              {t(
                "general.android.cardTitle",
                "Background Transfers & Battery",
              )}
            </h3>
            <p className="text-xs text-[#747775] dark:text-[#8E918F] mt-0.5">
              {t(
                "general.android.cardDescription",
                "Android may pause network transfers when switching apps or locking the screen unless unrestricted battery mode is enabled.",
              )}
            </p>
          </div>

          <div className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
            <div className="pb-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3.5">
              <div className="flex items-start gap-3 min-w-0">
                <div
                  className={cn(
                    "h-9 w-9 rounded-xl flex items-center justify-center shrink-0 mt-0.5",
                    androidBatteryUnrestricted
                      ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
                      : "bg-amber-500/15 text-amber-600 dark:text-amber-400",
                  )}
                >
                  {androidBatteryUnrestricted ? (
                    <BatteryCharging className="h-4.5 w-4.5" />
                  ) : (
                    <ShieldAlert className="h-4.5 w-4.5" />
                  )}
                </div>
                <div className="space-y-0.5">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-slate-900 dark:text-white">
                      {t(
                        "general.android.batteryTitle",
                        "Unrestricted background activity",
                      )}
                    </span>
                    <span
                      className={cn(
                        "inline-flex items-center gap-1 text-[11px] font-medium px-2 py-0.5 rounded-full",
                        androidBatteryUnrestricted
                          ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                          : "bg-amber-500/15 text-amber-700 dark:text-amber-300",
                      )}
                    >
                      {androidBatteryUnrestricted
                        ? t("general.android.statusUnrestricted", "Unrestricted")
                        : t(
                            "general.android.statusOptimized",
                            "Battery optimized",
                          )}
                    </span>
                  </div>
                  <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                    {t(
                      "general.android.batteryDescription",
                      "Exempt TeleDrive from Android Doze so large uploads, downloads, and backups continue while the screen is off.",
                    )}
                  </p>
                </div>
              </div>

              {!androidBatteryUnrestricted && (
                <Button
                  type="button"
                  size="sm"
                  onClick={handleRequestBatteryUnrestricted}
                  className="rounded-lg text-xs font-medium bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] h-9 px-4 shrink-0 cursor-pointer"
                >
                  {t(
                    "general.android.allowUnrestricted",
                    "Allow unrestricted",
                  )}
                </Button>
              )}
            </div>

            <div className="pt-4 flex flex-col sm:flex-row sm:items-center justify-between gap-3.5">
              <div className="flex items-start gap-3 min-w-0">
                <div
                  className={cn(
                    "h-9 w-9 rounded-xl flex items-center justify-center shrink-0 mt-0.5",
                    androidNotificationsAllowed
                      ? "bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-[#0B57D0] dark:text-[#8ab4f8]"
                      : "bg-amber-500/15 text-amber-600 dark:text-amber-400",
                  )}
                >
                  <BellRing className="h-4.5 w-4.5" />
                </div>
                <div className="space-y-0.5">
                  <div className="flex items-center gap-2 flex-wrap">
                    <span className="text-sm font-semibold text-slate-900 dark:text-white">
                      {t(
                        "general.android.notificationsTitle",
                        "System transfer notifications",
                      )}
                    </span>
                    {androidNotificationsAllowed && (
                      <CheckCircle2 className="h-3.5 w-3.5 text-emerald-600 dark:text-emerald-400 shrink-0" />
                    )}
                  </div>
                  <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                    {t(
                      "general.android.notificationsDescription",
                      "Show live upload and download progress in the Android notification bar and keep background sync active.",
                    )}
                  </p>
                </div>
              </div>

              {!androidNotificationsAllowed && (
                <Button
                  type="button"
                  size="sm"
                  variant="outline"
                  onClick={() => void handleRequestNotifications()}
                  className="rounded-lg text-xs font-medium h-9 px-4 shrink-0 cursor-pointer"
                >
                  {t(
                    "general.android.enableNotifications",
                    "Enable notifications",
                  )}
                </Button>
              )}
            </div>
          </div>
        </div>
      )}

      {/* Cross-OS Native Notifications Card */}
      <div className="p-5 sm:p-6 border border-slate-200/90 dark:border-white/[0.06] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5">
        <div className="flex flex-col sm:flex-row sm:items-center justify-between gap-3">
          <div>
            <div className="flex items-center gap-2 flex-wrap">
              <h3 className="text-sm font-semibold text-[#1F1F1F] dark:text-[#E3E3E3]">
                {t("general.notifications.title", "System Notifications")}
              </h3>
              <span
                className={cn(
                  "inline-flex items-center gap-1 text-[11px] font-medium px-2 py-0.5 rounded-full",
                  notifPermission === "granted"
                    ? "bg-emerald-500/15 text-emerald-700 dark:text-emerald-300"
                    : notifPermission === "denied"
                      ? "bg-red-500/15 text-red-700 dark:text-red-300"
                      : "bg-amber-500/15 text-amber-700 dark:text-amber-300",
                )}
              >
                {notifPermission === "granted"
                  ? t("general.notifications.statusAllowed", "Allowed")
                  : notifPermission === "denied"
                    ? t("general.notifications.statusBlocked", "Blocked")
                    : notifPermission === "unsupported"
                      ? t(
                          "general.notifications.statusUnsupported",
                          "Unavailable",
                        )
                      : t(
                          "general.notifications.statusPrompt",
                          "Permission needed",
                        )}
              </span>
            </div>
            <p className="text-xs text-[#747775] dark:text-[#8E918F] mt-0.5">
              {t(
                "general.notifications.description",
                "Receive native OS notifications across Windows, macOS, Linux, Android, and iOS when transfers or backups finish.",
              )}
            </p>
          </div>

          <div className="flex items-center gap-2 shrink-0 flex-wrap">
            {notifPermission !== "granted" &&
              notifPermission !== "unsupported" && (
                <Button
                  type="button"
                  size="sm"
                  onClick={() => void handleRequestNotifications()}
                  className="rounded-lg text-xs font-medium bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] h-8 px-3.5 cursor-pointer"
                >
                  {t(
                    "general.notifications.allowBtn",
                    "Allow notifications",
                  )}
                </Button>
              )}
            {notifPermission !== "unsupported" && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={testingNotification}
                onClick={() => void handleSendTestNotification()}
                className="rounded-lg text-xs font-medium h-8 px-3.5 cursor-pointer"
              >
                <Send className="h-3.5 w-3.5 mr-1.5" />
                {t("general.notifications.testBtn", "Test notification")}
              </Button>
            )}
          </div>
        </div>

        <div className="divide-y divide-slate-200/70 dark:divide-white/[0.06]">
          <div className="pb-4 flex items-center justify-between gap-4">
            <div className="flex items-start gap-3 min-w-0">
              <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0 mt-0.5">
                <Bell className="h-4.5 w-4.5" />
              </div>
              <div className="space-y-0.5">
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  {t(
                    "general.notifications.enabledTitle",
                    "Transfer & backup alerts",
                  )}
                </div>
                <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                  {t(
                    "general.notifications.enabledDescription",
                    "Send a native OS alert when uploads, downloads, or scheduled backups finish or encounter errors.",
                  )}
                </p>
              </div>
            </div>

            <SettingsSwitch
              checked={notifPrefs.enabled}
              label={t(
                "general.notifications.enabledTitle",
                "Transfer & backup alerts",
              )}
              onToggle={() =>
                setNotifPrefs(
                  setNotificationPreferences({ enabled: !notifPrefs.enabled }),
                )
              }
            />
          </div>

          <div className="pt-4 flex items-center justify-between gap-4">
            <div className="flex items-start gap-3 min-w-0">
              <div className="h-9 w-9 rounded-xl bg-slate-100 dark:bg-white/[0.06] text-slate-600 dark:text-slate-300 flex items-center justify-center shrink-0 mt-0.5">
                <BellRing className="h-4.5 w-4.5" />
              </div>
              <div className="space-y-0.5">
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  {t(
                    "general.notifications.backgroundOnlyTitle",
                    "Only notify when in background",
                  )}
                </div>
                <p className="text-xs text-slate-500 dark:text-slate-400 leading-relaxed">
                  {t(
                    "general.notifications.backgroundOnlyDescription",
                    "Skip system banners while TeleDrive is open and focused so in-app progress stays quiet.",
                  )}
                </p>
              </div>
            </div>

            <SettingsSwitch
              checked={notifPrefs.backgroundOnly}
              label={t(
                "general.notifications.backgroundOnlyTitle",
                "Only notify when in background",
              )}
              disabled={!notifPrefs.enabled}
              onToggle={() =>
                setNotifPrefs(
                  setNotificationPreferences({
                    backgroundOnly: !notifPrefs.backgroundOnly,
                  }),
                )
              }
            />
          </div>
        </div>
      </div>

      {/* Info Callout */}
      {isAndroid ? (
        <div className="p-4 rounded-2xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
          <Trans
            t={t}
            i18nKey="general.android.callout"
            defaults="<strong>Foreground Transfer Service:</strong> Active uploads, downloads, and backups run inside a native Android foreground service with Wi-Fi and CPU locks so transfers keep going even when you switch apps or lock your phone."
            components={{ strong: <strong /> }}
          />
        </div>
      ) : showDesktopStartup ? (
        <div className="p-4 rounded-2xl bg-[#F0F4F9] dark:bg-[#060709] border border-slate-200/60 dark:border-white/[0.06] text-xs text-[#444746] dark:text-[#C4C7C5] leading-relaxed">
          <Trans
            t={t}
            i18nKey="general.callout"
            defaults="<strong>Background Tray Operation:</strong> When TeleDrive starts silently, it remains active in your system tray with scheduled backups and sync running. Click the tray icon or launch TeleDrive again to bring the window forward."
            components={{ strong: <strong /> }}
          />
        </div>
      ) : null}
    </div>
  );
}
