/**
 * Unified Telegram RPC facade (Phase 2 M4b).
 *
 * Routes channel, dialog, history, search, message, pin, and logout calls
 * either 100% through native Rust `grammers-client` (TL Layer 233) OR 100%
 * through GramJS (TL Layer 198) so a single `auth_key` never mixes TL Layers.
 *
 * Callers (`channelManager`, `logout`, `backup/history`, `backup/snapshot`,
 * and next `indexQueue`, `metadataStore`, `recovery`) no longer import
 * `Api` or `utils` from `"telegram"` directly.
 */

import { getActiveNativeCredentials } from "./sessionState";
import { canonicalChannelId } from "./peerId";
import {
  authLogOutNative,
  cacheNativeChannelRef,
  clearNativeChannelRefCache,
  createChannelNative,
  deleteMessagesNative,
  editTextMessageNative,
  getCachedNativeChannelRef,
  getHistoryNative,
  getMessagesNative,
  getMtprotoBackendMode,
  isNativeMtprotoAvailable,
  listChannelsNative,
  pinMessageNative,
  resolveChannelNative,
  resolveUsernameNative,
  searchMessagesNative,
  sendTextMessageNative,
  type NativeChannelInfo,
  type NativeChannelRef,
  type NativeCredentials,
  type NativeMessageFilter,
  type NativeMessageMeta,
} from "./nativeBackend";

export interface TelegramMessageRecord {
  id: number;
  date: number;
  text: string;
  message: string;
  groupedId?: string | null;
  hasMedia: boolean;
  mediaKind?: string | null;
  fileName?: string | null;
  mimeType?: string | null;
  size?: number | null;
  hasThumb: boolean;
}

export interface TelegramChannelRecord {
  channelId: string;
  title: string;
  username?: string | null;
  isCreator: boolean;
  canPost: boolean;
  isBroadcast: boolean;
  isMegagroup: boolean;
}

function getSafeNativeCredentials(): NativeCredentials | null {
  try {
    return getActiveNativeCredentials();
  } catch {
    return null;
  }
}

let loadedClientModule: typeof import("./client") | null = null;
let clientModulePromise: Promise<typeof import("./client")> | null = null;

async function loadClientModule() {
  if (getMtprotoBackendMode() === "rust") {
    throw new Error("Native Pure-Rust MTProto session is unavailable. Please sign in or retry connection.");
  }
  if (loadedClientModule) return loadedClientModule;
  if (!clientModulePromise) {
    clientModulePromise = import("./client").then((m) => {
      loadedClientModule = m;
      return m;
    });
  }
  return clientModulePromise;
}

export async function getActiveNativeContext(): Promise<NativeCredentials | null> {
  if (getMtprotoBackendMode() !== "rust") return null;
  if (!(await isNativeMtprotoAvailable())) return null;
  return getSafeNativeCredentials();
}

export function normalizeGramJsMessage(msg: any): TelegramMessageRecord | null {
  if (!msg) return null;
  if (
    msg.className === "MessageEmpty" ||
    msg._ === "messageEmpty" ||
    msg.empty === true
  ) {
    return null;
  }
  const id = Number(msg.id);
  if (!Number.isFinite(id) || id <= 0) return null;
  const text = String(msg.text ?? msg.message ?? "");
  const doc = msg.media?.document;
  const photo = msg.media?.photo;
  let mediaKind: string | null = null;
  let fileName: string | null = null;
  let mimeType: string | null = null;
  let size: number | null = null;
  let hasThumb = false;

  if (doc) {
    mediaKind = "document";
    mimeType = typeof doc.mimeType === "string" ? doc.mimeType : null;
    size = doc.size != null ? Number(doc.size) : null;
    hasThumb = Array.isArray(doc.thumbs) && doc.thumbs.length > 0;
    const attrs = Array.isArray(doc.attributes) ? doc.attributes : [];
    const nameAttr = attrs.find(
      (a: any) => a?.className === "DocumentAttributeFilename" || typeof a?.fileName === "string"
    );
    if (nameAttr?.fileName) fileName = String(nameAttr.fileName);
  } else if (photo) {
    mediaKind = "photo";
    mimeType = "image/jpeg";
    hasThumb = Array.isArray(photo.sizes) && photo.sizes.length > 0;
  } else if (msg.media) {
    mediaKind = "other";
  }

  return {
    id,
    date: Number(msg.date) || 0,
    text,
    message: text,
    groupedId: msg.groupedId != null ? String(msg.groupedId) : null,
    hasMedia: Boolean(msg.media),
    mediaKind,
    fileName,
    mimeType,
    size,
    hasThumb,
  };
}

