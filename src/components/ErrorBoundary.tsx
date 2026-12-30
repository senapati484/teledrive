import { Component, ErrorInfo, ReactNode } from "react";
import { logger } from "@/lib/logger";
import { ArrowCounterClockwise as RotateCcw, WarningCircle as AlertCircle } from "@phosphor-icons/react";
import { Button } from "@/components/ui/button";
import i18n from "@/i18n";

interface Props {
  children?: ReactNode;
}

interface State {
  hasError: boolean;
  error: Error | null;
}

export class ErrorBoundary extends Component<Props, State> {
  public state: State = {
    hasError: false,
    error: null,
  };

  public static getDerivedStateFromError(error: Error): State {
    return { hasError: true, error };
  }

  public componentDidCatch(error: Error, errorInfo: ErrorInfo) {
    logger.error("Uncaught error caught by ErrorBoundary:", error, errorInfo);
  }

  public render() {
    if (this.state.hasError) {
      return (
        <div className="flex h-screen w-screen flex-col items-center justify-center bg-background text-foreground p-6 text-center select-none">
          <div className="mb-6 flex h-20 w-20 items-center justify-center rounded-2xl bg-card border border-border shadow-sm">
            <AlertCircle weight="duotone" className="h-10 w-10 text-primary" />
          </div>
          <h2 className="text-xl font-semibold text-foreground mb-2">{i18n.t("drive:errorBoundary.title")}</h2>
          <p className="text-sm text-muted-foreground max-w-sm mb-6 leading-relaxed">
            {i18n.t("drive:errorBoundary.description")}
          </p>
          <Button
            onClick={() => window.location.reload()}
            className="rounded-xl bg-primary hover:bg-primary/90 font-semibold px-6 py-2.5 text-sm gap-2 shadow-sm text-primary-foreground transition-colors duration-200 cursor-pointer"
          >
            <RotateCcw weight="bold" className="h-4 w-4" />
            {i18n.t("drive:errorBoundary.reload")}
          </Button>
        </div>
      );
    }

    return this.props.children;
  }
}
