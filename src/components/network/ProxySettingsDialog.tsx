import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import type { ProxySettings } from "@/lib/telegram/proxy";
import ProxySettingsPanel from "./ProxySettingsPanel";

interface ProxySettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onApplied?: (settings: ProxySettings) => void;
}

export function ProxySettingsDialog({
  open,
  onOpenChange,
  onApplied,
}: ProxySettingsDialogProps) {
  const { t } = useTranslation("settings");

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>{t("network.dialogTitle", "Telegram Proxy Setup")}</DialogTitle>
          <DialogDescription>
            {t(
              "network.description",
              "Configure an MTProto, SOCKS5, or HTTP proxy when Telegram direct connections are restricted in your region."
            )}
          </DialogDescription>
        </DialogHeader>

        <ProxySettingsPanel
          compact
          onApplied={(settings) => {
            onApplied?.(settings);
            onOpenChange(false);
          }}
        />
      </DialogContent>
    </Dialog>
  );
}
