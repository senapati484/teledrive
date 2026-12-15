import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  AlertTriangle,
  Check,
  Eye,
  EyeOff,
  KeyRound,
  Lock,
  ShieldCheck,
  Unlock,
} from "lucide-react";
import { toast } from "sonner";
import { cn } from "@/lib/utils";
import { logger } from "@/lib/logger";
import { useEncryptionStore } from "@/lib/secure/e2ee";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";

export default function EncryptionSection() {
  const { t } = useTranslation("settings");

  const configured = useEncryptionStore((s) => s.configured);
  const unlocked = useEncryptionStore((s) => s.unlocked);
  const encryptNewUploads = useEncryptionStore((s) => s.encryptNewUploads);
  const rememberKey = useEncryptionStore((s) => s.rememberKey);
  const config = useEncryptionStore((s) => s.config);
  const protectWithPassphrase = useEncryptionStore((s) => s.protectWithPassphrase);
  const changePassphrase = useEncryptionStore((s) => s.changePassphrase);
  const unlockWithPassphrase = useEncryptionStore((s) => s.unlockWithPassphrase);
  const lock = useEncryptionStore((s) => s.lock);
  const setEncryptNewUploads = useEncryptionStore((s) => s.setEncryptNewUploads);
  const setRememberKey = useEncryptionStore((s) => s.setRememberKey);
  const disableEncryption = useEncryptionStore((s) => s.disableEncryption);

  const isPassphraseMode = configured && (config?.mode ?? "passphrase") === "passphrase";

  // Setup state
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [encryptByDefault, setEncryptByDefault] = useState(true);
  const [rememberSetupKey, setRememberSetupKey] = useState(true);
  const [showSetupPassword, setShowSetupPassword] = useState(false);

  // Unlock state
  const [unlockInput, setUnlockInput] = useState("");
  const [showUnlockPassword, setShowUnlockPassword] = useState(false);

  // Change password state
  const [showChangeForm, setShowChangeForm] = useState(false);
  const [oldPassword, setOldPassword] = useState("");
  const [nextPassword, setNextPassword] = useState("");
  const [confirmNextPassword, setConfirmNextPassword] = useState("");

  // Disable confirmation dialog
  const [disableDialogOpen, setDisableDialogOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  const handleSetup = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    if (newPassword.length < 6) {
      toast.error(t("encryption.errors.tooShort", "Passphrase must be at least 6 characters long."));
      return;
    }
    if (newPassword !== confirmPassword) {
      toast.error(t("encryption.errors.mismatch", "Passphrases do not match."));
      return;
    }
    setBusy(true);
    try {
      await protectWithPassphrase(newPassword, {
        encryptNewUploads: encryptByDefault,
        rememberKey: rememberSetupKey,
      });
      setNewPassword("");
      setConfirmPassword("");
      toast.success(t("encryption.toasts.enabled", "Zero-Knowledge Encryption enabled for uploads."));
    } catch (err) {
      logger.error("[encryption] Failed to enable encryption:", err);
      toast.error(t("encryption.errors.setupFailed", "Failed to set up encryption."));
    } finally {
      setBusy(false);
    }
  };

  const handleUnlock = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy || !unlockInput) return;
    setBusy(true);
    try {
      const ok = await unlockWithPassphrase(unlockInput);
      if (!ok) {
        toast.error(t("encryption.errors.wrongPassphrase", "Incorrect passphrase. Please try again."));
        return;
      }
      setUnlockInput("");
      toast.success(t("encryption.toasts.unlocked", "Encryption vault unlocked."));
    } catch (err) {
      logger.error("[encryption] Failed to unlock vault:", err);
      toast.error(t("encryption.errors.unlockFailed", "Unable to unlock vault."));
    } finally {
      setBusy(false);
    }
  };

  const handleLock = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await lock();
      toast.success(t("encryption.toasts.locked", "Encryption vault locked."));
    } finally {
      setBusy(false);
    }
  };

  const handleToggleEncryptNewUploads = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await setEncryptNewUploads(!encryptNewUploads);
    } finally {
      setBusy(false);
    }
  };

  const handleToggleRememberKey = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await setRememberKey(!rememberKey);
    } finally {
      setBusy(false);
    }
  };

  const handleChangePassword = async (e: React.FormEvent) => {
    e.preventDefault();
    if (busy) return;
    if (nextPassword.length < 6) {
      toast.error(t("encryption.errors.tooShort", "Passphrase must be at least 6 characters long."));
      return;
    }
    if (nextPassword !== confirmNextPassword) {
      toast.error(t("encryption.errors.mismatch", "Passphrases do not match."));
      return;
    }
    setBusy(true);
    try {
      const ok = await changePassphrase(oldPassword, nextPassword);
      if (!ok) {
        toast.error(t("encryption.changePassword.wrongOld", "Current password is incorrect."));
        return;
      }
      setOldPassword("");
      setNextPassword("");
      setConfirmNextPassword("");
      setShowChangeForm(false);
      toast.success(
        t(
          "encryption.changePassword.updated",
          "Encryption password updated. All existing encrypted files remain accessible."
        )
      );
    } catch (err) {
      logger.error("[encryption] Failed to change password:", err);
      toast.error(t("encryption.errors.setupFailed", "Failed to set up encryption."));
    } finally {
      setBusy(false);
    }
  };

  const handleConfirmDisable = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await disableEncryption();
      setDisableDialogOpen(false);
      setShowChangeForm(false);
      setOldPassword("");
      setNextPassword("");
      setConfirmNextPassword("");
      setUnlockInput("");
      toast.success(t("encryption.toasts.disabled", "Local encryption setup cleared."));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-6 select-none max-w-2xl">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-[#1F1F1F] dark:text-[#E3E3E3] flex items-center gap-2">
          <ShieldCheck className="h-5 w-5 text-[#0B57D0] dark:text-[#8ab4f8]" />
          <span>{t("encryption.title", "Zero-Knowledge Encryption (E2EE)")}</span>
        </h2>
        <p className="text-sm text-[#444746] dark:text-[#C4C7C5]">
          {t(
            "encryption.description",
            "Encrypt files locally using AES-256-GCM before any bytes leave your device. Files appear unreadable inside Telegram."
          )}
        </p>
      </div>

      {/* Recovery Warning Banner */}
      <div className="flex items-start gap-2.5 rounded-2xl border border-amber-500/30 bg-amber-500/10 p-4 text-xs text-amber-800 dark:text-amber-200">
        <AlertTriangle className="h-4 w-4 shrink-0 mt-0.5 text-amber-600 dark:text-amber-400" />
        <div className="space-y-1">
          <p className="font-semibold">
            {t(
              "encryption.recoveryWarning",
              "If you forget your password, encrypted files cannot be recovered."
            )}
          </p>
          <p className="text-amber-700 dark:text-amber-300">
            {t(
              "encryption.setupHint",
              "TeleDrive never sends or stores your passphrase remotely. Keep a backup — lost passphrases cannot be recovered."
            )}
          </p>
        </div>
      </div>

      {!isPassphraseMode ? (
        <form
          onSubmit={handleSetup}
          className="p-6 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-5"
        >
          <div className="space-y-1">
            <h3 className="text-sm font-semibold text-slate-900 dark:text-white">
              {t("encryption.setupTitle", "Set Your Encryption Passphrase")}
            </h3>
            <p className="text-xs text-slate-500 dark:text-slate-400">
              {t(
                "encryption.encryptNewHelp",
                "New files upload inside an AES-256-GCM envelope with anonymized channel names."
              )}
            </p>
          </div>

          <div className="space-y-3">
            <div className="space-y-1.5">
              <Label htmlFor="e2ee-setup-pass">
                {t("encryption.newPassphrasePlaceholder", "Create passphrase (min. 6 characters)")}
              </Label>
              <div className="relative">
                <Input
                  id="e2ee-setup-pass"
                  type={showSetupPassword ? "text" : "password"}
                  value={newPassword}
                  disabled={busy}
                  autoComplete="new-password"
                  placeholder={t(
                    "encryption.newPassphrasePlaceholder",
                    "Create passphrase (min. 6 characters)"
                  )}
                  onChange={(e) => setNewPassword(e.target.value)}
                  className="pr-10"
                />
                <button
                  type="button"
                  onClick={() => setShowSetupPassword((v) => !v)}
                  className="absolute right-2 top-1/2 -translate-y-1/2 p-1.5 rounded-md text-slate-500 hover:bg-slate-100 dark:hover:bg-white/10"
                  aria-label="Toggle password visibility"
                >
                  {showSetupPassword ? <EyeOff className="h-4 w-4" /> : <Eye className="h-4 w-4" />}
                </button>
              </div>
            </div>

            <div className="space-y-1.5">
              <Label htmlFor="e2ee-setup-confirm">
                {t("encryption.confirmPassphrasePlaceholder", "Confirm passphrase")}
              </Label>
              <Input
                id="e2ee-setup-confirm"
                type={showSetupPassword ? "text" : "password"}
                value={confirmPassword}
                disabled={busy}
                autoComplete="new-password"
                placeholder={t("encryption.confirmPassphrasePlaceholder", "Confirm passphrase")}
                onChange={(e) => setConfirmPassword(e.target.value)}
              />
            </div>
          </div>

          <div className="space-y-2.5 pt-1">
            <label className="flex items-center gap-2.5 text-xs text-slate-700 dark:text-slate-300 cursor-pointer">
              <input
                type="checkbox"
                checked={encryptByDefault}
                onChange={(e) => setEncryptByDefault(e.target.checked)}
                className="rounded border-slate-300 dark:border-white/20"
              />
              <span>
                {t(
                  "encryption.encryptNewByDefault",
                  "Encrypt all newly uploaded files automatically"
                )}
              </span>
            </label>

            <label className="flex items-center gap-2.5 text-xs text-slate-700 dark:text-slate-300 cursor-pointer">
              <input
                type="checkbox"
                checked={rememberSetupKey}
                onChange={(e) => setRememberSetupKey(e.target.checked)}
                className="rounded border-slate-300 dark:border-white/20"
              />
              <span>
                {t("encryption.rememberOnDevice", "Remember key securely on this device")}
              </span>
            </label>
          </div>

          <Button type="submit" disabled={busy || !newPassword || !confirmPassword}>
            <Lock className="h-4 w-4 mr-2" />
            {t("encryption.enableButton", "Enable Encryption")}
          </Button>
        </form>
      ) : (
        <div className="space-y-4">
          {/* Status Card */}
          <div className="p-5 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-center gap-3">
                <div
                  className={cn(
                    "h-10 w-10 rounded-xl flex items-center justify-center shrink-0",
                    unlocked
                      ? "bg-emerald-500/10 text-emerald-600 dark:text-emerald-400"
                      : "bg-amber-500/10 text-amber-600 dark:text-amber-400"
                  )}
                >
                  {unlocked ? <Unlock className="h-5 w-5" /> : <Lock className="h-5 w-5" />}
                </div>
                <div>
                  <div className="text-sm font-semibold text-slate-900 dark:text-white">
                    {unlocked
                      ? t("encryption.statusUnlocked", "Encryption Vault Unlocked")
                      : t("encryption.statusLocked", "Encryption Vault Locked")}
                  </div>
                  <p className="text-xs text-slate-500 dark:text-slate-400">
                    {unlocked
                      ? t(
                          "encryption.unlockedSubtitle",
                          "Encrypted files decrypt transparently on preview and download."
                        )
                      : t(
                          "encryption.lockedSubtitle",
                          "Enter your passphrase to unlock or upload encrypted files."
                        )}
                  </p>
                </div>
              </div>

              {unlocked ? (
                <Button variant="outline" size="sm" disabled={busy} onClick={() => void handleLock()}>
                  <Lock className="h-3.5 w-3.5 mr-1.5" />
                  {t("encryption.lockButton", "Lock Vault")}
                </Button>
              ) : null}
            </div>

            {!unlocked ? (
              <form onSubmit={handleUnlock} className="flex items-center gap-2 pt-1">
                <div className="relative flex-1">
                  <Input
                    type={showUnlockPassword ? "text" : "password"}
                    value={unlockInput}
                    disabled={busy}
                    autoComplete="current-password"
                    placeholder={t(
                      "encryption.passphrasePlaceholder",
                      "Enter encryption passphrase"
                    )}
                    onChange={(e) => setUnlockInput(e.target.value)}
                    className="pr-10"
                  />
                  <button
                    type="button"
                    onClick={() => setShowUnlockPassword((v) => !v)}
                    className="absolute right-2 top-1/2 -translate-y-1/2 p-1.5 rounded-md text-slate-500 hover:bg-slate-100 dark:hover:bg-white/10"
                    aria-label="Toggle password visibility"
                  >
                    {showUnlockPassword ? (
                      <EyeOff className="h-4 w-4" />
                    ) : (
                      <Eye className="h-4 w-4" />
                    )}
                  </button>
                </div>
                <Button type="submit" disabled={busy || !unlockInput}>
                  {t("encryption.unlockButton", "Unlock")}
                </Button>
              </form>
            ) : null}
          </div>

          {/* Toggles Card */}
          <div className="p-5 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
            <div className="flex items-center justify-between gap-4">
              <div className="space-y-0.5">
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  {t("encryption.encryptNewTitle", "Encrypt new uploads")}
                </div>
                <p className="text-xs text-slate-500 dark:text-slate-400">
                  {t(
                    "encryption.encryptNewHelp",
                    "New files upload inside an AES-256-GCM envelope with anonymized channel names."
                  )}
                </p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={encryptNewUploads}
                aria-label={t("encryption.encryptNewTitle", "Encrypt new uploads")}
                disabled={busy}
                onClick={() => void handleToggleEncryptNewUploads()}
                className={cn(
                  "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-hidden disabled:opacity-60",
                  encryptNewUploads ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/20"
                )}
              >
                <span
                  className={cn(
                    "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm transition duration-200 ease-in-out",
                    encryptNewUploads ? "translate-x-5" : "translate-x-0"
                  )}
                />
              </button>
            </div>

            <div className="border-t border-slate-100 dark:border-white/[0.06] pt-4 flex items-center justify-between gap-4">
              <div className="space-y-0.5">
                <div className="text-sm font-semibold text-slate-900 dark:text-white">
                  {t("encryption.rememberTitle", "Remember key on this device")}
                </div>
                <p className="text-xs text-slate-500 dark:text-slate-400">
                  {t(
                    "encryption.rememberHelp",
                    "Auto-unlocks your vault when opening TeleDrive on this device."
                  )}
                </p>
              </div>
              <button
                type="button"
                role="switch"
                aria-checked={rememberKey}
                aria-label={t("encryption.rememberTitle", "Remember key on this device")}
                disabled={busy || !unlocked}
                onClick={() => void handleToggleRememberKey()}
                className={cn(
                  "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out focus:outline-hidden disabled:opacity-60",
                  rememberKey ? "bg-[#0B57D0]" : "bg-slate-300 dark:bg-white/20"
                )}
              >
                <span
                  className={cn(
                    "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm transition duration-200 ease-in-out",
                    rememberKey ? "translate-x-5" : "translate-x-0"
                  )}
                />
              </button>
            </div>
          </div>

          {/* Change Password & Disable */}
          <div className="p-5 border border-slate-200/90 dark:border-white/[0.08] rounded-2xl bg-white dark:bg-[#0c0d0f] shadow-xs space-y-4">
            <div className="flex flex-wrap items-center justify-between gap-3">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => setShowChangeForm((v) => !v)}
              >
                <KeyRound className="h-3.5 w-3.5 mr-1.5" />
                {t("encryption.changePassword.button", "Change Password")}
              </Button>

              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={busy}
                onClick={() => setDisableDialogOpen(true)}
                className="text-red-600 dark:text-red-400 border-red-200 dark:border-red-900/40 hover:bg-red-50 dark:hover:bg-red-950/20"
              >
                {t("encryption.disableButton", "Disable Encryption Setup")}
              </Button>
            </div>

            {showChangeForm ? (
              <form
                onSubmit={handleChangePassword}
                className="pt-3 border-t border-slate-100 dark:border-white/[0.06] space-y-3"
              >
                <p className="text-xs text-slate-500 dark:text-slate-400">
                  {t(
                    "encryption.changePassword.description",
                    "Re-wrap your master key with a new password. Existing encrypted files remain accessible with the new password."
                  )}
                </p>
                <Input
                  type="password"
                  value={oldPassword}
                  disabled={busy}
                  autoComplete="current-password"
                  placeholder={t(
                    "encryption.changePassword.oldPlaceholder",
                    "Current encryption password"
                  )}
                  onChange={(e) => setOldPassword(e.target.value)}
                />
                <Input
                  type="password"
                  value={nextPassword}
                  disabled={busy}
                  autoComplete="new-password"
                  placeholder={t(
                    "encryption.changePassword.newPlaceholder",
                    "New password (min. 6 characters)"
                  )}
                  onChange={(e) => setNextPassword(e.target.value)}
                />
                <Input
                  type="password"
                  value={confirmNextPassword}
                  disabled={busy}
                  autoComplete="new-password"
                  placeholder={t(
                    "encryption.changePassword.confirmPlaceholder",
                    "Confirm new password"
                  )}
                  onChange={(e) => setConfirmNextPassword(e.target.value)}
                />
                <Button
                  type="submit"
                  size="sm"
                  disabled={busy || !oldPassword || !nextPassword || !confirmNextPassword}
                >
                  <Check className="h-3.5 w-3.5 mr-1.5" />
                  {t("encryption.changePassword.saveButton", "Update Password")}
                </Button>
              </form>
            ) : null}
          </div>
        </div>
      )}

      <Dialog open={disableDialogOpen} onOpenChange={setDisableDialogOpen}>
        <DialogContent className="rounded-2xl max-w-md bg-white dark:bg-[#0e1015] border border-slate-200/90 dark:border-white/[0.08]">
          <DialogHeader>
            <DialogTitle>
              {t("encryption.disableDialog.title", "Disable Local Encryption Vault?")}
            </DialogTitle>
            <DialogDescription>
              {t(
                "encryption.disableDialog.description",
                "Existing encrypted files in Telegram remain encrypted and will ask for your original passphrase whenever opened."
              )}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="gap-2">
            <Button type="button" variant="ghost" onClick={() => setDisableDialogOpen(false)}>
              {t("logout.cancel", "Cancel")}
            </Button>
            <Button
              type="button"
              variant="destructive"
              disabled={busy}
              onClick={() => void handleConfirmDisable()}
            >
              {t("encryption.disableConfirm", "Disable")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
