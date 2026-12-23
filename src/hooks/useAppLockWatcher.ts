import { useEffect, useRef } from "react";
import { useAppLockStore } from "@/stores/appLockStore";
import { isTauriRuntime } from "@/lib/runtime/bridge";

export const PRIVACY_SHIELD_CLASS = "teledrive-privacy-shield";
export const WINDOW_HIDDEN_CLASS = "teledrive-window-hidden";

export function shouldEnablePrivacyShield(
  appLockEnabled: boolean,
  privacyShield: boolean
): boolean {
  return Boolean(appLockEnabled && privacyShield);
}

/**
 * Global lifecycle and idle timer watcher for TeleDrive App Lock.
 *
 * Automatically locks the application when:
 * 1. User is idle for longer than `autoLockMinutes`
 * 2. Window is blurred or minimized (if `lockOnMinimize` is enabled)
 * 3. User presses Cmd+L (macOS) or Ctrl+L (Windows/Linux)
 */
export function useAppLockWatcher() {
  const enabled = useAppLockStore((s) => s.enabled);
  const isLocked = useAppLockStore((s) => s.isLocked);
  const autoLockMinutes = useAppLockStore((s) => s.autoLockMinutes);
  const lockOnMinimize = useAppLockStore((s) => s.lockOnMinimize);
  const privacyShield = useAppLockStore((s) => s.privacyShield);
  const lockNow = useAppLockStore((s) => s.lockNow);

  const lastActivityRef = useRef<number>(Date.now());

  // Idle timer check
  useEffect(() => {
    if (!enabled || isLocked || autoLockMinutes <= 0) return;

    const timeoutMs = autoLockMinutes * 60 * 1000;

    const interval = setInterval(() => {
      const elapsed = Date.now() - lastActivityRef.current;
      if (elapsed >= timeoutMs) {
        lockNow();
      }
    }, 5000); // Check every 5 seconds

    return () => clearInterval(interval);
  }, [enabled, isLocked, autoLockMinutes, lockNow]);

  // User activity listeners to reset idle timer
  useEffect(() => {
    if (!enabled || isLocked) return;

    let throttled = false;
    const handleActivity = () => {
      if (throttled) return;
      throttled = true;
      lastActivityRef.current = Date.now();
      setTimeout(() => {
        throttled = false;
      }, 1000);
    };

    window.addEventListener("mousemove", handleActivity, { passive: true });
    window.addEventListener("mousedown", handleActivity, { passive: true });
    window.addEventListener("keydown", handleActivity, { passive: true });
    window.addEventListener("touchstart", handleActivity, { passive: true });
    window.addEventListener("scroll", handleActivity, { passive: true });

    return () => {
      window.removeEventListener("mousemove", handleActivity);
      window.removeEventListener("mousedown", handleActivity);
      window.removeEventListener("keydown", handleActivity);
      window.removeEventListener("touchstart", handleActivity);
      window.removeEventListener("scroll", handleActivity);
    };
  }, [enabled, isLocked]);

  // Window blur / minimize listener
  useEffect(() => {
    const shouldLockOnBlur = lockOnMinimize || autoLockMinutes === 0;
    if (!enabled || isLocked || !shouldLockOnBlur) return;

    const handleBlur = () => {
      lockNow();
    };

    window.addEventListener("blur", handleBlur);
    return () => window.removeEventListener("blur", handleBlur);
  }, [enabled, isLocked, lockOnMinimize, autoLockMinutes, lockNow]);

  // Window privacy shield (anti-task-switcher content scraping).
  // Only active when App Lock itself is enabled so users who have not turned
  // on App Lock never have their window blanked or obscured on blur.
  useEffect(() => {
    const rootEl = document.documentElement;
    if (!shouldEnablePrivacyShield(enabled, privacyShield)) {
      rootEl.classList.remove(PRIVACY_SHIELD_CLASS);
      return;
    }

    const handleBlur = () => {
      rootEl.classList.add(PRIVACY_SHIELD_CLASS);
    };

    const handleFocus = () => {
      rootEl.classList.remove(PRIVACY_SHIELD_CLASS);
    };

    window.addEventListener("blur", handleBlur);
    window.addEventListener("focus", handleFocus);

    return () => {
      window.removeEventListener("blur", handleBlur);
      window.removeEventListener("focus", handleFocus);
      rootEl.classList.remove(PRIVACY_SHIELD_CLASS);
    };
  }, [enabled, privacyShield]);

  // Pause CSS rendering/animations while minimized or hidden in the system tray
  // (JS uploads, downloads, sync, and scheduled backups continue unaffected).
  useEffect(() => {
    const rootEl = document.documentElement;
    let cancelled = false;
    let unlistenVisibility: (() => void) | null = null;

    const setHidden = (hidden: boolean) => {
      if (cancelled) return;
      rootEl.classList.toggle(WINDOW_HIDDEN_CLASS, hidden);
    };

    setHidden(typeof document !== "undefined" ? document.hidden : false);

    const handleVisibilityChange = () => {
      setHidden(document.hidden);
    };

    const handleFocus = () => {
      if (!document.hidden) {
        setHidden(false);
      }
    };

    document.addEventListener("visibilitychange", handleVisibilityChange);
    window.addEventListener("focus", handleFocus);

    if (isTauriRuntime()) {
      void import("@tauri-apps/api/window")
        .then(async ({ getCurrentWindow }) => {
          const win = getCurrentWindow();
          const [visible, minimized] = await Promise.all([
            win.isVisible().catch(() => true),
            win.isMinimized().catch(() => false),
          ]);
          if (!visible || minimized) {
            setHidden(true);
          }
        })
        .catch(() => {});

      void import("@tauri-apps/api/event")
        .then(({ listen }) =>
          listen<boolean>("teledrive://window-visibility", (event) => {
            setHidden(!event.payload);
          })
        )
        .then((unlisten) => {
          if (cancelled) {
            unlisten();
          } else {
            unlistenVisibility = unlisten;
          }
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      document.removeEventListener("visibilitychange", handleVisibilityChange);
      window.removeEventListener("focus", handleFocus);
      if (unlistenVisibility) unlistenVisibility();
      rootEl.classList.remove(WINDOW_HIDDEN_CLASS);
    };
  }, []);

  // Global keyboard shortcut: Cmd+L (Mac) / Ctrl+L (Win/Linux)
  useEffect(() => {
    if (!enabled || isLocked) return;

    const handleKeyDown = (e: KeyboardEvent) => {
      // Check Cmd+L on macOS or Ctrl+L on Windows/Linux
      const isMac = navigator.platform.toUpperCase().includes("MAC");
      const modifier = isMac ? e.metaKey : e.ctrlKey;

      if (modifier && e.key.toLowerCase() === "l") {
        e.preventDefault();
        lockNow();
      }
    };

    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  }, [enabled, isLocked, lockNow]);
}