function fromNativeMessage(m: NativeMessageMeta): TelegramMessageRecord {
  return {
    id: m.id,
    date: m.date,
    text: m.text,
    message: m.text,
    groupedId: m.groupedId ?? null,
    hasMedia: m.hasMedia,
    mediaKind: m.mediaKind ?? null,
    fileName: m.fileName ?? null,
    mimeType: m.mimeType ?? null,
    size: m.size ?? null,
    hasThumb: m.hasThumb,
  };
}

function fromNativeChannel(ch: NativeChannelInfo): TelegramChannelRecord {
  cacheNativeChannelRef(ch);
  return {
    channelId: canonicalChannelId(ch.channelId),
    title: ch.title || "Untitled Chat",
    username: ch.username ?? null,
    isCreator: ch.isCreator,
    canPost: Boolean(ch.canPost ?? (ch.isCreator || ch.isMegagroup)),
    isBroadcast: ch.isBroadcast,
    isMegagroup: ch.isMegagroup,
  };
}

export async function resolveNativeChannelRef(
  creds: NativeCredentials,
  channelIdOrUsername: string
): Promise<NativeChannelRef> {
  return resolveNativeRef(creds, channelIdOrUsername);
}

async function resolveNativeRef(
  creds: NativeCredentials,
  channelIdOrUsername: string
): Promise<NativeChannelRef> {
  const trimmed = channelIdOrUsername.trim();
  const isNumeric = /^-?\d+$/.test(trimmed);
  if (isNumeric) {
    const cached = getCachedNativeChannelRef(trimmed);
    if (cached) return cached;
  }
  const lower = trimmed.replace(/^@/, "").toLowerCase();
  for (const folder of [0, 1]) {
    const list = await listChannelsNative(creds, 200, folder);
    for (const info of list) {
      cacheNativeChannelRef(info);
      if (isNumeric && canonicalChannelId(info.channelId) === canonicalChannelId(trimmed)) {
        return { channelId: info.channelId, accessHash: info.accessHash };
      }
      if (!isNumeric && info.username && info.username.toLowerCase() === lower) {
        return { channelId: info.channelId, accessHash: info.accessHash };
      }
    }
  }
  if (!isNumeric && lower) {
    const info = await resolveUsernameNative(creds, lower);
    cacheNativeChannelRef(info);
    return { channelId: info.channelId, accessHash: info.accessHash };
  }
  throw new Error(`Channel ${channelIdOrUsername} not found or inaccessible.`);
}

async function loadGramJsApi() {
  const mod = await import("telegram");
  return mod;
}

const gramJsEntityCache = new Map<string, any>();

export function clearRpcPeerCache(): void {
  gramJsEntityCache.clear();
  clearNativeChannelRefCache();
}

async function resolveGramJsPeer(channelIdOrUsername: string): Promise<any> {
  const clientModule = loadedClientModule ?? (await loadClientModule());
  const client = clientModule.getClient();
  const trimmed = channelIdOrUsername.trim();
  const target = /^-?\d+$/.test(trimmed) ? canonicalChannelId(trimmed) : trimmed;
  const cached = gramJsEntityCache.get(target);
  if (cached) return cached;
  if (typeof client.getInputEntity === "function") {
    try {
      const input = await client.getInputEntity(target);
      if (input) return input;
    } catch {
      // Fallback to getEntity below
    }
  }
  const entity = await client.getEntity?.(target);
  return entity ?? target;
}

