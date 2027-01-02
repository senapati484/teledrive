/**
 * Typed TypeScript bridge and runtime backend selector for Phase 2 native Rust
 * MTProto (`src-tauri/src/mtproto/*`, behind Cargo feature `native-mtproto`).
 *
 * Defaults to pure-Rust (`"rust"`) inside Tauri desktop/mobile builds (with an
 * explicit `"gramjs"` rollback override via Settings -> Network) and stays on
 * `"gramjs"` for browser-only web builds (`teledrive.space`).
 */

import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type { ProxySettings } from "./proxy";

export type MtprotoBackendMode = "gramjs" | "rust";

const BACKEND_STORAGE_KEY = "teledrive_mtproto_backend";
const PURE_RUST_BOOT_KEY = "teledrive_mtproto_engine";

/**
 * Guardrail for Phase 2 M4: GramJS (`telegram@2.26.22`) speaks Telegram TL
 * Layer 198 while `grammers-tl-types@0.12.0` speaks Layer 233 (`message#7600b9d3`
 * / Constructor ID 1979759059). Telegram binds the negotiated TL Layer per
 * `auth_key`, so running both engines concurrently on the same session upgrades
 * the `auth_key` to Layer 233 and breaks GramJS RPCs that return a `Message`
 * (index saves, `getMessages` thumbnails). Hybrid mode stays disabled; switch
 * cleanly between full-session pure-Rust and legacy GramJS via
 * `setPureRustBootEnabled(boolean)` instead.
 */
export const HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH = true;

export function isPureRustBootEnabled(): boolean {
  if (!isTauriRuntime()) return false;
  if (
    typeof __TAURI_GRAMJS_STRIPPED__ !== "undefined" &&
    __TAURI_GRAMJS_STRIPPED__
  ) {
    return true;
  }
  if (typeof localStorage === "undefined") return false;
  try {
    return localStorage.getItem(PURE_RUST_BOOT_KEY) !== "gramjs";
  } catch {
    return true;
  }
}

export function setPureRustBootEnabled(enabled: boolean): void {
  if (typeof localStorage === "undefined") return;
  try {
    localStorage.setItem(PURE_RUST_BOOT_KEY, enabled ? "pure-rust" : "gramjs");
  } catch {
    /* ignore quota / privacy errors */
  }
}

let runtimeGramJsFallback = false;

/**
 * Activated by `restoreSession` when a Tauri binary was built without
 * `native-mtproto` and safely degraded to GramJS so every downstream caller
 * agrees on `"gramjs"` mode instead of throwing against missing commands.
 */
export function setRuntimeGramJsFallback(active: boolean): void {
  runtimeGramJsFallback = active;
}

export function isRuntimeGramJsFallback(): boolean {
  return runtimeGramJsFallback;
}

export function getMtprotoBackendMode(): MtprotoBackendMode {
  if (
    typeof __TAURI_GRAMJS_STRIPPED__ !== "undefined" &&
    __TAURI_GRAMJS_STRIPPED__ &&
    isTauriRuntime()
  ) {
    return "rust";
  }
  if (runtimeGramJsFallback) return "gramjs";
  if (typeof localStorage === "undefined") return "gramjs";
  try {
    if (HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH) {
      if (localStorage.getItem(BACKEND_STORAGE_KEY) === "rust") {
        localStorage.removeItem(BACKEND_STORAGE_KEY);
      }
      return isPureRustBootEnabled() ? "rust" : "gramjs";
    }
    return localStorage.getItem(BACKEND_STORAGE_KEY) === "rust" ? "rust" : "gramjs";
  } catch {
    return "gramjs";
  }
}

export function setMtprotoBackendMode(mode: MtprotoBackendMode): void {
  if (typeof localStorage === "undefined") return;
  try {
    if (HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH && mode === "rust") {
      localStorage.removeItem(BACKEND_STORAGE_KEY);
      return;
    }
    localStorage.setItem(BACKEND_STORAGE_KEY, mode);
  } catch {
    /* ignore quota / privacy errors */
  }
}

export interface NativeChannelRef {
  /** Decimal string recommended to avoid JS float53 precision loss on 64-bit IDs. */
  channelId: string | number;
  /** Decimal string recommended to avoid JS float53 precision loss on Telegram `access_hash`. */
  accessHash: string | number;
}

export interface NativeFileSpec {
  channel: NativeChannelRef;
  messageIds: number[];
  plainSize: number;
  e2eeKeyB64?: string | null;
}

