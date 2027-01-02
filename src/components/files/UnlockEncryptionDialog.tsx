import React, { useState, useEffect } from "react";
import {
  CircleNotch as Loader2,
  Eye,
  EyeSlash as EyeOff,
  LockKey as Lock,
} from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogFooter,
  DialogDescription,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useEncryptionStore } from "@/lib/secure/e2ee";

export function UnlockEncryptionDialog() {
  const { t } = useTranslation("settings");
  const open = useEncryptionStore((s) => s.unlockPromptOpen);
  const rememberDefault = useEncryptionStore((s) => s.rememberKey);
  const pendingUnlockSalt = useEncryptionStore((s) => s.pendingUnlockSalt);
  const unlockWithPassphrase = useEncryptionStore((s) => s.unlockWithPassphrase);
  const cancelUnlockPrompt = useEncryptionStore((s) => s.cancelUnlockPrompt);

  const [passphrase, setPassphrase] = useState("");
  const [showPass, setShowPass] = useState(false);
  const [remember, setRemember] = useState(rememberDefault);
  const [submitting, setSubmitting] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);

  useEffect(() => {
    if (open) {
      setPassphrase("");
      setErrorMsg(null);
      setRemember(rememberDefault);
    }
  }, [open, rememberDefault]);

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!passphrase.trim() || submitting) return;
    setSubmitting(true);
    setErrorMsg(null);
    try {
      const ok = await unlockWithPassphrase(passphrase, remember, pendingUnlockSalt);
      if (!ok) {
        setErrorMsg(
          t("encryption.errors.wrongPassphrase", "Incorrect passphrase. Please try again.")
        );
      }
    } catch (err: any) {
      setErrorMsg(err?.message || t("encryption.errors.unlockFailed", "Unable to unlock vault."));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) cancelUnlockPrompt();
      }}
    >
      <DialogContent className="max-w-sm sm:max-w-md">
        <DialogHeader>
          <div className="flex items-center gap-2.5 pr-8">
            <div className="h-9 w-9 rounded-xl bg-[#C2E7FF]/60 dark:bg-[#004A77]/40 text-[#0B57D0] dark:text-[#8ab4f8] flex items-center justify-center shrink-0">
              <Lock weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <DialogTitle className="pr-0">
              {t("encryption.unlockDialog.title", "Unlock Encrypted Files")}
            </DialogTitle>
          </div>
          <DialogDescription>
            {t(
              "encryption.unlockDialog.description",
              "Enter your Zero-Knowledge E2EE passphrase to decrypt this file locally on your device."
            )}
          </DialogDescription>
        </DialogHeader>

        <form onSubmit={handleSubmit} className="space-y-4">
          <div className="relative">
            <Input
              type={showPass ? "text" : "password"}
              value={passphrase}
              onChange={(e) => setPassphrase(e.target.value)}
              placeholder={t("encryption.passphrasePlaceholder", "Enter encryption passphrase")}
              aria-label={t("encryption.passphrasePlaceholder", "Enter encryption passphrase")}
              autoFocus
              className="rounded-xl h-10 pr-11 sm:pr-10 text-base sm:text-[13px] border-border bg-muted/40 focus-visible:border-ring focus-visible:ring-2 focus-visible:ring-ring/20"
            />
            <button
              type="button"
              onClick={() => setShowPass((v) => !v)}
              className="absolute right-1 sm:right-2 top-1/2 -translate-y-1/2 h-9 w-9 sm:h-7 sm:w-7 before:content-[''] before:absolute before:-inset-1 sm:before:hidden rounded-lg flex items-center justify-center text-slate-400 hover:text-slate-600 dark:hover:text-slate-200 hover:bg-slate-200/50 dark:hover:bg-white/[0.08] transition-colors cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0b57d0]/40 dark:focus-visible:ring-[#a8c7fa]/40"
              aria-label={showPass ? "Hide passphrase" : "Show passphrase"}
            >
              {showPass ? <EyeOff weight="duotone" className="h-4 w-4" /> : <Eye weight="duotone" className="h-4 w-4" />}
            </button>
          </div>

          <label className="flex items-center gap-2 text-xs text-[#444746] dark:text-[#C4C7C5] cursor-pointer select-none">
            <input
              type="checkbox"
              checked={remember}
              onChange={(e) => setRemember(e.target.checked)}
              className="h-3.5 w-3.5 rounded accent-[#0b57d0]"
            />
            <span>{t("encryption.rememberOnDevice", "Remember key securely on this device")}</span>
          </label>

          {errorMsg && (
            <p className="text-xs font-medium text-red-600 dark:text-red-400">{errorMsg}</p>
          )}

          <DialogFooter className="gap-2 justify-end">
            <Button
              type="button"
              variant="ghost"
              onClick={cancelUnlockPrompt}
              className="rounded-lg h-9 px-3.5 text-xs font-medium text-slate-600 dark:text-slate-300 hover:bg-slate-100 dark:hover:bg-white/[0.06] cursor-pointer"
            >
              {t("logout.cancel", "Cancel")}
            </Button>
            <Button
              type="submit"
              disabled={submitting || !passphrase.trim()}
              className="rounded-lg h-9 px-4 bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] text-white dark:text-[#003258] text-xs font-semibold shadow-xs cursor-pointer border-0 disabled:opacity-45"
            >
              {submitting && <Loader2 weight="bold" className="h-3.5 w-3.5 mr-1.5 animate-spin" />}
              {t("encryption.unlockButton", "Unlock")}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}

