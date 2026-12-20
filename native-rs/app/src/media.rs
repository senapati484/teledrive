use super::*;
use axum::extract::Path as WebPath;
use axum::http::{HeaderValue, header};
use std::ops::Range;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::io::ReaderStream;
fn kind(m: &str) -> Option<&'static str> {
    match m {
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/avif" => Some("image"),
        "audio/mpeg" | "audio/mp4" | "audio/ogg" | "audio/wav" | "audio/flac" => Some("audio"),
        "video/mp4" | "video/webm" | "video/ogg" => Some("video"),
        _ => None,
    }
}
fn document(html: &str) -> String {
    let mut out = String::new();
    let mut tag = false;
    for c in html.chars() {
        if c == '<' {
            tag = true;
        } else if c == '>' && tag {
            tag = false;
            if !out.ends_with('\n') {
                out.push('\n')
            }
        } else if !tag {
            out.push(c)
        }
    }
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}
pub(super) async fn preview(a: &mut App, q: &Value) -> Result<Value, E> {
    let f = a
        .files
        .iter()
        .find(|f| Some(f.id()) == q["id"].as_str() && !f.is_dir())
        .cloned()
        .ok_or("unknown item")?;
    if f.0.get("enc").is_some_and(|e| !e.is_null()) {
        return Ok(json!({"kind":"unsupported"}));
    }
    if let Some(k) = kind(f.mime()) {
        if a.telegram.is_none() && !blobs::path(&a.profile, &f)?.is_file() {
            return Err("payload unavailable".into());
        }
        let t = now();
        a.media.retain(|_, x| x.1 > t);
        if a.media.len() >= 64 {
            return Err("too many media previews".into());
        }
        let token = uuid::Uuid::new_v4().simple().to_string();
        a.media
            .insert(token.clone(), (f.id().to_string(), t + 3600 * 1000));
        return Ok(json!({"kind":k,"url":format!("/media/{token}")}));
    }
    let ext = f
        .name()
        .rsplit_once('.')
        .map(|x| x.1.to_ascii_lowercase())
        .unwrap_or_default();
    let rich = matches!(
        ext.as_str(),
        "csv"
            | "tsv"
            | "zip"
            | "tar"
            | "tgz"
            | "gz"
            | "docx"
            | "odt"
            | "rtf"
            | "epub"
            | "xlsx"
            | "ods"
            | "pptx"
            | "odp"
    );
    if !rich
        && !(f.mime().starts_with("text/")
            || matches!(f.mime(), "application/json" | "application/xml"))
    {
        return Ok(json!({"kind":"unsupported"}));
    }
    let max = if rich { 16 * 1024 * 1024 } else { 256 * 1024 };
    if rich && f.number("size") > max {
        return Ok(json!({"kind":"unsupported"}));
    }
    let mut bytes = vec![];
    if let Some(t) = &a.telegram {
        remote::stream_item(
            t,
            a.channel.as_ref().ok_or("no channel")?,
            &f,
            &mut bytes,
            Some(max),
        )
        .await?;
    } else {
        let mut file = tokio::fs::File::open(blobs::path(&a.profile, &f)?)
            .await?
            .take(max);
        file.read_to_end(&mut bytes).await?;
    }
    if !rich {
        let txt = if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
            let le = bytes[0] == 0xff;
            let units = bytes[2..]
                .chunks_exact(2)
                .map(|s| {
                    if le {
                        u16::from_le_bytes([s[0], s[1]])
                    } else {
                        u16::from_be_bytes([s[0], s[1]])
                    }
                })
                .collect::<Vec<_>>();
            String::from_utf16_lossy(&units)
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        return Ok(
            json!({"kind":"text","text":txt,"truncated":f.number("size")>bytes.len() as u64}),
        );
    }
    let p = tokio::task::spawn_blocking(move || {
        re_teledrive_content::preview::preview(f.name(), &bytes)
    })
    .await??;
    Ok(match p {
        re_teledrive_content::preview::Preview::Document { html } => {
            json!({"kind":"documentText","text":document(&html)})
        }
        re_teledrive_content::preview::Preview::Text { content } => {
            json!({"kind":"text","text":content})
        }
        other => serde_json::to_value(other)?,
    })
}
fn span(header: Option<&HeaderValue>, size: u64) -> Result<(Range<u64>, bool), StatusCode> {
    let Some(h) = header else {
        return Ok((0..size, false));
    };
    let s = h
        .to_str()
        .ok()
        .and_then(|s| s.strip_prefix("bytes="))
        .ok_or(StatusCode::RANGE_NOT_SATISFIABLE)?;
    let (left, right) = s.split_once('-').ok_or(StatusCode::RANGE_NOT_SATISFIABLE)?;
    if size == 0 || s.contains(',') {
        return Err(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    let num = |s: &str| {
        s.parse::<u64>()
            .map_err(|_| StatusCode::RANGE_NOT_SATISFIABLE)
    };
    let r = if left.is_empty() {
        let count = num(right)?;
        size.saturating_sub(count)..size
    } else {
        let start = num(left)?;
        let end = if right.is_empty() {
            size
        } else {
            num(right)?.saturating_add(1).min(size)
        };
        start..end
    };
    if r.start >= r.end {
        return Err(StatusCode::RANGE_NOT_SATISFIABLE);
    }
    Ok((r, true))
}
pub(super) async fn get(
    State(s): State<Shared>,
    WebPath(ticket): WebPath<String>,
    hdr: HeaderMap,
) -> Result<Response, StatusCode> {
    let a = s.lock().await;
    if a.auth != "ready" {
        return Err(StatusCode::FORBIDDEN);
    }
    let (id, expires) = a.media.get(&ticket).ok_or(StatusCode::NOT_FOUND)?;
    if *expires <= now() {
        return Err(StatusCode::GONE);
    }
    let f = a
        .files
        .iter()
        .find(|f| f.id() == id && !f.is_dir())
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    kind(f.mime()).ok_or(StatusCode::FORBIDDEN)?;
    let typ = f.mime().to_owned();
    let size = f.number("size");
    let (range, partial) = match span(hdr.get(header::RANGE), size) {
        Ok(x) => x,
        Err(code) => {
            return Ok(Response::builder()
                .status(code)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Body::empty())
                .unwrap());
        }
    };
    let len = range.end - range.start;
    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, typ)
        .header(header::CONTENT_LENGTH, len)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_DISPOSITION, "inline");
    if partial {
        builder = builder.status(StatusCode::PARTIAL_CONTENT).header(
            header::CONTENT_RANGE,
            format!("bytes {}-{}/{}", range.start, range.end - 1, size),
        );
    }
    let body = if let Some(t) = a.telegram.clone() {
        let c = a.channel.clone().ok_or(StatusCode::CONFLICT)?;
        drop(a);
        let (reader, mut writer) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let _ = remote::stream_range(&t, &c, &f, &mut writer, range).await;
        });
        Body::from_stream(ReaderStream::new(reader))
    } else {
        let path = blobs::path(&a.profile, &f).map_err(|_| StatusCode::NOT_FOUND)?;
        drop(a);
        let mut file = tokio::fs::File::open(path)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        if file
            .metadata()
            .await
            .map_err(|_| StatusCode::CONFLICT)?
            .len()
            != size
        {
            return Err(StatusCode::CONFLICT);
        }
        file.seek(std::io::SeekFrom::Start(range.start))
            .await
            .map_err(|_| StatusCode::CONFLICT)?;
        Body::from_stream(ReaderStream::new(file.take(len)))
    };
    builder
        .body(body)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ranges() {
        for (s, expected) in [
            ("bytes=0-0", 0..1),
            ("bytes=6-", 6..10),
            ("bytes=-2", 8..10),
            ("bytes=3-999", 3..10),
        ] {
            assert_eq!(
                span(Some(&s.parse().unwrap()), 10).unwrap(),
                (expected, true)
            );
        }
        for bad in ["bytes=10-", "bytes=6-2", "bytes=0-1,3-4", "bytes=-0"] {
            assert!(span(Some(&bad.parse().unwrap()), 10).is_err());
        }
    }
}
