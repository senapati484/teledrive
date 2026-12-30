import { Component, ErrorInfo, ReactNode } from "react";
import { logger } from "@/lib/logger";
import {
  ArrowClockwise,
  Check,
  CloudWarning,
  Copy,
} from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import i18n from "@/i18n";

interface Props {
  children?: ReactNode;
}

interface State {
  hasError: boolean;
  error: Error | null;
  copied: boolean;
}

export class ErrorBoundary extends Component<Props, State> {
  public state: State = {
    hasError: false,
    error: null,
    copied: false,
  };

  public static getDerivedStateFromError(error: Error): State {
    return { hasError: true, error, copied: false };
  }

  public componentDidCatch(error: Error, errorInfo: ErrorInfo) {
    logger.error("Uncaught error caught by ErrorBoundary:", error, errorInfo);
  }

  private handleCopyDetails = () => {
    const details = this.state.error
      ? `${this.state.error.name}: ${this.state.error.message}\n${this.state.error.stack ?? ""}`.trim()
      : "Unknown error";
    if (navigator.clipboard?.writeText) {
      void navigator.clipboard.writeText(details).then(() => {
        this.setState({ copied: true });
        setTimeout(() => this.setState({ copied: false }), 2000);
      });
    }
  };

  public render() {
    if (this.state.hasError) {
      const errorText = this.state.error
        ? `${this.state.error.name}: ${this.state.error.message}`
        : null;

      return (
        <div className="flex min-h-[100dvh] w-screen flex-col items-center justify-center bg-background text-foreground p-6 text-center select-none">
          <div className="w-full max-w-[420px] rounded-3xl bg-card border border-border/80 px-7 py-9 shadow-[0_12px_36px_-8px_rgba(15,23,42,0.1)] dark:shadow-[0_18px_48px_-8px_rgba(0,0,0,0.65)] flex flex-col items-center">
            {/* Concentric Quiet Vault emblem */}
            <div className="relative flex h-28 w-28 items-center justify-center mb-6">
              <span
                aria-hidden="true"
                className="absolute inset-0 rounded-full border border-dashed border-primary/25 dark:border-primary/20"
              />
              <span
                aria-hidden="true"
                className="absolute inset-3 rounded-full bg-primary/[0.06] dark:bg-primary/[0.09] border border-primary/15 dark:border-primary/20"
              />
              <div className="relative flex h-16 w-16 items-center justify-center rounded-2xl bg-card border border-border shadow-sm">
                <CloudWarning weight="duotone" className="h-8 w-8 text-primary" />
              </div>
            </div>

            <h2 className="text-xl font-semibold tracking-tight text-foreground mb-2">
              {i18n.t("drive:errorBoundary.title")}
            </h2>
            <p className="text-sm text-muted-foreground max-w-[320px] mb-6 leading-relaxed">
              {i18n.t("drive:errorBoundary.description")}
            </p>

            <div className="flex flex-wrap items-center justify-center gap-2.5">
              <Button
                onClick={() => window.location.reload()}
                className="rounded-full h-10 bg-primary hover:bg-primary/90 font-semibold px-5 text-sm gap-2 shadow-sm text-primary-foreground transition-colors duration-150 cursor-pointer"
              >
                <ArrowClockwise weight="bold" className="h-4 w-4" />
                {i18n.t("drive:errorBoundary.reload")}
              </Button>
              {errorText && (
                <Button
                  variant="outline"
                  onClick={this.handleCopyDetails}
                  className="rounded-full h-10 px-4 text-sm font-medium gap-1.5 cursor-pointer"
                >
                  {this.state.copied ? (
                    <Check weight="bold" className="h-4 w-4 text-emerald-600 dark:text-emerald-400" />
                  ) : (
                    <Copy weight="duotone" className="h-4 w-4" />
                  )}
                  {this.state.copied ? "Copied" : "Copy details"}
                </Button>
              )}
            </div>

            {errorText && (
              <details className="w-full mt-6 text-left group">
                <summary className="text-xs font-medium text-muted-foreground hover:text-foreground cursor-pointer select-none text-center transition-colors">
                  Technical details
                </summary>
                <pre className="mt-2.5 max-h-28 overflow-auto rounded-xl bg-muted border border-border/70 p-3 text-[11px] font-mono text-muted-foreground whitespace-pre-wrap break-words select-text">
                  {this.state.error?.stack
                    ? `${errorText}\n${this.state.error.stack}`
                    : errorText}
                </pre>
              </details>
            )}
          </div>
          <p className="mt-4 text-xs text-muted-foreground/80">
            Your files in Telegram are safe and untouched.
          </p>
        </div>
      );
    }

    return this.props.children;
  }
}