export interface NativeZipEntrySpec {
  entryName: string;
  mtimeUnix?: number | null;
  file: NativeFileSpec;
}

export interface NativeUploadRequest {
  transferId: string;
  channel: NativeChannelRef;
  folderPath: string;
  filePath: string;
  fileName: string;
  mimeType: string;
  caption: string;
  isPremium: boolean;
  e2eeKeyB64?: string | null;
  sourceKey?: string | null;
  /** Explicit checkpoint key matching frontend uploadCheckpoints verbatim. */
  checkpointKey?: string | null;
  /** Optional max concurrent part RPCs (`1..=4`, default `4`). */
  concurrency?: number;
  /** Optional cap (seconds) on `FLOOD_WAIT` waits before failing fast with `FLOOD_WAIT_ABORT`. */
  maxFloodWaitSeconds?: number;
  /** Optional local JPEG thumbnail path (<= 200 KiB) uploaded natively by Rust. */
  thumbPath?: string | null;
}

export interface NativeUploadRetry {
  transferId: string;
  attempt: number;
  maxAttempts: number;
  waitMs: number;
  floodSeconds?: number | null;
  label: string;
}

export async function listenNativeUploadRetry(
  handler: (event: NativeUploadRetry) => void
): Promise<UnlistenFn> {
  return listen<NativeUploadRetry>("mtproto-upload-retry", (event) => {
    handler(event.payload);
  });
}

export interface NativeUploadResult {
  segments: Array<{ messageId: number; size: number; index: number }>;
  plainSize: number;
  plainSha256Hex: string;
  encrypted: boolean;
  fileSaltB64?: string | null;
}

export interface NativeUploadProgress {
  transferId: string;
  bytesSent: number;
  totalBytes: number;
  segmentIndex: number;
  totalSegments: number;
  concurrency: number;
}

export interface NativeAuthUserProfile {
  userId: string;
  phone: string;
  username?: string | null;
  displayName: string;
  isPremium: boolean;
  sessionString: string;
  dcId: number;
}

export type NativeAuthOutcome =
  | { status: "authorized"; profile: NativeAuthUserProfile }
  | { status: "passwordRequired"; hint?: string | null }
  | { status: "signUpRequired" }
  | { status: "invalidCode" }
  | { status: "codeExpired" };

export type NativeQrLoginStep =
  | { status: "token"; url: string; expires: number }
  | { status: "passwordRequired"; hint?: string | null }
  | { status: "authorized"; profile: NativeAuthUserProfile };

export interface NativeSmokeResult {
  ok: boolean;
  dcId: number;
  route: string;
  userId: number;
  username?: string | null;
  displayName?: string;
  isPremium: boolean;
  dcOptionCount: number;
  latencyMs: number;
}

export interface NativeRemoteChannelDelta {
  kind: string;
  channelId: string;
}

export interface NativeCredentials {
  apiId: number;
  sessionString: string;
  proxySettings: ProxySettings;
}

function isTauriRuntime(): boolean {
  return (
    typeof window !== "undefined" &&
    Boolean((window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__)
  );
}

let cachedNativeAvailable = false;

/** Resets the cached native-mtproto probe result (used by unit tests). */
export function resetNativeAvailabilityCacheForTests(): void {
  cachedNativeAvailable = false;
}

/** Checks whether the running binary was compiled with `native-mtproto` (enabled by default). */
export async function isNativeMtprotoAvailable(): Promise<boolean> {
  if (!isTauriRuntime()) return false;
  if (cachedNativeAvailable) return true;
  try {
    // Calling cancel with an unknown id is a zero-cost no-op that returns false
    // when the native-mtproto feature is compiled in, and throws "unknown command" otherwise.
    await invoke<boolean>("mtproto_upload_cancel", { transferId: "__probe__" });
    cachedNativeAvailable = true;
    return true;
  } catch {
    return false;
  }
}

export async function runNativeSmokeTest(
  creds: NativeCredentials
): Promise<NativeSmokeResult> {
  return invoke<NativeSmokeResult>("mtproto_m0_smoke_test", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
  });
}

export interface NativeDownloadProgress {
  transferId: string;
  bytesReceived: number;
  totalBytes: number;
}

export async function downloadFileNative(
  creds: NativeCredentials,
  spec: NativeFileSpec,
  destPath: string,
  transferId?: string
): Promise<number> {
  return invoke<number>("mtproto_download_to_path", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    spec,
    destPath,
    ...(transferId ? { transferId } : {}),
  });
}

