//! High-level Telegram channel, dialog, history, message, logout, and zero-JS
//! thumbnail commands on the native Rust `grammers-client` engine (Phase 2 M4a).
//!
//! Completes the RPC surface needed to remove GramJS in M4b/M4c so a single
//! `auth_key` only ever speaks TL Layer 233.

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use grammers_mtsender::InvocationError;
use grammers_tl_types as tl;
use serde::Serialize;
use tauri::AppHandle;
#[cfg(target_os = "macos")]
use tokio::sync::Semaphore;

use crate::mtproto::cooldown::{parse_flood_wait_error, CooldownGate};
#[cfg(target_os = "macos")]
use crate::mtproto::download::NativeFileSpec;
use crate::mtproto::download::{self, ChannelRef};
use crate::mtproto::runtime::MtprotoRuntime;
use crate::{preview_cache_root, sanitize_preview_cache_filename, temp_sibling};

const GET_MESSAGES_BATCH: usize = 100;
const MAX_DIALOG_PAGES: usize = 5;
const MAX_THUMB_BYTES: u64 = 128 * 1024;
const MAX_NATIVE_THUMB_SOURCE_BYTES: u64 = 45 * 1024 * 1024;

fn rpc_cooldown() -> &'static CooldownGate {
    static GATE: OnceLock<CooldownGate> = OnceLock::new();
    GATE.get_or_init(CooldownGate::new)
}

