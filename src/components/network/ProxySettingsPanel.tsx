import { useCallback, useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  CaretDown as ChevronDown,
  CaretUp as ChevronUp,
  CheckCircle as CheckCircle2,
  CircleNotch as Loader2,
  ClipboardText as ClipboardPaste,
  Globe,
  Plug as Unplug,
  ShieldCheck,
  Warning as TriangleAlert,
} from "@phosphor-icons/react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { cn, getErrorMessage } from "@/lib/utils";
import {
  buildProxySettingsFromLink,
  clearProxySettings,
  DEFAULT_PROXY_SETTINGS,
  getProxySettings,
  isProxySupported,
  subscribeProxySettings,
  type ProxySettings,
} from "@/lib/telegram/proxy";
import { getMtprotoBackendMode } from "@/lib/telegram/nativeBackend";
import { updateNativeSessionProxySettings } from "@/lib/telegram/sessionState";
import {
  applyTestedProxySettings,
  buildManualProxyCandidate,
  formValuesFromSettings,
  PROXY_TYPE_DEFAULT_PORTS,
  type ManualProxyFormValues,
  type SelectableProxyType,
} from "./proxyFormUtils";

interface ProxySettingsPanelProps {
  compact?: boolean;
  onApplied?: (settings: ProxySettings) => void;
}

const DEFAULT_PORT_STRINGS = new Set(["", "443", "1080", "8080"]);

