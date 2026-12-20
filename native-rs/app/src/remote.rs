use crate::{E, native_session::ConnectionRoute, storage};
use re_teledrive_catalog::{IndexMessage, TeleFile, decode_chunk, select_snapshot};
use re_teledrive_telegram::{StorageChannel, StorageMessage, Telegram};
use std::{
    borrow::Cow,
    collections::HashMap,
    net::{Ipv4Addr, Ipv6Addr},
    path::Path,
};
use tokio::io::AsyncWrite;
pub fn open(profile: &Path) -> Result<Telegram, E> {
    let proxy = selected_proxy(ConnectionRoute::Environment)?;
    open_resolved(profile, proxy.as_deref())
}
pub(crate) fn open_resolved(profile: &Path, proxy: Option<&str>) -> Result<Telegram, E> {
    let id = std::env::var("TELEGRAM_API_ID")
        .map_err(|_| "set TELEGRAM_API_ID to your own Telegram application ID")?
        .parse()?;
    open_resolved_with_id(profile, proxy, id)
}
pub(crate) fn open_resolved_with_id(
    profile: &Path,
    proxy: Option<&str>,
    id: i32,
) -> Result<Telegram, E> {
    storage::session_dir(profile)?;
    // Only Grammers establishes the connection. Configure one route up front;
    // no direct fallback and no custom tunnel/authentication.
    Ok(Telegram::open_with_proxy(
        profile.join("account"),
        id,
        proxy,
    )?)
}
pub(crate) fn selected_proxy(route: ConnectionRoute<'_>) -> Result<Option<Cow<'_, str>>, E> {
    resolve_proxy(route, || std::env::var("TELEDRIVE_SOCKS5").ok())
}
fn resolve_proxy<'a>(
    route: ConnectionRoute<'a>,
    legacy: impl FnOnce() -> Option<String>,
) -> Result<Option<Cow<'a, str>>, E> {
    match route {
        ConnectionRoute::Environment => Ok(legacy().map(Cow::Owned)),
        ConnectionRoute::Direct => Ok(None),
        ConnectionRoute::Socks5(url) => {
            if !anonymous_socks5(url) {
                return Err("Use an anonymous SOCKS5 endpoint: socks5://host:port.".into());
            }
            Ok(Some(Cow::Borrowed(url)))
        }
    }
}
fn anonymous_socks5(url: &str) -> bool {
    let Some(authority) = url.strip_prefix("socks5://") else {
        return false;
    };
    if authority.len() > 260
        || authority.is_empty()
        || authority.bytes().any(|b| {
            b.is_ascii_whitespace()
                || b.is_ascii_control()
                || matches!(b, b'@' | b'%' | b'/' | b'\\' | b'?' | b'#')
        })
    {
        return false;
    }
    let port = if let Some(ip) = authority.strip_prefix('[') {
        let Some((address, rest)) = ip.split_once(']') else {
            return false;
        };
        if address.parse::<Ipv6Addr>().is_err() {
            return false;
        }
        let Some(port) = rest.strip_prefix(':') else {
            return false;
        };
        port
    } else {
        let Some((host, port)) = authority.rsplit_once(':') else {
            return false;
        };
        if !valid_host(host) {
            return false;
        }
        port
    };
    !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|n| n > 0)
}
fn valid_host(host: &str) -> bool {
    if host.parse::<Ipv4Addr>().is_ok() {
        return true;
    }
    let h = host.strip_suffix('.').unwrap_or(host);
    !h.is_empty() && h.len()<=253
        // Do not pass numeric shorthand/address ambiguity to the resolver.
        && !h.bytes().all(|b|b.is_ascii_digit() || b==b'.')
        && h.split('.').all(|part| {
            (1..=63).contains(&part.len())
            && !part.starts_with('-') && !part.ends_with('-')
            && part.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')
        })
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

#[cfg(test)]
mod route_tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn route_precedence_does_not_consult_legacy_for_explicit_choices() {
        let plan = resolve_proxy(ConnectionRoute::Direct, || {
            panic!("unexpected legacy lookup")
        })
        .unwrap();
        assert!(plan.is_none());
        let plan = resolve_proxy(
            ConnectionRoute::Socks5("socks5://proxy.invalid:1080"),
            || panic!("unexpected legacy lookup"),
        )
        .unwrap();
        assert_eq!(plan.as_deref(), Some("socks5://proxy.invalid:1080"));
        let called = Cell::new(0);
        let v = resolve_proxy(ConnectionRoute::Environment, || {
            called.set(called.get() + 1);
            Some("socks5://legacy.invalid:1080".into())
        })
        .unwrap();
        assert_eq!(called.get(), 1);
        assert_eq!(v.as_deref(), Some("socks5://legacy.invalid:1080"));
        assert_eq!(
            resolve_proxy(ConnectionRoute::Environment, || None).unwrap(),
            None
        );
    }

    #[test]
    fn anonymous_route_rejects_credentials_url_variants_and_bad_addresses() {
        for ok in [
            "socks5://proxy.invalid:1080",
            "socks5://localhost:1",
            "socks5://192.0.2.8:1080",
            "socks5://[2001:db8::5]:65535",
            "socks5://[::1]:1080",
        ] {
            assert!(anonymous_socks5(ok));
        }
        for bad in [
            "socks5://proxy.invalid",
            "http://proxy.invalid:1080",
            "socks5://u:p@proxy.invalid:1080",
            "socks5://u%40proxy.invalid:1080",
            "socks5://proxy.invalid:1080/foo",
            "socks5://proxy.invalid:1080#",
            "socks5://proxy.invalid:1080?",
            "socks5://proxy.invalid:0",
            "socks5://proxy.invalid:65536",
            "socks5://127.1:1080",
            "socks5://[fe80::1%25x]:1080",
            "socks5://2001:db8::5:1080",
            "socks5://.invalid:1080",
            "socks5://bad-.invalid:1080",
            "socks5://proxy.invalid:1080 ",
            "socks5://proxy.invalid:1080\\..",
            "socks5://proxy.invalid:1080
",
        ] {
            assert!(!anonymous_socks5(bad));
            assert!(
                resolve_proxy(ConnectionRoute::Socks5(bad), || panic!(
                    "must not fall back"
                ))
                .is_err()
            );
        }
    }
}