export async function rpcListChannels(folderId?: number): Promise<TelegramChannelRecord[]> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const list = await listChannelsNative(creds, 200, folderId);
    return list.map(fromNativeChannel);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const dialogs = await client.getDialogs(folderId !== undefined ? { folder: folderId } : {});
  const out: TelegramChannelRecord[] = [];
  for (const dialog of dialogs) {
    if (
      !dialog.isChannel &&
      !dialog.isGroup &&
      dialog.entity?.className !== "Channel" &&
      dialog.entity?.className !== "Chat"
    ) {
      continue;
    }
    if (!dialog.id) continue;
    const entity = dialog.entity as any;
    const idKey = canonicalChannelId(String(dialog.id));
    if (entity) gramJsEntityCache.set(idKey, entity);
    const isCreator = Boolean(entity?.creator);
    const isBroadcast = Boolean(entity?.broadcast);
    const isMegagroup = Boolean(entity?.megagroup);
    out.push({
      channelId: idKey,
      title: dialog.title || "Untitled Chat",
      username: typeof entity?.username === "string" ? entity.username : null,
      isCreator,
      canPost:
        isCreator ||
        Boolean(entity?.adminRights?.postMessages) ||
        Boolean(dialog.isGroup),
      isBroadcast,
      isMegagroup,
    });
  }
  return out;
}

export async function rpcResolveChannel(
  channelIdOrUsername: string
): Promise<TelegramChannelRecord | null> {
  const creds = await getActiveNativeContext();
  if (creds) {
    try {
      const ref = await resolveNativeRef(creds, channelIdOrUsername);
      const info = await resolveChannelNative(creds, ref);
      return fromNativeChannel(info);
    } catch {
      return null;
    }
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const trimmed = channelIdOrUsername.trim();
  const target = /^-?\d+$/.test(trimmed) ? canonicalChannelId(trimmed) : trimmed;
  const peer = await client.getEntity(target);
  if (!peer) return null;
  const { utils } = await loadGramJsApi();
  let peerId: string;
  try {
    peerId = String(utils.getPeerId(peer));
  } catch {
    peerId = String((peer as any)?.id || target);
  }
  const p = peer as any;
  const isCreator = Boolean(p?.creator);
  return {
    channelId: canonicalChannelId(peerId),
    title: String(p?.title ?? "Untitled Chat"),
    username: typeof p?.username === "string" ? p.username : null,
    isCreator,
    canPost: isCreator || Boolean(p?.adminRights?.postMessages),
    isBroadcast: Boolean(p?.broadcast),
    isMegagroup: Boolean(p?.megagroup),
  };
}

export async function rpcCreateChannel(
  title: string,
  about: string,
  megagroup = false
): Promise<TelegramChannelRecord> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const info = await createChannelNative(creds, title, about, megagroup);
    return fromNativeChannel(info);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const { Api, utils } = await loadGramJsApi();
  const result = await client.invoke(
    new Api.channels.CreateChannel({
      title,
      about,
      broadcast: !megagroup,
      megagroup,
    })
  );
  const chats = (result as any).chats || [];
  const channel = chats[0];
  if (!channel) {
    throw new Error("Failed to create storage channel: channel info missing in updates");
  }
  const idStr = canonicalChannelId(utils.getPeerId(channel));
  return {
    channelId: idStr,
    title: String(channel.title ?? title),
    username: typeof channel.username === "string" ? channel.username : null,
    isCreator: true,
    canPost: true,
    isBroadcast: !megagroup,
    isMegagroup: megagroup,
  };
}

export async function rpcGetMessages(
  channelId: string,
  ids: number[]
): Promise<TelegramMessageRecord[]> {
  if (ids.length === 0) return [];
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    const msgs = await getMessagesNative(creds, ref, ids);
    return msgs.map(fromNativeMessage);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  const msgs = await client.getMessages(peer, { ids });
  return (Array.isArray(msgs) ? msgs : [])
    .map(normalizeGramJsMessage)
    .filter((m): m is TelegramMessageRecord => m !== null);
}

