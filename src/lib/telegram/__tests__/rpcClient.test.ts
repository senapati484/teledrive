import { beforeEach, describe, expect, it, vi } from "vitest";

const { nativeMock, gramClientMock } = vi.hoisted(() => ({
  nativeMock: {
    active: false,
    listChannelsNative: vi.fn(),
    sendTextMessageNative: vi.fn(),
    pinMessageNative: vi.fn(),
    authLogOutNative: vi.fn(),
    cache: new Map<string, { channelId: string; accessHash: string }>(),
  },
  gramClientMock: {
    connected: true,
    getDialogs: vi.fn(),
    getEntity: vi.fn(),
    getInputEntity: vi.fn(),
    getMessages: vi.fn(),
    sendMessage: vi.fn(),
    editMessage: vi.fn(),
    deleteMessages: vi.fn(),
    invoke: vi.fn(),
  },
}));

vi.mock("../sessionState", () => ({
  getActiveNativeCredentials: () =>
    nativeMock.active
      ? {
          apiId: 123,
          sessionString: "1AAA",
          proxySettings: {
            enabled: false,
            proxyType: "direct",
            host: "",
            port: 443,
            secret: "",
            username: "",
            password: "",
          },
        }
      : null,
}));

vi.mock("../client", () => ({
  getClient: () => gramClientMock,
  getActiveNativeCredentials: () =>
    nativeMock.active
      ? {
          apiId: 123,
          sessionString: "1AAA",
          proxySettings: {
            enabled: false,
            proxyType: "direct",
            host: "",
            port: 443,
            secret: "",
            username: "",
            password: "",
          },
        }
      : null,
}));

vi.mock("../nativeBackend", () => ({
  getMtprotoBackendMode: () => (nativeMock.active ? "rust" : "gramjs"),
  isNativeMtprotoAvailable: async () => nativeMock.active,
  listChannelsNative: (...args: any[]) => nativeMock.listChannelsNative(...args),
  createChannelNative: vi.fn(),
  resolveChannelNative: vi.fn(),
  getMessagesNative: vi.fn(),
  getHistoryNative: vi.fn(),
  searchMessagesNative: vi.fn(),
  sendTextMessageNative: (...args: any[]) => nativeMock.sendTextMessageNative(...args),
  editTextMessageNative: vi.fn(),
  deleteMessagesNative: vi.fn(),
  pinMessageNative: (...args: any[]) => nativeMock.pinMessageNative(...args),
  authLogOutNative: (...args: any[]) => nativeMock.authLogOutNative(...args),
  cacheNativeChannelRef: (info: { channelId: string; accessHash: string }) => {
    nativeMock.cache.set(`-100${info.channelId.replace(/^-100|-/, "")}`, {
      channelId: info.channelId,
      accessHash: info.accessHash,
    });
  },
  getCachedNativeChannelRef: (id: string) =>
    nativeMock.cache.get(`-100${String(id).replace(/^-100|-/, "")}`) ?? null,
  clearNativeChannelRefCache: () => nativeMock.cache.clear(),
}));

import {
  normalizeGramJsMessage,
  rpcListChannels,
  rpcLogOut,
  rpcPinMessage,
  rpcSendTextMessage,
} from "../rpcClient";

beforeEach(() => {
  vi.clearAllMocks();
  nativeMock.active = false;
  nativeMock.cache.clear();
});

describe("rpcClient", () => {
  it("normalizes GramJS messages and drops empty/invalid placeholders", () => {
    expect(normalizeGramJsMessage(null)).toBeNull();
    expect(normalizeGramJsMessage({ id: 1, className: "MessageEmpty" })).toBeNull();
    const docMsg = normalizeGramJsMessage({
      id: 42,
      date: 1700000000,
      message: "teledrive_file:test",
      groupedId: BigInt("9007199254740993"),
      media: {
        document: {
          mimeType: "image/heic",
          size: 2892615,
          thumbs: [{}],
          attributes: [{ className: "DocumentAttributeFilename", fileName: "IMG_0159.HEIC" }],
        },
      },
    });
    expect(docMsg).toEqual({
      id: 42,
      date: 1700000000,
      text: "teledrive_file:test",
      message: "teledrive_file:test",
      groupedId: "9007199254740993",
      hasMedia: true,
      mediaKind: "document",
      fileName: "IMG_0159.HEIC",
      mimeType: "image/heic",
      size: 2892615,
      hasThumb: true,
    });
  });

  it("routes all RPCs through native Rust with stringified 64-bit ChannelRef when active", async () => {
    nativeMock.active = true;
    nativeMock.listChannelsNative.mockResolvedValueOnce([
      {
        channelId: "4372075300",
        accessHash: "9007199254740993",
        title: "TeleDrive Storage",
        username: null,
        isCreator: true,
        isBroadcast: true,
        isMegagroup: false,
      },
    ]);
    nativeMock.sendTextMessageNative.mockResolvedValueOnce({ id: 99, date: 1700000001 });
    nativeMock.pinMessageNative.mockResolvedValueOnce(undefined);
    nativeMock.authLogOutNative.mockResolvedValueOnce("dG9r");

    const channels = await rpcListChannels(0);
    expect(channels[0].channelId).toBe("-1004372075300");

    const sent = await rpcSendTextMessage("-1004372075300", "hello", { silent: true });
    expect(sent).toEqual({ id: 99, date: 1700000001 });
    expect(nativeMock.sendTextMessageNative).toHaveBeenCalledWith(
      expect.any(Object),
      { channelId: "4372075300", accessHash: "9007199254740993" },
      "hello",
      true
    );

    await rpcPinMessage("-1004372075300", 99, { unpin: false });
    expect(nativeMock.pinMessageNative).toHaveBeenCalledWith(
      expect.any(Object),
      { channelId: "4372075300", accessHash: "9007199254740993" },
      99,
      false
    );

    await expect(rpcLogOut()).resolves.toBe("dG9r");
    expect(gramClientMock.invoke).not.toHaveBeenCalled();
  });

  it("falls back cleanly to GramJS when native mode is inactive", async () => {
    gramClientMock.getInputEntity.mockResolvedValueOnce({ peer: "ch" });
    gramClientMock.sendMessage.mockResolvedValueOnce({ id: 12, date: 100 });
    const sent = await rpcSendTextMessage("-100123", "hi", { silent: true });
    expect(sent).toEqual({ id: 12, date: 100 });
    expect(nativeMock.sendTextMessageNative).not.toHaveBeenCalled();
  });
});
