import { useEffect, useState } from "react";
import { Check, Cpu, Gauge, Info, Lightning } from "@phosphor-icons/react";
import { useTranslation } from "react-i18next";
import { toast } from "sonner";
import ProxySettingsPanel from "@/components/network/ProxySettingsPanel";
import { Button } from "@/components/ui/button";
import { getActiveNativeCredentials } from "@/lib/telegram/sessionState";
import {
  HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH,
  isNativeMtprotoAvailable,
  isPureRustBootEnabled,
  runNativeSmokeTest,
  setPureRustBootEnabled,
} from "@/lib/telegram/nativeBackend";
import { cn } from "@/lib/utils";
import { useUIStore, type UploadConcurrencyMode } from "@/stores/uiStore";

const UPLOAD_MODES: { value: UploadConcurrencyMode; labelKey: string; descKey: string; fallbackLabel: string; fallbackDesc: string }[] = [
  {
    value: "conservative",
    labelKey: "network.parallelUploads.conservative.label",
    descKey: "network.parallelUploads.conservative.description",
    fallbackLabel: "Conservative",
    fallbackDesc: "1 large / 2 small · 2 chunks · 1 connection",
  },
  {
    value: "balanced",
    labelKey: "network.parallelUploads.balanced.label",
    descKey: "network.parallelUploads.balanced.description",
    fallbackLabel: "Balanced",
    fallbackDesc: "1 large / 4 small · 4 chunks · 2 connections (Default)",
  },
  {
    value: "fast",
    labelKey: "network.parallelUploads.fast.label",
    descKey: "network.parallelUploads.fast.description",
    fallbackLabel: "Fast",
    fallbackDesc: "2 large / 6 small · 8 chunks · 4 connections",
  },
];

