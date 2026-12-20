use crate::{E, storage};
use re_teledrive_catalog::{IndexMessage, TeleFile, decode_chunk, select_snapshot};
use re_teledrive_telegram::{StorageChannel, StorageMessage, Telegram};
use std::{collections::HashMap, path::Path};
use tokio::io::AsyncWrite;
pub fn open(profile: &Path) -> Result<Telegram, E> {
    storage::session_dir(profile)?;
    let id = std::env::var("TELEGRAM_API_ID")
        .map_err(|_| "set TELEGRAM_API_ID to your own Telegram application ID")?
        .parse()?;
    let proxy = std::env::var("TELEDRIVE_SOCKS5").ok();
    Ok(Telegram::open_with_proxy(
        profile.join("account"),
        id,
        proxy.as_deref(),
    )?)
}
fn parse(m: StorageMessage) -> Option<IndexMessage> {
    Some(IndexMessage {
        msg_id: m.id.into(),
        edited_at: u64::try_from(m.date_unix).ok()?.saturating_mul(1000),
        chunk: decode_chunk(&m.text).ok()?,
    })
}
pub async fn catalog(t: &Telegram) -> Result<(StorageChannel, Vec<TeleFile>), E> {
    // Refuse ambiguous channels instead of automatically choosing a possibly different library.
    let channels = t.channels().await?;
    let c = if let Ok(id) = std::env::var("TELEDRIVE_CHANNEL_ID") {
        let id: i64 = id.parse()?;
        t.find_storage(Some(id))
            .await?
            .filter(|c| c.id == id)
            .ok_or("selected storage channel not available")?
    } else if channels.len() == 1 {
        channels.into_iter().next().unwrap()
    } else {
        return Err(
            "no unique existing storage; select your account's TELEDRIVE_CHANNEL_ID".into(),
        );
    };
    let mut index: HashMap<i64, IndexMessage> = HashMap::new();
    for m in t.pins(&c, 100).await? {
        if let Some(r) = parse(m) {
            index.insert(r.msg_id, r);
        }
    }
    let mut before = None;
    let mut complete = false;
    for _ in 0..20 {
        let page = t.history(&c, before, 100).await?;
        if page.is_empty() {
            complete = true;
            break;
        }
        let len = page.len();
        let last = page.last().unwrap().id;
        if before.is_some_and(|x| last >= x) {
            return Err("history cursor did not advance".into());
        }
        before = Some(last);
        for m in page {
            if let Some(r) = parse(m) {
                index.insert(r.msg_id, r);
            }
        }
        // A pinned COW manifest names its satellites directly, even on a very busy channel.
        if len < 100 {
            complete = true;
            break;
        }
    }
    let ids: std::collections::BTreeSet<_> = index
        .values()
        .filter(|r| r.chunk.valid_manifest())
        .flat_map(|r| r.chunk.chunk_msg_ids.iter().flatten().copied())
        .collect();
    if ids.len() > 10000 {
        return Err("catalog exceeds native preview safety limit".into());
    }
    for id in ids {
        if index.contains_key(&id) {
            continue;
        };
        let id = i32::try_from(id)?;
        if let Some(r) = t.message(&c, id).await?.and_then(parse) {
            index.insert(r.msg_id, r);
        }
    }
    let rows = index.into_values().collect::<Vec<_>>();
    let snap = select_snapshot(&rows)
        .ok_or("no complete supported index found; remote storage unchanged")?;
    if !complete && !snap.iter().any(|r| r.chunk.valid_manifest()) {
        return Err("legacy history scan limit reached: refusing uncertain snapshot".into());
    }
    Ok((c, snap.into_iter().flat_map(|r| r.chunk.files).collect()))
}
pub async fn stream_item<W: AsyncWrite + Unpin>(
    t: &Telegram,
    c: &StorageChannel,
    f: &TeleFile,
    w: &mut W,
    limit: Option<u64>,
) -> Result<u64, E> {
    let end = limit.unwrap_or(f.number("size")).min(f.number("size"));
    stream_range(t, c, f, w, 0..end).await
}
pub async fn stream_range<W: AsyncWrite + Unpin>(
    t: &Telegram,
    c: &StorageChannel,
    f: &TeleFile,
    w: &mut W,
    range: std::ops::Range<u64>,
) -> Result<u64, E> {
    if range.start > range.end || range.end > f.number("size") {
        return Err("invalid logical file range".into());
    }
    if f.is_dir() || f.0.get("enc").is_some_and(|v| !v.is_null()) {
        return Err("encrypted or non-file item: use original client".into());
    }
    let seg = f.segments();
    if seg.is_empty() {
        return Err("no valid file segments".into());
    }
    if f.0
        .get("segments")
        .and_then(|v| v.as_array())
        .is_some_and(|s| !s.is_empty() && s.len() != seg.len())
    {
        return Err("malformed segment list".into());
    }
    if seg.iter().try_fold(0u64, |a, s| a.checked_add(s.1)) != Some(f.number("size")) {
        return Err("segment lengths do not match catalog".into());
    }
    let bound = range.end - range.start;
    let mut total = 0;
    let mut cursor = 0u64;
    for (id, len) in seg {
        if total >= bound {
            break;
        }
        let end = cursor.checked_add(len).ok_or("file size overflow")?;
        let lo = range.start.max(cursor);
        let hi = range.end.min(end);
        let offset = cursor;
        cursor = end;
        if lo >= hi {
            continue;
        }
        let n = hi - lo;
        let id = i32::try_from(id)?;
        let sent = t
            .download_to(c, id, Some(lo - offset..hi - offset), w)
            .await?;
        if sent != n {
            return Err("incomplete segment; download abandoned".into());
        }
        total += sent;
    }
    if total != bound {
        return Err("incomplete download".into());
    }
    Ok(total)
}
