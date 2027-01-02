import React, { useState, useEffect, useCallback, useRef } from "react";
import { useTranslation } from "react-i18next";
import {
  CircleNotch as Loader2,
  Eye,
  EyeSlash as EyeOff,
  Fingerprint,
  LockKey as Lock,
  ShieldWarning as ShieldAlert,
  Warning as AlertTriangle,
} from "@phosphor-icons/react";
import { useAppLockStore } from "@/stores/appLockStore";
import { useAuthStore } from "@/stores/authStore";
import { PinKeypad } from "./PinKeypad";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import { isTauriRuntime } from "@/lib/runtime/bridge";

export function LockScreen() {
  const { t } = useTranslation("settings");

  const isLocked = useAppLockStore((s) => s.isLocked);
  const enabled = useAppLockStore((s) => s.enabled);
  const mode = useAppLockStore((s) => s.mode);
  const passcodeFormat = useAppLockStore((s) => s.passcodeFormat);
  const pinLength = useAppLockStore((s) => s.pinLength);
  const lockoutRemainingSec = useAppLockStore((s) => s.lockoutRemainingSec);
  const biometricsType = useAppLockStore((s) => s.biometricsType);
  const unlockWithBiometrics = useAppLockStore((s) => s.unlockWithBiometrics);
  const unlockWithPasscode = useAppLockStore((s) => s.unlockWithPasscode);
  const resetAppLockOnLogout = useAppLockStore((s) => s.resetAppLockOnLogout);

  const phoneNumber = useAuthStore((s) => s.phoneNumber);
  const logout = useAuthStore((s) => s.logout);

  const [pinDigits, setPinDigits] = useState<string[]>([]);
  const [passphrase, setPassphrase] = useState("");
  const [showPassphrase, setShowPassphrase] = useState(false);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [shake, setShake] = useState(false);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [forgotDialogOpen, setForgotDialogOpen] = useState(false);

  const autoBiometricsTriggered = useRef(false);

  // Auto-trigger biometric prompt once the window is actually visible.
  // Prevents OS Touch ID / Windows Hello prompts from popping up when launched minimized to tray.
  useEffect(() => {
    if (!isLocked) {
      autoBiometricsTriggered.current = false;
      return;
    }
    if (!enabled || mode !== "device_biometric" || autoBiometricsTriggered.current) {
      return;
    }

    let cancelled = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let unlistenFocus: (() => void) | null = null;

    const triggerIfVisible = async () => {
      if (cancelled || autoBiometricsTriggered.current) return;
      let visible = typeof document !== "undefined" ? !document.hidden : true;
      if (visible && isTauriRuntime()) {
        try {
          const { getCurrentWindow } = await import("@tauri-apps/api/window");
          visible = await getCurrentWindow().isVisible();
        } catch {
          // Fall back to document visibility in non-window test environments
        }
      }
      if (!visible || cancelled || autoBiometricsTriggered.current) return;
      autoBiometricsTriggered.current = true;
      timer = setTimeout(() => {
        if (!cancelled) {
          void unlockWithBiometrics();
        }
      }, 300);
    };

    void triggerIfVisible();

    const handleVisibleOrFocus = () => {
      void triggerIfVisible();
    };
    window.addEventListener("focus", handleVisibleOrFocus);
    document.addEventListener("visibilitychange", handleVisibleOrFocus);

    if (isTauriRuntime()) {
      void import("@tauri-apps/api/window")
        .then(({ getCurrentWindow }) =>
          getCurrentWindow().onFocusChanged(({ payload: focused }) => {
            if (focused) {
              void triggerIfVisible();
            }
          })
        )
        .then((unlisten) => {
          if (cancelled) {
            unlisten();
          } else {
            unlistenFocus = unlisten;
          }
        })
        .catch(() => {});
    }

    return () => {
      cancelled = true;
      if (timer) clearTimeout(timer);
      window.removeEventListener("focus", handleVisibleOrFocus);
      document.removeEventListener("visibilitychange", handleVisibleOrFocus);
      if (unlistenFocus) unlistenFocus();
    };
  }, [isLocked, enabled, mode, unlockWithBiometrics]);

  // Trigger shake animation on error
  const triggerShake = useCallback(() => {
    setShake(true);
    setTimeout(() => setShake(false), 500);
  }, []);

  // Handle PIN digit input
  const handleDigit = useCallback(
    async (digit: string) => {
      if (isSubmitting || lockoutRemainingSec > 0) return;
      setErrorMessage(null);

      const targetLength = pinLength || 4;
      const nextDigits = [...pinDigits, digit];
      if (nextDigits.length <= targetLength) {
        setPinDigits(nextDigits);

        // Auto-submit when target PIN length is reached
        if (nextDigits.length === targetLength) {
          setIsSubmitting(true);
          const pinStr = nextDigits.join("");
          const res = await unlockWithPasscode(pinStr);

          if (!res.success) {
            triggerShake();
            setTimeout(() => {
              setPinDigits([]);
              setIsSubmitting(false);
            }, 300);

            if (res.error === "cooldown") {
              setErrorMessage(
                t("security.lockScreen.cooldown", {
                  seconds: res.lockoutSec ?? 30,
                  defaultValue: `Too many attempts. Try again in ${res.lockoutSec ?? 30}s.`,
                })
              );
            } else {
              setErrorMessage(
                t("security.lockScreen.wrongPin", "Incorrect PIN. Please try again.")
              );
            }
          } else {
            setPinDigits([]);
            setIsSubmitting(false);
          }
        }
      }
    },
    [pinDigits, isSubmitting, lockoutRemainingSec, pinLength, unlockWithPasscode, triggerShake, t]
  );

  const handlePinSubmit = useCallback(async () => {
    if (pinDigits.length < 4 || isSubmitting || lockoutRemainingSec > 0) return;
    setIsSubmitting(true);
    setErrorMessage(null);
    const pinStr = pinDigits.join("");
    const res = await unlockWithPasscode(pinStr);

    if (!res.success) {
      triggerShake();
      setTimeout(() => {
        setPinDigits([]);
        setIsSubmitting(false);
      }, 300);

      if (res.error === "cooldown") {
        setErrorMessage(
          t("security.lockScreen.cooldown", {
            seconds: res.lockoutSec ?? 30,
            defaultValue: `Too many attempts. Try again in ${res.lockoutSec ?? 30}s.`,
          })
        );
      } else {
        setErrorMessage(
          t("security.lockScreen.wrongPin", "Incorrect PIN. Please try again.")
        );
      }
    } else {
      setPinDigits([]);
      setIsSubmitting(false);
    }
  }, [pinDigits, isSubmitting, lockoutRemainingSec, unlockWithPasscode, triggerShake, t]);

  const handleBackspace = useCallback(() => {
    if (isSubmitting || pinDigits.length === 0) return;
    setErrorMessage(null);
    setPinDigits((prev) => prev.slice(0, prev.length - 1));
  }, [isSubmitting, pinDigits.length]);

  const handlePassphraseSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!passphrase.trim() || isSubmitting || lockoutRemainingSec > 0) return;

    setIsSubmitting(true);
    setErrorMessage(null);
    const res = await unlockWithPasscode(passphrase.trim());

    if (!res.success) {
      triggerShake();
      setIsSubmitting(false);
      if (res.error === "cooldown") {
        setErrorMessage(
          t("security.lockScreen.cooldown", {
            seconds: res.lockoutSec ?? 30,
            defaultValue: `Too many attempts. Try again in ${res.lockoutSec ?? 30}s.`,
          })
        );
      } else {
        setErrorMessage(
          t("security.lockScreen.wrongPasscode", "Incorrect passcode. Please try again.")
        );
      }
    } else {
      setPassphrase("");
      setIsSubmitting(false);
    }
  };

  const handleForgotConfirm = async () => {
    setForgotDialogOpen(false);
    const {
      hasActiveTransfersInFlight,
      listSavedAccounts,
      removeSavedAccountRecord,
    } = await import("@/lib/telegram/accounts");
    if (hasActiveTransfersInFlight()) {
      setErrorMessage(
        t(
          "security.lockScreen.transfersInFlight",
          "Wait for active uploads, downloads, or backups to finish before resetting."
        )
      );
      return;
    }
    const [{ logoutTelegram }, { useFileStore }, { invoke }, { isTauriRuntime }] =
      await Promise.all([
        import("@/lib/telegram/logout"),
        import("@/stores/fileStore"),
        import("@tauri-apps/api/core"),
        import("@/lib/runtime/bridge"),
      ]);
    await logoutTelegram().catch(() => {});
    try {
      const snapshot = await listSavedAccounts();
      for (const account of snapshot.accounts) {
        await removeSavedAccountRecord(account.id).catch(() => {});
      }
    } catch {
      // Best-effort cleanup before clearing active session
    }
    if (isTauriRuntime()) {
      await invoke("clear_session").catch(() => {});
    }
    await resetAppLockOnLogout();
    useFileStore.getState().resetForAccountSwitch();
    logout();
  };

  if (!isLocked || !enabled) return null;

  const biometryLabel =
    biometricsType === "touch_id"
      ? t("security.lockScreen.touchId", "Unlock with Touch ID")
      : biometricsType === "face_id"
      ? t("security.lockScreen.faceId", "Unlock with Face ID")
      : biometricsType === "optic_id"
      ? t("security.lockScreen.opticId", "Unlock with Optic ID")
      : biometricsType === "windows_hello"
      ? t("security.lockScreen.windowsHello", "Unlock with Windows Hello")
      : t("security.lockScreen.deviceCreds", "Unlock with Device Password");

  return (
    <div className="fixed inset-0 z-50 flex flex-col items-center justify-between pt-[max(1rem,var(--safe-area-top,0px))] pb-[max(1rem,var(--safe-area-bottom,0px))] pl-[max(1rem,var(--safe-area-left,0px))] pr-[max(1rem,var(--safe-area-right,0px))] sm:p-10 select-none bg-white dark:bg-[#090A0D] animate-in fade-in duration-200 overflow-y-auto overscroll-contain">
      {/* Top TeleDrive emblem & header */}
      <div className="w-full flex items-center justify-between max-w-sm sm:max-w-md shrink-0 mb-2">
        <div className="flex items-center gap-2.5">
          <img
            src="/teledrive.png"
            alt="TeleDrive"
            className="h-8 w-8 object-contain shrink-0 drop-shadow-sm"
          />
          <span className="text-base font-semibold tracking-tight text-slate-900 dark:text-white">
            TeleDrive
          </span>
        </div>

        <div className="flex items-center gap-1.5 px-3 py-1 rounded-full bg-slate-100 dark:bg-white/[0.06] border border-slate-200/80 dark:border-white/[0.08] text-xs font-medium text-slate-600 dark:text-slate-300">
          <Lock weight="duotone" className="h-3 w-3 text-[#0B57D0] dark:text-[#8ab4f8]" />
          <span>{t("security.lockScreen.lockedBadge", "Locked")}</span>
        </div>
      </div>

      {/* Main Lock Content */}
      <div
        className={cn(
          "w-full max-w-sm sm:max-w-md flex-1 flex flex-col items-center justify-center text-center py-2",
          shake && "animate-shake"
        )}
      >
        {/* Animated Avatar / Lock Icon */}
        <div className="relative mb-4 sm:mb-5 [@media(max-height:560px)]:mb-2">
          <div className="h-16 w-16 sm:h-20 sm:w-20 [@media(max-height:560px)]:h-12 [@media(max-height:560px)]:w-12 rounded-full bg-[#E8F0FE] dark:bg-[#0B57D0]/20 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shadow-inner">
            {mode === "device_biometric" ? (
              <Fingerprint weight="duotone" className="h-8 w-8 sm:h-10 sm:w-10 [@media(max-height:560px)]:h-6 [@media(max-height:560px)]:w-6" />
            ) : (
              <Lock weight="duotone" className="h-7 w-7 sm:h-9 sm:w-9 [@media(max-height:560px)]:h-5 [@media(max-height:560px)]:w-5" />
            )}
          </div>
        </div>

        <h1 className="text-xl sm:text-2xl font-bold tracking-tight text-slate-900 dark:text-white mb-1">
          {t("security.lockScreen.title", "TeleDrive is Locked")}
        </h1>

        {phoneNumber && (
          <p className="text-xs sm:text-sm font-medium text-slate-500 dark:text-slate-400 mb-4 sm:mb-6 [@media(max-height:560px)]:mb-2.5">
            {phoneNumber}
          </p>
        )}

        {/* Lockout alert */}
        {lockoutRemainingSec > 0 && (
          <div
            role="alert"
            aria-live="assertive"
            className="w-full mb-6 p-3 rounded-xl bg-rose-50 dark:bg-rose-950/40 border border-rose-200 dark:border-rose-800/50 flex items-center gap-2.5 text-rose-700 dark:text-rose-300 text-xs text-left"
          >
            <AlertTriangle weight="duotone" className="h-4 w-4 shrink-0" />
            <span>
              {t("security.lockScreen.cooldown", {
                seconds: lockoutRemainingSec,
                defaultValue: `Too many failed attempts. Try again in ${lockoutRemainingSec}s.`,
              })}
            </span>
          </div>
        )}

        {/* Error message */}
        {errorMessage && lockoutRemainingSec === 0 && (
          <div
            role="alert"
            aria-live="assertive"
            className="w-full mb-4 p-2.5 rounded-xl bg-amber-50 dark:bg-amber-950/30 border border-amber-200 dark:border-amber-800/40 text-amber-700 dark:text-amber-300 text-xs"
          >
            {errorMessage}
          </div>
        )}

        {/* Biometrics Mode */}
        {mode === "device_biometric" && (
          <div className="w-full flex flex-col items-center gap-3">
            <Button
              type="button"
              disabled={isSubmitting || lockoutRemainingSec > 0}
              onClick={() => void unlockWithBiometrics()}
              className="w-full h-12 rounded-full bg-[#0B57D0] hover:bg-[#0842a0] dark:bg-blue-600 dark:hover:bg-blue-500 text-white font-medium text-sm flex items-center justify-center gap-2 shadow-sm cursor-pointer transition-all active:scale-98 outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/60 dark:focus-visible:ring-[#8ab4f8]/60 focus-visible:ring-offset-2"
            >
              <Fingerprint weight="duotone" className="h-5 w-5" />
              <span>{biometryLabel}</span>
            </Button>
            <p className="text-xs text-slate-400 dark:text-slate-500">
              {t(
                "security.lockScreen.biometricHint",
                "Touch your fingerprint sensor or enter your device password."
              )}
            </p>
          </div>
        )}

        {/* Custom Passcode Mode */}
        {mode === "custom_passcode" && passcodeFormat === "pin" && (
          <div className="w-full flex flex-col items-center">
            {/* Dynamic Dot Indicators */}
            <div className="flex items-center gap-4 mb-6 sm:mb-8 [@media(max-height:560px)]:mb-3.5">
              {Array.from({ length: pinLength || 4 }).map((_, idx) => {
                const filled = pinDigits.length > idx;
                return (
                  <div
                    key={idx}
                    className={cn(
                      "h-4 w-4 rounded-full transition-all duration-200 ease-out",
                      filled
                        ? "bg-[#0B57D0] dark:bg-[#8ab4f8] scale-110 shadow-xs ring-2 ring-blue-500/20 dark:ring-blue-400/25"
                        : "border-2 border-slate-300 dark:border-white/20 bg-transparent scale-100"
                    )}
                  />
                );
              })}
            </div>

            {/* Virtual Keypad */}
            <PinKeypad
              onDigit={handleDigit}
              onBackspace={handleBackspace}
              onSubmit={handlePinSubmit}
              disabled={isSubmitting || lockoutRemainingSec > 0}
            />
          </div>
        )}

        {/* Custom Passcode Mode (Alphanumeric) */}
        {mode === "custom_passcode" && passcodeFormat === "alphanumeric" && (
          <form onSubmit={handlePassphraseSubmit} className="w-full space-y-4">
            <div className="relative">
              <Input
                type={showPassphrase ? "text" : "password"}
                placeholder={t("security.lockScreen.enterPassphrase", "Enter master passphrase")}
                value={passphrase}
                onChange={(e) => setPassphrase(e.target.value)}
                autoFocus
                disabled={isSubmitting || lockoutRemainingSec > 0}
                className="h-12 pl-4 pr-11 rounded-xl text-base md:text-sm border-slate-300 dark:border-white/10"
              />
              <button
                type="button"
                onClick={() => setShowPassphrase(!showPassphrase)}
                aria-label={showPassphrase ? t("security.lockScreen.hidePassphrase", "Hide passphrase") : t("security.lockScreen.showPassphrase", "Show passphrase")}
                className="absolute right-1.5 top-1/2 -translate-y-1/2 h-9 w-9 flex items-center justify-center rounded-lg text-slate-400 hover:text-slate-600 dark:hover:text-slate-200 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50"
              >
                {showPassphrase ? <EyeOff weight="duotone" className="h-4 w-4" /> : <Eye weight="duotone" className="h-4 w-4" />}
              </button>
            </div>

            <Button
              type="submit"
              disabled={isSubmitting || !passphrase.trim() || lockoutRemainingSec > 0}
              className="w-full h-11 rounded-xl bg-[#0B57D0] hover:bg-[#0B57D0]/90 text-white font-medium text-sm flex items-center justify-center gap-2 cursor-pointer shadow-xs"
            >
              {isSubmitting ? (
                <Loader2 weight="bold" className="h-4 w-4 animate-spin" />
              ) : (
                <span>{t("security.lockScreen.unlockBtn", "Unlock")}</span>
              )}
            </Button>
          </form>
        )}
      </div>

      {/* Footer / Forgot Passcode recovery action */}
      <div className="w-full flex items-center justify-center max-w-sm sm:max-w-md">
        <button
          type="button"
          onClick={() => setForgotDialogOpen(true)}
          className="text-xs font-medium text-slate-400 hover:text-slate-700 dark:hover:text-slate-200 cursor-pointer transition-colors px-3 py-2 rounded-lg outline-none focus:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50"
        >
          {t("security.lockScreen.forgot", "Forgot passcode?")}
        </button>
      </div>

      {/* Forgot Passcode Recovery Modal */}
      <Dialog open={forgotDialogOpen} onOpenChange={setForgotDialogOpen}>
        <DialogContent className="max-w-md">
          <DialogHeader>
            <div className="flex items-center gap-2.5 pr-8">
              <div className="h-9 w-9 rounded-xl bg-rose-100 dark:bg-rose-950/60 text-rose-600 dark:text-rose-400 flex items-center justify-center shrink-0">
                <ShieldAlert weight="duotone" className="h-5 w-5" />
              </div>
              <DialogTitle className="pr-0">
                {t("security.lockScreen.forgotTitle", "Forgot Your Passcode?")}
              </DialogTitle>
            </div>
            <DialogDescription>
              {t(
                "security.lockScreen.forgotDescription",
                "To protect your privacy, TeleDrive cannot recover a forgotten passcode. Resetting it will sign you out of this device and remove the lock. All your files and backups remain completely safe and untouched in your Telegram cloud."
              )}
            </DialogDescription>
          </DialogHeader>

          <DialogFooter className="flex sm:flex-row gap-2">
            <Button
              type="button"
              variant="ghost"
              onClick={() => setForgotDialogOpen(false)}
              className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
            >
              {t("security.lockScreen.cancel", "Cancel")}
            </Button>
            <Button
              type="button"
              onClick={handleForgotConfirm}
              className="rounded-lg h-9 px-4 text-xs font-semibold bg-red-600 hover:bg-red-700 text-white shadow-xs cursor-pointer border-0"
            >
              {t("security.lockScreen.resetAndLogout", "Sign Out & Reset Lock")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