export async function downloadRangeNative(
  creds: NativeCredentials,
  spec: NativeFileSpec,
  rangeStart: number,
  rangeEnd: number,
  destPath: string,
  transferId?: string
): Promise<number> {
  return invoke<number>("mtproto_download_range_to_path", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    spec,
    rangeStart,
    rangeEnd,
    destPath,
    ...(transferId ? { transferId } : {}),
  });
}

export async function cancelNativeDownload(transferId: string): Promise<boolean> {
  return invoke<boolean>("mtproto_download_cancel", { transferId });
}

export async function listenNativeDownloadProgress(
  handler: (progress: NativeDownloadProgress) => void
): Promise<UnlistenFn> {
  return listen<NativeDownloadProgress>("mtproto-download-progress", (event) => {
    handler(event.payload);
  });
}

export async function downloadPrefixNative(
  creds: NativeCredentials,
  spec: NativeFileSpec,
  maxBytes: number
): Promise<Uint8Array> {
  const raw = await invoke<ArrayBuffer | number[]>("mtproto_download_prefix", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    spec,
    maxBytes,
  });
  return raw instanceof ArrayBuffer ? new Uint8Array(raw) : new Uint8Array(raw);
}

export async function zipDownloadNative(
  creds: NativeCredentials,
  destZipPath: string,
  entries: NativeZipEntrySpec[],
  transferId?: string
): Promise<number> {
  return invoke<number>("mtproto_zip_download", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    destZipPath,
    entries,
    ...(transferId ? { transferId } : {}),
  });
}

export async function registerNativeMediaStream(
  creds: NativeCredentials,
  spec: NativeFileSpec,
  mime: string,
  fileName: string
): Promise<{ streamId: string; url: string }> {
  return invoke<{ streamId: string; url: string }>("mtproto_register_native_stream", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    spec,
    mime,
    fileName,
  });
}

export async function uploadFileNative(
  creds: NativeCredentials,
  request: NativeUploadRequest
): Promise<NativeUploadResult> {
  return invoke<NativeUploadResult>("mtproto_upload_file", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    request,
  });
}

export async function cancelNativeUpload(transferId: string): Promise<boolean> {
  return invoke<boolean>("mtproto_upload_cancel", { transferId });
}

export interface NativeUploadCheckpoint {
  key: string;
  segmentIndex: number;
  fileIdStr: string;
  totalParts: number;
  completedParts: number;
  fileSaltB64?: string;
  completedSegments: Array<{ messageId: number; size: number; index: number }>;
  maxPlainSegmentBytes?: number;
  encrypted: boolean;
  updatedAt: number;
}

export async function loadNativeUploadCheckpoint(
  key: string
): Promise<NativeUploadCheckpoint | null> {
  return invoke<NativeUploadCheckpoint | null>("mtproto_upload_checkpoint_load", { key });
}

export async function clearNativeUploadCheckpoint(key: string): Promise<void> {
  await invoke("mtproto_upload_checkpoint_clear", { key });
}

export async function gzipCompressNative(bytes: Uint8Array): Promise<Uint8Array> {
  const raw = await invoke<ArrayBuffer | number[]>("mtproto_gzip_compress", bytes);
  return raw instanceof ArrayBuffer ? new Uint8Array(raw) : new Uint8Array(raw);
}

export async function gzipDecompressNative(
  bytes: Uint8Array,
  maxOutputBytes?: number
): Promise<Uint8Array> {
  const headers: Record<string, string> = {};
  if (typeof maxOutputBytes === "number" && Number.isFinite(maxOutputBytes) && maxOutputBytes > 0) {
    headers["x-max-output-bytes"] = String(Math.floor(maxOutputBytes));
  }
  const raw = await invoke<ArrayBuffer | number[]>("mtproto_gzip_decompress", bytes, {
    headers,
  });
  return raw instanceof ArrayBuffer ? new Uint8Array(raw) : new Uint8Array(raw);
}

export interface NativeSentCodeMeta {
  delivery: "app" | "sms" | "call" | "email" | "emailSetup" | "fragment" | "unknown";
  typeName: string;
  codeLength: number;
  phoneCodeHash: string;
  nextDelivery?: "sms" | "call" | "fragment" | null;
  nextTypeName?: string | null;
  timeoutSeconds: number;
  emailPattern?: string | null;
  resetAvailablePeriod?: number | null;
  resetPendingDate?: number | null;
  fragmentUrl?: string | null;
}

