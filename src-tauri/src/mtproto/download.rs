//! Native zero-JS MTProto read path (Phase 2 M1).
//!
//! Streams single- or multi-segment plain and `TDE1`-encrypted Telegram files
//! directly into disk files (`.part` atomic rename), prefix buffers, thumbnail
//! batches, `zip_writer::ZipSession` archives, and `media_stream.rs` loopback
//! HTTP `206` sockets without passing file chunks across WebView IPC.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs::{self, OpenOptions};
use std::future::Future;
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use grammers_mtsender::InvocationError;
use grammers_tl_types as tl;
use serde::{Deserialize, Deserializer, Serialize};
use tauri::{AppHandle, Emitter};
use tokio::sync::{watch, Semaphore};

use crate::mtproto::cooldown::parse_flood_wait_error;
use crate::mtproto::runtime::MtprotoRuntime;
use crate::mtproto::tde1::{self, Tde1StreamDecryptor};
use crate::zip_writer::ZipSession;
use crate::{normalize_local_file_path, temp_sibling};

const MIN_ALIGN_BYTES: u64 = 4 * 1024;
const MAX_UPLOAD_CHUNK_BYTES: u64 = 512 * 1024;
const STREAM_PREFETCH_CONCURRENCY: usize =
    if cfg!(any(target_os = "android", target_os = "ios")) { 2 } else { 4 };
const MAX_PREFIX_BYTES: usize = 8 * 1024 * 1024;
const DISK_BUF_BYTES: usize =
    if cfg!(any(target_os = "android", target_os = "ios")) { 128 * 1024 } else { 256 * 1024 };
const THUMB_CONCURRENCY: usize = 4;
const FILE_MIGRATE_CODE: i32 = 303;
const GET_MESSAGES_BATCH: usize = 100;
const PROGRESS_EMIT_INTERVAL: Duration = Duration::from_millis(120);
const DOWNLOAD_RPC_TIMEOUT: Duration = Duration::from_secs(30);

static PART_SEQ: AtomicU64 = AtomicU64::new(0);

