import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const invokeMock = vi.fn().mockResolvedValue(undefined);
const isNativeMtprotoAvailableMock = vi.fn().mockResolvedValue(true);
const getMtprotoBackendModeMock = vi.fn(() => "rust");
const resolveNativeChannelRefMock = vi.fn().mockResolvedValue({
  channelId: "123456",
  accessHash: "7890",
});
const getSecretMock = vi.fn().mockResolvedValue("123456");
const getActiveNativeCredentialsMock = vi.fn(() => ({
  apiId: 42,
  sessionString: "sess",
  proxySettings: { enabled: false, proxyType: "direct", host: "", port: 0 },
}));

vi.mock("@tauri-apps/api/core", () => ({
  invoke: (...args: unknown[]) => invokeMock(...args),
}));

vi.mock("../../telegram/nativeBackend", () => ({
  getMtprotoBackendMode: () => getMtprotoBackendModeMock(),
  isNativeMtprotoAvailable: () => isNativeMtprotoAvailableMock(),
}));

vi.mock("../../telegram/rpcClient", () => ({
  resolveNativeChannelRef: (...args: unknown[]) => resolveNativeChannelRefMock(...args),
}));

vi.mock("../../secure/vault", () => ({
  channelIdKey: (phone: string) => `ch_${phone}`,
  VAULT_KEY_CHANNEL_ID: "ch_default",
  getSecret: (...args: unknown[]) => getSecretMock(...args),
}));

vi.mock("../../telegram/sessionState", () => ({
  getActiveNativeCredentials: () => getActiveNativeCredentialsMock(),
  registerClientTeardownListener: () => () => {},
  registerNativeCredentialsChangeListener: () => () => {},
}));

import { useAuthStore } from "../../../stores/authStore";
import { useFileStore } from "../../../stores/fileStore";
import { useEncryptionStore } from "../../secure/e2ee";
import {
  clearNativeWebdavCatalog,
  flushNativeWebdavCatalogSync,
  resetNativeWebdavCatalogSyncForTests,
  setWebdavCatalogSyncActive,
  startNativeWebdavCatalogSync,
} from "../nativeCatalogSync";

describe("nativeCatalogSync", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    invokeMock.mockClear();
    isNativeMtprotoAvailableMock.mockResolvedValue(true);
    getMtprotoBackendModeMock.mockReturnValue("rust");
    useAuthStore.setState({
      isAuthenticated: true,
      phoneNumber: "+15550001111",
      activeAccountId: "+15550001111",
      sessionString: "sess",
    });
    useEncryptionStore.setState({ masterKey: null });
    useFileStore.setState({
      indexLoadState: "ready",
      bootstrapComplete: true,
      files: [
        {
          id: "f1",
          name: "doc.pdf",
          folderPath: "Docs/",
          mime: "application/pdf",
          size: 1234,
          messageId: 77,
          channelId: "123456",
          uploadedAt: 1_700_000_000_000,
        },
      ],
    });
  });

  afterEach(() => {
    resetNativeWebdavCatalogSyncForTests();
    vi.unstubAllGlobals();
  });

  it("stays dormant when WebDAV is disabled", async () => {
    startNativeWebdavCatalogSync();
    await flushNativeWebdavCatalogSync();
    expect(invokeMock).not.toHaveBeenCalled();
  });

  it("pushes normalized catalog snapshot when active in pure-Rust mode and clears on disable", async () => {
    startNativeWebdavCatalogSync();
    setWebdavCatalogSyncActive(true);
    await vi.waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith(
        "webdav_sync_catalog",
        expect.objectContaining({
          snapshot: expect.objectContaining({
            apiId: 42,
            channelId: "123456",
            accessHash: "7890",
            e2eeKeyB64: null,
            files: [
              expect.objectContaining({
                id: "f1",
                name: "doc.pdf",
                folderPath: "/Docs",
                size: 1234,
                plainSize: 1234,
                messageId: 77,
                encrypted: false,
              }),
            ],
          }),
        })
      );
    });

    invokeMock.mockClear();
    await flushNativeWebdavCatalogSync();
    expect(invokeMock).not.toHaveBeenCalled();

    setWebdavCatalogSyncActive(false);
    await vi.waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("webdav_clear_catalog");
    });
  });

  it("clears the Rust catalog when switching to GramJS fallback mode", async () => {
    startNativeWebdavCatalogSync();
    setWebdavCatalogSyncActive(true);
    await vi.waitFor(() => {
      expect(invokeMock).toHaveBeenCalledWith("webdav_sync_catalog", expect.anything());
    });

    invokeMock.mockClear();
    getMtprotoBackendModeMock.mockReturnValue("gramjs");
    await flushNativeWebdavCatalogSync();
    expect(invokeMock).toHaveBeenCalledWith("webdav_clear_catalog");
    await clearNativeWebdavCatalog();
  });
});