#[cfg(target_os = "macos")]
fn native_thumb_semaphore() -> &'static Semaphore {
    static SEM: OnceLock<Semaphore> = OnceLock::new();
    SEM.get_or_init(|| Semaphore::new(1))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeChannelInfo {
    /// Decimal strings avoid JS float53 precision loss on 64-bit IDs.
    pub channel_id: String,
    pub access_hash: String,
    pub title: String,
    pub username: Option<String>,
    pub is_creator: bool,
    pub can_post: bool,
    pub is_broadcast: bool,
    pub is_megagroup: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeMessageMeta {
    pub id: i32,
    pub date: i32,
    pub text: String,
    pub grouped_id: Option<String>,
    pub has_media: bool,
    pub media_kind: Option<String>,
    pub file_name: Option<String>,
    pub mime_type: Option<String>,
    pub size: Option<u64>,
    pub has_thumb: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeSentMessage {
    pub id: i32,
    pub date: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeClonedSegment {
    pub message_id: i32,
    pub size: u64,
}

fn input_channel(ch: &ChannelRef) -> tl::enums::InputChannel {
    tl::enums::InputChannel::Channel(tl::types::InputChannel {
        channel_id: ch.channel_id,
        access_hash: ch.access_hash,
    })
}

fn input_peer_channel(ch: &ChannelRef) -> tl::enums::InputPeer {
    tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
        channel_id: ch.channel_id,
        access_hash: ch.access_hash,
    })
}

fn random_i64() -> Result<i64, String> {
    let mut buf = [0u8; 8];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    Ok(i64::from_le_bytes(buf))
}

fn record_and_format_error(label: &str, err: InvocationError) -> String {
    if let Some(secs) = parse_flood_wait_error(&err) {
        rpc_cooldown().record_flood_wait(secs);
        return format!("FLOOD_WAIT_{secs} ({label})");
    }
    format!("{label} failed: {err}")
}

fn check_cooldown(label: &str) -> Result<(), String> {
    let rem = rpc_cooldown().remaining();
    if !rem.is_zero() {
        let secs = rem.as_secs().max(1);
        return Err(format!("FLOOD_WAIT_{secs} ({label} blocked by active cooldown)"));
    }
    Ok(())
}

pub(crate) fn extract_channel_info(chat: &tl::enums::Chat) -> Option<NativeChannelInfo> {
    match chat {
        tl::enums::Chat::Channel(ch) => {
            let can_post = ch.creator
                || ch.megagroup
                || ch.admin_rights.as_ref().is_some_and(|rights| {
                    let tl::enums::ChatAdminRights::Rights(r) = rights;
                    r.post_messages
                });
            Some(NativeChannelInfo {
                channel_id: ch.id.to_string(),
                access_hash: ch.access_hash?.to_string(),
                title: ch.title.clone(),
                username: ch.username.clone(),
                is_creator: ch.creator,
                can_post,
                is_broadcast: ch.broadcast,
                is_megagroup: ch.megagroup,
            })
        }
        _ => None,
    }
}

pub(crate) fn extract_message_meta(msg: &tl::enums::Message) -> Option<NativeMessageMeta> {
    let tl::enums::Message::Message(m) = msg else {
        return None;
    };
    let (has_media, media_kind, file_name, mime_type, size, has_thumb) = match m.media.as_ref() {
        Some(tl::enums::MessageMedia::Document(doc_media)) => {
            if let Some(tl::enums::Document::Document(doc)) = doc_media.document.as_ref() {
                let name = doc.attributes.iter().find_map(|attr| match attr {
                    tl::enums::DocumentAttribute::Filename(f) => Some(f.file_name.clone()),
                    _ => None,
                });
                let has_thumb = doc
                    .thumbs
                    .as_deref()
                    .is_some_and(|thumbs| !thumbs.is_empty());
                (
                    true,
                    Some("document".to_string()),
                    name,
                    Some(doc.mime_type.clone()),
                    Some(doc.size.max(0) as u64),
                    has_thumb,
                )
            } else {
                (true, Some("document".to_string()), None, None, None, false)
            }
        }
        Some(tl::enums::MessageMedia::Photo(photo_media)) => {
            if let Some(tl::enums::Photo::Photo(photo)) = photo_media.photo.as_ref() {
                let max_size = photo.sizes.iter().filter_map(|s| match s {
                    tl::enums::PhotoSize::Size(ps) => Some(ps.size.max(0) as u64),
                    tl::enums::PhotoSize::Progressive(pp) => {
                        pp.sizes.iter().copied().max().map(|v| v.max(0) as u64)
                    }
                    _ => None,
                }).max();
                (
                    true,
                    Some("photo".to_string()),
                    None,
                    Some("image/jpeg".to_string()),
                    max_size,
                    !photo.sizes.is_empty(),
                )
            } else {
                (true, Some("photo".to_string()), None, Some("image/jpeg".to_string()), None, false)
            }
        }
        Some(_) => (true, Some("other".to_string()), None, None, None, false),
        None => (false, None, None, None, None, false),
    };

    Some(NativeMessageMeta {
        id: m.id,
        date: m.date,
        text: m.message.clone(),
        grouped_id: m.grouped_id.map(|g| g.to_string()),
        has_media,
        media_kind,
        file_name,
        mime_type,
        size,
        has_thumb,
    })
}

pub(crate) fn extract_sent_message(
    updates: &tl::enums::Updates,
    expected_random_id: Option<i64>,
) -> Option<NativeSentMessage> {
    let (list, default_date) = match updates {
        tl::enums::Updates::Updates(u) => (&u.updates, u.date),
        tl::enums::Updates::Combined(c) => (&c.updates, c.date),
        tl::enums::Updates::UpdateShortSentMessage(s) => {
            return Some(NativeSentMessage {
                id: s.id,
                date: s.date,
            });
        }
        tl::enums::Updates::UpdateShort(s) => {
            return match &s.update {
                tl::enums::Update::NewChannelMessage(m) => match &m.message {
                    tl::enums::Message::Message(msg) => Some(NativeSentMessage {
                        id: msg.id,
                        date: msg.date,
                    }),
                    _ => None,
                },
                tl::enums::Update::EditChannelMessage(m) => match &m.message {
                    tl::enums::Message::Message(msg) => Some(NativeSentMessage {
                        id: msg.id,
                        date: msg.date,
                    }),
                    _ => None,
                },
                tl::enums::Update::MessageId(mid)
                    if expected_random_id.is_none_or(|r| mid.random_id == r) =>
                {
                    Some(NativeSentMessage {
                        id: mid.id,
                        date: s.date,
                    })
                }
                _ => None,
            };
        }
        _ => return None,
    };

    for upd in list {
        match upd {
            tl::enums::Update::NewChannelMessage(m) => {
                if let tl::enums::Message::Message(msg) = &m.message {
                    return Some(NativeSentMessage {
                        id: msg.id,
                        date: msg.date,
                    });
                }
            }
            tl::enums::Update::EditChannelMessage(m) => {
                if let tl::enums::Message::Message(msg) = &m.message {
                    return Some(NativeSentMessage {
                        id: msg.id,
                        date: msg.date,
                    });
                }
            }
            tl::enums::Update::MessageId(mid)
                if expected_random_id.is_none_or(|r| mid.random_id == r) =>
            {
                return Some(NativeSentMessage {
                    id: mid.id,
                    date: default_date,
                });
            }
            _ => {}
        }
    }
    None
}

fn is_valid_raster_image_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    if bytes[0] == 0xff && bytes[1] == 0xd8 && bytes[2] == 0xff {
        return true;
    }
    if bytes.starts_with(&[0x89, 0x50, 0x4e, 0x47]) {
        return true;
    }
    if bytes.starts_with(b"GIF8") || bytes.starts_with(b"BM") {
        return true;
    }
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

fn sanitize_thumb_filename(channel_id: i64, message_id: i32) -> String {
    sanitize_preview_cache_filename(&format!("thumb_-100{channel_id}_{message_id}.jpg"))
}

pub async fn list_channels(
    runtime: &MtprotoRuntime,
    limit: usize,
    folder_id: Option<i32>,
) -> Result<Vec<NativeChannelInfo>, String> {
    let target = limit.clamp(1, 500);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut offset_date = 0i32;
    let mut offset_id = 0i32;
    let mut offset_peer = tl::enums::InputPeer::Empty;

    for _ in 0..MAX_DIALOG_PAGES {
        if out.len() >= target {
            break;
        }
        let batch_limit = (target - out.len()).min(100) as i32;
        let res = runtime
            .client
            .invoke(&tl::functions::messages::GetDialogs {
                exclude_pinned: false,
                folder_id,
                offset_date,
                offset_id,
                offset_peer: offset_peer.clone(),
                limit: batch_limit,
                hash: 0,
            })
            .await
            .map_err(|e| record_and_format_error("messages.GetDialogs", e))?;

        let (dialogs, messages, chats, users) = match res {
            tl::enums::messages::Dialogs::Dialogs(d) => (d.dialogs, d.messages, d.chats, d.users),
            tl::enums::messages::Dialogs::Slice(d) => (d.dialogs, d.messages, d.chats, d.users),
            tl::enums::messages::Dialogs::NotModified(_) => break,
        };

        for chat in &chats {
            if let Some(info) = extract_channel_info(chat) {
                if seen.insert(info.channel_id.clone()) {
                    out.push(info);
                }
            }
        }

        if dialogs.len() < batch_limit as usize || dialogs.is_empty() {
            break;
        }
        let Some(tl::enums::Dialog::Dialog(last_dlg)) = dialogs.last() else {
            break;
        };
        offset_id = last_dlg.top_message;
        if let Some(date) = messages.iter().find_map(|m| match m {
            tl::enums::Message::Message(msg) if msg.id == last_dlg.top_message => Some(msg.date),
            tl::enums::Message::Service(svc) if svc.id == last_dlg.top_message => Some(svc.date),
            _ => None,
        }) {
            offset_date = date;
        } else {
            break;
        }
        offset_peer = match &last_dlg.peer {
            tl::enums::Peer::Channel(ch) => chats
                .iter()
                .find_map(|c| match c {
                    tl::enums::Chat::Channel(info) if info.id == ch.channel_id => {
                        Some(tl::enums::InputPeer::Channel(tl::types::InputPeerChannel {
                            channel_id: info.id,
                            access_hash: info.access_hash?,
                        }))
                    }
                    _ => None,
                })
                .unwrap_or(tl::enums::InputPeer::Empty),
            tl::enums::Peer::Chat(chat) => tl::enums::InputPeer::Chat(tl::types::InputPeerChat {
                chat_id: chat.chat_id,
            }),
            tl::enums::Peer::User(user) => users
                .iter()
                .find_map(|u| match u {
                    tl::enums::User::User(info) if info.id == user.user_id => {
                        Some(tl::enums::InputPeer::User(tl::types::InputPeerUser {
                            user_id: info.id,
                            access_hash: info.access_hash?,
                        }))
                    }
                    _ => None,
                })
                .unwrap_or(tl::enums::InputPeer::Empty),
        };
        if matches!(offset_peer, tl::enums::InputPeer::Empty) {
            break;
        }
    }

    Ok(out)
}

pub async fn create_channel(
    runtime: &MtprotoRuntime,
    title: String,
    about: String,
    megagroup: bool,
) -> Result<NativeChannelInfo, String> {
    check_cooldown("channels.CreateChannel")?;
    let updates = runtime
        .client
        .invoke(&tl::functions::channels::CreateChannel {
            broadcast: !megagroup,
            megagroup,
            for_import: false,
            forum: false,
            title,
            about,
            geo_point: None,
            address: None,
            ttl_period: None,
        })
        .await
        .map_err(|e| record_and_format_error("channels.CreateChannel", e))?;

    let chats = match &updates {
        tl::enums::Updates::Updates(u) => &u.chats,
        tl::enums::Updates::Combined(c) => &c.chats,
        _ => return Err("channels.CreateChannel returned no channel metadata.".to_string()),
    };
    chats
        .iter()
        .find_map(extract_channel_info)
        .ok_or_else(|| "channels.CreateChannel response missing channel access_hash.".to_string())
}

pub async fn resolve_channel(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
) -> Result<NativeChannelInfo, String> {
    let res = runtime
        .client
        .invoke(&tl::functions::channels::GetChannels {
            id: vec![input_channel(channel)],
        })
        .await
        .map_err(|e| record_and_format_error("channels.GetChannels", e))?;
    let chats = match res {
        tl::enums::messages::Chats::Chats(c) => c.chats,
        tl::enums::messages::Chats::Slice(c) => c.chats,
    };
    chats
        .iter()
        .find_map(extract_channel_info)
        .ok_or_else(|| format!("Channel {} not found or inaccessible.", channel.channel_id))
}

pub async fn resolve_username(
    runtime: &MtprotoRuntime,
    username: &str,
) -> Result<NativeChannelInfo, String> {
    let cleaned = username.trim().trim_start_matches('@');
    if cleaned.is_empty() {
        return Err("Username cannot be empty.".to_string());
    }
    let tl::enums::contacts::ResolvedPeer::Peer(resolved) = runtime
        .client
        .invoke(&tl::functions::contacts::ResolveUsername {
            username: cleaned.to_string(),
            referer: None,
        })
        .await
        .map_err(|e| record_and_format_error("contacts.ResolveUsername", e))?;
    resolved
        .chats
        .iter()
        .find_map(extract_channel_info)
        .ok_or_else(|| format!("Channel @{cleaned} not found or inaccessible."))
}

/// Zero-byte server clone: creates fresh channel message(s) referencing existing
/// MTProto `Document` handles without re-uploading any bytes.
pub async fn clone_messages(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    source_message_ids: &[i32],
    folder_path: &str,
    file_name: &str,
) -> Result<Vec<NativeClonedSegment>, String> {
    if source_message_ids.is_empty() {
        return Err("Source file has no live Telegram messages to clone.".to_string());
    }
    check_cooldown("channels.GetMessages")?;
    let ic = input_channel(channel);
    let mut docs_by_id: std::collections::HashMap<i32, (tl::enums::InputDocument, u64)> =
        std::collections::HashMap::with_capacity(source_message_ids.len());

    for batch in source_message_ids.chunks(GET_MESSAGES_BATCH) {
        let res = runtime
            .client
            .invoke(&tl::functions::channels::GetMessages {
                channel: ic.clone(),
                id: batch
                    .iter()
                    .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
                    .collect(),
            })
            .await
            .map_err(|e| record_and_format_error("channels.GetMessages", e))?;
        let msgs = match res {
            tl::enums::messages::Messages::Messages(m) => m.messages,
            tl::enums::messages::Messages::Slice(m) => m.messages,
            tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        for m in msgs {
            let tl::enums::Message::Message(msg) = m else {
                continue;
            };
            let Some(tl::enums::MessageMedia::Document(doc_media)) = msg.media else {
                continue;
            };
            let Some(tl::enums::Document::Document(doc)) = doc_media.document else {
                continue;
            };
            docs_by_id.insert(
                msg.id,
                (
                    tl::enums::InputDocument::Document(tl::types::InputDocument {
                        id: doc.id,
                        access_hash: doc.access_hash,
                        file_reference: doc.file_reference,
                    }),
                    doc.size.max(0) as u64,
                ),
            );
        }
    }

    let peer = input_peer_channel(channel);
    let total_segs = source_message_ids.len() as u32;
    let mut cloned = Vec::with_capacity(source_message_ids.len());
    for (idx, &src_id) in source_message_ids.iter().enumerate() {
        let (input_doc, size) = docs_by_id
            .remove(&src_id)
            .ok_or_else(|| "Source document missing on Telegram; falling back to upload.".to_string())?;
        let fallback_caption = format!(
            "teledrive_file:{}",
            serde_json::json!({ "folder": folder_path })
        );
        let caption = crate::mtproto::upload::build_segment_caption(
            &fallback_caption,
            folder_path,
            file_name,
            idx as u32,
            total_segs,
        );
        let random_id = random_i64()?;
        check_cooldown("messages.SendMedia")?;
        let updates = runtime
            .client
            .invoke(&tl::functions::messages::SendMedia {
                silent: true,
                background: false,
                clear_draft: false,
                noforwards: false,
                update_stickersets_order: false,
                invert_media: false,
                allow_paid_floodskip: false,
                peer: peer.clone(),
                reply_to: None,
                media: tl::enums::InputMedia::Document(tl::types::InputMediaDocument {
                    spoiler: false,
                    id: input_doc,
                    video_cover: None,
                    video_timestamp: None,
                    ttl_seconds: None,
                    query: None,
                }),
                message: caption,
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
            })
            .await
            .map_err(|e| record_and_format_error("messages.SendMedia", e))?;
        let sent = extract_sent_message(&updates, Some(random_id))
            .ok_or_else(|| "messages.SendMedia returned no message ID during clone.".to_string())?;
        cloned.push(NativeClonedSegment {
            message_id: sent.id,
            size,
        });
    }
    Ok(cloned)
}

pub async fn get_messages_by_ids(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    message_ids: &[i32],
) -> Result<Vec<NativeMessageMeta>, String> {
    if message_ids.is_empty() {
        return Ok(Vec::new());
    }
    let ic = input_channel(channel);
    let mut out = Vec::with_capacity(message_ids.len());
    for chunk in message_ids.chunks(GET_MESSAGES_BATCH) {
        let req = tl::functions::channels::GetMessages {
            channel: ic.clone(),
            id: chunk
                .iter()
                .map(|&id| tl::enums::InputMessage::Id(tl::types::InputMessageId { id }))
                .collect(),
        };
        let res = runtime
            .client
            .invoke(&req)
            .await
            .map_err(|e| record_and_format_error("channels.GetMessages", e))?;
        let msgs = match res {
            tl::enums::messages::Messages::Messages(m) => m.messages,
            tl::enums::messages::Messages::Slice(m) => m.messages,
            tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        for m in &msgs {
            if let Some(meta) = extract_message_meta(m) {
                out.push(meta);
            }
        }
    }
    Ok(out)
}

pub async fn get_history(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    offset_id: i32,
    limit: i32,
    min_id: Option<i32>,
) -> Result<Vec<NativeMessageMeta>, String> {
    let target = limit.clamp(1, 500) as usize;
    let peer = input_peer_channel(channel);
    let min_id_val = min_id.unwrap_or(0);
    let mut cursor = offset_id;
    let mut out = Vec::with_capacity(target.min(100));
    while out.len() < target {
        let batch_limit = (target - out.len()).min(100) as i32;
        let req = tl::functions::messages::GetHistory {
            peer: peer.clone(),
            offset_id: cursor,
            offset_date: 0,
            add_offset: 0,
            limit: batch_limit,
            max_id: 0,
            min_id: min_id_val,
            hash: 0,
        };
        let res = runtime
            .client
            .invoke(&req)
            .await
            .map_err(|e| record_and_format_error("messages.GetHistory", e))?;
        let msgs = match res {
            tl::enums::messages::Messages::Messages(m) => m.messages,
            tl::enums::messages::Messages::Slice(m) => m.messages,
            tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        let batch_len = msgs.len();
        if batch_len == 0 {
            break;
        }
        let mut lowest_id = i32::MAX;
        for m in &msgs {
            let id = match m {
                tl::enums::Message::Message(mm) => mm.id,
                tl::enums::Message::Service(ms) => ms.id,
                tl::enums::Message::Empty(me) => me.id,
            };
            if id > 0 && id < lowest_id {
                lowest_id = id;
            }
            if let Some(meta) = extract_message_meta(m) {
                out.push(meta);
            }
        }
        if batch_len < batch_limit as usize || lowest_id == i32::MAX {
            break;
        }
        if min_id_val > 0 && lowest_id <= min_id_val {
            break;
        }
        if cursor > 0 && lowest_id >= cursor {
            break;
        }
        cursor = lowest_id;
    }
    Ok(out)
}

pub fn parse_message_filter(filter: Option<&str>) -> tl::enums::MessagesFilter {
    match filter.map(|s| s.trim().to_ascii_lowercase()).as_deref() {
        Some("pinned") => tl::enums::MessagesFilter::InputMessagesFilterPinned,
        Some("document") | Some("documents") => {
            tl::enums::MessagesFilter::InputMessagesFilterDocument
        }
        _ => tl::enums::MessagesFilter::InputMessagesFilterEmpty,
    }
}

pub async fn search_messages(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    query: String,
    filter: Option<&str>,
    offset_id: i32,
    limit: i32,
    min_id: Option<i32>,
) -> Result<Vec<NativeMessageMeta>, String> {
    let target = limit.clamp(1, 500) as usize;
    let peer = input_peer_channel(channel);
    let msg_filter = parse_message_filter(filter);
    let min_id_val = min_id.unwrap_or(0);
    let mut cursor = offset_id;
    let mut out = Vec::with_capacity(target.min(100));
    while out.len() < target {
        let batch_limit = (target - out.len()).min(100) as i32;
        let req = tl::functions::messages::Search {
            peer: peer.clone(),
            q: query.clone(),
            from_id: None,
            saved_peer_id: None,
            saved_reaction: None,
            top_msg_id: None,
            filter: msg_filter.clone(),
            min_date: 0,
            max_date: 0,
            offset_id: cursor,
            add_offset: 0,
            limit: batch_limit,
            max_id: 0,
            min_id: min_id_val,
            hash: 0,
        };
        let res = runtime
            .client
            .invoke(&req)
            .await
            .map_err(|e| record_and_format_error("messages.Search", e))?;
        let msgs = match res {
            tl::enums::messages::Messages::Messages(m) => m.messages,
            tl::enums::messages::Messages::Slice(m) => m.messages,
            tl::enums::messages::Messages::ChannelMessages(m) => m.messages,
            tl::enums::messages::Messages::NotModified(_) => Vec::new(),
        };
        let batch_len = msgs.len();
        if batch_len == 0 {
            break;
        }
        let mut lowest_id = i32::MAX;
        for m in &msgs {
            let id = match m {
                tl::enums::Message::Message(mm) => mm.id,
                tl::enums::Message::Service(ms) => ms.id,
                tl::enums::Message::Empty(me) => me.id,
            };
            if id > 0 && id < lowest_id {
                lowest_id = id;
            }
            if let Some(meta) = extract_message_meta(m) {
                out.push(meta);
            }
        }
        if batch_len < batch_limit as usize || lowest_id == i32::MAX {
            break;
        }
        if min_id_val > 0 && lowest_id <= min_id_val {
            break;
        }
        if cursor > 0 && lowest_id >= cursor {
            break;
        }
        cursor = lowest_id;
    }
    Ok(out)
}

pub async fn send_text_message(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    text: String,
    silent: bool,
) -> Result<NativeSentMessage, String> {
    check_cooldown("messages.SendMessage")?;
    let random_id = random_i64()?;
    let updates = runtime
        .client
        .invoke(&tl::functions::messages::SendMessage {
            no_webpage: true,
            silent,
            background: false,
            clear_draft: false,
            noforwards: false,
            update_stickersets_order: false,
            invert_media: false,
            allow_paid_floodskip: false,
            peer: input_peer_channel(channel),
            reply_to: None,
            message: text,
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
            rich_message: None,
        })
        .await
        .map_err(|e| record_and_format_error("messages.SendMessage", e))?;
    extract_sent_message(&updates, Some(random_id))
        .ok_or_else(|| "messages.SendMessage returned no message ID.".to_string())
}

pub async fn edit_text_message(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    message_id: i32,
    text: String,
) -> Result<NativeSentMessage, String> {
    check_cooldown("messages.EditMessage")?;
    let updates = runtime
        .client
        .invoke(&tl::functions::messages::EditMessage {
            no_webpage: true,
            invert_media: false,
            peer: input_peer_channel(channel),
            id: message_id,
            message: Some(text),
            media: None,
            reply_markup: None,
            entities: None,
            schedule_date: None,
            schedule_repeat_period: None,
            quick_reply_shortcut_id: None,
            rich_message: None,
        })
        .await
        .map_err(|e| record_and_format_error("messages.EditMessage", e))?;
    Ok(extract_sent_message(&updates, None).unwrap_or(NativeSentMessage {
        id: message_id,
        date: 0,
    }))
}

pub async fn delete_messages(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    message_ids: &[i32],
) -> Result<i32, String> {
    if message_ids.is_empty() {
        return Ok(0);
    }
    check_cooldown("channels.DeleteMessages")?;
    let ic = input_channel(channel);
    let mut total_pts = 0i32;
    for chunk in message_ids.chunks(GET_MESSAGES_BATCH) {
        let res = runtime
            .client
            .invoke(&tl::functions::channels::DeleteMessages {
                channel: ic.clone(),
                id: chunk.to_vec(),
            })
            .await
            .map_err(|e| record_and_format_error("channels.DeleteMessages", e))?;
        let tl::enums::messages::AffectedMessages::Messages(aff) = res;
        total_pts = total_pts.saturating_add(aff.pts_count);
    }
    Ok(total_pts)
}

pub async fn pin_message(
    runtime: &MtprotoRuntime,
    channel: &ChannelRef,
    message_id: i32,
    unpin: bool,
) -> Result<(), String> {
    check_cooldown("messages.UpdatePinnedMessage")?;
    runtime
        .client
        .invoke(&tl::functions::messages::UpdatePinnedMessage {
            silent: true,
            unpin,
            pm_oneside: false,
            peer: input_peer_channel(channel),
            id: message_id,
        })
        .await
        .map_err(|e| record_and_format_error("messages.UpdatePinnedMessage", e))?;
    Ok(())
}

fn encode_base64_token(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub async fn auth_log_out(runtime: &MtprotoRuntime) -> Result<Option<String>, String> {
    let tl::enums::auth::LoggedOut::Out(out) = runtime
        .client
        .invoke(&tl::functions::auth::LogOut {})
        .await
        .map_err(|e| record_and_format_error("auth.LogOut", e))?;
    Ok(out
        .future_auth_token
        .filter(|b| !b.is_empty())
        .map(|b| encode_base64_token(&b)))
}

/// Pure-Rust zero-JS thumbnail pipeline: reuses existing `preview_cache` hits,
/// fetches server-side Telegram `thumb_location` straight to disk when present,
/// or (on macOS) streams legacy HEIC/RAW/PSD/TIFF/Office/3D files directly to a
/// temp source file and converts via `sips`/`qlmanage -t` with RAII cleanup.
pub async fn generate_thumbnail_to_cache(
    app: AppHandle,
    runtime: Arc<MtprotoRuntime>,
    channel: ChannelRef,
    message_id: i32,
    file_name: String,
    dest_file_name: Option<String>,
    max_dimension: Option<u32>,
) -> Result<Option<String>, String> {
    let root = preview_cache_root(&app)?;
    let thumb_name = dest_file_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(sanitize_preview_cache_filename)
        .unwrap_or_else(|| sanitize_thumb_filename(channel.channel_id, message_id));
    let dest: PathBuf = root.join(&thumb_name);

    if fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
        return Ok(Some(dest.to_string_lossy().into_owned()));
    }

    let resolved = download::resolve_segment_locations(&runtime, &channel, &[message_id]).await?;
    let Some(seg) = resolved.into_iter().next() else {
        return Ok(None);
    };

    // Fast path: Telegram already generated a compact raster thumbnail.
    if let Some(thumb_loc) = seg.thumb_location {
        let mut buf = Vec::new();
        let res = download::fetch_location_range_opts(
            &runtime,
            &thumb_loc,
            seg.dc_id,
            0,
            MAX_THUMB_BYTES - 1,
            None,
            true,
            |chunk| {
                buf.extend_from_slice(&chunk);
                async { Ok(()) }
            },
        )
        .await;
        match res {
            Ok(()) if !buf.is_empty() && is_valid_raster_image_bytes(&buf) => {
                // Guard against permanently caching a thumbnail truncated right at MAX_THUMB_BYTES.
                let hit_cap = (buf.len() as u64) >= MAX_THUMB_BYTES;
                let has_jpeg_eoi = buf.len() >= 2 && buf[buf.len() - 2..] == [0xFF, 0xD9];
                let has_png_iend = buf.windows(4).rev().take(16).any(|w| w == b"IEND");
                if !hit_cap || has_jpeg_eoi || has_png_iend {
                    let tmp = temp_sibling(&dest, "jpg")?;
                    fs::write(&tmp, &buf).map_err(|e| {
                        let _ = fs::remove_file(&tmp);
                        format!("Failed writing thumbnail temp: {e}")
                    })?;
                    fs::rename(&tmp, &dest).map_err(|e| {
                        let _ = fs::remove_file(&tmp);
                        format!("Failed committing thumbnail: {e}")
                    })?;
                    return Ok(Some(dest.to_string_lossy().into_owned()));
                }
            }
            Err(err)
                if err.contains("FLOOD_WAIT") || err.contains("AUTH_KEY_UNREGISTERED") =>
            {
                return Err(err);
            }
            _ => {}
        }
    }

    // Fallback path (macOS): stream original directly to disk (0 JS bytes) & convert natively.
    #[cfg(target_os = "macos")]
    {
        if seg.wire_size == 0 || seg.wire_size > MAX_NATIVE_THUMB_SOURCE_BYTES {
            return Ok(None);
        }
        let _permit = native_thumb_semaphore()
            .acquire()
            .await
            .map_err(|_| "Thumbnail semaphore closed.".to_string())?;
        // Re-check disk cache after acquiring sequential semaphore.
        if fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
            return Ok(Some(dest.to_string_lossy().into_owned()));
        }
        let ext = file_name
            .rsplit('.')
            .next()
            .map(|e| {
                e.chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .collect::<String>()
                    .to_ascii_lowercase()
            })
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| "bin".to_string());
        let src_name =
            sanitize_preview_cache_filename(&format!("thumb_src_{}_{}.{ext}", channel.channel_id, message_id));
        let src_path = root.join(src_name);
        let spec = NativeFileSpec {
            channel,
            message_ids: vec![message_id],
            plain_size: seg.wire_size,
            e2ee_key_b64: None,
        };
        download::download_to_path(&runtime, &spec, &src_path.to_string_lossy()).await?;
        crate::convert_image_for_preview(
            app,
            src_path.to_string_lossy().into_owned(),
            Some(max_dimension.unwrap_or(320)),
            Some(thumb_name),
            Some(true),
        )
        .await
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (file_name, max_dimension, MAX_NATIVE_THUMB_SOURCE_BYTES);
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_channel_info_with_stringified_64bit_ids() {
        let chat = tl::enums::Chat::Channel(tl::types::Channel {
            creator: true,
            left: false,
            broadcast: true,
            verified: false,
            megagroup: false,
            restricted: false,
            signatures: false,
            min: false,
            scam: false,
            has_link: false,
            has_geo: false,
            slowmode_enabled: false,
            call_active: false,
            call_not_empty: false,
            fake: false,
            gigagroup: false,
            noforwards: false,
            join_to_send: false,
            join_request: false,
            forum: false,
            stories_hidden: false,
            stories_hidden_min: false,
            stories_unavailable: false,
            signature_profiles: false,
            autotranslation: false,
            broadcast_messages_allowed: false,
            monoforum: false,
            forum_tabs: false,
            in_news: false,
            forum_sidebar: false,
            id: 4_372_075_300,
            access_hash: Some(9_007_199_254_740_993),
            title: "TeleDrive Vault".to_string(),
            username: Some("teledrive_test".to_string()),
            photo: tl::enums::ChatPhoto::Empty,
            date: 1_700_000_000,
            restriction_reason: None,
            admin_rights: None,
            banned_rights: None,
            default_banned_rights: None,
            participants_count: Some(1),
            usernames: None,
            stories_max_id: None,
            color: None,
            profile_color: None,
            emoji_status: None,
            level: None,
            subscription_until_date: None,
            bot_verification_icon: None,
            send_paid_messages_stars: None,
            linked_monoforum_id: None,
            linked_community_id: None,
            pinned_msg_id: None,
        });
        let info = extract_channel_info(&chat).expect("channel extracted");
        assert_eq!(info.channel_id, "4372075300");
        assert_eq!(info.access_hash, "9007199254740993");
        assert_eq!(info.title, "TeleDrive Vault");
        assert!(info.is_creator && info.is_broadcast);
    }

    #[test]
    fn extracts_sent_message_from_short_and_combined_updates() {
        let short = tl::enums::Updates::UpdateShortSentMessage(tl::types::UpdateShortSentMessage {
            out: true,
            id: 42,
            pts: 10,
            pts_count: 1,
            date: 1_700_000_123,
            media: None,
            entities: None,
            ttl_period: None,
        });
        assert_eq!(
            extract_sent_message(&short, Some(99)),
            Some(NativeSentMessage {
                id: 42,
                date: 1_700_000_123,
            })
        );

        let updates = tl::enums::Updates::Updates(tl::types::Updates {
            updates: vec![tl::enums::Update::MessageId(tl::types::UpdateMessageId {
                id: 77,
                random_id: 555,
            })],
            users: Vec::new(),
            chats: Vec::new(),
            date: 1_700_000_456,
            seq: 0,
        });
        assert_eq!(
            extract_sent_message(&updates, Some(555)),
            Some(NativeSentMessage {
                id: 77,
                date: 1_700_000_456,
            })
        );
        assert_eq!(extract_sent_message(&updates, Some(999)), None);
    }

    #[test]
    fn parses_message_filters_and_encodes_future_auth_token() {
        assert!(matches!(
            parse_message_filter(Some("pinned")),
            tl::enums::MessagesFilter::InputMessagesFilterPinned
        ));
        assert!(matches!(
            parse_message_filter(Some("document")),
            tl::enums::MessagesFilter::InputMessagesFilterDocument
        ));
        assert!(matches!(
            parse_message_filter(None),
            tl::enums::MessagesFilter::InputMessagesFilterEmpty
        ));
        assert_eq!(encode_base64_token(b"tok"), "dG9r");
        assert_eq!(encode_base64_token(b"ab"), "YWI=");
    }
}
