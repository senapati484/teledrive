//! Local blobs are stored under opaque IDs, never user-provided file paths.
use super::*;
use axum::extract::{Path as WebPath, Query};
use futures_util::StreamExt;
use percent_encoding::{NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde::Deserialize;
use tokio_util::io::ReaderStream;
use uuid::Uuid;
type Failure = (StatusCode, &'static str);
const MAX: u64 = 4 * 1024 * 1024 * 1024;
fn fail() -> Failure {
    (
        StatusCode::UNPROCESSABLE_ENTITY,
        "The upload was not committed.",
    )
}
pub(super) fn path(p: &Path, f: &cat::TeleFile) -> Result<PathBuf, E> {
    let raw = f.text("nativeBlob");
    let id =
        Uuid::parse_str(raw).map_err(|_| "original content not present in this offline profile")?;
    if id.to_string() != raw {
        return Err("invalid local blob".into());
    }
    Ok(p.join("objects").join(raw))
}
pub(super) fn ticket(a: &mut App, q: &Value) -> Result<Value, E> {
    let f = a
        .files
        .iter()
        .find(|f| Some(f.id()) == q["id"].as_str() && !f.is_dir())
        .ok_or("no such file")?;
    if f.0.get("enc").is_some_and(|v| !v.is_null()) {
        return Err("encrypted files require the upstream client".into());
    }
    if a.telegram.is_none() && !path(&a.profile, f)?.is_file() {
        return Err("no payload for the imported metadata".into());
    }
    let now = now();
    a.tickets.retain(|_, v| v.1 > now);
    if a.tickets.len() >= 128 {
        return Err("too many pending downloads".into());
    }
    let tok = Uuid::new_v4().simple().to_string();
    a.tickets.insert(tok.clone(), (f.id().into(), now + 60_000));
    Ok(json!({"url":format!("/files/{tok}"),"name":f.name()}))
}
#[derive(Deserialize)]
pub(super) struct Target {
    #[serde(rename = "folderId")]
    folder: Option<String>,
}
pub(super) async fn upload(
    State(s): State<Shared>,
    Query(target): Query<Target>,
    h: HeaderMap,
    body: Body,
) -> Result<Json<Value>, Failure> {
    let name = h
        .get("x-file-name")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| percent_decode_str(s).decode_utf8().ok())
        .ok_or_else(fail)?
        .into_owned();
    if name.trim().is_empty()
        || name.len() > 255
        || name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\')
        || matches!(name.as_str(), "." | "..")
    {
        return Err(fail());
    }
    let length = h
        .get(header::CONTENT_LENGTH)
        .and_then(|h| h.to_str().ok())
        .and_then(|n| n.parse::<u64>().ok());
    if length.is_some_and(|n| n > MAX) {
        return Err((StatusCode::PAYLOAD_TOO_LARGE, "File exceeds upload limit."));
    }
    let profile = {
        let a = s.lock().await;
        if a.auth != "ready"
            || (a.telegram.is_some()
                && (!a.writable || !a.loaded || a.snapshot.iter().any(|r| r.chunk.e2ee.is_some())))
        {
            return Err((StatusCode::FORBIDDEN, "Uploads require a writable profile."));
        }
        a.profile.clone()
    };
    let objects = profile.join("objects");
    storage::session_dir(&objects).map_err(|_| fail())?;
    let tmp = tempfile::NamedTempFile::new_in(&objects).map_err(|_| fail())?;
    let mut file = tokio::fs::File::from_std(tmp.reopen().map_err(|_| fail())?);
    let mut total = 0u64;
    let mut stream = body.into_data_stream();
    while let Some(next) = stream.next().await {
        let bytes = next.map_err(|_| fail())?;
        total = total
            .checked_add(bytes.len() as u64)
            .filter(|n| *n <= MAX)
            .ok_or((StatusCode::PAYLOAD_TOO_LARGE, "File exceeds upload limit."))?;
        file.write_all(&bytes).await.map_err(|_| fail())?
    }
    if length.is_some_and(|n| n != total) {
        return Err(fail());
    }
    file.flush().await.map_err(|_| fail())?;
    file.sync_all().await.map_err(|_| fail())?;
    drop(file);
    let mut a = s.lock().await;
    let dir = folder(&a.files, &json!({"folderId":target.folder})).map_err(|_| fail())?;
    if cat::under_backup(&dir)
        || a.files
            .iter()
            .any(|f| f.active() && f.folder_path() == dir && f.name() == name)
    {
        return Err((
            StatusCode::CONFLICT,
            "An item with this name already exists, or the folder is read-only.",
        ));
    }
    let id = Uuid::new_v4().to_string();
    let mime = mime_guess::from_path(&name)
        .first_or_octet_stream()
        .to_string();
    let (message_id, channel, local) = if let Some(t) = &a.telegram {
        let c = a.channel.as_ref().ok_or_else(fail)?;
        if !a.writable || !a.loaded || a.snapshot.iter().any(|r| r.chunk.e2ee.is_some()) {
            return Err((
                StatusCode::CONFLICT,
                "Refusing to downgrade an encrypted or unknown remote catalog.",
            ));
        }
        // A failure after Telegram accepts media can leave an unindexed document with a recovery caption.
        // Never delete the remote document on an uncertain publication result.
        if total > 2 * 1024 * 1024 * 1024 {
            return Err((
                StatusCode::PAYLOAD_TOO_LARGE,
                "This preview supports a single Telegram document up to 2 GiB.",
            ));
        }
        let mut caption = format!("teledrive_file:{}", json!({"folder":dir}));
        if caption.encode_utf16().count() > 1024 {
            caption = "teledrive_file:{\"folder\":\"/\"}".into();
        }
        let mid = t
            .upload_file(c, tmp.path(), &name, &mime, &caption)
            .await
            .map_err(|_| fail())?;
        (mid, c.id.to_string(), false)
    } else {
        let blob = objects.join(&id);
        tmp.persist_noclobber(&blob).map_err(|_| fail())?;
        (0, "local".into(), true)
    };
    let mut f:cat::TeleFile=serde_json::from_value(json!({"id":id,"name":name,"folderPath":dir,"size":total,"mime":mime,"uploadedAt":now(),"channelId":channel,"messageId":message_id,"starred":false,"archived":false,"trashed":false})).map_err(|_|fail())?;
    if local {
        f.set("nativeBlob", id.clone());
    }
    let mut files = a.files.clone();
    files.push(f);
    a.save(files).await.map_err(|_| {
        (
            StatusCode::CONFLICT,
            "Index publication uncertain. Refresh before retrying. A recovery document may remain.",
        )
    })?;
    Ok(Json(json!({"ok":true,"id":id,"size":total})))
}
pub(super) async fn download(
    State(s): State<Shared>,
    WebPath(tok): WebPath<String>,
) -> Result<Response, StatusCode> {
    let mut a = s.lock().await;
    if a.auth != "ready" {
        return Err(StatusCode::FORBIDDEN);
    }
    let (id, expires) = a.tickets.remove(&tok).ok_or(StatusCode::NOT_FOUND)?;
    if expires < now() {
        return Err(StatusCode::GONE);
    }
    let f = a
        .files
        .iter()
        .find(|f| f.id() == id && !f.is_dir())
        .cloned()
        .ok_or(StatusCode::NOT_FOUND)?;
    let n = f.number("size");
    let name = f.name().to_owned();
    let body = if let Some(t) = a.telegram.clone() {
        let c = a.channel.clone().ok_or(StatusCode::CONFLICT)?;
        drop(a);
        let (reader, mut writer) = tokio::io::duplex(64 * 1024);
        tokio::spawn(async move {
            let _ = remote::stream_item(&t, &c, &f, &mut writer, None).await;
        });
        Body::from_stream(ReaderStream::new(reader))
    } else {
        let file = tokio::fs::File::open(path(&a.profile, &f).map_err(|_| StatusCode::NOT_FOUND)?)
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        if file
            .metadata()
            .await
            .map_err(|_| StatusCode::CONFLICT)?
            .len()
            != n
        {
            return Err(StatusCode::CONFLICT);
        }
        Body::from_stream(ReaderStream::new(file))
    };
    Response::builder()
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .header(header::CONTENT_LENGTH, n)
        .header(
            header::CONTENT_DISPOSITION,
            format!(
                "attachment; filename=download; filename*=UTF-8''{}",
                utf8_percent_encode(&name, NON_ALPHANUMERIC)
            ),
        )
        .body(body)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}