export type NativeSendCodeOutcome =
  | { status: "sent"; meta: NativeSentCodeMeta }
  | { status: "authorized"; profile: NativeAuthUserProfile };

export async function nativeAuthSendCode(
  apiId: number,
  apiHash: string,
  phone: string,
  proxySettings: ProxySettings,
  logoutTokens?: Uint8Array[]
): Promise<NativeSendCodeOutcome> {
  return invoke<NativeSendCodeOutcome>("mtproto_auth_send_code", {
    apiId,
    apiHash,
    phone,
    proxySettings,
    ...(logoutTokens && logoutTokens.length > 0
      ? { logoutTokens: logoutTokens.map((t) => Array.from(t)) }
      : {}),
  });
}

export async function nativeAuthResendCode(
  reason?: string
): Promise<NativeSendCodeOutcome> {
  return invoke<NativeSendCodeOutcome>("mtproto_auth_resend_code", {
    reason: reason ?? null,
  });
}

export async function nativeAuthSignIn(code: string): Promise<NativeAuthOutcome> {
  return invoke<NativeAuthOutcome>("mtproto_auth_sign_in", { code });
}

export async function nativeAuthCheckPassword(
  password: string
): Promise<NativeAuthOutcome> {
  return invoke<NativeAuthOutcome>("mtproto_auth_check_password", { password });
}

export async function nativeAuthExportQr(
  apiId: number,
  apiHash: string,
  exceptIds: number[],
  proxySettings: ProxySettings
): Promise<NativeQrLoginStep> {
  return invoke<NativeQrLoginStep>("mtproto_auth_export_qr", {
    apiId,
    apiHash,
    exceptIds,
    proxySettings,
  });
}

export async function nativeAuthCancel(): Promise<void> {
  await invoke("mtproto_auth_cancel");
}

export async function startNativeRealtimeSync(
  creds: NativeCredentials
): Promise<void> {
  await invoke("mtproto_start_realtime_sync", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
  });
}

export async function shutdownNativeRuntime(): Promise<void> {
  await invoke("mtproto_shutdown");
}

export async function listenNativeRemoteUpdates(
  onDelta: (delta: NativeRemoteChannelDelta) => void
): Promise<UnlistenFn> {
  return listen<NativeRemoteChannelDelta>("teledrive-remote-update", (event) => {
    onDelta(event.payload);
  });
}

export interface NativeThumbnailBatchItem {
  messageId: number;
  bytes?: number[] | null;
}

export async function fetchThumbnailsNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageIds: number[]
): Promise<NativeThumbnailBatchItem[]> {
  return invoke<NativeThumbnailBatchItem[]>("mtproto_fetch_thumbnails", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageIds,
  });
}

export async function listenNativeUploadProgress(
  onProgress: (progress: NativeUploadProgress) => void
): Promise<UnlistenFn> {
  return listen<NativeUploadProgress>("mtproto-upload-progress", (event) => {
    onProgress(event.payload);
  });
}

// ---------------------------------------------------------------------------
// Phase 2 M4a: High-level channel/history/message/logout/thumbnail RPCs
// (all 64-bit IDs serialized as decimal strings to prevent float53 loss)
// ---------------------------------------------------------------------------

export interface NativeChannelInfo {
  channelId: string;
  accessHash: string;
  title: string;
  username?: string | null;
  isCreator: boolean;
  canPost?: boolean;
  isBroadcast: boolean;
  isMegagroup: boolean;
}

export interface NativeMessageMeta {
  id: number;
  date: number;
  text: string;
  groupedId?: string | null;
  hasMedia: boolean;
  mediaKind?: string | null;
  fileName?: string | null;
  mimeType?: string | null;
  size?: number | null;
  hasThumb: boolean;
}

export interface NativeSentMessage {
  id: number;
  date: number;
}

export async function listChannelsNative(
  creds: NativeCredentials,
  limit = 100,
  folderId?: number
): Promise<NativeChannelInfo[]> {
  return invoke<NativeChannelInfo[]>("mtproto_list_channels", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    limit,
    folderId,
  });
}

export async function createChannelNative(
  creds: NativeCredentials,
  title: string,
  about: string,
  megagroup = false
): Promise<NativeChannelInfo> {
  return invoke<NativeChannelInfo>("mtproto_create_channel", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    title,
    about,
    megagroup,
  });
}