export async function rpcGetHistory(
  channelId: string,
  options: { offsetId?: number; limit?: number; minId?: number } = {}
): Promise<TelegramMessageRecord[]> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    const msgs = await getHistoryNative(
      creds,
      ref,
      options.offsetId ?? 0,
      options.limit ?? 100,
      options.minId
    );
    return msgs.map(fromNativeMessage);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  const params: Record<string, any> = { limit: options.limit ?? 100 };
  if (options.offsetId && options.offsetId > 0) params.offsetId = options.offsetId;
  if (options.minId !== undefined) params.minId = options.minId;
  const msgs = await client.getMessages(peer, params);
  return (Array.isArray(msgs) ? msgs : [])
    .map(normalizeGramJsMessage)
    .filter((m): m is TelegramMessageRecord => m !== null);
}

export async function rpcSearchMessages(
  channelId: string,
  options: {
    query?: string;
    filter?: NativeMessageFilter;
    offsetId?: number;
    limit?: number;
    minId?: number;
  } = {}
): Promise<TelegramMessageRecord[]> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    const msgs = await searchMessagesNative(creds, ref, options);
    return msgs.map(fromNativeMessage);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  const params: Record<string, any> = { limit: options.limit ?? 100 };
  if (options.query) params.search = options.query;
  if (options.offsetId && options.offsetId > 0) params.offsetId = options.offsetId;
  if (options.minId !== undefined) params.minId = options.minId;
  if (options.filter === "pinned") {
    const { Api } = await loadGramJsApi();
    params.filter = new Api.InputMessagesFilterPinned();
  } else if (options.filter === "document") {
    const { Api } = await loadGramJsApi();
    params.filter = new Api.InputMessagesFilterDocument();
  }
  const msgs = await client.getMessages(peer, params);
  return (Array.isArray(msgs) ? msgs : [])
    .map(normalizeGramJsMessage)
    .filter((m): m is TelegramMessageRecord => m !== null);
}

export async function rpcSendTextMessage(
  channelId: string,
  text: string,
  options: { silent?: boolean } = {}
): Promise<{ id: number; date: number }> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    return sendTextMessageNative(creds, ref, text, options.silent ?? true);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  const res = await client.sendMessage(peer, {
    message: text,
    parseMode: false,
    ...(options.silent ? { silent: true } : {}),
  } as any);
  return {
    id: Number((res as any)?.id),
    date: Number((res as any)?.date) || 0,
  };
}

export async function rpcEditTextMessage(
  channelId: string,
  messageId: number,
  text: string
): Promise<{ id: number; date: number }> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    return editTextMessageNative(creds, ref, messageId, text);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  await client.editMessage(peer, {
    message: messageId,
    text,
    parseMode: false,
  } as any);
  return { id: messageId, date: 0 };
}

export async function rpcDeleteMessages(
  channelId: string,
  ids: number[]
): Promise<void> {
  if (ids.length === 0) return;
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    await deleteMessagesNative(creds, ref, ids);
    return;
  }
  const clientModule = loadedClientModule ?? (await loadClientModule());
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  await client.deleteMessages(peer, ids, { revoke: true });
}

export async function rpcPinMessage(
  channelId: string,
  messageId: number,
  options: { unpin?: boolean } = {}
): Promise<void> {
  const creds = await getActiveNativeContext();
  if (creds) {
    const ref = await resolveNativeRef(creds, channelId);
    await pinMessageNative(creds, ref, messageId, options.unpin ?? false);
    return;
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  const peer = await resolveGramJsPeer(channelId);
  const { Api } = await loadGramJsApi();
  await client.invoke(
    new Api.messages.UpdatePinnedMessage({
      peer,
      id: messageId,
      unpin: options.unpin ?? false,
      silent: true,
    })
  );
}

/** Logs out and returns a base64 future_auth_token when Telegram provides one. */
export async function rpcLogOut(): Promise<string | Uint8Array | null> {
  const creds = await getActiveNativeContext();
  if (creds) {
    return authLogOutNative(creds);
  }
  const clientModule = await loadClientModule();
  const client = clientModule.getClient();
  if (!client?.connected) return null;
  const { Api } = await loadGramJsApi();
  const result: any = await client.invoke(new Api.auth.LogOut());
  return result?.futureAuthToken ?? null;
}