fn format_invocation_error(prefix: &str, err: &InvocationError) -> String {
    if let Some(secs) = parse_flood_wait_error(err) {
        format!("FLOOD_WAIT_{secs} ({prefix})")
    } else {
        format!("{prefix}: {err}")
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeDownloadProgress {
    pub transfer_id: String,
    pub bytes_received: u64,
    pub total_bytes: u64,
}

static ACTIVE_DOWNLOADS: OnceLock<Mutex<HashMap<String, watch::Sender<bool>>>> = OnceLock::new();

fn active_downloads() -> &'static Mutex<HashMap<String, watch::Sender<bool>>> {
    ACTIVE_DOWNLOADS.get_or_init(|| Mutex::new(HashMap::new()))
}

struct ActiveDownloadGuard {
    id: String,
    tx: watch::Sender<bool>,
}

impl Drop for ActiveDownloadGuard {
    fn drop(&mut self) {
        if let Ok(mut map) = active_downloads().lock() {
            if map.get(&self.id).is_some_and(|cur| cur.same_channel(&self.tx)) {
                map.remove(&self.id);
            }
        }
    }
}

pub fn cancel_download(transfer_id: &str) -> bool {
    let Ok(map) = active_downloads().lock() else {
        return false;
    };
    if let Some(tx) = map.get(transfer_id) {
        let _ = tx.send(true);
        return true;
    }
    false
}

/// Signals all in-flight native downloads to cancel (called on app exit).
pub fn cancel_all_downloads() {
    let senders: Vec<watch::Sender<bool>> = {
        let Ok(map) = active_downloads().lock() else {
            return;
        };
        map.values().cloned().collect()
    };
    for tx in senders {
        let _ = tx.send(true);
    }
}

fn register_download_cancel(transfer_id: Option<&str>) -> (Option<ActiveDownloadGuard>, Option<watch::Receiver<bool>>) {
    let Some(id) = transfer_id.filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    let (tx, rx) = watch::channel(false);
    if let Ok(mut map) = active_downloads().lock() {
        map.insert(id.to_string(), tx.clone());
    }
    (Some(ActiveDownloadGuard { id: id.to_string(), tx }), Some(rx))
}

fn de_i64_str_or_num<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrNum {
        Str(String),
        Num(i64),
    }
    match StrOrNum::deserialize(deserializer)? {
        StrOrNum::Num(n) => Ok(n),
        StrOrNum::Str(s) => s.trim().parse::<i64>().map_err(serde::de::Error::custom),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChannelRef {
    #[serde(deserialize_with = "de_i64_str_or_num")]
    pub channel_id: i64,
    #[serde(deserialize_with = "de_i64_str_or_num")]
    pub access_hash: i64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeFileSpec {
    pub channel: ChannelRef,
    /// Ordered Telegram message IDs forming the file (1 for normal files, N for multi-segment).
    pub message_ids: Vec<i32>,
    /// Expected plaintext total byte length (for encrypted files this is the unencrypted size).
    pub plain_size: u64,
    /// Optional base64-encoded 32-byte AES-256-GCM key for `TDE1` encrypted files.
    pub e2ee_key_b64: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ZipEntrySpec {
    pub entry_name: String,
    pub mtime_unix: Option<i64>,
    pub file: NativeFileSpec,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThumbnailBatchItem {
    pub message_id: i32,
    pub bytes: Option<Vec<u8>>,
}

#[derive(Clone)]
pub struct NativeStreamSource {
    pub runtime: Arc<MtprotoRuntime>,
    pub spec: NativeFileSpec,
    pub key: Option<[u8; 32]>,
    resolved: Arc<tokio::sync::RwLock<Option<Vec<ResolvedSegment>>>>,
}

impl NativeStreamSource {
    pub fn new(runtime: Arc<MtprotoRuntime>, spec: NativeFileSpec) -> Result<Self, String> {
        let key = decode_optional_key(spec.e2ee_key_b64.as_deref())?;
        Ok(Self {
            runtime,
            spec,
            key,
            resolved: Arc::new(tokio::sync::RwLock::new(None)),
        })
    }

    /// Re-fetches Telegram message locations (refreshes expired `file_reference`
    /// tokens during long paused video playback) with double-checked write lock
    /// to prevent thundering-herd duplicate RPCs on concurrent Range probes.
    pub async fn segments(&self) -> Result<Vec<ResolvedSegment>, String> {
        if let Some(cached) = self.resolved.read().await.as_ref() {
            return Ok(cached.clone());
        }
        let mut guard = self.resolved.write().await;
        if let Some(cached) = guard.as_ref() {
            return Ok(cached.clone());
        }
        let fresh =
            resolve_segment_locations(&self.runtime, &self.spec.channel, &self.spec.message_ids)
                .await?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    /// Re-fetches Telegram message locations (refreshes expired `file_reference`
    /// tokens during long paused video playback).
    pub async fn refresh_segments(&self) -> Result<Vec<ResolvedSegment>, String> {
        let mut guard = self.resolved.write().await;
        let fresh =
            resolve_segment_locations(&self.runtime, &self.spec.channel, &self.spec.message_ids)
                .await?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }
}

#[derive(Debug, Clone)]
pub struct ResolvedSegment {
    pub message_id: i32,
    pub location: tl::enums::InputFileLocation,
    pub dc_id: i32,
    pub wire_size: u64,
    pub thumb_location: Option<tl::enums::InputFileLocation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SegmentSlice {
    pub segment_index: usize,
    pub local_start: u64,
    pub local_end: u64, // inclusive
}

/// Decodes an optional base64-encoded 32-byte AES-256-GCM key.
pub fn decode_optional_key(key_b64: Option<&str>) -> Result<Option<[u8; 32]>, String> {
    let Some(raw) = key_b64.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let bytes = crate::decode_base64(raw)?;
    if bytes.len() != 32 {
        return Err(format!(
            "Invalid TDE1 key length: expected 32 bytes, got {}.",
            bytes.len()
        ));
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    Ok(Some(key))
}

/// Maps a global wire byte range `[start, end]` (inclusive) across ordered segments.
pub(crate) fn slice_segments_for_range(
    segment_sizes: &[u64],
    start: u64,
    end: u64,
) -> Vec<SegmentSlice> {
    if segment_sizes.is_empty() || end < start {
        return Vec::new();
    }
    let mut slices = Vec::new();
    let mut cursor = 0u64;
    for (idx, &size) in segment_sizes.iter().enumerate() {
        if size == 0 {
            continue;
        }
        let seg_end = cursor.saturating_add(size - 1);
        if seg_end >= start && cursor <= end {
            let local_start = start.saturating_sub(cursor);
            let local_end = end.min(seg_end) - cursor;
            slices.push(SegmentSlice {
                segment_index: idx,
                local_start,
                local_end,
            });
        }
        cursor = cursor.saturating_add(size);
        if cursor > end {
            break;
        }
    }
    slices
}

/// Chooses a valid 4 KiB-aligned `upload.GetFile` chunk limit (up to 512 KiB).
pub(crate) fn aligned_chunk_limit(bytes_needed: u64) -> i32 {
    if bytes_needed <= 16 * 1024 {
        16 * 1024
    } else if bytes_needed <= 64 * 1024 {
        64 * 1024
    } else if bytes_needed <= 128 * 1024 {
        128 * 1024
    } else if bytes_needed <= 256 * 1024 {
        256 * 1024
    } else {
        MAX_UPLOAD_CHUNK_BYTES as i32
    }
}

/// Selects the smallest non-empty photo thumbnail code (`m`, `s`, `x`, ...).
pub(crate) fn select_best_thumb_size(sizes: &[tl::enums::PhotoSize]) -> Option<String> {
    let mut best: Option<(i32, String)> = None;
    for s in sizes {
        match s {
            tl::enums::PhotoSize::Size(ps) if ps.size > 0 => {
                let area = ps.w.saturating_mul(ps.h);
                if area >= 60 * 60
                    && best
                        .as_ref()
                        .is_none_or(|(best_area, _)| area < *best_area)
                {
                    best = Some((area, ps.r#type.clone()));
                }
            }
            tl::enums::PhotoSize::Progressive(pp) => {
                let area = pp.w.saturating_mul(pp.h);
                if area >= 60 * 60
                    && best
                        .as_ref()
                        .is_none_or(|(best_area, _)| area < *best_area)
                {
                    best = Some((area, pp.r#type.clone()));
                }
            }
            _ => {}
        }
    }
    best.map(|(_, t)| t)
}

fn extract_segment_from_message(msg: &tl::enums::Message) -> Option<ResolvedSegment> {
    let tl::enums::Message::Message(m) = msg else {
        return None;
    };
    let media = m.media.as_ref()?;
    match media {
        tl::enums::MessageMedia::Document(doc_media) => {
            let tl::enums::Document::Document(doc) = doc_media.document.as_ref()? else {
                return None;
            };
            let location = tl::enums::InputFileLocation::InputDocumentFileLocation(
                tl::types::InputDocumentFileLocation {
                    id: doc.id,
                    access_hash: doc.access_hash,
                    file_reference: doc.file_reference.clone(),
                    thumb_size: String::new(),
                },
            );
            let thumb_location = doc
                .thumbs
                .as_deref()
                .and_then(select_best_thumb_size)
                .map(|thumb_size| {
                    tl::enums::InputFileLocation::InputDocumentFileLocation(
                        tl::types::InputDocumentFileLocation {
                            id: doc.id,
                            access_hash: doc.access_hash,
                            file_reference: doc.file_reference.clone(),
                            thumb_size,
                        },
                    )
                });
            Some(ResolvedSegment {
                message_id: m.id,
                location,
                dc_id: doc.dc_id,
                wire_size: doc.size.max(0) as u64,
                thumb_location,
            })
        }
        tl::enums::MessageMedia::Photo(photo_media) => {
            let tl::enums::Photo::Photo(photo) = photo_media.photo.as_ref()? else {
                return None;
            };
            let full_size_type = photo
                .sizes
                .iter()
                .filter_map(|s| match s {
                    tl::enums::PhotoSize::Size(ps) => {
                        Some((ps.w.saturating_mul(ps.h), ps.size.max(0) as u64, ps.r#type.clone()))
                    }
                    tl::enums::PhotoSize::Progressive(pp) => {
                        let max_sz = pp.sizes.iter().copied().max().unwrap_or(0).max(0) as u64;
                        Some((pp.w.saturating_mul(pp.h), max_sz, pp.r#type.clone()))
                    }
                    _ => None,
                })
                .max_by_key(|(area, _, _)| *area)?;
            let location = tl::enums::InputFileLocation::InputPhotoFileLocation(
                tl::types::InputPhotoFileLocation {
                    id: photo.id,
                    access_hash: photo.access_hash,
                    file_reference: photo.file_reference.clone(),
                    thumb_size: full_size_type.2,
                },
            );
            let thumb_location = select_best_thumb_size(&photo.sizes).map(|thumb_size| {
                tl::enums::InputFileLocation::InputPhotoFileLocation(
                    tl::types::InputPhotoFileLocation {
                        id: photo.id,
                        access_hash: photo.access_hash,
                        file_reference: photo.file_reference.clone(),
                        thumb_size,
                    },
                )
            });
            Some(ResolvedSegment {
                message_id: m.id,
                location,
                dc_id: photo.dc_id,
                wire_size: full_size_type.1,
                thumb_location,
            })
        }
        _ => None,
    }
}

/// Fetches Telegram document/photo locations for ordered message IDs in batches of 100.
pub async fn resolve_segment_locations(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    message_ids: &[i32],
) -> Result<Vec<ResolvedSegment>, String> {
    if message_ids.is_empty() {
        return Err("No message IDs provided for Telegram file.".to_string());
    }
    let input_channel = tl::enums::InputChannel::Channel(tl::types::InputChannel {
        channel_id: channel.channel_id,
        access_hash: channel.access_hash,
    });
    let mut found: HashMap<i32, ResolvedSegment> = HashMap::with_capacity(message_ids.len());
    for batch in message_ids.chunks(GET_MESSAGES_BATCH) {
        let req = tl::functions::channels::GetMessages {
            channel: input_channel.clone(),
            id: batch
                .iter()
                .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
                .collect(),
        };
        let resp = tokio::time::timeout(DOWNLOAD_RPC_TIMEOUT, runtime.client.invoke(&req))
            .await
            .map_err(|_| "channels.GetMessages timed out.".to_string())?
            .map_err(|e| format_invocation_error("channels.GetMessages failed", &e))?;
        let messages = match resp {
            tl::enums::messages::Messages::ChannelMessages(cm) => cm.messages,
            tl::enums::messages::Messages::Messages(mm) => mm.messages,
            tl::enums::messages::Messages::Slice(ms) => ms.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        for msg in &messages {
            if let Some(seg) = extract_segment_from_message(msg) {
                found.insert(seg.message_id, seg);
            }
        }
    }

    let mut ordered = Vec::with_capacity(message_ids.len());
    for &id in message_ids {
        let seg = found
            .remove(&id)
            .ok_or_else(|| format!("Telegram message {id} missing downloadable media."))?;
        ordered.push(seg);
    }
    Ok(ordered)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrefetchSlice {
    pub aligned_offset: u64,
    pub limit: i32,
    pub skip: usize,
    pub take: usize,
    pub end_pos: u64,
}

/// Plans up to `max_chunks` contiguous 4 KiB-aligned `upload.GetFile` slices
/// covering `[start_pos, range_end]` (inclusive).
const DISK_WRITE_QUEUE_DEPTH: usize = 4;

fn next_prefetch_slice(pos: u64, range_end: u64) -> Option<PrefetchSlice> {
    if pos > range_end {
        return None;
    }
    let aligned_offset = (pos / MIN_ALIGN_BYTES) * MIN_ALIGN_BYTES;
    let skip = (pos - aligned_offset) as usize;
    let remaining = range_end - pos + 1;
    let limit = aligned_chunk_limit(remaining + (skip as u64));
    let max_payload = (limit as usize).saturating_sub(skip);
    if max_payload == 0 {
        return None;
    }
    let take = remaining.min(max_payload as u64) as usize;
    Some(PrefetchSlice {
        aligned_offset,
        limit,
        skip,
        take,
        end_pos: pos.saturating_add(take as u64),
    })
}

#[cfg(test)]
pub(crate) fn plan_prefetch_slices(
    start_pos: u64,
    range_end: u64,
    max_chunks: usize,
) -> Vec<PrefetchSlice> {
    let mut slices = Vec::with_capacity(max_chunks);
    let mut pos = start_pos;
    while slices.len() < max_chunks {
        let Some(sl) = next_prefetch_slice(pos, range_end) else {
            break;
        };
        pos = sl.end_pos;
        slices.push(sl);
    }
    slices
}

enum AlignedFetchErr {
    NeedsAuth(i32),
    Fatal(String),
}

async fn fetch_single_aligned_raw(
    client: grammers_client::Client,
    location: tl::enums::InputFileLocation,
    mut dc: i32,
    offset: u64,
    limit: i32,
) -> Result<(Vec<u8>, i32), AlignedFetchErr> {
    const MAX_FILE_MIGRATE_HOPS: usize = 6;
    let mut migrate_hops = 0usize;
    loop {
        let req = tl::functions::upload::GetFile {
            precise: true,
            cdn_supported: false,
            location: location.clone(),
            offset: offset as i64,
            limit,
        };
        let inv = tokio::time::timeout(DOWNLOAD_RPC_TIMEOUT, client.invoke_in_dc(dc, &req))
            .await
            .map_err(|_| AlignedFetchErr::Fatal(format!("upload.GetFile timed out on DC{dc}.")))?;
        match inv {
            Ok(tl::enums::upload::File::File(f)) => return Ok((f.bytes, dc)),
            Ok(tl::enums::upload::File::CdnRedirect(_)) => {
                return Err(AlignedFetchErr::Fatal(
                    "Unexpected Telegram CDN redirect (cdn_supported = false).".to_string(),
                ));
            }
            Err(InvocationError::Rpc(err)) if err.code == FILE_MIGRATE_CODE => {
                migrate_hops += 1;
                if migrate_hops > MAX_FILE_MIGRATE_HOPS {
                    return Err(AlignedFetchErr::Fatal(format!(
                        "Exceeded maximum Telegram FILE_MIGRATE redirects ({MAX_FILE_MIGRATE_HOPS})."
                    )));
                }
                let Some(next_dc) = err.value else {
                    return Err(AlignedFetchErr::Fatal(
                        "Telegram returned FILE_MIGRATE without a target DC.".to_string(),
                    ));
                };
                dc = next_dc as i32;
                continue;
            }
            Err(InvocationError::Rpc(err)) if err.name == "AUTH_KEY_UNREGISTERED" => {
                return Err(AlignedFetchErr::NeedsAuth(dc));
            }
            Err(e) => return Err(AlignedFetchErr::Fatal(format_invocation_error("upload.GetFile failed", &e))),
        }
    }
}

async fn fetch_single_aligned_bytes(
    runtime: &MtprotoRuntime,
    location: &tl::enums::InputFileLocation,
    mut dc: i32,
    offset: u64,
    limit: i32,
) -> Result<(Vec<u8>, i32), String> {
    const MAX_AUTH_EXPORTS: usize = 4;
    let mut exported_dcs = HashSet::new();
    loop {
        match fetch_single_aligned_raw(runtime.client.clone(), location.clone(), dc, offset, limit)
            .await
        {
            Ok(res) => return Ok(res),
            Err(AlignedFetchErr::NeedsAuth(target_dc)) => {
                if exported_dcs.len() >= MAX_AUTH_EXPORTS || !exported_dcs.insert(target_dc) {
                    return Err(format!(
                        "upload.GetFile unauthorized on DC{target_dc} after auth export."
                    ));
                }
                runtime.invalidate_dc_auth(target_dc).await;
                runtime.ensure_auth_for_dc(target_dc).await?;
                dc = target_dc;
            }
            Err(AlignedFetchErr::Fatal(msg)) => return Err(msg),
        }
    }
}

type PrefetchHandle = tokio::task::JoinHandle<Result<(Vec<u8>, i32), AlignedFetchErr>>;

/// Aborts all queued prefetch RPC tasks if the caller returns early or is aborted
/// (e.g., video/PDF seek cancelling `serve_native_stream_range`).
struct InFlightQueue(VecDeque<(PrefetchSlice, PrefetchHandle)>);

impl Drop for InFlightQueue {
    fn drop(&mut self) {
        while let Some((_, h)) = self.0.pop_front() {
            h.abort();
        }
    }
}

/// Streams wire bytes `[range_start, range_end]` (inclusive) from a single Telegram
/// location using 4 KiB-aligned `precise: true` `upload.GetFile` calls.
/// When `allow_short_eof` is true (e.g. bounded thumbnail reads where exact size is
/// unknown), returning fewer bytes than `limit` terminates cleanly as EOF.
#[allow(clippy::too_many_arguments)]
pub async fn fetch_location_range_opts<F, Fut>(
    runtime: &MtprotoRuntime,
    location: &tl::enums::InputFileLocation,
    initial_dc: i32,
    range_start: u64,
    range_end: u64,
    cancel_rx: Option<&watch::Receiver<bool>>,
    allow_short_eof: bool,
    mut sink: F,
) -> Result<(), String>
where
    F: FnMut(Vec<u8>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    if range_end < range_start {
        return Ok(());
    }
    let mut dc = initial_dc;
    let mut current_pos = range_start;
    let mut next_spawn_pos = range_start;
    let mut first_chunk = true;
    let mut in_flight = InFlightQueue(VecDeque::with_capacity(STREAM_PREFETCH_CONCURRENCY));

    while current_pos <= range_end {
        if cancel_rx.is_some_and(|rx| *rx.borrow()) {
            return Err("Transfer cancelled.".to_string());
        }

        let target_window = if first_chunk {
            1
        } else {
            STREAM_PREFETCH_CONCURRENCY
        };
        while in_flight.0.len() < target_window && next_spawn_pos <= range_end {
            let Some(sl) = next_prefetch_slice(next_spawn_pos, range_end) else {
                break;
            };
            next_spawn_pos = sl.end_pos;
            let client = runtime.client.clone();
            let loc = location.clone();
            let task = tokio::spawn(fetch_single_aligned_raw(
                client,
                loc,
                dc,
                sl.aligned_offset,
                sl.limit,
            ));
            in_flight.0.push_back((sl, task));
        }

        let Some((sl, handle)) = in_flight.0.pop_front() else {
            break;
        };
        first_chunk = false;

        let raw_res = if let Some(rx) = cancel_rx {
            let mut cancel_watch = rx.clone();
            let mut handle = handle;
            tokio::select! {
                res = &mut handle => match res {
                    Ok(r) => r,
                    Err(join_err) => return Err(format!("Download prefetch task failed: {join_err}")),
                },
                _ = cancel_watch.changed() => {
                    if *cancel_watch.borrow() {
                        handle.abort();
                        return Err("Transfer cancelled.".to_string());
                    }
                    match handle.await {
                        Ok(r) => r,
                        Err(join_err) => return Err(format!("Download prefetch task failed: {join_err}")),
                    }
                }
            }
        } else {
            match handle.await {
                Ok(r) => r,
                Err(join_err) => {
                    return Err(format!("Download prefetch task failed: {join_err}"));
                }
            }
        };

        if cancel_rx.is_some_and(|rx| *rx.borrow()) {
            return Err("Transfer cancelled.".to_string());
        }

        let (bytes, resolved_dc) = match raw_res {
            Ok(ok) => ok,
            Err(AlignedFetchErr::NeedsAuth(target_dc)) => {
                runtime.invalidate_dc_auth(target_dc).await;
                runtime.ensure_auth_for_dc(target_dc).await?;
                fetch_single_aligned_bytes(
                    runtime,
                    location,
                    target_dc,
                    sl.aligned_offset,
                    sl.limit,
                )
                .await?
            }
            Err(AlignedFetchErr::Fatal(err)) => return Err(err),
        };
        dc = resolved_dc;

        if bytes.len() <= sl.skip {
            if allow_short_eof {
                return Ok(());
            }
            return Err("Unexpected EOF from Telegram upload.GetFile.".to_string());
        }
        let bytes_len = bytes.len();
        let take = sl.take.min(bytes_len - sl.skip);
        let chunk = if sl.skip == 0 && take == bytes_len {
            bytes
        } else if sl.skip == 0 {
            let mut b = bytes;
            b.truncate(take);
            b
        } else {
            bytes[sl.skip..sl.skip + take].to_vec()
        };
        sink(chunk).await?;
        current_pos = current_pos.saturating_add(take as u64);

        if bytes_len < (sl.limit as usize) && current_pos <= range_end {
            if allow_short_eof {
                return Ok(());
            }
            return Err("Telegram returned fewer bytes than requested before EOF.".to_string());
        }
    }
    Ok(())
}

pub async fn fetch_location_range<F, Fut>(
    runtime: &MtprotoRuntime,
    location: &tl::enums::InputFileLocation,
    initial_dc: i32,
    range_start: u64,
    range_end: u64,
    cancel_rx: Option<&watch::Receiver<bool>>,
    sink: F,
) -> Result<(), String>
where
    F: FnMut(Vec<u8>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    fetch_location_range_opts(
        runtime,
        location,
        initial_dc,
        range_start,
        range_end,
        cancel_rx,
        false,
        sink,
    )
    .await
}

/// Streams wire bytes `[wire_start, wire_end]` (inclusive) across ordered segments.
async fn fetch_multi_segment_wire_range<F, Fut>(
    runtime: &MtprotoRuntime,
    segments: &[ResolvedSegment],
    wire_start: u64,
    wire_end: u64,
    cancel_rx: Option<&watch::Receiver<bool>>,
    mut sink: F,
) -> Result<(), String>
where
    F: FnMut(Vec<u8>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let sizes: Vec<u64> = segments.iter().map(|s| s.wire_size).collect();
    let slices = slice_segments_for_range(&sizes, wire_start, wire_end);
    if slices.is_empty() {
        return Err("Requested range lies outside Telegram segment sizes.".to_string());
    }
    for sl in slices {
        let seg = &segments[sl.segment_index];
        fetch_location_range(
            runtime,
            &seg.location,
            seg.dc_id,
            sl.local_start,
            sl.local_end,
            cancel_rx,
            &mut sink,
        )
        .await?;
    }
    Ok(())
}

/// Streams plaintext bytes `[range_start, range_end]` (inclusive) for either a
/// plain or `TDE1` AES-256-GCM encrypted single- or multi-segment Telegram file.
#[allow(clippy::too_many_arguments)]
pub async fn stream_plaintext_range<F, Fut>(
    runtime: &MtprotoRuntime,
    segments: &[ResolvedSegment],
    plain_total_size: u64,
    e2ee_key: Option<&[u8; 32]>,
    range_start: u64,
    range_end: u64,
    cancel_rx: Option<&watch::Receiver<bool>>,
    mut sink: F,
) -> Result<(), String>
where
    F: FnMut(Vec<u8>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    if plain_total_size == 0 || range_end < range_start {
        return Ok(());
    }
    let clamped_end = range_end.min(plain_total_size - 1);

    let Some(key) = e2ee_key else {
        return fetch_multi_segment_wire_range(
            runtime,
            segments,
            range_start,
            clamped_end,
            cancel_rx,
            sink,
        )
        .await;
    };

    // Fast path for full-file encrypted downloads (`range_start == 0` through EOF):
    // stream straight from wire offset 0 to skip the extra 16 KiB header RTT regardless of block_size.
    if range_start == 0 && clamped_end.saturating_add(1) == plain_total_size {
        let mut decryptor = Tde1StreamDecryptor::new(key)?;
        let mut bytes_remaining = plain_total_size;
        let wire_end_max = segments.iter().map(|s| s.wire_size).sum::<u64>().saturating_sub(1);
        let mut plain_scratch: Vec<u8> = Vec::new();
        fetch_multi_segment_wire_range(
            runtime,
            segments,
            0,
            wire_end_max,
            cancel_rx,
            |wire_chunk| {
                plain_scratch.clear();
                let next_plain = decryptor
                    .push_chunk_into(&wire_chunk, &mut plain_scratch)
                    .map(|()| {
                        if plain_scratch.is_empty() || bytes_remaining == 0 {
                            return None;
                        }
                        let take = bytes_remaining.min(plain_scratch.len() as u64) as usize;
                        bytes_remaining -= take as u64;
                        let mut out = std::mem::take(&mut plain_scratch);
                        out.truncate(take);
                        Some(out)
                    });
                let fut = match next_plain {
                    Ok(Some(bytes)) => Ok(Some(sink(bytes))),
                    Ok(None) => Ok(None),
                    Err(e) => Err(e),
                };
                async move {
                    match fut {
                        Ok(Some(f)) => f.await,
                        Ok(None) => Ok(()),
                        Err(e) => Err(e),
                    }
                }
            },
        )
        .await?;
        decryptor.finish()?;
        if bytes_remaining != 0 {
            return Err("Encrypted range ended prematurely before requested byte count.".to_string());
        }
        return Ok(());
    }

    // 1. Read 32-byte TDE1 header from wire offset 0.
    let mut header = Vec::with_capacity(tde1::E2EE_HEADER_BYTES);
    fetch_multi_segment_wire_range(
        runtime,
        segments,
        0,
        (tde1::E2EE_HEADER_BYTES as u64) - 1,
        cancel_rx,
        |chunk| {
            header.extend_from_slice(&chunk);
            async { Ok(()) }
        },
    )
    .await?;

    // 2. Compute exact encrypted wire byte span covering requested plaintext range.
    let plan = tde1::compute_seek_plan(&header, plain_total_size, range_start, clamped_end)?;
    let mut decryptor = Tde1StreamDecryptor::new(key)?;
    decryptor.init_seek_state(plan.file_salt, plan.block_size, plan.start_block);

    let mut skip_remaining = plan.first_block_skip_bytes;
    let mut bytes_remaining = plan.plain_length_needed;
    let mut plain_scratch: Vec<u8> = Vec::new();

    fetch_multi_segment_wire_range(
        runtime,
        segments,
        plan.wire_start_offset,
        plan.wire_end_offset,
        cancel_rx,
        |wire_chunk| {
            plain_scratch.clear();
            let next_plain = decryptor
                .push_chunk_into(&wire_chunk, &mut plain_scratch)
                .map(|()| {
                    if plain_scratch.is_empty() || bytes_remaining == 0 {
                        return None;
                    }
                    if skip_remaining >= plain_scratch.len() {
                        skip_remaining -= plain_scratch.len();
                        return None;
                    }
                    let start_off = skip_remaining;
                    skip_remaining = 0;
                    let avail = plain_scratch.len() - start_off;
                    let take = bytes_remaining.min(avail as u64) as usize;
                    bytes_remaining -= take as u64;
                    if start_off == 0 {
                        let mut out = std::mem::take(&mut plain_scratch);
                        out.truncate(take);
                        Some(out)
                    } else {
                        Some(plain_scratch[start_off..start_off + take].to_vec())
                    }
                });
            let fut = match next_plain {
                Ok(Some(bytes)) => Ok(Some(sink(bytes))),
                Ok(None) => Ok(None),
                Err(e) => Err(e),
            };
            async move {
                match fut {
                    Ok(Some(f)) => f.await,
                    Ok(None) => Ok(()),
                    Err(e) => Err(e),
                }
            }
        },
    )
    .await?;

    decryptor.finish()?;
    if bytes_remaining != 0 {
        return Err("Encrypted range ended prematurely before requested byte count.".to_string());
    }
    Ok(())
}

/// Downloads an inclusive plaintext byte range `[range_start, range_end]` directly
/// to disk via a `.part` sibling + atomic rename, with optional cancellation and
/// throttled progress events (`mtproto-download-progress`).
pub async fn download_range_to_path_tracked(
    runtime: &MtprotoRuntime,
    spec: &NativeFileSpec,
    range_start: u64,
    range_end: u64,
    dest_path: &str,
    app: Option<&AppHandle>,
    transfer_id: Option<&str>,
) -> Result<u64, String> {
    let (_guard, cancel_rx) = register_download_cancel(transfer_id);
    let key = decode_optional_key(spec.e2ee_key_b64.as_deref())?;
    let mut segments = resolve_segment_locations(runtime, &spec.channel, &spec.message_ids).await?;
    let final_path = normalize_local_file_path(dest_path)?;
    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create parent directory: {e}"))?;
    }
    let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
    let part_path: PathBuf = temp_sibling(&final_path, &format!("{}-{seq}.part", std::process::id()))?;

    let effective_plain_size = if spec.plain_size > 0 {
        spec.plain_size
    } else if key.is_none() {
        segments.iter().map(|s| s.wire_size).sum()
    } else {
        return Err("Encrypted download requires known plain_size.".to_string());
    };

    let mut written = 0u64;
    let mut res = Ok(());
    for attempt in 0..2 {
        written = 0;
        let mut last_emit = Instant::now();

        let (attempt_res, flush_res) = if effective_plain_size > 0 && range_start <= range_end {
            let clamped_end = range_end.min(effective_plain_size - 1);
            let expected_total = clamped_end.saturating_sub(range_start).saturating_add(1);
            if range_start > clamped_end {
                (Err("Requested byte range exceeds file size.".to_string()), Ok(()))
            } else {
                let mut opts = OpenOptions::new();
                opts.create_new(true).write(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    opts.mode(0o600);
                }
                let _ = std::fs::remove_file(&part_path);
                let file = opts
                    .open(&part_path)
                    .map_err(|e| format!("Failed to create download temp file: {e}"))?;
                let (chunk_tx, mut chunk_rx) =
                    tokio::sync::mpsc::channel::<Vec<u8>>(DISK_WRITE_QUEUE_DEPTH);
                let writer_task = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
                    let mut writer = BufWriter::with_capacity(DISK_BUF_BYTES, file);
                    while let Some(chunk) = chunk_rx.blocking_recv() {
                        writer
                            .write_all(&chunk)
                            .map_err(|e| format!("Disk write failed: {e}"))?;
                    }
                    writer
                        .flush()
                        .and_then(|_| writer.get_ref().sync_all())
                        .map_err(|e| format!("Disk flush failed: {e}"))
                });

                let stream_res = stream_plaintext_range(
                    runtime,
                    &segments,
                    effective_plain_size,
                    key.as_ref(),
                    range_start,
                    clamped_end,
                    cancel_rx.as_ref(),
                    |chunk| {
                        let chunk_len = chunk.len() as u64;
                        let tx = chunk_tx.clone();
                        let next_written = written.saturating_add(chunk_len);
                        written = next_written;
                        let emit_now = match (app, transfer_id) {
                            (Some(app_handle), Some(tid))
                                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                                    || next_written >= expected_total =>
                            {
                                last_emit = Instant::now();
                                Some((app_handle.clone(), tid.to_string()))
                            }
                            _ => None,
                        };
                        async move {
                            tx.send(chunk)
                                .await
                                .map_err(|_| "Disk writer stopped unexpectedly.".to_string())?;
                            if let Some((app_handle, tid)) = emit_now {
                                let _ = app_handle.emit(
                                    "mtproto-download-progress",
                                    NativeDownloadProgress {
                                        transfer_id: tid,
                                        bytes_received: next_written,
                                        total_bytes: expected_total,
                                    },
                                );
                            }
                            Ok(())
                        }
                    },
                )
                .await
                .and_then(|()| {
                    if written != expected_total {
                        Err(format!(
                            "Incomplete download: wrote {written} of {expected_total} bytes."
                        ))
                    } else {
                        Ok(())
                    }
                });

                drop(chunk_tx);
                let disk_res = writer_task
                    .await
                    .map_err(|e| format!("Disk writer task failed: {e}"))
                    .and_then(|r| r);
                (stream_res, disk_res)
            }
        } else {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&part_path)
                .map_err(|e| format!("Failed to create download temp file: {e}"))?;
            let sync_res = file
                .sync_all()
                .map_err(|e| format!("Disk flush failed: {e}"));
            (Ok(()), sync_res)
        };

        if let Err(err) = attempt_res {
            let is_stale_ref = err.contains("FILE_REFERENCE_EXPIRED")
                || err.contains("FILE_REFERENCE_EMPTY")
                || err.contains("FILEREF_UPGRADE_NEEDED");
            if attempt == 0 && is_stale_ref {
                if let Ok(fresh) =
                    resolve_segment_locations(runtime, &spec.channel, &spec.message_ids).await
                {
                    segments = fresh;
                    continue;
                }
            }
            res = Err(err);
            break;
        }
        res = flush_res;
        break;
    }

    if let Err(err) = res {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }

    if let Err(err) = crate::replace_file_safely(&part_path, &final_path) {
        let _ = fs::remove_file(&part_path);
        return Err(err);
    }
    Ok(written)
}

/// Downloads an inclusive plaintext byte range `[range_start, range_end]` directly
/// to disk via a `.part` sibling + atomic rename (used by `download_to_path` and WebDAV `Range` GETs).
#[allow(dead_code)]
pub async fn download_range_to_path(
    runtime: &MtprotoRuntime,
    spec: &NativeFileSpec,
    range_start: u64,
    range_end: u64,
    dest_path: &str,
) -> Result<u64, String> {
    download_range_to_path_tracked(runtime, spec, range_start, range_end, dest_path, None, None)
        .await
}

/// Downloads a Telegram file directly to disk via a `.part` sibling + atomic rename.
pub async fn download_to_path_tracked(
    runtime: &MtprotoRuntime,
    spec: &NativeFileSpec,
    dest_path: &str,
    app: Option<&AppHandle>,
    transfer_id: Option<&str>,
) -> Result<u64, String> {
    let end = if spec.plain_size > 0 {
        spec.plain_size - 1
    } else {
        u64::MAX
    };
    download_range_to_path_tracked(runtime, spec, 0, end, dest_path, app, transfer_id).await
}

/// Downloads a Telegram file directly to disk via a `.part` sibling + atomic rename.
#[allow(dead_code)]
pub async fn download_to_path(
    runtime: &MtprotoRuntime,
    spec: &NativeFileSpec,
    dest_path: &str,
) -> Result<u64, String> {
    download_to_path_tracked(runtime, spec, dest_path, None, None).await
}

/// Fetches up to `max_bytes` (capped at 8 MiB) from offset 0 straight into memory.
pub async fn download_prefix(
    runtime: &MtprotoRuntime,
    spec: &NativeFileSpec,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let key = decode_optional_key(spec.e2ee_key_b64.as_deref())?;
    let cap = max_bytes.min(MAX_PREFIX_BYTES) as u64;
    if cap == 0 {
        return Ok(Vec::new());
    }
    let segments = resolve_segment_locations(runtime, &spec.channel, &spec.message_ids).await?;
    let total_wire: u64 = segments.iter().map(|s| s.wire_size).sum();
    let effective_plain_size = if key.is_none() {
        if spec.plain_size > 0 {
            spec.plain_size.min(total_wire)
        } else {
            total_wire
        }
    } else {
        spec.plain_size
    };
    let take = effective_plain_size.min(cap);
    if take == 0 {
        return Ok(Vec::new());
    }
    let mut out = Vec::with_capacity(take as usize);
    stream_plaintext_range(
        runtime,
        &segments,
        effective_plain_size,
        key.as_ref(),
        0,
        take - 1,
        None,
        |chunk| {
            out.extend_from_slice(&chunk);
            async { Ok(()) }
        },
    )
    .await?;
    Ok(out)
}

/// Fetches a bounded batch of Telegram document/photo thumbnails (max concurrency 4).
pub async fn fetch_thumbnail_batch(
    runtime: Arc<MtprotoRuntime>,
    channel: ChannelRef,
    message_ids: Vec<i32>,
) -> Result<Vec<ThumbnailBatchItem>, String> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    const MAX_THUMB_BATCH: usize = 64;
    let bounded_ids: Vec<i32> = message_ids.into_iter().take(MAX_THUMB_BATCH).collect();
    let resolved = resolve_segment_locations(&runtime, &channel, &bounded_ids).await?;
    let rem = runtime.cooldown.remaining();
    if !rem.is_zero() {
        let secs = rem.as_secs().max(1);
        return Err(format!("FLOOD_WAIT_{secs} (thumbnail batch blocked by active cooldown)"));
    }
    let sem = Arc::new(Semaphore::new(THUMB_CONCURRENCY));
    let mut handles = Vec::with_capacity(resolved.len());
    for seg in resolved {
        let rt = Arc::clone(&runtime);
        let sem_clone = Arc::clone(&sem);
        handles.push(tokio::spawn(async move {
            let _permit = sem_clone.acquire_owned().await.ok();
            let Some(thumb_loc) = seg.thumb_location else {
                return Ok::<_, String>(ThumbnailBatchItem {
                    message_id: seg.message_id,
                    bytes: None,
                });
            };
            let mut buf = Vec::new();
            let res = fetch_location_range_opts(
                &rt,
                &thumb_loc,
                seg.dc_id,
                0,
                (128 * 1024) - 1,
                None,
                true,
                |chunk| {
                    if buf.is_empty() {
                        buf = chunk;
                    } else {
                        buf.extend_from_slice(&chunk);
                    }
                    async { Ok(()) }
                },
            )
            .await;
            match res {
                Ok(()) => Ok(ThumbnailBatchItem {
                    message_id: seg.message_id,
                    bytes: (!buf.is_empty()).then_some(buf),
                }),
                Err(err)
                    if err.contains("FLOOD_WAIT") || err.contains("AUTH_KEY_UNREGISTERED") =>
                {
                    Err(err)
                }
                Err(_) => Ok(ThumbnailBatchItem {
                    message_id: seg.message_id,
                    bytes: None,
                }),
            }
        }));
    }
    let mut items = Vec::with_capacity(handles.len());
    for h in handles {
        items.push(
            h.await
                .map_err(|e| format!("Thumbnail task join error: {e}"))??,
        );
    }
    Ok(items)
}

/// Streams multiple Telegram files straight into a local STORE-mode ZIP32/ZIP64
/// archive via `zip_writer::ZipSession` with zero JS chunk IPC traffic.
pub async fn zip_download_entries_tracked(
    runtime: &MtprotoRuntime,
    dest_zip_path: &str,
    entries: &[ZipEntrySpec],
    app: Option<&AppHandle>,
    transfer_id: Option<&str>,
) -> Result<u64, String> {
    let (_guard, cancel_rx) = register_download_cancel(transfer_id);
    let dest = normalize_local_file_path(dest_zip_path)?;
    let mut zip_opt = Some(ZipSession::open(dest)?);
    let mut total_bytes = 0u64;
    let grand_total: u64 = entries.iter().map(|e| e.file.plain_size).sum();
    let mut last_emit = Instant::now();

    // Batch-resolve segment locations per channel (up to 100 msg IDs/RPC instead of 1 RPC/entry).
    let mut prefetched_locs: HashMap<(i64, i32), ResolvedSegment> = HashMap::new();
    let mut by_channel: HashMap<i64, (ChannelRef, Vec<i32>)> = HashMap::new();
    for entry in entries {
        let bucket = by_channel
            .entry(entry.file.channel.channel_id)
            .or_insert_with(|| (entry.file.channel.clone(), Vec::new()));
        bucket.1.extend_from_slice(&entry.file.message_ids);
    }
    for (channel_id, (ch_ref, mut ids)) in by_channel {
        ids.sort_unstable();
        ids.dedup();
        if let Ok(resolved) = resolve_segment_locations(runtime, &ch_ref, &ids).await {
            for seg in resolved {
                prefetched_locs.insert((channel_id, seg.message_id), seg);
            }
        }
    }

    for entry in entries {
        if cancel_rx.as_ref().is_some_and(|rx| *rx.borrow()) {
            if let Some(z) = zip_opt.take() {
                z.abort();
            }
            return Err("Transfer cancelled.".to_string());
        }
        let key = match decode_optional_key(entry.file.e2ee_key_b64.as_deref()) {
            Ok(k) => k,
            Err(e) => {
                if let Some(z) = zip_opt.take() {
                    z.abort();
                }
                return Err(e);
            }
        };
        let batched: Option<Vec<ResolvedSegment>> = entry
            .file
            .message_ids
            .iter()
            .map(|&id| prefetched_locs.get(&(entry.file.channel.channel_id, id)).cloned())
            .collect();
        let mut segments = match batched {
            Some(s) if !s.is_empty() => s,
            _ => match resolve_segment_locations(
                runtime,
                &entry.file.channel,
                &entry.file.message_ids,
            )
            .await
            {
                Ok(s) => s,
                Err(e) => {
                    if let Some(z) = zip_opt.take() {
                        z.abort();
                    }
                    return Err(e);
                }
            },
        };
        let effective_plain_size = if entry.file.plain_size > 0 {
            entry.file.plain_size
        } else if key.is_none() {
            segments.iter().map(|s| s.wire_size).sum()
        } else {
            if let Some(z) = zip_opt.take() {
                z.abort();
            }
            return Err("Encrypted ZIP entry requires known plain_size.".to_string());
        };
        let entry_name = entry.entry_name.clone();
        let mtime_unix = entry.mtime_unix;
        let mut zip = zip_opt
            .take()
            .ok_or_else(|| "ZIP session missing unexpectedly.".to_string())?;
        let (ret_zip, begin_res) = tauri::async_runtime::spawn_blocking(move || {
            let r = zip.begin_entry(&entry_name, mtime_unix, Some(effective_plain_size));
            (zip, r)
        })
        .await
        .map_err(|e| format!("ZIP begin_entry task failed: {e}"))?;
        if let Err(e) = begin_res {
            ret_zip.abort();
            return Err(e);
        }
        zip_opt = Some(ret_zip);

        if effective_plain_size > 0 {
            let mut entry_written = 0u64;
            let mut attempt_err: Option<String> = None;
            for attempt in 0..2 {
                let before_total = total_bytes;
                let mut z = zip_opt
                    .take()
                    .ok_or_else(|| "ZIP session missing unexpectedly.".to_string())?;
                let (chunk_tx, mut chunk_rx) =
                    tokio::sync::mpsc::channel::<Vec<u8>>(DISK_WRITE_QUEUE_DEPTH);
                // Pipeline slicing-by-8 CRC-32 + disk writes on a blocking thread alongside prefetch.
                let writer_task = tauri::async_runtime::spawn_blocking(move || {
                    let mut write_err = None;
                    while let Some(chunk) = chunk_rx.blocking_recv() {
                        if let Err(e) = z.write_chunk(&chunk) {
                            write_err = Some(e);
                            break;
                        }
                    }
                    (z, write_err)
                });
                let res = stream_plaintext_range(
                    runtime,
                    &segments,
                    effective_plain_size,
                    key.as_ref(),
                    0,
                    effective_plain_size - 1,
                    cancel_rx.as_ref(),
                    |chunk| {
                        let chunk_len = chunk.len() as u64;
                        let tx = chunk_tx.clone();
                        entry_written = entry_written.saturating_add(chunk_len);
                        total_bytes = total_bytes.saturating_add(chunk_len);
                        let cur_total = total_bytes;
                        let emit_now = match (app, transfer_id) {
                            (Some(app_handle), Some(tid))
                                if last_emit.elapsed() >= PROGRESS_EMIT_INTERVAL
                                    || cur_total >= grand_total =>
                            {
                                last_emit = Instant::now();
                                Some((app_handle.clone(), tid.to_string()))
                            }
                            _ => None,
                        };
                        async move {
                            tx.send(chunk)
                                .await
                                .map_err(|_| "ZIP writer stopped unexpectedly.".to_string())?;
                            if let Some((app_handle, tid)) = emit_now {
                                let _ = app_handle.emit(
                                    "mtproto-download-progress",
                                    NativeDownloadProgress {
                                        transfer_id: tid,
                                        bytes_received: cur_total,
                                        total_bytes: grand_total.max(cur_total),
                                    },
                                );
                            }
                            Ok(())
                        }
                    },
                )
                .await;
                drop(chunk_tx);
                let (ret_zip, write_err) = writer_task
                    .await
                    .map_err(|e| format!("ZIP writer task failed: {e}"))?;
                zip_opt = Some(ret_zip);
                let combined_res = match (res, write_err) {
                    (_, Some(we)) => Err(we),
                    (Err(e), None) => Err(e),
                    (Ok(()), None) => Ok(()),
                };
                match combined_res {
                    Ok(()) => {
                        if entry_written != effective_plain_size {
                            attempt_err = Some(format!(
                                "Truncated ZIP entry '{}': expected {effective_plain_size} bytes, got {entry_written}.",
                                entry.entry_name
                            ));
                        } else {
                            attempt_err = None;
                        }
                        break;
                    }
                    Err(e) => {
                        let stale_ref = e.contains("FILE_REFERENCE_EXPIRED")
                            || e.contains("FILE_REFERENCE_EMPTY")
                            || e.contains("FILEREF_UPGRADE_NEEDED");
                        // Only retry before any bytes of this entry were written to the ZIP stream.
                        if attempt == 0 && stale_ref && total_bytes == before_total {
                            if let Ok(fresh) = resolve_segment_locations(
                                runtime,
                                &entry.file.channel,
                                &entry.file.message_ids,
                            )
                            .await
                            {
                                segments = fresh;
                                continue;
                            }
                        }
                        attempt_err = Some(e);
                        break;
                    }
                }
            }
            if let Some(e) = attempt_err {
                if let Some(z) = zip_opt.take() {
                    z.abort();
                }
                return Err(e);
            }
        }
        let mut zip = zip_opt
            .take()
            .ok_or_else(|| "ZIP session missing unexpectedly.".to_string())?;
        let (ret_zip, end_res) = tauri::async_runtime::spawn_blocking(move || {
            let r = zip.end_entry();
            (zip, r)
        })
        .await
        .map_err(|e| format!("ZIP end_entry task failed: {e}"))?;
        if let Err(e) = end_res {
            ret_zip.abort();
            return Err(e);
        }
        zip_opt = Some(ret_zip);
    }

    let zip = zip_opt
        .take()
        .ok_or_else(|| "ZIP session missing unexpectedly.".to_string())?;
    tauri::async_runtime::spawn_blocking(move || zip.finish())
        .await
        .map_err(|e| format!("ZIP finish task failed: {e}"))??;
    Ok(total_bytes)
}

#[allow(dead_code)]
pub async fn zip_download_entries(
    runtime: &MtprotoRuntime,
    dest_zip_path: &str,
    entries: &[ZipEntrySpec],
) -> Result<u64, String> {
    zip_download_entries_tracked(runtime, dest_zip_path, entries, None, None).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slices_multi_segment_wire_ranges_accurately() {
        // 3 segments of sizes 100, 200, 150 -> global [0..449]
        let sizes = [100u64, 200, 150];
        let s = slice_segments_for_range(&sizes, 80, 320);
        assert_eq!(
            s,
            vec![
                SegmentSlice {
                    segment_index: 0,
                    local_start: 80,
                    local_end: 99,
                },
                SegmentSlice {
                    segment_index: 1,
                    local_start: 0,
                    local_end: 199,
                },
                SegmentSlice {
                    segment_index: 2,
                    local_start: 0,
                    local_end: 20,
                },
            ]
        );
        assert!(slice_segments_for_range(&sizes, 500, 600).is_empty());
        assert!(slice_segments_for_range(&[], 0, 10).is_empty());
    }

    #[test]
    fn picks_aligned_chunk_limits_and_best_thumbnail() {
        assert_eq!(aligned_chunk_limit(100), 16 * 1024);
        assert_eq!(aligned_chunk_limit(40 * 1024), 64 * 1024);
        assert_eq!(aligned_chunk_limit(100 * 1024), 128 * 1024);
        assert_eq!(aligned_chunk_limit(200 * 1024), 256 * 1024);
        assert_eq!(aligned_chunk_limit(5 * 1024 * 1024), 512 * 1024);

        let sizes = vec![
            tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                r#type: "s".to_string(),
                w: 90,
                h: 90,
                size: 1200,
            }),
            tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                r#type: "m".to_string(),
                w: 320,
                h: 320,
                size: 8000,
            }),
            tl::enums::PhotoSize::Size(tl::types::PhotoSize {
                r#type: "i".to_string(),
                w: 40,
                h: 40,
                size: 400,
            }),
        ];
        assert_eq!(select_best_thumb_size(&sizes).as_deref(), Some("s"));
    }

    #[test]
    fn plans_aligned_prefetch_slices_accurately() {
        // Tiny 2-byte HTTP probe: single 4 KiB-aligned fetch taking 2 bytes.
        let probe = plan_prefetch_slices(0, 1, 4);
        assert_eq!(probe.len(), 1);
        assert_eq!(probe[0].aligned_offset, 0);
        assert_eq!(probe[0].skip, 0);
        assert_eq!(probe[0].take, 2);

        // Unaligned 1.2 MiB range splits into 3 aligned 512 KiB slices.
        let range = plan_prefetch_slices(100, 100 + 1_200_000 - 1, 4);
        assert_eq!(range.len(), 3);
        assert_eq!(range[0].aligned_offset, 0);
        assert_eq!(range[0].skip, 100);
        let total: usize = range.iter().map(|s| s.take).sum();
        assert_eq!(total, 1_200_000);
        assert_eq!(range[1].aligned_offset % MIN_ALIGN_BYTES, 0);
        assert_eq!(range[2].aligned_offset % MIN_ALIGN_BYTES, 0);
    }

    #[test]
    fn decodes_optional_tde1_key_strictly() {
        assert_eq!(decode_optional_key(None).unwrap(), None);
        assert_eq!(decode_optional_key(Some("   ")).unwrap(), None);
        // 32 zero bytes base64
        let zero_b64 = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
        assert_eq!(decode_optional_key(Some(zero_b64)).unwrap(), Some([0u8; 32]));
        assert!(decode_optional_key(Some("AAAA")).is_err());
    }

    #[test]
    fn deserializes_full_64bit_channel_ref_from_string_or_number() {
        let from_str: ChannelRef =
            serde_json::from_str(r#"{"channelId":"1234567890","accessHash":"-9007199254740993123"}"#)
                .unwrap();
        assert_eq!(from_str.channel_id, 1_234_567_890);
        assert_eq!(from_str.access_hash, -9_007_199_254_740_993_123);

        let from_num: ChannelRef =
            serde_json::from_str(r#"{"channelId":42,"accessHash":99}"#).unwrap();
        assert_eq!(from_num.channel_id, 42);
        assert_eq!(from_num.access_hash, 99);
    }
}
