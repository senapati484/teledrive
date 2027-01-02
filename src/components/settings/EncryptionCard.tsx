import React, { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Eye,
  EyeSlash as EyeOff,
  Info,
  Key as KeyRound,
  Lock,
  LockOpen,
  ShieldCheck,
  Warning as AlertTriangle,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  MIN_PASSPHRASE_LENGTH,
  useEncryptionStore,
} from "@/lib/secure/e2ee";
import { cn } from "@/lib/utils";

function SwitchToggle({
  checked,
  label,
  disabled,
  onToggle,
}: {
  checked: boolean;
  label: string;
  disabled?: boolean;
  onToggle: () => void;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={onToggle}
      className={cn(
        "relative inline-flex h-5 w-9 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 ease-in-out before:content-[''] before:absolute before:-inset-3 sm:before:hidden focus:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-card disabled:opacity-50 disabled:cursor-not-allowed",
        checked ? "bg-primary" : "bg-slate-300 dark:bg-white/20"
      )}
    >
      <span
        className={cn(
          "pointer-events-none inline-block h-4 w-4 transform rounded-full bg-white shadow-sm ring-0 transition duration-200 ease-in-out",
          checked ? "translate-x-4 dark:bg-[#003258]" : "translate-x-0"
        )}
      />
    </button>
  );
}