export async function resolveChannelNative(
  creds: NativeCredentials,
  channel: NativeChannelRef
): Promise<NativeChannelInfo> {
  return invoke<NativeChannelInfo>("mtproto_resolve_channel", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
  });
}

export async function resolveUsernameNative(
  creds: NativeCredentials,
  username: string
): Promise<NativeChannelInfo> {
  return invoke<NativeChannelInfo>("mtproto_resolve_username", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    username,
  });
}

export interface NativeClonedSegment {
  messageId: number;
  size: number;
}

export async function cloneMessagesNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  sourceMessageIds: number[],
  folderPath: string,
  fileName: string,
  encrypted = false
): Promise<NativeClonedSegment[]> {
  return invoke<NativeClonedSegment[]>("mtproto_clone_messages", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    sourceMessageIds,
    folderPath,
    fileName,
    encrypted,
  });
}

export async function getMessagesNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageIds: number[]
): Promise<NativeMessageMeta[]> {
  return invoke<NativeMessageMeta[]>("mtproto_get_messages", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageIds,
  });
}

export async function getHistoryNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  offsetId = 0,
  limit = 100,
  minId?: number
): Promise<NativeMessageMeta[]> {
  return invoke<NativeMessageMeta[]>("mtproto_get_history", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    offsetId,
    limit,
    minId,
  });
}

export async function sendTextMessageNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  text: string,
  silent = true
): Promise<NativeSentMessage> {
  return invoke<NativeSentMessage>("mtproto_send_text_message", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    text,
    silent,
  });
}

export async function editTextMessageNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageId: number,
  text: string
): Promise<NativeSentMessage> {
  return invoke<NativeSentMessage>("mtproto_edit_text_message", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageId,
    text,
  });
}

export async function deleteMessagesNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageIds: number[]
): Promise<number> {
  return invoke<number>("mtproto_delete_messages", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageIds,
  });
}

export async function pinMessageNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageId: number,
  unpin = false
): Promise<void> {
  await invoke("mtproto_pin_message", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageId,
    unpin,
  });
}

export type NativeMessageFilter = "empty" | "pinned" | "document";

export async function searchMessagesNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  options: {
    query?: string;
    filter?: NativeMessageFilter;
    offsetId?: number;
    limit?: number;
    minId?: number;
  } = {}
): Promise<NativeMessageMeta[]> {
  return invoke<NativeMessageMeta[]>("mtproto_search_messages", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    query: options.query ?? "",
    filter: options.filter ?? "empty",
    offsetId: options.offsetId ?? 0,
    limit: options.limit ?? 100,
    minId: options.minId,
  });
}

/**
 * In-memory cache of canonical channel IDs (`-100...`) -> exact stringified
 * `NativeChannelRef` (`channelId`, `accessHash`) so M4b callers never lose
 * 64-bit precision across JS float53 boundaries.
 */
const channelRefCache = new Map<string, NativeChannelRef>();

function canonicalizeKey(channelId: string | number): string {
  const raw = String(channelId).trim();
  if (raw.startsWith("-100")) return raw;
  const stripped = raw.replace(/^-/, "");
  return `-100${stripped}`;
}

export function cacheNativeChannelRef(info: Pick<NativeChannelInfo, "channelId" | "accessHash">): void {
  const key = canonicalizeKey(info.channelId);
  channelRefCache.set(key, {
    channelId: String(info.channelId),
    accessHash: String(info.accessHash),
  });
}

export function getCachedNativeChannelRef(channelId: string | number): NativeChannelRef | null {
  return channelRefCache.get(canonicalizeKey(channelId)) ?? null;
}

export function clearNativeChannelRefCache(): void {
  channelRefCache.clear();
}

export async function authLogOutNative(
  creds: NativeCredentials
): Promise<string | null> {
  return invoke<string | null>("mtproto_auth_log_out", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
  });
}

export async function generateThumbnailToCacheNative(
  creds: NativeCredentials,
  channel: NativeChannelRef,
  messageId: number,
  fileName: string,
  destFileName?: string,
  maxDimension?: number
): Promise<string | null> {
  return invoke<string | null>("mtproto_generate_thumbnail_to_cache", {
    apiId: creds.apiId,
    sessionString: creds.sessionString,
    proxySettings: creds.proxySettings,
    channel,
    messageId,
    fileName,
    destFileName,
    maxDimension,
  });
}
