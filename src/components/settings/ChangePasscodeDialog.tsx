import React, { useState } from "react";
import { useTranslation } from "react-i18next";
import { CircleNotch as Loader2, Key as KeyRound } from "@phosphor-icons/react";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogFooter,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useAppLockStore } from "@/stores/appLockStore";
import { toast } from "sonner";

interface ChangePasscodeDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  format?: "pin" | "alphanumeric";
}

export function ChangePasscodeDialog({
  open,
  onOpenChange,
  format = "pin",
}: ChangePasscodeDialogProps) {
  const { t } = useTranslation("settings");

  const isConfigured = useAppLockStore((s) => s.isConfigured);
  const storedConfig = useAppLockStore((s) => s.storedConfig);
  const setCustomPasscode = useAppLockStore((s) => s.setCustomPasscode);

  const [currentPass, setCurrentPass] = useState("");
  const [newPass, setNewPass] = useState("");
  const [confirmPass, setConfirmPass] = useState("");
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);

  const hasExistingCustom =
    isConfigured && storedConfig?.mode === "custom_passcode";

  const handleClose = () => {
    setCurrentPass("");
    setNewPass("");
    setConfirmPass("");
    setErrorMsg(null);
    setIsSubmitting(false);
    onOpenChange(false);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setErrorMsg(null);

    if (hasExistingCustom) {
      const result = await useAppLockStore.getState().verifyCurrentPasscode(currentPass);
      if (!result.success) {
        if (result.error === "cooldown" && result.lockoutSec) {
          setErrorMsg(
            t("security.errors.cooldown", "Too many attempts. Try again in {{seconds}}s.", {
              seconds: result.lockoutSec,
            })
          );
        } else {
          setErrorMsg(t("security.errors.wrongCurrentPass", "Current passcode is incorrect."));
        }
        return;
      }
    }

    if (format === "pin") {
      if (!/^\d{4,6}$/.test(newPass)) {
        setErrorMsg(t("security.errors.pinFormat", "PIN must be between 4 and 6 digits."));
        return;
      }
    } else {
      if (newPass.length < 6) {
        setErrorMsg(
          t("security.errors.passphraseLength", "Passphrase must be at least 6 characters.")
        );
        return;
      }
    }

    if (newPass !== confirmPass) {
      setErrorMsg(t("security.errors.mismatch", "Passcodes do not match."));
      return;
    }

    setIsSubmitting(true);
    try {
      const ok = await setCustomPasscode(newPass, format);
      if (ok) {
        toast.success(t("security.toasts.passcodeSaved", "App lock passcode updated successfully!"));
        handleClose();
      } else {
        setErrorMsg(t("security.errors.saveFailed", "Failed to save new passcode."));
      }
    } catch (err: any) {
      setErrorMsg(err?.message || "Failed to save passcode.");
    } finally {
      setIsSubmitting(false);
    }
  };

  return (
    <Dialog open={open} onOpenChange={handleClose}>
      <DialogContent className="max-w-sm sm:max-w-md">
        <DialogHeader>
          <div className="flex items-center gap-2.5 pr-8">
            <div className="h-9 w-9 rounded-xl bg-[#E8F0FE] dark:bg-[#004A77]/40 text-primary flex items-center justify-center shrink-0">
              <KeyRound weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <DialogTitle className="pr-0">
              {hasExistingCustom
                ? t("security.dialog.changeTitle", "Change Passcode")
                : t("security.dialog.setTitle", "Set App Lock Passcode")}
            </DialogTitle>
          </div>
          <DialogDescription>
            {format === "pin"
              ? t("security.dialog.pinHint", "Enter a 4-to-6 digit numeric PIN.")
              : t("security.dialog.passphraseHint", "Enter a master passphrase.")}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="space-y-3.5">
          {hasExistingCustom && (
            <div className="space-y-1.5">
              <label className="text-xs font-medium text-slate-700 dark:text-slate-300">
                {t("security.dialog.currentPass", "Current Passcode")}
              </label>
              <Input
                type="password"
                inputMode={format === "pin" ? "numeric" : "text"}
                maxLength={format === "pin" ? 6 : undefined}
                autoComplete="off"
                autoCorrect="off"
                spellCheck={false}
                value={currentPass}
                onChange={(e) => setCurrentPass(e.target.value)}
                placeholder="••••"
                required
                className="h-10 rounded-xl text-[13px] border-slate-200/90 dark:border-white/[0.09] bg-muted/40 focus-visible:border-[#0b57d0] dark:focus-visible:border-[#a8c7fa] focus-visible:ring-2 focus-visible:ring-[#0b57d0]/18 dark:focus-visible:ring-[#a8c7fa]/20"
              />
            </div>
          )}

          <div className="space-y-1.5">
            <label className="text-xs font-medium text-slate-700 dark:text-slate-300">
              {t("security.dialog.newPass", "New Passcode")}
            </label>
            <Input
              type="password"
              inputMode={format === "pin" ? "numeric" : "text"}
              maxLength={format === "pin" ? 6 : undefined}
              autoComplete="off"
              autoCorrect="off"
              spellCheck={false}
              value={newPass}
              onChange={(e) => setNewPass(e.target.value)}
              placeholder="••••"
              required
              className="h-10 rounded-xl text-[13px] border-slate-200/90 dark:border-white/[0.09] bg-muted/40 focus-visible:border-[#0b57d0] dark:focus-visible:border-[#a8c7fa] focus-visible:ring-2 focus-visible:ring-[#0b57d0]/18 dark:focus-visible:ring-[#a8c7fa]/20"
            />
          </div>

          <div className="space-y-1.5">
            <label className="text-xs font-medium text-slate-700 dark:text-slate-300">
              {t("security.dialog.confirmPass", "Confirm New Passcode")}
            </label>
            <Input
              type="password"
              inputMode={format === "pin" ? "numeric" : "text"}
              maxLength={format === "pin" ? 6 : undefined}
              autoComplete="off"
              autoCorrect="off"
              spellCheck={false}
              value={confirmPass}
              onChange={(e) => setConfirmPass(e.target.value)}
              placeholder="••••"
              required
              className="h-10 rounded-xl text-[13px] border-slate-200/90 dark:border-white/[0.09] bg-muted/40 focus-visible:border-[#0b57d0] dark:focus-visible:border-[#a8c7fa] focus-visible:ring-2 focus-visible:ring-[#0b57d0]/18 dark:focus-visible:ring-[#a8c7fa]/20"
            />
          </div>

          {errorMsg && (
            <div className="p-2.5 rounded-xl bg-rose-50 dark:bg-rose-950/40 border border-rose-200 dark:border-rose-800/40 text-xs text-rose-600 dark:text-rose-300">
              {errorMsg}
            </div>
          )}

          <DialogFooter className="flex sm:flex-row gap-2">
            <Button
              type="button"
              variant="ghost"
              onClick={handleClose}
              className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
            >
              {t("security.dialog.cancel", "Cancel")}
            </Button>
            <Button
              type="submit"
              disabled={isSubmitting || !newPass || !confirmPass}
              className="rounded-lg h-9 px-4 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] text-xs font-semibold shadow-xs cursor-pointer border-0 disabled:opacity-45"
            >
              {isSubmitting ? (
                <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin" />
              ) : (
                <span>{t("security.dialog.save", "Save Passcode")}</span>
              )}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