export function EncryptionCard() {
  const { t } = useTranslation("settings");
  const {
    initialized,
    configured,
    unlocked,
    config,
    encryptNewUploads,
    rememberKey,
    initFromVault,
    setupPassphrase,
    unlockWithPassphrase,
    lock,
    setEncryptNewUploads,
    setRememberKey,
    disableEncryption,
  } = useEncryptionStore();

  const [passphrase, setPassphrase] = useState("");
  const [confirmPassphrase, setConfirmPassphrase] = useState("");
  const [showPass, setShowPass] = useState(false);
  const [rememberChoice, setRememberChoice] = useState(true);
  const [encryptChoice, setEncryptChoice] = useState(true);
  const [busy, setBusy] = useState(false);
  const [disableConfirmOpen, setDisableConfirmOpen] = useState(false);

  const isLegacyAuto = configured && config?.mode === "auto";
  const hasPassphraseVault =
    configured && (config?.mode ?? "passphrase") === "passphrase";

  useEffect(() => {
    if (!initialized) {
      void initFromVault();
    }
  }, [initialized, initFromVault]);

  const handleSetup = async (e: React.FormEvent) => {
    e.preventDefault();
    if (passphrase.length < MIN_PASSPHRASE_LENGTH) {
      toast.error(
        t("encryption.errors.tooShort", {
          min: MIN_PASSPHRASE_LENGTH,
          defaultValue: `Passphrase must be at least ${MIN_PASSPHRASE_LENGTH} characters long.`,
        })
      );
      return;
    }
    if (passphrase !== confirmPassphrase) {
      toast.error(t("encryption.errors.mismatch", "Passphrases do not match."));
      return;
    }
    setBusy(true);
    try {
      await setupPassphrase(passphrase, {
        encryptNewUploads: encryptChoice,
        rememberKey: rememberChoice,
      });
      setPassphrase("");
      setConfirmPassphrase("");
      toast.success(
        encryptChoice
          ? t(
              "encryption.toasts.enabled",
              "Zero-Knowledge Encryption enabled for new uploads."
            )
          : t("encryption.toasts.configured", "Encryption passphrase saved.")
      );
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : undefined;
      toast.error(
        msg || t("encryption.errors.setupFailed", "Failed to set up encryption.")
      );
    } finally {
      setBusy(false);
    }
  };

  const handleUnlock = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!passphrase || busy) return;
    setBusy(true);
    try {
      const ok = await unlockWithPassphrase(passphrase, rememberChoice, null);
      if (!ok) {
        toast.error(
          t(
            "encryption.errors.wrongPassphrase",
            "Incorrect passphrase. Please try again."
          )
        );
        return;
      }
      setPassphrase("");
      toast.success(t("encryption.toasts.unlocked", "Encryption vault unlocked."));
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : undefined;
      toast.error(
        msg || t("encryption.errors.unlockFailed", "Unable to unlock vault.")
      );
    } finally {
      setBusy(false);
    }
  };

  const handleToggleEncryptNew = async () => {
    try {
      await setEncryptNewUploads(!encryptNewUploads);
    } catch (err: unknown) {
      const msg = err instanceof Error ? err.message : undefined;
      toast.error(
        msg || t("encryption.errors.setupFailed", "Failed to update encryption setting.")
      );
    }
  };

  return (
    <div className="space-y-4 pt-2 border-t border-border/70">
      <div className="space-y-1">
        <h3 className="text-base font-semibold tracking-tight text-foreground">
          {t("encryption.title", "Zero-Knowledge Encryption (E2EE)")}
        </h3>
        <p className="text-xs text-muted-foreground leading-relaxed">
          {t(
            "encryption.description",
            "Encrypt new file contents locally with AES-256-GCM (TDE1) before bytes leave your device. Files appear unreadable inside Telegram."
          )}
        </p>
      </div>

      <div className="p-5 sm:p-6 rounded-2xl border border-border bg-card space-y-5">
        {!hasPassphraseVault ? (
          <form onSubmit={handleSetup} className="space-y-4">
            {isLegacyAuto && (
              <div className="p-3.5 rounded-xl bg-amber-500/10 border border-amber-500/25 flex items-start gap-2.5 text-xs text-amber-800 dark:text-amber-300">
                <Info weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
                <span>
                  {t(
                    "encryption.legacyAutoNotice",
                    "This account has a legacy auto-key vault (decrypt-only; the key was stored in channel metadata and is not zero-knowledge against Telegram). Set a passphrase below to enable zero-knowledge encryption for new uploads."
                  )}
                </span>
              </div>
            )}

            <div className="flex items-start gap-3">
              <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 text-primary flex items-center justify-center shrink-0">
                <ShieldCheck weight="duotone" className="h-5 w-5" />
              </div>
              <div className="space-y-1">
                <div className="text-sm font-semibold text-foreground">
                  {t("encryption.setupTitle", "Set Your Encryption Passphrase")}
                </div>
                <p className="text-xs text-muted-foreground leading-relaxed">
                  {t(
                    "encryption.setupHint",
                    "TeleDrive never sends or stores your passphrase remotely. Keep a backup — lost passphrases cannot be recovered. Telegram can still see message timestamps, sizes, and catalog metadata."
                  )}
                </p>
              </div>
            </div>

            <div className="space-y-3">
              <div className="relative">
                <Input
                  type={showPass ? "text" : "password"}
                  autoComplete="new-password"
                  value={passphrase}
                  onChange={(e) => setPassphrase(e.target.value)}
                  placeholder={t("encryption.newPassphrasePlaceholder", {
                    min: MIN_PASSPHRASE_LENGTH,
                    defaultValue: `Create passphrase (min. ${MIN_PASSPHRASE_LENGTH} characters)`,
                  })}
                  aria-label={t("encryption.newPassphrasePlaceholder", {
                    min: MIN_PASSPHRASE_LENGTH,
                    defaultValue: `Create passphrase (min. ${MIN_PASSPHRASE_LENGTH} characters)`,
                  })}
                  className="rounded-xl h-10 pr-10 text-base sm:text-sm"
                />
                <button
                  type="button"
                  onClick={() => setShowPass((v) => !v)}
                  aria-label={showPass ? "Hide passphrase" : "Show passphrase"}
                  className="absolute right-2 top-1/2 -translate-y-1/2 h-7 w-7 rounded-lg flex items-center justify-center text-muted-foreground hover:text-foreground cursor-pointer"
                >
                  {showPass ? (
                    <EyeOff className="h-4 w-4" />
                  ) : (
                    <Eye className="h-4 w-4" />
                  )}
                </button>
              </div>

              <Input
                type={showPass ? "text" : "password"}
                autoComplete="new-password"
                value={confirmPassphrase}
                onChange={(e) => setConfirmPassphrase(e.target.value)}
                placeholder={t(
                  "encryption.confirmPassphrasePlaceholder",
                  "Confirm passphrase"
                )}
                aria-label={t(
                  "encryption.confirmPassphrasePlaceholder",
                  "Confirm passphrase"
                )}
                className="rounded-xl h-10 text-base sm:text-sm"
              />
            </div>

            <div className="space-y-3 pt-1">
              <div className="flex items-center justify-between gap-4">
                <span className="text-xs font-medium text-foreground">
                  {t(
                    "encryption.encryptNewByDefault",
                    "Encrypt all newly uploaded files automatically"
                  )}
                </span>
                <SwitchToggle
                  checked={encryptChoice}
                  label={t(
                    "encryption.encryptNewByDefault",
                    "Encrypt all newly uploaded files automatically"
                  )}
                  onToggle={() => setEncryptChoice((v) => !v)}
                />
              </div>

              <div className="flex items-center justify-between gap-4">
                <span className="text-xs font-medium text-foreground">
                  {t(
                    "encryption.rememberOnDevice",
                    "Remember key securely on this device"
                  )}
                </span>
                <SwitchToggle
                  checked={rememberChoice}
                  label={t(
                    "encryption.rememberOnDevice",
                    "Remember key securely on this device"
                  )}
                  onToggle={() => setRememberChoice((v) => !v)}
                />
              </div>
            </div>

            <div className="pt-1 flex justify-end">
              <Button
                type="submit"
                disabled={busy}
                className="rounded-full cursor-pointer"
              >
                {t("encryption.enableButton", "Enable Encryption")}
              </Button>
            </div>
          </form>
        ) : (
          <div className="space-y-4">
            <div className="flex items-center justify-between gap-4">
              <div className="flex items-start gap-3">
                <div
                  className={cn(
                    "h-9 w-9 rounded-xl flex items-center justify-center shrink-0",
                    unlocked
                      ? "bg-emerald-500/15 text-emerald-600 dark:text-emerald-400"
                      : "bg-amber-500/15 text-amber-600 dark:text-amber-400"
                  )}
                >
                  {unlocked ? (
                    <LockOpen weight="duotone" className="h-5 w-5" />
                  ) : (
                    <Lock weight="duotone" className="h-5 w-5" />
                  )}
                </div>
                <div className="space-y-0.5">
                  <div className="text-sm font-semibold text-foreground">
                    {unlocked
                      ? t("encryption.statusUnlocked", "Encryption Vault Unlocked")
                      : t("encryption.statusLocked", "Encryption Vault Locked")}
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {unlocked
                      ? t(
                          "encryption.unlockedSubtitle",
                          "Encrypted files decrypt transparently on preview, download, and WebDAV."
                        )
                      : t(
                          "encryption.lockedSubtitle",
                          "Enter your passphrase to unlock or upload encrypted files."
                        )}
                  </p>
                </div>
              </div>

              {unlocked && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  onClick={async () => {
                    await lock();
                    toast.info(t("encryption.toasts.locked", "Encryption vault locked."));
                  }}
                  className="rounded-full cursor-pointer shrink-0"
                >
                  {t("encryption.lockButton", "Lock Vault")}
                </Button>
              )}
            </div>

            {!unlocked && (
              <form
                onSubmit={handleUnlock}
                className="flex flex-col sm:flex-row gap-2.5 pt-1"
              >
                <div className="relative flex-1">
                  <KeyRound
                    weight="duotone"
                    className="absolute left-3 top-1/2 -translate-y-1/2 h-4 w-4 text-muted-foreground pointer-events-none"
                  />
                  <Input
                    type={showPass ? "text" : "password"}
                    autoComplete="current-password"
                    value={passphrase}
                    onChange={(e) => setPassphrase(e.target.value)}
                    placeholder={t(
                      "encryption.passphrasePlaceholder",
                      "Enter encryption passphrase"
                    )}
                    aria-label={t(
                      "encryption.passphrasePlaceholder",
                      "Enter encryption passphrase"
                    )}
                    className="rounded-xl h-9 pl-9 pr-9 text-base sm:text-sm"
                  />
                  <button
                    type="button"
                    onClick={() => setShowPass((v) => !v)}
                    aria-label={showPass ? "Hide passphrase" : "Show passphrase"}
                    className="absolute right-2 top-1/2 -translate-y-1/2 h-6 w-6 rounded-md flex items-center justify-center text-muted-foreground hover:text-foreground cursor-pointer"
                  >
                    {showPass ? (
                      <EyeOff className="h-3.5 w-3.5" />
                    ) : (
                      <Eye className="h-3.5 w-3.5" />
                    )}
                  </button>
                </div>
                <Button
                  type="submit"
                  size="sm"
                  disabled={busy || !passphrase}
                  className="rounded-full cursor-pointer h-9 px-5 shrink-0"
                >
                  {t("encryption.unlockButton", "Unlock")}
                </Button>
              </form>
            )}

            <div className="space-y-3 border-t border-border/70 pt-4">
              <div className="flex items-center justify-between gap-4">
                <div className="space-y-0.5">
                  <p className="text-xs font-semibold text-foreground">
                    {t("encryption.encryptNewTitle", "Encrypt new uploads")}
                  </p>
                  <p className="text-[11px] text-muted-foreground">
                    {t(
                      "encryption.encryptNewHelp",
                      "New files upload inside a TDE1 AES-256-GCM envelope with anonymized names and empty captions."
                    )}
                  </p>
                </div>
                <SwitchToggle
                  checked={encryptNewUploads}
                  label={t("encryption.encryptNewTitle", "Encrypt new uploads")}
                  onToggle={() => void handleToggleEncryptNew()}
                />
              </div>

              {unlocked && (
                <div className="flex items-center justify-between gap-4">
                  <div className="space-y-0.5">
                    <p className="text-xs font-semibold text-foreground">
                      {t("encryption.rememberTitle", "Remember key on this device")}
                    </p>
                    <p className="text-[11px] text-muted-foreground">
                      {t(
                        "encryption.rememberHelp",
                        "Auto-unlocks your vault when opening TeleDrive on this device."
                      )}
                    </p>
                  </div>
                  <SwitchToggle
                    checked={rememberKey}
                    label={t("encryption.rememberTitle", "Remember key on this device")}
                    onToggle={() => void setRememberKey(!rememberKey)}
                  />
                </div>
              )}

              <div className="p-3 rounded-xl bg-muted/50 border border-border/70 flex items-start gap-2 text-[11px] text-muted-foreground">
                <Info weight="duotone" className="h-4 w-4 shrink-0 text-primary mt-0.5" />
                <span>
                  {t(
                    "encryption.metadataNote",
                    "File contents are encrypted with TDE1 before leaving your device. Telegram can still see message timestamps, encrypted sizes, and catalog metadata."
                  )}
                </span>
              </div>

              <div className="pt-1 flex justify-end">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setDisableConfirmOpen(true)}
                  className="text-red-600 dark:text-red-400 hover:bg-red-50 dark:hover:bg-red-950/20 rounded-full cursor-pointer"
                >
                  {t("encryption.disableButton", "Disable Encryption Setup")}
                </Button>
              </div>
            </div>
          </div>
        )}
      </div>

      <Dialog open={disableConfirmOpen} onOpenChange={setDisableConfirmOpen}>
        <DialogContent className="rounded-2xl max-w-md bg-card border border-border">
          <DialogHeader>
            <DialogTitle className="flex items-center gap-2 text-base font-semibold text-foreground">
              <AlertTriangle weight="duotone" className="h-5 w-5 text-amber-500" />
              {t("encryption.disableDialog.title", "Disable Local Encryption Vault?")}
            </DialogTitle>
            <DialogDescription className="text-xs text-muted-foreground">
              {t(
                "encryption.disableDialog.description",
                "Existing encrypted files in Telegram remain encrypted and will ask for your original passphrase whenever opened."
              )}
            </DialogDescription>
          </DialogHeader>
          <DialogFooter className="gap-2 justify-end">
            <Button
              type="button"
              variant="ghost"
              onClick={() => setDisableConfirmOpen(false)}
              className="rounded-full cursor-pointer"
            >
              {t("logout.cancel", "Cancel")}
            </Button>
            <Button
              type="button"
              variant="destructive"
              onClick={async () => {
                setDisableConfirmOpen(false);
                await disableEncryption();
                toast.info(
                  t("encryption.toasts.disabled", "Local encryption setup cleared.")
                );
              }}
              className="rounded-full cursor-pointer"
            >
              {t("encryption.disableConfirm", "Disable")}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </div>
  );
}
