import { invoke } from "@tauri-apps/api/core";
import { isMobilePlatform } from "../platform";
import { isTauriRuntime } from "../runtime/bridge";

export interface WebdavSettingsStatus {
  enabled: boolean;
  running: boolean;
  port: number;
  username: string;
  password: string;
  url: string;
  error: string | null;
  mountPoint?: string;
  autoMount?: boolean;
}

export interface WebdavMountStatus {
  mounted: boolean;
  mountPoint: string | null;
  error: string | null;
  winfspInstalled: boolean;
}

export function isWebdavSupported(): boolean {
  return isTauriRuntime() && !isMobilePlatform();
}

const UNSUPPORTED: WebdavSettingsStatus = {
  enabled: false,
  running: false,
  port: 8747,
  username: "teledrive",
  password: "",
  url: "",
  error: null,
  mountPoint: "Z:",
  autoMount: false,
};

export async function getWebdavSettings(): Promise<WebdavSettingsStatus> {
  if (!isWebdavSupported()) return { ...UNSUPPORTED };
  return invoke<WebdavSettingsStatus>("get_webdav_settings");
}

export async function setWebdavSettings(input: {
  enabled: boolean;
  port: number;
  username: string;
  password: string;
  mountPoint?: string;
  autoMount?: boolean;
}): Promise<WebdavSettingsStatus> {
  if (!isWebdavSupported()) return { ...UNSUPPORTED };
  return invoke<WebdavSettingsStatus>("set_webdav_settings", {
    enabled: input.enabled,
    port: input.port,
    username: input.username,
    password: input.password,
    mountPoint: input.mountPoint,
    autoMount: input.autoMount,
  });
}

export async function regenerateWebdavPassword(): Promise<WebdavSettingsStatus> {
  if (!isWebdavSupported()) return { ...UNSUPPORTED };
  return invoke<WebdavSettingsStatus>("regenerate_webdav_password");
}

export async function startWebdavMount(mountPoint?: string): Promise<WebdavMountStatus> {
  if (!isWebdavSupported()) {
    return { mounted: false, mountPoint: null, error: "Unsupported platform", winfspInstalled: false };
  }
  return invoke<WebdavMountStatus>("start_webdav_mount", { mountPoint });
}

export async function stopWebdavMount(): Promise<WebdavMountStatus> {
  if (!isWebdavSupported()) {
    return { mounted: false, mountPoint: null, error: null, winfspInstalled: false };
  }
  return invoke<WebdavMountStatus>("stop_webdav_mount");
}

export async function getMountStatus(): Promise<WebdavMountStatus> {
  if (!isWebdavSupported()) {
    return { mounted: false, mountPoint: null, error: null, winfspInstalled: false };
  }
  return invoke<WebdavMountStatus>("get_mount_status");
}
