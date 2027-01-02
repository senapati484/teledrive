//! Native zero-JS streaming upload worker pool (Phase 2 M2).
//!
//! Reads directly from local disk without passing file bytes across WebView IPC,
//! computes streaming plaintext SHA-256 (+ small-file MD5), optionally applies
//! `TDE1` AES-256-GCM framing on the fly, adapts part concurrency (`1..=4`) via
//! `CooldownGate` on `FLOOD_WAIT` / transport errors, persists contiguous
//! `teledrive_upload_checkpoints_v1`-compatible checkpoints, and commits segments
//! via `messages.SendMedia`.

use std::collections::{BTreeSet, HashMap};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use grammers_tl_types as tl;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::mtproto::checkpoints::{
    build_checkpoint_key, now_unix_ms, CheckpointStore, TeleFileSegmentRecord, UploadCheckpoint,
    CHECKPOINTS_FILE_NAME,
};
use crate::mtproto::cooldown::{
    clamp_flood_wait, is_hard_error, is_transport_retry_error, next_concurrency_after_clean_ack,
    next_concurrency_after_flood, parse_flood_wait_error, parse_flood_wait_message, CooldownGate,
    DEFAULT_BIG_PART_CONCURRENCY,
};
use crate::mtproto::download::{decode_optional_key, ChannelRef};
use crate::mtproto::runtime::MtprotoRuntime;
use crate::mtproto::tde1::{
    encrypted_segment_wire_size, Tde1StreamEncryptor, E2EE_DEFAULT_BLOCK_SIZE, E2EE_HEADER_BYTES,
};
use crate::normalize_local_file_path;

pub const UPLOAD_CHUNK_SIZE: usize = 512 * 1024;
pub const BIG_FILE_THRESHOLD_BYTES: u64 = 10 * 1024 * 1024;
pub const SAFE_FREE_SEGMENT_BYTES: u64 = 1_900 * 1024 * 1024;
pub const SAFE_PREMIUM_SEGMENT_BYTES: u64 = 3_800 * 1024 * 1024;
const MAX_PART_RETRIES: usize = 6;
const UPLOAD_RPC_TIMEOUT: Duration = Duration::from_secs(45);
const MAX_FLOOD_WAIT_FOR_RETRY: Duration = Duration::from_secs(300);
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(120);
const CHECKPOINT_SAVE_EVERY_PARTS: i32 = 8;
const CHECKPOINT_SAVE_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedSegment {
    pub index: u32,
    pub offset: u64,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeUploadRequest {
    pub transfer_id: String,
    pub channel: ChannelRef,
    pub folder_path: String,
    pub file_path: String,
    pub file_name: String,
    pub mime_type: String,
    pub caption: String,
    pub is_premium: bool,
    /// Optional base64-encoded 32-byte AES-256-GCM key for `TDE1` encryption.
    pub e2ee_key_b64: Option<String>,
    /// Optional override for checkpoint resume key scoping.
    pub source_key: Option<String>,
    /// Optional explicit checkpoint key matching the frontend's key verbatim.
    pub checkpoint_key: Option<String>,
    /// Optional max concurrent part RPCs (`1..=4`, default `4`).
    pub concurrency: Option<usize>,
    /// Optional cap (seconds) on `FLOOD_WAIT` waits before failing fast with `FLOOD_WAIT_ABORT`.
    pub max_flood_wait_seconds: Option<u64>,
    /// Optional local JPEG thumbnail file path (≤ 200 KiB) uploaded directly by Rust.
    pub thumb_path: Option<String>,
}

const MAX_UPLOAD_THUMB_BYTES: u64 = 200 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeUploadRetry {
    pub transfer_id: String,
    pub attempt: usize,
    pub max_attempts: usize,
    pub wait_ms: u64,
    pub flood_seconds: Option<u64>,
    pub label: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeUploadProgress {
    pub transfer_id: String,
    pub bytes_sent: u64,
    pub total_bytes: u64,
    pub segment_index: u32,
    pub total_segments: u32,
    pub concurrency: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeUploadResult {
    pub segments: Vec<TeleFileSegmentRecord>,
    pub plain_size: u64,
    pub plain_sha256_hex: String,
    pub encrypted: bool,
    pub file_salt_b64: Option<String>,
}

type ActiveUploadMap = HashMap<String, (u64, watch::Sender<bool>)>;
static ACTIVE_UPLOADS: OnceLock<Mutex<ActiveUploadMap>> = OnceLock::new();
static NEXT_UPLOAD_TOKEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

fn active_uploads() -> &'static Mutex<ActiveUploadMap> {
    ACTIVE_UPLOADS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ActiveUploadGuard {
    id: String,
    token: u64,
}

impl Drop for ActiveUploadGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = active_uploads().lock() {
            if map.get(&self.id).is_some_and(|(tok, _)| *tok == self.token) {
                map.remove(&self.id);
            }
        }
    }
}

pub fn cancel_upload(transfer_id: &str) -> bool {
    let Ok(map) = active_uploads().lock() else {
        return false;
    };
    if let Some((_, tx)) = map.get(transfer_id) {
        let _ = tx.send(true);
        return true;
    }
    false
}

pub fn cancel_all_uploads() {
    if let Ok(map) = active_uploads().lock() {
        for (_, tx) in map.values() {
            let _ = tx.send(true);
        }
    }
}

/// Splits `total_size` into sequential upload segments bounded by `max_segment_bytes`.
pub fn plan_file_segments(total_size: u64, max_segment_bytes: u64) -> Vec<PlannedSegment> {
    if total_size == 0 || max_segment_bytes == 0 {
        return Vec::new();
    }
    if total_size <= max_segment_bytes {
        return vec![PlannedSegment {
            index: 0,
            offset: 0,
            size: total_size,
        }];
    }
    let mut segments = Vec::new();
    let mut offset = 0u64;
    let mut index = 0u32;
    while offset < total_size {
        let size = max_segment_bytes.min(total_size - offset);
        segments.push(PlannedSegment {
            index,
            offset,
            size,
        });
        offset = offset.saturating_add(size);
        index += 1;
    }
    segments
}

fn random_i64() -> Result<i64, String> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(i64::from_le_bytes(buf))
}

fn random_salt() -> Result<[u8; 16], String> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(buf)
}