export default function ProxySettingsPanel({
  compact = false,
  onApplied,
}: ProxySettingsPanelProps) {
  const { t } = useTranslation("settings");
  const supported = isProxySupported();

  const [savedSettings, setSavedSettings] = useState<ProxySettings>(DEFAULT_PROXY_SETTINGS);
  const [linkInput, setLinkInput] = useState("");
  const [manualOpen, setManualOpen] = useState(false);
  const [formValues, setFormValues] = useState<ManualProxyFormValues>(() =>
    formValuesFromSettings(DEFAULT_PROXY_SETTINGS)
  );
  const [busyAction, setBusyAction] = useState<"link" | "manual" | "clear" | null>(null);
  const [lastLatencyMs, setLastLatencyMs] = useState<number | null>(null);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [pendingFailedCandidate, setPendingFailedCandidate] = useState<ProxySettings | null>(
    null
  );

  useEffect(() => {
    let active = true;
    void getProxySettings()
      .then((settings) => {
        if (!active) return;
        setSavedSettings(settings);
        setFormValues(formValuesFromSettings(settings));
        if (settings.enabled) {
          setManualOpen(true);
        }
      })
      .catch(() => {});

    const unsub = subscribeProxySettings((next) => {
      if (!active) return;
      setSavedSettings(next);
      setFormValues(formValuesFromSettings(next));
    });

    return () => {
      active = false;
      unsub();
    };
  }, []);

  const runCandidate = useCallback(
    async (candidate: ProxySettings, source: "link" | "manual", forceSave = false) => {
      setBusyAction(source);
      setErrorMsg(null);
      if (!forceSave) {
        setPendingFailedCandidate(null);
      }

      try {
        const outcome = await applyTestedProxySettings(candidate, { forceSave });
        if (!outcome.ok) {
          setErrorMsg(outcome.message);
          setPendingFailedCandidate(outcome.candidate);
          return;
        }

        setSavedSettings(outcome.saved);
        setFormValues(formValuesFromSettings(outcome.saved));
        setLastLatencyMs(outcome.latencyMs > 0 ? outcome.latencyMs : null);
        setPendingFailedCandidate(null);
        setLinkInput("");
        toast.success(
          outcome.latencyMs > 0
            ? t("network.toasts.connectedWithLatency", {
                ms: outcome.latencyMs,
                defaultValue: `Proxy connected (${outcome.latencyMs} ms)`,
              })
            : t("network.toasts.saved", "Proxy settings saved")
        );
        onApplied?.(outcome.saved);
      } catch (err: unknown) {
        setErrorMsg(getErrorMessage(err, t("network.errors.saveFailed", "Could not apply proxy settings.")));
      } finally {
        setBusyAction(null);
      }
    },
    [onApplied, t]
  );

  const handleImportLink = useCallback(
    async (raw?: string) => {
      const target = (raw ?? linkInput).trim();
      if (!target) {
        setErrorMsg(t("network.errors.linkRequired", "Paste a Telegram or proxy link first."));
        return;
      }
      try {
        const candidate = buildProxySettingsFromLink(target);
        setFormValues(formValuesFromSettings(candidate));
        await runCandidate(candidate, "link");
      } catch (err: unknown) {
        setErrorMsg(getErrorMessage(err, t("network.errors.invalidLink", "Invalid proxy link.")));
      }
    },
    [linkInput, runCandidate, t]
  );

  const handlePasteFromClipboard = useCallback(async () => {
    try {
      const text = await navigator.clipboard?.readText();
      if (text && text.trim()) {
        setLinkInput(text.trim());
        await handleImportLink(text.trim());
      } else {
        toast.info(t("network.toasts.clipboardEmpty", "Paste a proxy link into the field."));
      }
    } catch {
      toast.info(t("network.toasts.clipboardEmpty", "Paste a proxy link into the field."));
    }
  }, [handleImportLink, t]);

  const handleSaveManual = useCallback(
    async (e?: React.FormEvent) => {
      e?.preventDefault();
      try {
        const candidate = buildManualProxyCandidate(formValues);
        await runCandidate(candidate, "manual");
      } catch (err: unknown) {
        setErrorMsg(getErrorMessage(err, t("network.errors.invalidFields", "Check host, port, and secret.")));
      }
    },
    [formValues, runCandidate, t]
  );

  const handleSelectProtocol = (nextType: SelectableProxyType) => {
    setErrorMsg(null);
    setPendingFailedCandidate(null);
    setFormValues((prev) => ({
      ...prev,
      proxyType: nextType,
      port: DEFAULT_PORT_STRINGS.has(prev.port.trim())
        ? String(PROXY_TYPE_DEFAULT_PORTS[nextType])
        : prev.port,
    }));
  };

  const handleUseDirect = useCallback(async () => {
    setBusyAction("clear");
    setErrorMsg(null);
    setPendingFailedCandidate(null);
    setLastLatencyMs(null);
    try {
      const cleared = await clearProxySettings();
      updateNativeSessionProxySettings(cleared);
      setSavedSettings(cleared);
      if (getMtprotoBackendMode() !== "rust") {
        const { reconnectActiveClient } = await import("@/lib/telegram/client");
        await reconnectActiveClient().catch(() => false);
      }
      toast.success(t("network.toasts.directRestored", "Switched back to direct connection"));
      onApplied?.(cleared);
    } catch (err: unknown) {
      setErrorMsg(getErrorMessage(err, t("network.errors.clearFailed", "Could not disable proxy.")));
    } finally {
      setBusyAction(null);
    }
  }, [onApplied, t]);

  const activeProtoLabel =
    savedSettings.proxyType === "mtproxy"
      ? "MTProto"
      : savedSettings.proxyType === "socks5"
      ? "SOCKS5"
      : savedSettings.proxyType === "http"
      ? "HTTP"
      : "Direct";

  const isBusy = busyAction !== null;

  return (
    <div className={cn("space-y-4", compact && "space-y-3.5")}>
      {/* Current Connection Route Status */}
      <div
        role="status"
        aria-live="polite"
        className={cn(
          "flex flex-col sm:flex-row sm:items-center justify-between gap-2.5 px-3.5 py-2.5 rounded-xl border text-xs",
          savedSettings.enabled
            ? "bg-emerald-50/70 dark:bg-emerald-950/25 border-emerald-500/25 text-emerald-900 dark:text-emerald-200"
            : "bg-muted/60 border-border/80 text-muted-foreground"
        )}
      >
        <div className="flex items-center gap-2.5 min-w-0">
          {isBusy ? (
            <Loader2 weight="bold" className="h-4 w-4 animate-spin text-[#0B57D0] dark:text-[#A8C7FA] shrink-0" />
          ) : savedSettings.enabled ? (
            <ShieldCheck weight="duotone" className="h-4 w-4 text-emerald-600 dark:text-emerald-400 shrink-0" />
          ) : (
            <Globe weight="duotone" className="h-4 w-4 text-[#0B57D0] dark:text-[#A8C7FA] shrink-0" />
          )}
          <div className="min-w-0">
            <span className="font-semibold block truncate">
              {isBusy
                ? t("network.status.testing", "Testing proxy connection…")
                : savedSettings.enabled
                ? t("network.status.connected", {
                    protocol: activeProtoLabel,
                    defaultValue: `${activeProtoLabel} Proxy Active`,
                  })
                : t("network.status.direct", "Direct / Automatic Route")}
            </span>
            {savedSettings.enabled && savedSettings.host && (
              <span className="text-[11px] opacity-85 font-mono tabular-nums block truncate">
                {savedSettings.host}:{savedSettings.port}
                {lastLatencyMs !== null ? ` · ${lastLatencyMs} ms` : ""}
              </span>
            )}
          </div>
        </div>

        {savedSettings.enabled && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={isBusy}
            onClick={() => void handleUseDirect()}
            className="h-9 sm:h-7 px-2.5 rounded-lg text-xs font-medium text-emerald-900 dark:text-emerald-200 hover:bg-emerald-500/15 self-start sm:self-auto shrink-0 cursor-pointer"
          >
            <Unplug weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
            {t("network.actions.useDirect", "Use Direct")}
          </Button>
        )}
      </div>

      {!supported && (
        <div className="text-xs px-3 py-2.5 rounded-xl bg-amber-500/10 border border-amber-500/25 text-amber-900 dark:text-amber-200">
          {t(
            "network.desktopOnlyHint",
            "Custom MTProto / SOCKS5 proxy tunnels require the native TeleDrive app (Desktop, Android, or iOS)."
          )}
        </div>
      )}

      {/* Quick Proxy Link Import */}
      <div className="space-y-2">
        <label
          htmlFor="teledrive-proxy-link"
          className="text-xs font-medium text-foreground block"
        >
          {t("network.linkInput.label", "Quick Connect with Proxy Link")}
        </label>
        <div className="flex flex-col sm:flex-row gap-2">
          <div className="relative flex-1 min-w-0">
            <input
              id="teledrive-proxy-link"
              type="url"
              value={linkInput}
              disabled={!supported || isBusy}
              onChange={(e) => {
                setLinkInput(e.target.value);
                setErrorMsg(null);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  void handleImportLink();
                }
              }}
              placeholder={t(
                "network.linkInput.placeholder",
                "tg://proxy?server=...&port=...&secret=... or t.me/proxy..."
              )}
              className="w-full h-11 sm:h-9.5 pl-3 pr-9 text-base sm:text-xs rounded-xl border border-border bg-muted/50 text-foreground placeholder:text-muted-foreground/70 focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            />
            <button
              type="button"
              disabled={!supported || isBusy}
              onClick={() => void handlePasteFromClipboard()}
              title={t("network.actions.paste", "Paste proxy link")}
              aria-label={t("network.actions.paste", "Paste proxy link")}
              className="absolute right-1.5 top-1/2 -translate-y-1/2 h-8 w-8 sm:h-7 sm:w-7 rounded-lg flex items-center justify-center text-muted-foreground hover:text-foreground hover:bg-slate-200/60 dark:hover:bg-white/[0.08] cursor-pointer transition-colors"
            >
              <ClipboardPaste weight="duotone" className="h-3.5 w-3.5" />
            </button>
          </div>
          <Button
            type="button"
            disabled={!supported || isBusy || !linkInput.trim()}
            onClick={() => void handleImportLink()}
            className="h-11 sm:h-9.5 px-4 rounded-lg text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] dark:text-[#003258] text-white shrink-0 cursor-pointer"
          >
            {busyAction === "link" ? (
              <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin mr-1.5" />
            ) : null}
            {t("network.actions.connect", "Test & Connect")}
          </Button>
        </div>
        <p className="text-[11px] text-muted-foreground leading-relaxed">
          {t(
            "network.linkInput.hint",
            "Supports tg://proxy, t.me/proxy (MTProto incl. Fake-TLS), tg://socks, socks5://, and http:// links."
          )}
        </p>
      </div>

      {/* Inline Validation / Connection Test Error */}
      {errorMsg && (
        <div
          role="alert"
          className="p-3 rounded-xl bg-destructive/10 border border-destructive/25 text-xs text-destructive space-y-2"
        >
          <div className="flex items-start gap-2">
            <TriangleAlert weight="duotone" className="h-4 w-4 shrink-0 mt-0.5" />
            <span className="leading-relaxed break-words">{errorMsg}</span>
          </div>
          {pendingFailedCandidate && (
            <div className="flex items-center justify-end gap-2">
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={isBusy}
                onClick={() => void runCandidate(pendingFailedCandidate, "manual", true)}
                className="h-8 px-3 rounded-lg text-xs border-destructive/30 text-destructive hover:bg-destructive/10 cursor-pointer"
              >
                {t("network.actions.saveAnyway", "Save anyway")}
              </Button>
            </div>
          )}
        </div>
      )}

      {/* Collapsible Manual Setup (MTProxy / SOCKS5 / HTTP) */}
      <div className="border-t border-slate-200/70 dark:border-white/[0.06] pt-3">
        <button
          type="button"
          onClick={() => setManualOpen((prev) => !prev)}
          aria-expanded={manualOpen}
          className="w-full min-h-11 sm:min-h-8 flex items-center justify-between text-xs font-semibold text-foreground hover:text-[#0B57D0] dark:hover:text-[#A8C7FA] transition-colors cursor-pointer"
        >
          <span>{t("network.manual.toggle", "Manual server configuration")}</span>
          {manualOpen ? (
            <ChevronUp weight="bold" className="h-4 w-4 text-muted-foreground" />
          ) : (
            <ChevronDown weight="bold" className="h-4 w-4 text-muted-foreground" />
          )}
        </button>

        {manualOpen && (
          <form onSubmit={(e) => void handleSaveManual(e)} className="mt-3 space-y-3">
            {/* Protocol Segmented Switch */}
            <div
              role="radiogroup"
              aria-label={t("network.manual.protocol", "Proxy type")}
              className="flex bg-[#F0F4F9] dark:bg-[#1E1F22] p-1 rounded-full"
            >
              {(
                [
                  { id: "mtproxy" as const, label: "MTProto" },
                  { id: "socks5" as const, label: "SOCKS5" },
                  { id: "http" as const, label: "HTTP" },
                ]
              ).map((item) => {
                const selected = formValues.proxyType === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    role="radio"
                    aria-checked={selected}
                    onClick={() => handleSelectProtocol(item.id)}
                    className={cn(
                      "flex-1 h-10 sm:h-8 text-xs font-medium rounded-full transition-all cursor-pointer",
                      selected
                        ? "bg-white dark:bg-[#2C2D30] text-foreground shadow-xs font-semibold"
                        : "text-muted-foreground hover:text-foreground"
                    )}
                  >
                    {item.label}
                  </button>
                );
              })}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-3 gap-2.5">
              <div className="sm:col-span-2 space-y-1">
                <label
                  htmlFor="proxy-manual-host"
                  className="text-[11px] font-medium text-muted-foreground block"
                >
                  {t("network.manual.host", "Server / Hostname")}
                </label>
                <input
                  id="proxy-manual-host"
                  type="text"
                  value={formValues.host}
                  disabled={!supported || isBusy}
                  onChange={(e) =>
                    setFormValues((prev) => ({ ...prev, host: e.target.value }))
                  }
                  placeholder="proxy.example.com"
                  className="w-full h-11 sm:h-9 px-3 text-base sm:text-xs rounded-xl border border-border bg-muted/50 text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                />
              </div>
              <div className="space-y-1">
                <label
                  htmlFor="proxy-manual-port"
                  className="text-[11px] font-medium text-muted-foreground block"
                >
                  {t("network.manual.port", "Port")}
                </label>
                <input
                  id="proxy-manual-port"
                  type="number"
                  min={1}
                  max={65535}
                  inputMode="numeric"
                  value={formValues.port}
                  disabled={!supported || isBusy}
                  onChange={(e) =>
                    setFormValues((prev) => ({ ...prev, port: e.target.value }))
                  }
                  placeholder={String(PROXY_TYPE_DEFAULT_PORTS[formValues.proxyType])}
                  className="w-full h-11 sm:h-9 px-3 text-base sm:text-xs tabular-nums rounded-xl border border-border bg-muted/50 text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                />
              </div>
            </div>

            {formValues.proxyType === "mtproxy" ? (
              <div className="space-y-1">
                <label
                  htmlFor="proxy-manual-secret"
                  className="text-[11px] font-medium text-muted-foreground block"
                >
                  {t("network.manual.secret", "MTProto Secret")}
                </label>
                <input
                  id="proxy-manual-secret"
                  type="text"
                  value={formValues.secret}
                  disabled={!supported || isBusy}
                  onChange={(e) =>
                    setFormValues((prev) => ({ ...prev, secret: e.target.value }))
                  }
                  placeholder="dd... / ee... or 32-char hex"
                  className="w-full h-11 sm:h-9 px-3 text-base sm:text-xs font-mono rounded-xl border border-border bg-muted/50 text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                />
              </div>
            ) : (
              <div className="grid grid-cols-1 sm:grid-cols-2 gap-2.5">
                <div className="space-y-1">
                  <label
                    htmlFor="proxy-manual-username"
                    className="text-[11px] font-medium text-muted-foreground block"
                  >
                    {t("network.manual.username", "Username (optional)")}
                  </label>
                  <input
                    id="proxy-manual-username"
                    type="text"
                    value={formValues.username}
                    disabled={!supported || isBusy}
                    onChange={(e) =>
                      setFormValues((prev) => ({ ...prev, username: e.target.value }))
                    }
                    className="w-full h-11 sm:h-9 px-3 text-base sm:text-xs rounded-xl border border-border bg-muted/50 text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  />
                </div>
                <div className="space-y-1">
                  <label
                    htmlFor="proxy-manual-password"
                    className="text-[11px] font-medium text-muted-foreground block"
                  >
                    {t("network.manual.password", "Password (optional)")}
                  </label>
                  <input
                    id="proxy-manual-password"
                    type="password"
                    value={formValues.password}
                    disabled={!supported || isBusy}
                    onChange={(e) =>
                      setFormValues((prev) => ({ ...prev, password: e.target.value }))
                    }
                    className="w-full h-11 sm:h-9 px-3 text-base sm:text-xs rounded-xl border border-border bg-muted/50 text-foreground focus:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  />
                </div>
              </div>
            )}

            <div className="flex flex-col sm:flex-row sm:items-center justify-end gap-2 pt-1">
              <Button
                type="submit"
                disabled={!supported || isBusy || !formValues.host.trim()}
                className="h-11 sm:h-9 px-4 rounded-lg text-xs font-semibold bg-[#0b57d0] hover:bg-[#0842a0] dark:bg-[#a8c7fa] dark:hover:bg-[#7cacf8] dark:text-[#003258] text-white cursor-pointer"
              >
                {busyAction === "manual" ? (
                  <Loader2 weight="bold" className="h-3.5 w-3.5 animate-spin mr-1.5" />
                ) : (
                  <CheckCircle2 weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
                )}
                {t("network.actions.testAndSave", "Test & Save Proxy")}
              </Button>
            </div>
          </form>
        )}
      </div>
    </div>
  );
}