export default function NetworkSection() {
  const { t } = useTranslation("settings");
  const uploadConcurrencyMode = useUIStore((s) => s.uploadConcurrencyMode);
  const setUploadConcurrencyMode = useUIStore((s) => s.setUploadConcurrencyMode);
  const [nativeAvailable, setNativeAvailable] = useState<boolean | null>(null);
  const [pureRustEnabled, setPureRustEnabled] = useState<boolean>(() =>
    isPureRustBootEnabled()
  );
  const [initialPureRust] = useState<boolean>(() => isPureRustBootEnabled());
  const [testingNative, setTestingNative] = useState(false);

  useEffect(() => {
    let active = true;
    void isNativeMtprotoAvailable().then((ok) => {
      if (active) setNativeAvailable(ok);
    });
    return () => {
      active = false;
    };
  }, []);

  const restartPending = pureRustEnabled !== initialPureRust;
  const activePureRustSession =
    Boolean(nativeAvailable) &&
    initialPureRust &&
    pureRustEnabled &&
    Boolean(getActiveNativeCredentials());

  const handleTogglePureRust = () => {
    const next = !pureRustEnabled;
    setPureRustBootEnabled(next);
    setPureRustEnabled(next);
    toast.info(
      next
        ? t(
            "network.nativeEngine.pureRustPendingToast",
            "Pure-Rust (Layer 233) enabled. Reload TeleDrive to switch engines cleanly."
          )
        : t(
            "network.nativeEngine.gramJsPendingToast",
            "GramJS (Layer 198) selected. Reload TeleDrive to switch engines cleanly."
          )
    );
  };

  const handleTestNativeEngine = async () => {
    if (!activePureRustSession) {
      toast.info(
        t(
          "network.nativeEngine.layerPausedToast",
          "Enable Pure-Rust mode and reload TeleDrive before testing to avoid Layer 233 vs 198 conflicts."
        )
      );
      return;
    }
    const creds = getActiveNativeCredentials();
    if (!creds) {
      toast.error(t("network.nativeEngine.noSession", "Sign in first to test the native engine."));
      return;
    }
    setTestingNative(true);
    try {
      const res = await runNativeSmokeTest(creds);
      toast.success(
        `Native Rust OK · DC${res.dcId} (${res.route}) · ${res.username ? `@${res.username}` : res.userId} · ${res.latencyMs}ms`
      );
    } catch (err) {
      toast.error(err instanceof Error ? err.message : String(err));
    } finally {
      setTestingNative(false);
    }
  };

  return (
    <div className="space-y-6 select-none">
      <div className="space-y-1">
        <h2 className="text-xl font-semibold tracking-tight text-foreground">
          {t("network.title", "Network & Proxy")}
        </h2>
        <p className="text-sm text-muted-foreground">
          {t(
            "network.description",
            "Configure an MTProto, SOCKS5, or HTTP proxy when Telegram direct connections are restricted in your region."
          )}
        </p>
      </div>

      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card shadow-xs space-y-4">
        <div className="flex items-start gap-3">
          <div className="h-9 w-9 rounded-xl bg-[#0B57D0]/10 dark:bg-[#8ab4f8]/10 text-primary flex items-center justify-center shrink-0 mt-0.5">
            <Gauge weight="duotone" className="h-4.5 w-4.5" />
          </div>
          <div className="space-y-0.5">
            <h3 className="text-sm font-semibold text-foreground">
              {t("network.parallelUploads.title", "Parallel Uploads")}
            </h3>
            <p className="text-xs text-muted-foreground">
              {t(
                "network.parallelUploads.description",
                "Balance upload speed against Telegram rate limits. Adaptive FLOOD_WAIT backoff stays active in all modes."
              )}
            </p>
          </div>
        </div>

        <div
          role="radiogroup"
          aria-label={t("network.parallelUploads.title", "Parallel Uploads")}
          className="grid grid-cols-1 sm:grid-cols-3 gap-2.5"
        >
          {UPLOAD_MODES.map((opt) => {
            const active = uploadConcurrencyMode === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                role="radio"
                aria-checked={active}
                onClick={() => setUploadConcurrencyMode(opt.value)}
                className={cn(
                  "p-3.5 rounded-xl border text-left transition-all duration-150 cursor-pointer focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[#0B57D0]/50 dark:focus-visible:ring-[#8ab4f8]/50 focus-visible:ring-offset-2 focus-visible:ring-offset-card",
                  active
                    ? "border-[#0B57D0] bg-[#E8F0FE]/40 dark:bg-[#0B57D0]/15 dark:border-[#8ab4f8] shadow-xs"
                    : "border-slate-200/80 dark:border-white/[0.08] bg-slate-50/40 dark:bg-white/[0.02] hover:border-slate-300 dark:hover:border-white/[0.15]"
                )}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className={cn("text-xs font-semibold", active ? "text-accent-foreground" : "text-foreground")}>
                    {t(opt.labelKey, opt.fallbackLabel)}
                  </span>
                  <span
                    className={cn(
                      "h-4 w-4 rounded-full flex items-center justify-center shrink-0 transition-colors",
                      active
                        ? "bg-primary text-primary-foreground"
                        : "border border-slate-300 dark:border-white/[0.12]"
                    )}
                  >
                    {active && <Check weight="bold" className="h-2.5 w-2.5" />}
                  </span>
                </div>
                <div className="text-[11px] text-muted-foreground mt-1 tabular-nums leading-relaxed">
                  {t(opt.descKey, opt.fallbackDesc)}
                </div>
              </button>
            );
          })}
        </div>
      </div>

      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card shadow-xs space-y-4">
        <div className="flex items-start justify-between gap-4">
          <div className="flex items-start gap-3 min-w-0">
            <div className="h-9 w-9 rounded-xl bg-amber-500/10 text-amber-600 dark:text-amber-400 flex items-center justify-center shrink-0 mt-0.5">
              <Cpu weight="duotone" className="h-4.5 w-4.5" />
            </div>
            <div className="space-y-0.5 min-w-0">
              <div className="flex items-center gap-2 flex-wrap">
                <h3 className="text-sm font-semibold text-foreground">
                  {t("network.nativeEngine.pureRustTitle", "Pure-Rust MTProto Engine (Preview)")}
                </h3>
                <span className="text-[10px] font-semibold uppercase tracking-wide px-1.5 py-0.5 rounded-md bg-muted text-muted-foreground">
                  {nativeAvailable === false
                    ? "Flag Required"
                    : nativeAvailable === null
                      ? "Checking"
                      : restartPending
                        ? "Reload Required"
                        : activePureRustSession
                          ? "Active · Layer 233"
                          : "Available · Layer 233"}
                </span>
              </div>
              <p className="text-xs text-muted-foreground leading-relaxed">
                {nativeAvailable === false
                  ? t(
                      "network.nativeEngine.unavailable",
                      "Launch with `npm run tauri dev -- --features native-mtproto` to enable the native Rust MTProto engine."
                    )
                  : t(
                      "network.nativeEngine.pureRustDesc",
                      "Runs the entire session on native Rust (grammers, Layer 233) with zero GramJS loaded after reload, avoiding Layer 233 vs 198 auth key conflicts."
                    )}
                {HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH && nativeAvailable && (
                  <span className="block mt-1 text-[11px] text-muted-foreground/85">
                    {t(
                      "network.nativeEngine.hybridDisabledNote",
                      "Hybrid mode stays disabled so GramJS (Layer 198) and Rust (Layer 233) never share an auth key."
                    )}
                  </span>
                )}
              </p>
            </div>
          </div>

          <button
            type="button"
            role="switch"
            aria-checked={pureRustEnabled && Boolean(nativeAvailable)}
            aria-label={t("network.nativeEngine.pureRustTitle", "Pure-Rust MTProto Engine (Preview)")}
            disabled={!nativeAvailable}
            onClick={handleTogglePureRust}
            className={cn(
              "relative inline-flex h-6 w-11 shrink-0 cursor-pointer rounded-full border-2 border-transparent transition-colors duration-200 disabled:opacity-50 disabled:cursor-not-allowed",
              pureRustEnabled && nativeAvailable
                ? "bg-primary"
                : "bg-slate-300 dark:bg-white/20"
            )}
          >
            <span
              className={cn(
                "pointer-events-none inline-block h-5 w-5 transform rounded-full bg-white shadow-sm transition duration-200",
                pureRustEnabled && nativeAvailable
                  ? "translate-x-5 dark:bg-[#003258]"
                  : "translate-x-0"
              )}
            />
          </button>
        </div>

        {(restartPending || activePureRustSession) && (
          <div className="flex flex-wrap items-center justify-between gap-3 pt-1">
            {restartPending ? (
              <p className="text-[11px] text-amber-700 dark:text-amber-300">
                {t(
                  "network.nativeEngine.reloadHint",
                  "Reload required so TeleDrive boots cleanly on the selected MTProto engine."
                )}
              </p>
            ) : (
              <span />
            )}
            <div className="flex items-center gap-2 ml-auto">
              {restartPending && (
                <Button
                  type="button"
                  size="sm"
                  onClick={() => window.location.reload()}
                  className="rounded-xl text-xs"
                >
                  {t("network.nativeEngine.reloadButton", "Reload App")}
                </Button>
              )}
              {activePureRustSession && (
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={testingNative}
                  onClick={() => void handleTestNativeEngine()}
                  className="rounded-xl text-xs"
                >
                  <Lightning weight="duotone" className="h-3.5 w-3.5 mr-1.5" />
                  {testingNative
                    ? t("network.nativeEngine.testing", "Testing…")
                    : t("network.nativeEngine.testButton", "Test Rust Connection")}
                </Button>
              )}
            </div>
          </div>
        )}
      </div>

      <div className="p-5 sm:p-6 border border-border rounded-2xl bg-card shadow-xs animate-fade-in">
        <ProxySettingsPanel />
      </div>

      <div className="p-4 rounded-2xl border border-border/70 bg-muted/60 text-xs text-muted-foreground leading-relaxed flex items-start gap-3">
        <Info weight="duotone" className="h-4.5 w-4.5 text-primary shrink-0 mt-0.5" />
        <p>
          {t(
            "network.autoFallbackNote",
            "When no custom proxy is set, TeleDrive automatically falls back between Telegram WebSocket, direct MTProto TCP, and system SOCKS5/HTTP proxies."
          )}
        </p>
      </div>
    </div>
  );
}