fn encode_base64_small(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn build_segment_file_name(base_name: &str, seg_index: u32, total_segments: u32) -> String {
    if total_segments <= 1 {
        return base_name.to_string();
    }
    format!("{base_name}.part{:03}", seg_index + 1)
}

pub(crate) fn build_segment_caption(
    fallback_caption: &str,
    folder_path: &str,
    file_name: &str,
    seg_index: u32,
    total_segments: u32,
    encrypted: bool,
) -> String {
    if total_segments <= 1 {
        return if encrypted {
            String::new()
        } else {
            fallback_caption.to_string()
        };
    }
    let prefix = if seg_index == 0 {
        "teledrive_file:"
    } else {
        "teledrive_file_part:"
    };
    if encrypted {
        let payload = serde_json::json!({
            "folder": "/",
            "seg": seg_index,
            "totalSegs": total_segments,
        });
        return format!("{prefix}{payload}");
    }
    let normalized = {
        let trimmed = folder_path.trim().replace('\\', "/");
        if trimmed.is_empty() || trimmed == "/" {
            "/".to_string()
        } else {
            let with_slash = if trimmed.starts_with('/') {
                trimmed
            } else {
                format!("/{trimmed}")
            };
            with_slash.trim_end_matches('/').to_string()
        }
    };
    let mut candidate = normalized;
    loop {
        let payload = serde_json::json!({
            "folder": candidate,
            "name": file_name,
            "seg": seg_index,
            "totalSegs": total_segments,
        });
        let full = format!("{prefix}{payload}");
        if full.len() <= 1024 || candidate == "/" {
            if full.len() <= 1024 {
                return full;
            }
            let max_name = file_name.len().min(64);
            let truncated: String = file_name.chars().take(max_name).collect();
            let short = serde_json::json!({
                "folder": "/",
                "name": truncated,
                "seg": seg_index,
                "totalSegs": total_segments,
            });
            return format!("{prefix}{short}");
        }
        candidate = match candidate.rfind('/') {
            Some(0) | None => "/".to_string(),
            Some(pos) => candidate[..pos].to_string(),
        };
    }
}

fn read_next_upload_chunk(
    f: &mut impl Read,
    read_buf: &mut Vec<u8>,
    hasher: &mut Sha256,
    enc_opt: &mut Option<Tde1StreamEncryptor>,
    local_part_buf: &mut Vec<u8>,
    want: usize,
) -> Result<usize, String> {
    if read_buf.len() < want {
        read_buf.resize(UPLOAD_CHUNK_SIZE.max(want), 0);
    }
    let mut filled = 0usize;
    while filled < want {
        let n = f
            .read(&mut read_buf[filled..want])
            .map_err(|e| format!("Read failed: {e}"))?;
        if n == 0 {
            return Err("Unexpected EOF while reading upload file.".to_string());
        }
        filled += n;
    }
    hasher.update(&read_buf[..filled]);
    if let Some(enc) = enc_opt.as_mut() {
        enc.encrypt_block_into(&read_buf[..filled], local_part_buf)?;
    } else if local_part_buf.is_empty() && filled == read_buf.len() {
        // Zero-copy transfer to the outgoing part buffer while keeping `read_buf`
        // sized at `UPLOAD_CHUNK_SIZE` for subsequent chunk reads.
        *local_part_buf = std::mem::replace(read_buf, vec![0u8; UPLOAD_CHUNK_SIZE]);
    } else {
        local_part_buf.extend_from_slice(&read_buf[..filled]);
    }
    Ok(filled)
}

fn decode_salt_b64(raw: &str) -> Option<[u8; 16]> {
    let bytes = crate::decode_base64(raw.trim()).ok()?;
    bytes.try_into().ok()
}

fn to_hex_lower(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn extract_sent_message_id(
    updates: &tl::enums::Updates,
    expected_random_id: i64,
    expected_channel_id: i64,
) -> Option<i32> {
    let list = match updates {
        tl::enums::Updates::Updates(u) => &u.updates,
        tl::enums::Updates::Combined(c) => &c.updates,
        tl::enums::Updates::UpdateShortSentMessage(s) => return Some(s.id),
        tl::enums::Updates::UpdateShort(s) => {
            return match &s.update {
                tl::enums::Update::NewChannelMessage(m) => match &m.message {
                    tl::enums::Message::Message(msg)
                        if matches!(
                            msg.peer_id,
                            tl::enums::Peer::Channel(ref c) if c.channel_id == expected_channel_id
                        ) =>
                    {
                        Some(msg.id)
                    }
                    _ => None,
                },
                tl::enums::Update::MessageId(mid) if mid.random_id == expected_random_id => {
                    Some(mid.id)
                }
                _ => None,
            };
        }
        _ => return None,
    };

    for upd in list {
        if let tl::enums::Update::MessageId(mid) = upd {
            if mid.random_id == expected_random_id {
                return Some(mid.id);
            }
        }
    }
    for upd in list {
        if let tl::enums::Update::NewChannelMessage(m) = upd {
            if let tl::enums::Message::Message(msg) = &m.message {
                if matches!(
                    msg.peer_id,
                    tl::enums::Peer::Channel(ref c) if c.channel_id == expected_channel_id
                ) {
                    return Some(msg.id);
                }
            }
        }
    }
    None
}

async fn upload_optional_thumb(
    runtime: &MtprotoRuntime,
    thumb_path: Option<&str>,
) -> Option<tl::enums::InputFile> {
    let raw = thumb_path?.trim();
    if raw.is_empty() {
        return None;
    }
    let path = normalize_local_file_path(raw).ok()?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_UPLOAD_THUMB_BYTES {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let file_id = random_i64().ok()?;
    let mut md5_ctx = md5::Context::new();
    md5_ctx.consume(&bytes);
    let md5_checksum = format!("{:x}", md5_ctx.finalize());
    let ok = tokio::time::timeout(
        UPLOAD_RPC_TIMEOUT,
        runtime.client.invoke(&tl::functions::upload::SaveFilePart {
            file_id,
            file_part: 0,
            bytes,
        }),
    )
    .await
    .ok()?
    .ok()?;
    if !ok {
        return None;
    }
    Some(tl::enums::InputFile::File(tl::types::InputFile {
        id: file_id,
        parts: 1,
        name: "thumb.jpg".to_string(),
        md5_checksum,
    }))
}

#[allow(clippy::too_many_arguments)]
async fn upload_part_with_retry(
    app: &AppHandle,
    transfer_id: &str,
    runtime: &MtprotoRuntime,
    cooldown: &CooldownGate,
    cancel_rx: &watch::Receiver<bool>,
    max_flood_wait: Duration,
    is_big: bool,
    file_id: i64,
    part_index: i32,
    total_parts: i32,
    bytes: Vec<u8>,
) -> Result<bool /* hit_throttle */, String> {
    enum PartRequest {
        Big(tl::functions::upload::SaveBigFilePart),
        Small(tl::functions::upload::SaveFilePart),
    }
    // Build the TL request ONCE so retries borrow `&req` with zero 512 KiB buffer clones.
    let part_req = if is_big {
        PartRequest::Big(tl::functions::upload::SaveBigFilePart {
            file_id,
            file_part: part_index,
            file_total_parts: total_parts,
            bytes,
        })
    } else {
        PartRequest::Small(tl::functions::upload::SaveFilePart {
            file_id,
            file_part: part_index,
            bytes,
        })
    };
    let mut hit_throttle = false;
    for attempt in 0..MAX_PART_RETRIES {
        cooldown
            .wait_abortable(Some(max_flood_wait), Some(cancel_rx))
            .await?;
        if *cancel_rx.borrow() {
            return Err("Upload cancelled.".to_string());
        }

        let mut cancel_wait = cancel_rx.clone();
        let rpc_res = tokio::select! {
            biased;
            _ = async {
                while !*cancel_wait.borrow() {
                    if cancel_wait.changed().await.is_err() {
                        std::future::pending::<()>().await;
                    }
                }
            } => {
                return Err("Upload cancelled.".to_string());
            }
            timed = tokio::time::timeout(UPLOAD_RPC_TIMEOUT, async {
                match &part_req {
                    PartRequest::Big(r) => runtime.client.invoke(r).await,
                    PartRequest::Small(r) => runtime.client.invoke(r).await,
                }
            }) => match timed {
                Ok(res) => res,
                Err(_) => {
                    hit_throttle = true;
                    if attempt + 1 >= MAX_PART_RETRIES {
                        return Err(format!("Upload part {part_index} timed out after retries."));
                    }
                    let backoff_ms = (500u64 << attempt.min(4)).min(8_000);
                    let _ = app.emit(
                        "mtproto-upload-retry",
                        NativeUploadRetry {
                            transfer_id: transfer_id.to_string(),
                            attempt: attempt + 1,
                            max_attempts: MAX_PART_RETRIES,
                            wait_ms: backoff_ms,
                            flood_seconds: None,
                            label: format!("part {part_index} timeout"),
                        },
                    );
                    let mut rx_sleep = cancel_rx.clone();
                    tokio::select! {
                        biased;
                        _ = async {
                            while !*rx_sleep.borrow() {
                                if rx_sleep.changed().await.is_err() {
                                    std::future::pending::<()>().await;
                                }
                            }
                        } => return Err("Upload cancelled.".to_string()),
                        _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                    }
                    continue;
                }
            },
        };

        match rpc_res {
            Ok(true) => return Ok(hit_throttle),
            Ok(false) => {
                hit_throttle = true;
                if attempt + 1 >= MAX_PART_RETRIES {
                    return Err(format!("Telegram rejected upload part {part_index}."));
                }
                let wait_ms = 500 * (attempt as u64 + 1);
                let _ = app.emit(
                    "mtproto-upload-retry",
                    NativeUploadRetry {
                        transfer_id: transfer_id.to_string(),
                        attempt: attempt + 1,
                        max_attempts: MAX_PART_RETRIES,
                        wait_ms,
                        flood_seconds: None,
                        label: format!("part {part_index}"),
                    },
                );
                let mut cancel_sleep = cancel_rx.clone();
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                    _ = cancel_sleep.changed() => {
                        if *cancel_sleep.borrow() {
                            return Err("Upload cancelled.".to_string());
                        }
                    }
                }
            }
            Err(err) => {
                let msg = err.to_string();
                if let Some(secs) = parse_flood_wait_error(&err).or_else(|| parse_flood_wait_message(&msg)) {
                    let clamped = clamp_flood_wait(secs);
                    hit_throttle = true;
                    cooldown.record_flood_wait(clamped);
                    if clamped > max_flood_wait.as_secs() {
                        return Err(format!(
                            "FLOOD_WAIT_ABORT: Telegram requested a {clamped}s cooldown (exceeds {}s cap)",
                            max_flood_wait.as_secs()
                        ));
                    }
                    let _ = app.emit(
                        "mtproto-upload-retry",
                        NativeUploadRetry {
                            transfer_id: transfer_id.to_string(),
                            attempt: attempt + 1,
                            max_attempts: MAX_PART_RETRIES,
                            wait_ms: clamped * 1000,
                            flood_seconds: Some(clamped),
                            label: format!("part {part_index}"),
                        },
                    );
                    if attempt + 1 >= MAX_PART_RETRIES {
                        return Err(format!("FLOOD_WAIT_{secs} exhausted retries on part {part_index}."));
                    }
                    continue;
                }
                if is_hard_error(&msg) || !is_transport_retry_error(&msg) {
                    return Err(format!("Upload part {part_index} failed: {msg}"));
                }
                hit_throttle = true;
                if attempt + 1 >= MAX_PART_RETRIES {
                    return Err(format!("Upload part {part_index} failed after retries: {msg}"));
                }
                let backoff_ms = (500u64 << attempt.min(4)).min(8_000);
                let _ = app.emit(
                    "mtproto-upload-retry",
                    NativeUploadRetry {
                        transfer_id: transfer_id.to_string(),
                        attempt: attempt + 1,
                        max_attempts: MAX_PART_RETRIES,
                        wait_ms: backoff_ms,
                        flood_seconds: None,
                        label: format!("part {part_index}"),
                    },
                );
                let mut rx_clone = cancel_rx.clone();
                tokio::select! {
                    biased;
                    _ = async {
                        while !*rx_clone.borrow() {
                            if rx_clone.changed().await.is_err() {
                                std::future::pending::<()>().await;
                            }
                        }
                    } => return Err("Upload cancelled.".to_string()),
                    _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
                }
            }
        }
    }
    Err(format!("Upload part {part_index} exhausted retries."))
}

/// Streams a local file to Telegram using bounded adaptive concurrency, optional
/// `TDE1` encryption, streaming SHA-256, and atomic checkpoint resume.
pub async fn upload_file_native(
    app: &AppHandle,
    runtime: Arc<MtprotoRuntime>,
    req: NativeUploadRequest,
) -> Result<NativeUploadResult, String> {
    let local_path = normalize_local_file_path(&req.file_path)?;
    let plain_size = std::fs::metadata(&local_path)
        .map_err(|e| format!("Cannot stat {}: {e}", local_path.display()))?
        .len();
    if plain_size == 0 {
        return Err("Cannot upload an empty file.".to_string());
    }

    let e2ee_key = decode_optional_key(req.e2ee_key_b64.as_deref())?;
    let encrypted = e2ee_key.is_some();
    let max_plain_seg = if req.is_premium {
        SAFE_PREMIUM_SEGMENT_BYTES
    } else {
        SAFE_FREE_SEGMENT_BYTES
    };
    let target_concurrency = req
        .concurrency
        .unwrap_or(DEFAULT_BIG_PART_CONCURRENCY)
        .clamp(1, DEFAULT_BIG_PART_CONCURRENCY);
    let max_flood_wait = req
        .max_flood_wait_seconds
        .map(|s| Duration::from_secs(s.clamp(1, MAX_FLOOD_WAIT_FOR_RETRY.as_secs())))
        .unwrap_or(MAX_FLOOD_WAIT_FOR_RETRY);

    let (cancel_tx, cancel_rx) = watch::channel(false);
    let upload_token = NEXT_UPLOAD_TOKEN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    {
        let mut map = active_uploads()
            .lock()
            .map_err(|_| "active uploads lock poisoned".to_string())?;
        map.insert(req.transfer_id.clone(), (upload_token, cancel_tx));
    }
    let _guard = ActiveUploadGuard {
        id: req.transfer_id.clone(),
        token: upload_token,
    };

    let cp_path = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir for checkpoints: {e}"))?
        .join(CHECKPOINTS_FILE_NAME);
    let cp_store = CheckpointStore::new(cp_path);
    let can_resume = req.checkpoint_key.as_deref().is_some_and(|s| !s.is_empty())
        || req.source_key.as_deref().is_some_and(|s| !s.is_empty());
    let cp_key = req
        .checkpoint_key
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| {
            build_checkpoint_key(
                &req.channel.channel_id.to_string(),
                &req.folder_path,
                &req.file_name,
                plain_size,
                req.source_key.as_deref(),
            )
        });
    let existing_cp = if can_resume {
        cp_store.load(&cp_key, now_unix_ms()).filter(|cp| {
            cp.encrypted == encrypted
                && cp.max_plain_segment_bytes.unwrap_or(max_plain_seg) == max_plain_seg
                && (!encrypted || cp.block_size == Some(E2EE_DEFAULT_BLOCK_SIZE))
        })
    } else {
        None
    };

    let segments = plan_file_segments(plain_size, max_plain_seg);
    let total_segments = segments.len() as u32;
    // Share the runtime-wide CooldownGate so concurrent uploads coordinate FLOOD_WAIT backoff.
    let cooldown = Arc::clone(&runtime.cooldown);

    let mut completed_segments: Vec<TeleFileSegmentRecord> = existing_cp
        .as_ref()
        .map(|cp| cp.completed_segments.clone())
        .unwrap_or_default();
    let mut sha256_hasher = Sha256::new();
    let mut file_salt_b64: Option<String> = existing_cp
        .as_ref()
        .and_then(|cp| cp.file_salt_b64.clone());

    let mut global_plain_sent = 0u64;
    let mut current_concurrency = target_concurrency;
    let mut clean_acks = 0usize;

    let input_peer = tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
        channel_id: req.channel.channel_id,
        access_hash: req.channel.access_hash,
    });

    for seg in &segments {
        // Compute streaming SHA-256 across every segment (including already-completed ones)
        // without re-uploading completed segments.
        if completed_segments.iter().any(|s| s.index == seg.index) {
            let path_clone = local_path.clone();
            let offset = seg.offset;
            let size = seg.size;
            let digest_state = tauri::async_runtime::spawn_blocking(move || {
                let mut f = File::open(&path_clone)
                    .map_err(|e| format!("Failed opening {}: {e}", path_clone.display()))?;
                f.seek(SeekFrom::Start(offset))
                    .map_err(|e| format!("Seek failed: {e}"))?;
                let mut buf = vec![0u8; UPLOAD_CHUNK_SIZE];
                let mut left = size;
                while left > 0 {
                    let want = (left as usize).min(buf.len());
                    let n = f
                        .read(&mut buf[..want])
                        .map_err(|e| format!("Read failed: {e}"))?;
                    if n == 0 {
                        return Err("Unexpected EOF while hashing resumed segment.".to_string());
                    }
                    sha256_hasher.update(&buf[..n]);
                    left -= n as u64;
                }
                Ok::<Sha256, String>(sha256_hasher)
            })
            .await
            .map_err(|e| format!("hash task join error: {e}"))??;
            sha256_hasher = digest_state;
            global_plain_sent = global_plain_sent.saturating_add(seg.size);
            continue;
        }

        let include_e2ee_header = seg.index == 0;
        let wire_size = if encrypted {
            encrypted_segment_wire_size(seg.size, E2EE_DEFAULT_BLOCK_SIZE, include_e2ee_header)
        } else {
            seg.size
        };
        let total_parts = wire_size.div_ceil(UPLOAD_CHUNK_SIZE as u64) as i32;
        let is_big = wire_size > BIG_FILE_THRESHOLD_BYTES;

        let resume_cp = existing_cp.as_ref().filter(|cp| {
            cp.segment_index == seg.index
                && cp.total_parts == total_parts
                && cp.completed_parts >= 0
                && cp.completed_parts <= total_parts
        });

        let file_id = match resume_cp.and_then(|cp| cp.file_id_str.parse::<i64>().ok()) {
            Some(id) => id,
            None => random_i64()?,
        };
        let resume_completed_parts = resume_cp.map(|cp| cp.completed_parts).unwrap_or(0);

        let encryptor = if let Some(key) = e2ee_key.as_ref() {
            let salt = match file_salt_b64
                .as_deref()
                .and_then(decode_salt_b64)
                .or_else(|| {
                    resume_cp
                        .and_then(|cp| cp.file_salt_b64.as_deref())
                        .and_then(decode_salt_b64)
                }) {
                Some(s) => s,
                None if seg.index > 0 || !include_e2ee_header || resume_completed_parts > 0 => {
                    return Err(
                        "Missing E2EE file salt for resumed upload; restart upload to avoid corrupting encryption."
                            .to_string(),
                    );
                }
                None => random_salt()?,
            };
            file_salt_b64 = Some(encode_base64_small(&salt));
            let mut enc = Tde1StreamEncryptor::new(key, E2EE_DEFAULT_BLOCK_SIZE, salt)?;
            if !include_e2ee_header {
                let start_block = u32::try_from(seg.offset / (E2EE_DEFAULT_BLOCK_SIZE as u64))
                    .map_err(|_| "E2EE block index exceeds u32 limit.".to_string())?;
                enc.set_block_index(start_block);
            }
            Some(enc)
        } else {
            None
        };

        let mut md5_hasher = if !is_big {
            Some(md5::Context::new())
        } else {
            None
        };

        let mut contiguous_prefix = resume_completed_parts;
        let mut out_of_order: BTreeSet<i32> = BTreeSet::new();
        let mut last_persisted_prefix = resume_completed_parts;
        let mut last_cp_save = Instant::now();
        let mut last_emit = Instant::now() - PROGRESS_EMIT_INTERVAL;
        let mut part_buf: Vec<u8> = Vec::with_capacity(UPLOAD_CHUNK_SIZE * 2);
        let mut read_buf = vec![0u8; UPLOAD_CHUNK_SIZE];
        let mut next_part_index = 0i32;
        let mut seek_offset = seg.offset;
        let mut plain_left = seg.size;
        let mut encryptor = encryptor;

        // Fast-resume for big files: hash skipped plaintext prefix once and encrypt only
        // the single boundary block straddling `resume_completed_parts * UPLOAD_CHUNK_SIZE`.
        let skip_wire = (resume_completed_parts as u64) * (UPLOAD_CHUNK_SIZE as u64);
        let mut header_emitted = false;
        if is_big && resume_completed_parts > 0 && skip_wire > 0 {
            if let Some(enc) = encryptor.as_mut() {
                let header_len = if include_e2ee_header {
                    E2EE_HEADER_BYTES as u64
                } else {
                    0
                };
                if skip_wire >= header_len {
                    header_emitted = true;
                    let payload_skip = skip_wire - header_len;
                    let frame_size = (E2EE_DEFAULT_BLOCK_SIZE as u64) + 20;
                    let full_blocks = payload_skip / frame_size;
                    let boundary_off = (payload_skip % frame_size) as usize;
                    let skip_plain =
                        full_blocks.saturating_mul(E2EE_DEFAULT_BLOCK_SIZE as u64).min(seg.size);
                    let start_block = if include_e2ee_header {
                        0u32
                    } else {
                        u32::try_from(seg.offset / (E2EE_DEFAULT_BLOCK_SIZE as u64))
                            .map_err(|_| "E2EE block index exceeds u32 limit.".to_string())?
                    };
                    let new_block_idx = start_block
                        .checked_add(
                            u32::try_from(full_blocks)
                                .map_err(|_| "E2EE resume block index overflow.".to_string())?,
                        )
                        .ok_or_else(|| "E2EE resume block index overflow.".to_string())?;
                    enc.set_block_index(new_block_idx);

                    if skip_plain > 0 {
                        let path_clone = local_path.clone();
                        let off = seg.offset;
                        let mut h = sha256_hasher;
                        sha256_hasher = tauri::async_runtime::spawn_blocking(move || {
                            let mut f = File::open(&path_clone)
                                .map_err(|e| format!("Failed opening {}: {e}", path_clone.display()))?;
                            f.seek(SeekFrom::Start(off))
                                .map_err(|e| format!("Seek failed: {e}"))?;
                            let mut buf = vec![0u8; UPLOAD_CHUNK_SIZE];
                            let mut left = skip_plain;
                            while left > 0 {
                                let want = (left as usize).min(buf.len());
                                let n = f
                                    .read(&mut buf[..want])
                                    .map_err(|e| format!("Read failed: {e}"))?;
                                if n == 0 {
                                    return Err("Unexpected EOF while hashing resumed upload.".to_string());
                                }
                                h.update(&buf[..n]);
                                left -= n as u64;
                            }
                            Ok::<_, String>(h)
                        })
                        .await
                        .map_err(|e| format!("Resume hash task failed: {e}"))??;
                    }
                    seek_offset = seg.offset.saturating_add(skip_plain);
                    plain_left = seg.size.saturating_sub(skip_plain);
                    next_part_index = resume_completed_parts;

                    if boundary_off > 0 && plain_left > 0 {
                        let want = (plain_left as usize).min(UPLOAD_CHUNK_SIZE);
                        let path_clone = local_path.clone();
                        let off = seek_offset;
                        let mut h = sha256_hasher;
                        let mut enc_owned = encryptor.take().unwrap();
                        let mut rb = std::mem::take(&mut read_buf);
                        let (ret_h, ret_enc, ret_rb, tail_frame, filled) =
                            tauri::async_runtime::spawn_blocking(move || {
                                let mut f = File::open(&path_clone)
                                    .map_err(|e| format!("Failed opening {}: {e}", path_clone.display()))?;
                                f.seek(SeekFrom::Start(off))
                                    .map_err(|e| format!("Seek failed: {e}"))?;
                                let mut filled = 0usize;
                                while filled < want {
                                    let n = f
                                        .read(&mut rb[filled..want])
                                        .map_err(|e| format!("Read failed: {e}"))?;
                                    if n == 0 {
                                        return Err("Unexpected EOF while reading boundary block.".to_string());
                                    }
                                    filled += n;
                                }
                                h.update(&rb[..filled]);
                                let mut frame = Vec::with_capacity(filled + 20);
                                enc_owned.encrypt_block_into(&rb[..filled], &mut frame)?;
                                let tail = if boundary_off < frame.len() {
                                    frame[boundary_off..].to_vec()
                                } else {
                                    Vec::new()
                                };
                                Ok::<_, String>((h, enc_owned, rb, tail, filled))
                            })
                            .await
                            .map_err(|e| format!("Resume boundary task failed: {e}"))??;
                        sha256_hasher = ret_h;
                        encryptor = Some(ret_enc);
                        read_buf = ret_rb;
                        part_buf.extend_from_slice(&tail_frame);
                        seek_offset = seek_offset.saturating_add(filled as u64);
                        plain_left = plain_left.saturating_sub(filled as u64);
                    }
                }
            } else {
                let skip_plain = skip_wire.min(seg.size);
                let path_clone = local_path.clone();
                let off = seg.offset;
                let mut h = sha256_hasher;
                sha256_hasher = tauri::async_runtime::spawn_blocking(move || {
                    let mut f = File::open(&path_clone)
                        .map_err(|e| format!("Failed opening {}: {e}", path_clone.display()))?;
                    f.seek(SeekFrom::Start(off))
                        .map_err(|e| format!("Seek failed: {e}"))?;
                    let mut buf = vec![0u8; UPLOAD_CHUNK_SIZE];
                    let mut left = skip_plain;
                    while left > 0 {
                        let want = (left as usize).min(buf.len());
                        let n = f
                            .read(&mut buf[..want])
                            .map_err(|e| format!("Read failed: {e}"))?;
                        if n == 0 {
                            return Err("Unexpected EOF while hashing resumed upload.".to_string());
                        }
                        h.update(&buf[..n]);
                        left -= n as u64;
                    }
                    Ok::<_, String>(h)
                })
                .await
                .map_err(|e| format!("Resume hash task failed: {e}"))??;
                seek_offset = seg.offset.saturating_add(skip_plain);
                plain_left = seg.size.saturating_sub(skip_plain);
                next_part_index = resume_completed_parts;
            }
        }

        if include_e2ee_header && !header_emitted {
            if let Some(enc) = encryptor.as_ref() {
                part_buf.extend_from_slice(&enc.header);
            }
        }

        let mut reader_state = Some((
            {
                let mut f = File::open(&local_path)
                    .map_err(|e| format!("Failed opening {}: {e}", local_path.display()))?;
                f.seek(SeekFrom::Start(seek_offset))
                    .map_err(|e| format!("Seek failed: {e}"))?;
                f
            },
            read_buf,
            sha256_hasher,
            encryptor,
        ));

        let mut in_flight: JoinSet<Result<(i32, usize, bool), String>> = JoinSet::new();
        let mut seg_wire_sent = (resume_completed_parts as u64) * (UPLOAD_CHUNK_SIZE as u64);

        let mut last_cp_task: Option<tauri::async_runtime::JoinHandle<()>> = None;
        let mut drain_one = |joined: Result<Result<(i32, usize, bool), String>, tokio::task::JoinError>,
                             curr_conc: &mut usize,
                             clean_count: &mut usize|
         -> Result<(), String> {
            let (part_idx, part_len, hit_throttle) = joined
                .map_err(|e| format!("Upload worker panic: {e}"))??;
            if part_idx == contiguous_prefix {
                contiguous_prefix += 1;
                while out_of_order.remove(&contiguous_prefix) {
                    contiguous_prefix += 1;
                }
            } else if part_idx > contiguous_prefix {
                out_of_order.insert(part_idx);
            }
            seg_wire_sent = seg_wire_sent.saturating_add(part_len as u64);
            if hit_throttle {
                *curr_conc = next_concurrency_after_flood(*curr_conc);
                *clean_count = 0;
            } else {
                let (next_c, next_clean) = next_concurrency_after_clean_ack(
                    *curr_conc,
                    target_concurrency,
                    *clean_count,
                );
                *curr_conc = next_c;
                *clean_count = next_clean;
            }

            let prefix = contiguous_prefix;
            let should_save_cp = prefix > last_persisted_prefix
                && (prefix - last_persisted_prefix >= CHECKPOINT_SAVE_EVERY_PARTS
                    || last_cp_save.elapsed() >= CHECKPOINT_SAVE_INTERVAL
                    || prefix >= total_parts);
            if can_resume
                && should_save_cp
                && (prefix >= total_parts
                    || last_cp_task.as_ref().is_none_or(|t| t.inner().is_finished()))
            {
                last_persisted_prefix = prefix;
                last_cp_save = Instant::now();
                let store_bg = cp_store.clone();
                let cp = UploadCheckpoint {
                    key: cp_key.clone(),
                    segment_index: seg.index,
                    file_id_str: file_id.to_string(),
                    total_parts,
                    completed_parts: prefix,
                    file_salt_b64: file_salt_b64.clone(),
                    block_size: if encrypted {
                        Some(E2EE_DEFAULT_BLOCK_SIZE)
                    } else {
                        None
                    },
                    completed_segments: completed_segments.clone(),
                    max_plain_segment_bytes: Some(max_plain_seg),
                    encrypted,
                    updated_at: now_unix_ms(),
                };
                last_cp_task = Some(tauri::async_runtime::spawn_blocking(move || {
                    let _ = store_bg.save(cp, now_unix_ms());
                }));
            }

            let bytes_sent = global_plain_sent.saturating_add(seg_wire_sent.min(seg.size));
            if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL || bytes_sent >= plain_size {
                last_emit = Instant::now();
                let _ = app.emit(
                    "mtproto-upload-progress",
                    NativeUploadProgress {
                        transfer_id: req.transfer_id.clone(),
                        bytes_sent,
                        total_bytes: plain_size,
                        segment_index: seg.index,
                        total_segments,
                        concurrency: *curr_conc,
                    },
                );
            }
            Ok(())
        };

        while plain_left > 0 || !part_buf.is_empty() {
            if plain_left > 0 && part_buf.len() < UPLOAD_CHUNK_SIZE {
                let want = (plain_left as usize).min(UPLOAD_CHUNK_SIZE);
                let (mut f, mut read_buf, mut hasher, mut enc_opt) = reader_state
                    .take()
                    .ok_or_else(|| "Upload reader state missing.".to_string())?;
                let mut local_part_buf = std::mem::take(&mut part_buf);
                let (ret_f, ret_read, ret_hasher, ret_enc, ret_part_buf, filled) =
                    tauri::async_runtime::spawn_blocking(move || {
                        let filled = read_next_upload_chunk(
                            &mut f,
                            &mut read_buf,
                            &mut hasher,
                            &mut enc_opt,
                            &mut local_part_buf,
                            want,
                        )?;
                        Ok::<_, String>((f, read_buf, hasher, enc_opt, local_part_buf, filled))
                    })
                    .await
                    .map_err(|e| format!("Upload read task failed: {e}"))??;
                reader_state = Some((ret_f, ret_read, ret_hasher, ret_enc));
                part_buf = ret_part_buf;
                plain_left -= filled as u64;
            }

            let flush_ready = part_buf.len() >= UPLOAD_CHUNK_SIZE || (plain_left == 0 && !part_buf.is_empty());
            if !flush_ready {
                continue;
            }
            let take = part_buf.len().min(UPLOAD_CHUNK_SIZE);
            let part_bytes: Vec<u8> = if part_buf.len() == take {
                std::mem::take(&mut part_buf)
            } else {
                part_buf.drain(..take).collect()
            };
            if let Some(md5) = md5_hasher.as_mut() {
                md5.consume(&part_bytes);
            }

            let part_idx = next_part_index;
            next_part_index += 1;
            if part_idx < resume_completed_parts {
                continue;
            }

            while in_flight.len() >= current_concurrency {
                if let Some(joined) = in_flight.join_next().await {
                    drain_one(joined, &mut current_concurrency, &mut clean_acks)?;
                }
            }

            let app_clone = app.clone();
            let tid_clone = req.transfer_id.clone();
            let rt_clone = Arc::clone(&runtime);
            let cd_clone = Arc::clone(&cooldown);
            let cancel_clone = cancel_rx.clone();
            let part_len = part_bytes.len();
            in_flight.spawn(async move {
                let throttled = upload_part_with_retry(
                    &app_clone,
                    &tid_clone,
                    &rt_clone,
                    &cd_clone,
                    &cancel_clone,
                    max_flood_wait,
                    is_big,
                    file_id,
                    part_idx,
                    total_parts,
                    part_bytes,
                )
                .await?;
                Ok((part_idx, part_len, throttled))
            });
        }

        while let Some(joined) = in_flight.join_next().await {
            drain_one(joined, &mut current_concurrency, &mut clean_acks)?;
        }
        if let Some(cp_task) = last_cp_task.take() {
            let _ = cp_task.await;
        }
        let (_, _, ret_hasher, _) = reader_state
            .take()
            .ok_or_else(|| "Upload reader state missing.".to_string())?;
        sha256_hasher = ret_hasher;

        if *cancel_rx.borrow() {
            return Err("Upload cancelled.".to_string());
        }

        let wire_base_name = if encrypted {
            "blob.bin"
        } else {
            &req.file_name
        };
        let seg_file_name = build_segment_file_name(wire_base_name, seg.index, total_segments);
        let seg_caption = build_segment_caption(
            &req.caption,
            &req.folder_path,
            wire_base_name,
            seg.index,
            total_segments,
            encrypted,
        );

        let input_file = if is_big {
            tl::enums::InputFile::Big(tl::types::InputFileBig {
                id: file_id,
                parts: total_parts,
                name: seg_file_name.clone(),
            })
        } else {
            let md5_checksum = md5_hasher
                .map(|m| format!("{:x}", m.finalize()))
                .unwrap_or_default();
            tl::enums::InputFile::File(tl::types::InputFile {
                id: file_id,
                parts: total_parts,
                name: seg_file_name.clone(),
                md5_checksum,
            })
        };

        let thumb = if seg.index == 0 && !encrypted {
            upload_optional_thumb(&runtime, req.thumb_path.as_deref()).await
        } else {
            None
        };

        let random_id = random_i64()?;
        let media = tl::enums::InputMedia::UploadedDocument(tl::types::InputMediaUploadedDocument {
            nosound_video: false,
            force_file: true,
            spoiler: false,
            file: input_file,
            thumb,
            mime_type: if encrypted {
                "application/octet-stream".to_string()
            } else {
                req.mime_type.clone()
            },
            attributes: vec![tl::enums::DocumentAttribute::Filename(
                tl::types::DocumentAttributeFilename {
                    file_name: seg_file_name,
                },
            )],
            stickers: None,
            video_cover: None,
            video_timestamp: None,
            ttl_seconds: None,
        });

        let send_req = tl::functions::messages::SendMedia {
            silent: true,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: input_peer.clone(),
            reply_to: None,
            media,
            message: seg_caption,
            random_id,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            send_as: None,
            quick_reply_shortcut: None,
            effect: None,
            allow_paid_stars: None,
            suggested_post: None,
        };
        let mut updates_opt = None;
        for commit_attempt in 0..MAX_PART_RETRIES {
            cooldown
                .wait_abortable(Some(max_flood_wait), Some(&cancel_rx))
                .await?;
            if *cancel_rx.borrow() {
                return Err("Upload cancelled.".to_string());
            }
            let mut commit_cancel = cancel_rx.clone();
            let send_res = tokio::select! {
                biased;
                _ = async {
                    while !*commit_cancel.borrow() {
                        if commit_cancel.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                } => return Err("Upload cancelled.".to_string()),
                timed = tokio::time::timeout(UPLOAD_RPC_TIMEOUT, runtime.client.invoke(&send_req)) => timed,
            };
            match send_res {
                Err(_) => {
                    if commit_attempt + 1 < MAX_PART_RETRIES {
                        let wait_ms = (500u64 << commit_attempt.min(5)).min(8_000);
                        let _ = app.emit(
                            "mtproto-upload-retry",
                            NativeUploadRetry {
                                transfer_id: req.transfer_id.clone(),
                                attempt: commit_attempt + 1,
                                max_attempts: MAX_PART_RETRIES,
                                wait_ms,
                                flood_seconds: None,
                                label: "messages.SendMedia timeout".to_string(),
                            },
                        );
                        let mut rx_sleep = cancel_rx.clone();
                        tokio::select! {
                            biased;
                            _ = async {
                                while !*rx_sleep.borrow() {
                                    if rx_sleep.changed().await.is_err() {
                                        std::future::pending::<()>().await;
                                    }
                                }
                            } => return Err("Upload cancelled.".to_string()),
                            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                        }
                        continue;
                    }
                    return Err("messages.SendMedia timed out.".to_string());
                }
                Ok(Ok(u)) => {
                    updates_opt = Some(u);
                    break;
                }
                Ok(Err(e)) => {
                    let msg = e.to_string();
                    if let Some(secs) =
                        parse_flood_wait_error(&e).or_else(|| parse_flood_wait_message(&msg))
                    {
                        let clamped = clamp_flood_wait(secs);
                        cooldown.record_flood_wait(clamped);
                        if clamped > max_flood_wait.as_secs() {
                            return Err(format!(
                                "FLOOD_WAIT_ABORT: Telegram requested a {clamped}s cooldown (exceeds {}s cap)",
                                max_flood_wait.as_secs()
                            ));
                        }
                        if commit_attempt + 1 < MAX_PART_RETRIES {
                            let _ = app.emit(
                                "mtproto-upload-retry",
                                NativeUploadRetry {
                                    transfer_id: req.transfer_id.clone(),
                                    attempt: commit_attempt + 1,
                                    max_attempts: MAX_PART_RETRIES,
                                    wait_ms: clamped * 1000,
                                    flood_seconds: Some(clamped),
                                    label: format!("FLOOD_WAIT_{clamped}"),
                                },
                            );
                            continue;
                        }
                    } else if !is_hard_error(&msg)
                        && is_transport_retry_error(&msg)
                        && commit_attempt + 1 < MAX_PART_RETRIES
                    {
                        let wait_ms = (500u64 << commit_attempt.min(5)).min(8_000);
                        let _ = app.emit(
                            "mtproto-upload-retry",
                            NativeUploadRetry {
                                transfer_id: req.transfer_id.clone(),
                                attempt: commit_attempt + 1,
                                max_attempts: MAX_PART_RETRIES,
                                wait_ms,
                                flood_seconds: None,
                                label: msg,
                            },
                        );
                        let mut rx_sleep = cancel_rx.clone();
                        tokio::select! {
                            biased;
                            _ = async {
                                while !*rx_sleep.borrow() {
                                    if rx_sleep.changed().await.is_err() {
                                        std::future::pending::<()>().await;
                                    }
                                }
                            } => return Err("Upload cancelled.".to_string()),
                            _ = tokio::time::sleep(Duration::from_millis(wait_ms)) => {}
                        }
                        continue;
                    }
                    return Err(format!("messages.SendMedia failed: {e}"));
                }
            }
        }
        let updates = updates_opt
            .ok_or_else(|| "messages.SendMedia failed after retries.".to_string())?;

        let msg_id = extract_sent_message_id(&updates, random_id, req.channel.channel_id)
            .ok_or_else(|| "messages.SendMedia response did not include a message id.".to_string())?;

        completed_segments.push(TeleFileSegmentRecord {
            message_id: msg_id,
            size: wire_size,
            index: seg.index,
        });
        global_plain_sent = global_plain_sent.saturating_add(seg.size);

        if can_resume {
            let store_bg = cp_store.clone();
            let cp = UploadCheckpoint {
                key: cp_key.clone(),
                segment_index: seg.index + 1,
                file_id_str: String::new(),
                total_parts: 0,
                completed_parts: 0,
                file_salt_b64: file_salt_b64.clone(),
                block_size: if encrypted {
                    Some(E2EE_DEFAULT_BLOCK_SIZE)
                } else {
                    None
                },
                completed_segments: completed_segments.clone(),
                max_plain_segment_bytes: Some(max_plain_seg),
                encrypted,
                updated_at: now_unix_ms(),
            };
            let _ = tauri::async_runtime::spawn_blocking(move || {
                let _ = store_bg.save(cp, now_unix_ms());
            })
            .await;
        }
    }

    if can_resume {
        let clear_key = cp_key.clone();
        let store_bg = cp_store.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            let _ = store_bg.clear(&clear_key);
        })
        .await;
    }
    let plain_sha256_hex = to_hex_lower(&sha256_hasher.finalize());

    Ok(NativeUploadResult {
        segments: completed_segments,
        plain_size,
        plain_sha256_hex,
        encrypted,
        file_salt_b64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_single_and_multi_segments_accurately() {
        assert!(plan_file_segments(0, 100).is_empty());
        assert_eq!(
            plan_file_segments(50, 100),
            vec![PlannedSegment {
                index: 0,
                offset: 0,
                size: 50,
            }]
        );
        assert_eq!(
            plan_file_segments(250, 100),
            vec![
                PlannedSegment {
                    index: 0,
                    offset: 0,
                    size: 100,
                },
                PlannedSegment {
                    index: 1,
                    offset: 100,
                    size: 100,
                },
                PlannedSegment {
                    index: 2,
                    offset: 200,
                    size: 50,
                },
            ]
        );
    }

    #[test]
    fn computes_md5_and_encrypted_part_count_parity() {
        let mut ctx = md5::Context::new();
        ctx.consume(b"abc");
        assert_eq!(
            format!("{:x}", ctx.finalize()),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        // 1 MiB plain encrypted with 512 KiB blocks -> 32 + 2*(4+16) + 1 MiB
        let wire = encrypted_segment_wire_size(1024 * 1024, E2EE_DEFAULT_BLOCK_SIZE, true);
        assert_eq!(wire, 32 + 40 + 1024 * 1024);
        let cont_wire = encrypted_segment_wire_size(1024 * 1024, E2EE_DEFAULT_BLOCK_SIZE, false);
        assert_eq!(cont_wire, 40 + 1024 * 1024);
        let parts = wire.div_ceil(UPLOAD_CHUNK_SIZE as u64);
        assert_eq!(parts, 3);
    }

    #[test]
    fn builds_multi_segment_captions_and_filenames() {
        assert_eq!(build_segment_file_name("big.bin", 0, 1), "big.bin");
        assert_eq!(build_segment_file_name("big.bin", 0, 2), "big.bin.part001");
        assert_eq!(build_segment_file_name("big.bin", 1, 2), "big.bin.part002");

        let cap0 = build_segment_caption("fallback", "/Videos", "big.bin", 0, 2, false);
        assert!(cap0.starts_with("teledrive_file:"));
        assert!(cap0.contains("\"seg\":0") && cap0.contains("\"totalSegs\":2"));
        assert!(cap0.contains("\"name\":\"big.bin\""));

        let cap1 = build_segment_caption("fallback", "/Videos", "big.bin", 1, 2, false);
        assert!(cap1.starts_with("teledrive_file_part:"));
        assert!(cap1.contains("\"seg\":1") && cap1.contains("\"totalSegs\":2"));

        // Encrypted single- and multi-segment captions must never leak file names or folders.
        assert_eq!(
            build_segment_caption("secret caption", "/Private", "secret.pdf", 0, 1, true),
            ""
        );
        let enc_cap0 = build_segment_caption("secret", "/Private", "secret.pdf", 0, 2, true);
        assert!(enc_cap0.starts_with("teledrive_file:"));
        assert!(enc_cap0.contains("\"folder\":\"/\""));
        assert!(!enc_cap0.contains("Private") && !enc_cap0.contains("secret") && !enc_cap0.contains("\"name\""));
    }

    #[test]
    fn reads_multi_chunk_plain_uploads_without_shrinking_read_buf() {
        for total_len in [
            UPLOAD_CHUNK_SIZE,
            UPLOAD_CHUNK_SIZE + 1,
            UPLOAD_CHUNK_SIZE * 2,
            UPLOAD_CHUNK_SIZE * 3 + 17,
        ] {
            let input: Vec<u8> = (0..total_len).map(|i| (i % 251) as u8).collect();
            let mut cursor = std::io::Cursor::new(&input);
            let mut read_buf = vec![0u8; UPLOAD_CHUNK_SIZE];
            let mut hasher = Sha256::new();
            let mut enc_opt = None;
            let mut out = Vec::with_capacity(total_len);
            let mut left = total_len;
            while left > 0 {
                let want = left.min(UPLOAD_CHUNK_SIZE);
                let mut part_buf = Vec::new();
                let filled = read_next_upload_chunk(
                    &mut cursor,
                    &mut read_buf,
                    &mut hasher,
                    &mut enc_opt,
                    &mut part_buf,
                    want,
                )
                .unwrap();
                assert_eq!(filled, want);
                assert_eq!(read_buf.len(), UPLOAD_CHUNK_SIZE);
                out.extend_from_slice(&part_buf);
                left -= filled;
            }
            assert_eq!(out, input);
            let expected_hash = to_hex_lower(&Sha256::digest(&input));
            assert_eq!(to_hex_lower(&hasher.finalize()), expected_hash);
        }
    }

    #[test]
    fn extracts_message_id_from_updates_short_and_channel_update() {
        let short = tl::enums::Updates::UpdateShortSentMessage(
            tl::types::UpdateShortSentMessage {
                out: true,
                id: 777,
                pts: 1,
                pts_count: 1,
                date: 100,
                media: None,
                entities: None,
                ttl_period: None,
            },
        );
        assert_eq!(extract_sent_message_id(&short, 123, 999), Some(777));

        let combined = tl::enums::Updates::Updates(tl::types::Updates {
            updates: vec![tl::enums::Update::MessageId(tl::types::UpdateMessageId {
                id: 888,
                random_id: 42,
            })],
            users: Vec::new(),
            chats: Vec::new(),
            date: 100,
            seq: 1,
        });
        assert_eq!(extract_sent_message_id(&combined, 42, 999), Some(888));

        let wrong_channel = tl::enums::Updates::Updates(tl::types::Updates {
            updates: vec![tl::enums::Update::NewChannelMessage(
                tl::types::UpdateNewChannelMessage {
                    message: tl::enums::Message::Message(tl::types::Message {
                        out: true,
                        mentioned: false,
                        media_unread: false,
                        silent: false,
                        post: true,
                        from_scheduled: false,
                        legacy: false,
                        edit_hide: false,
                        pinned: false,
                        noforwards: false,
                        invert_media: false,
                        offline: false,
                        video_processing_pending: false,
                        paid_suggested_post_stars: false,
                        paid_suggested_post_ton: false,
                        id: 999,
                        from_id: None,
                        from_boosts_applied: None,
                        peer_id: tl::enums::Peer::Channel(tl::types::PeerChannel {
                            channel_id: 111,
                        }),
                        saved_peer_id: None,
                        fwd_from: None,
                        via_bot_id: None,
                        via_business_bot_id: None,
                        reply_to: None,
                        date: 100,
                        message: String::new(),
                        media: None,
                        reply_markup: None,
                        entities: None,
                        views: None,
                        forwards: None,
                        replies: None,
                        edit_date: None,
                        post_author: None,
                        grouped_id: None,
                        reactions: None,
                        restriction_reason: None,
                        ttl_period: None,
                        quick_reply_shortcut_id: None,
                        effect: None,
                        factcheck: None,
                        report_delivery_until_date: None,
                        paid_message_stars: None,
                        suggested_post: None,
                        schedule_repeat_period: None,
                        summary_from_language: None,
                        from_rank: None,
                        guestchat_via_from: None,
                        rich_message: None,
                    }),
                    pts: 1,
                    pts_count: 1,
                },
            )],
            users: Vec::new(),
            chats: Vec::new(),
            date: 100,
            seq: 1,
        });
        assert_eq!(extract_sent_message_id(&wrong_channel, 42, 222), None);
        assert_eq!(extract_sent_message_id(&wrong_channel, 42, 111), Some(999));
    }
}
