use crate::{E, remote, storage};
use axum::{
    Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::post,
};
use re_teledrive_catalog as cat;
use re_teledrive_telegram::{LoginState, StorageChannel, Telegram};
use serde_json::{Value, json};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{io::AsyncWriteExt, sync::Mutex};
use tower_http::services::ServeDir;
#[path = "blobs.rs"]
mod blobs;
#[path = "media.rs"]
mod media;
pub(crate) fn timestamp() -> u64 {
    now()
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn strval<'a>(v: &'a Value, key: &str) -> Result<&'a str, E> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 4096)
        .ok_or_else(|| "missing or invalid field".into())
}
struct App {
    media: std::collections::HashMap<String, (String, u64)>,
    writable: bool,
    snapshot: Vec<cat::IndexMessage>,
    profile: PathBuf,
    tickets: std::collections::HashMap<String, (String, u64)>,
    telegram: Option<Arc<Telegram>>,
    channel: Option<StorageChannel>,
    auth: &'static str,
    files: Vec<cat::TeleFile>,
    prefs: Value,
    loaded: bool,
    _lock: std::fs::File,
}
type Shared = Arc<Mutex<App>>;
fn folder(files: &[cat::TeleFile], req: &Value) -> Result<String, E> {
    if req["folderId"].is_null() {
        return Ok("/".into());
    }
    let id = strval(req, "folderId")?;
    files
        .iter()
        .find(|f| f.id() == id && f.is_dir())
        .map(|f| f.full_path())
        .ok_or_else(|| "unknown folder".into())
}
fn rows(files: &[cat::TeleFile], r: &Value) -> Result<Value, E> {
    let scope = strval(r, "scope")?;
    let path = folder(files, r)?;
    let below = r["folderId"].is_string();
    let mut items: Vec<&cat::TeleFile> = match scope {
        "search" => cat::search(
            files,
            r["query"].as_str().unwrap_or(""),
            Default::default(),
            now(),
        ),
        "drive" | "starred" | "recent" | "archived" | "trash" | "backups" => files
            .iter()
            .filter(|f| match scope {
                "drive" => {
                    f.active()
                        && f.folder_path() == path
                        && (!f.is_backup() || cat::under_backup(&path))
                }
                "starred" => f.active() && f.flag("starred"),
                "recent" => {
                    f.active()
                        && !f.is_dir()
                        && (f.number("lastOpenedAt") > 0 || f.number("uploadedAt") > 0)
                }
                "archived" => {
                    f.flag("archived") && !f.flag("trashed") && (!below || f.folder_path() == path)
                }
                "trash" => f.flag("trashed") && (!below || f.folder_path() == path),
                "backups" => {
                    f.active()
                        && if below {
                            f.folder_path() == path
                        } else {
                            f.folder_path() == cat::BACKUP_ROOT
                        }
                }
                _ => false,
            })
            .collect(),
        _ => return Err("unknown view".into()),
    };
    if scope == "recent" {
        items.sort_by_key(|f| {
            std::cmp::Reverse(f.number("lastOpenedAt").max(f.number("uploadedAt")))
        });
    }
    Ok(
        json!({"items":items.into_iter().map(|f|json!({"id":f.id(),"name":f.name(),"kind":if f.is_dir(){"folder"}else{"file"},"size":f.number("size"),"modified":f.number("uploadedAt"),"archived":f.flag("archived"),"starred":f.flag("starred"),"mime":f.mime()})).collect::<Vec<_>>()}),
    )
}
impl App {
    fn state(&self) -> Value {
        let remote = self.telegram.is_some();
        let mut caps = vec![];
        if remote && self.auth == "phone" {
            caps.push("login_qr");
        }
        if self.auth == "ready" {
            caps.extend(["set_setting", "download_url", "preview"]);
            if remote {
                caps.extend(["logout", "sync"]);
            }
            if !remote || self.writable {
                caps.extend([
                    "create_folder",
                    "rename",
                    "move",
                    "star",
                    "archive",
                    "trash",
                    "restore",
                ]);
                if !remote {
                    caps.extend(["load_file", "delete"]);
                } else if self.loaded && self.snapshot.iter().all(|r| r.chunk.e2ee.is_none()) {
                    caps.push("load_file");
                }
            }
        }
        json!({"auth":self.auth,"mode":if remote{"telegram"}else{"local"},"name":if remote&&self.writable{"Telegram · writable preview"}else if remote{"Telegram · read-only preview"}else{"Local catalog · offline"},"usageBytes":self.files.iter().map(|f|f.number("size")).fold(0u64,u64::saturating_add),"theme":self.prefs["theme"],"language":self.prefs["language"],"capabilities":caps})
    }
    async fn run(&mut self, q: &Value) -> Result<Value, E> {
        let a = strval(q, "action")?;
        if a == "state" {
            return Ok(self.state());
        }
        if let Some(t) = &self.telegram {
            match (a, self.auth) {
                ("login_qr", "phone") => {
                    let hash = std::env::var("TELEGRAM_API_HASH")
                        .map_err(|_| "missing Telegram application hash")?;
                    let (phase, fields) = crate::qr::login(t, &hash).await?;
                    self.auth = match phase.as_str() {
                        "phone" => "phone",
                        "ready" => "ready",
                        "password" => "password",
                        _ => return Err("unsupported response".into()),
                    };
                    let mut s = self.state();
                    if let Some(o) = fields.as_object() {
                        for (k, v) in o {
                            if matches!(k.as_str(), "qrMatrix" | "expiresAt") {
                                s[k] = v.clone()
                            }
                        }
                    }
                    return Ok(s);
                }
                ("login_phone", "phone") => {
                    let hash = std::env::var("TELEGRAM_API_HASH")
                        .map_err(|_| "missing Telegram application hash")?;
                    t.request_login_code(strval(q, "phone")?, &hash).await?;
                    self.auth = "code";
                    return Ok(self.state());
                }
                ("login_code", "code") => {
                    self.auth = match t.sign_in(strval(q, "code")?).await? {
                        LoginState::PasswordNeeded => "password",
                        LoginState::Ready => "ready",
                    };
                    return Ok(self.state());
                }
                ("login_password", "password") => {
                    t.check_password(strval(q, "password")?).await?;
                    self.auth = "ready";
                    return Ok(self.state());
                }
                ("logout", "ready") => {
                    t.sign_out().await?;
                    self.files.clear();
                    self.snapshot.clear();
                    self.loaded = false;
                    self.channel = None;
                    self.tickets.clear();
                    self.media.clear();
                    self.auth = "phone";
                    return Ok(self.state());
                }
                _ => {}
            }
        }
        if self.auth != "ready" {
            return Err("sign in first".into());
        }
        if a == "set_setting" {
            let k = strval(q, "key")?;
            let v = strval(q, "value")?;
            if !(k == "theme" && ["light", "system", "dark"].contains(&v)
                || k == "language"
                    && [
                        "en", "de", "es", "fr", "hi", "id", "ja", "pt-BR", "ru", "zh-CN", "zh-TW",
                    ]
                    .contains(&v))
            {
                return Err("unknown preference".into());
            }
            let mut next = self.prefs.clone();
            next[k] = json!(v);
            storage::file_json(&self.profile, "settings.json", &next)?;
            self.prefs = next;
            return Ok(self.state());
        }
        if a == "download_url" {
            return blobs::ticket(self, q);
        }
        if a == "preview" && self.loaded {
            return media::preview(self, q).await;
        }
        if let Some(t) = &self.telegram {
            if !self.loaded || a == "sync" {
                if self.writable {
                    let (c, snap) = crate::commit::load(t).await?;
                    self.files = snap
                        .iter()
                        .flat_map(|r| r.chunk.files.iter().cloned())
                        .collect();
                    self.snapshot = snap;
                    self.channel = Some(c);
                } else {
                    let (c, files) = remote::catalog(t).await?;
                    self.channel = Some(c);
                    self.files = files;
                }
                self.loaded = true;
            }
            if a == "preview" {
                let f = self
                    .files
                    .iter()
                    .find(|f| Some(f.id()) == q["id"].as_str())
                    .ok_or("file not found")?;
                if !(f.mime().starts_with("text/")
                    || matches!(f.mime(), "application/json" | "application/xml"))
                    || f.is_encrypted()
                {
                    return Ok(json!({"kind":"unsupported"}));
                }
                let mut bytes = vec![];
                let n = remote::stream_item(
                    t,
                    self.channel.as_ref().ok_or("no channel")?,
                    f,
                    &mut bytes,
                    Some(256 * 1024),
                )
                .await?;
                return Ok(
                    json!({"kind":"text","text":String::from_utf8_lossy(&bytes),"truncated":n<f.number("size")}),
                );
            }
            if !matches!(a, "list" | "sync") && (!self.writable || a == "delete") {
                return Err("remote catalog writes are not enabled in the preview".into());
            }
        }
        if a == "list" {
            let mut result = rows(&self.files, q)?;
            result["capabilities"] = self.state()["capabilities"].clone();
            return Ok(result);
        }
        if a == "sync" {
            return Ok(self.state());
        }
        if matches!(a, "rename" | "create_folder") {
            let name = strval(q, "name")?;
            if name.trim().is_empty()
                || name.chars().count() > 255
                || name
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '/' | '\\'))
                || matches!(name, "." | "..")
            {
                return Err("invalid file name".into());
            }
        }
        let mut purge = Vec::new();
        let mut next = self.files.clone();
        let id = q["id"].as_str().unwrap_or_default();
        if a != "create_folder" && !next.iter().any(|f| f.id() == id) {
            return Err("unknown item".into());
        }
        match a {
            "create_folder" => {
                let path = folder(&next, q)?;
                cat::create_folder(
                    &mut next,
                    &path,
                    strval(q, "name")?,
                    &self
                        .channel
                        .as_ref()
                        .map(|c| c.id.to_string())
                        .unwrap_or_else(|| "local".into()),
                    now(),
                )?;
            }
            "rename" => cat::rename(&mut next, id, strval(q, "name")?)?,
            "move" => {
                let path = folder(&next, q)?;
                cat::move_items(&mut next, &[id.to_string()], &path)?;
            }
            "star" | "archive" | "trash" | "restore" => {
                let act = match a {
                    "star" if q["starred"].as_bool().ok_or("invalid starred")? => {
                        cat::DriveAction::Star
                    }
                    "star" => cat::DriveAction::Unstar,
                    "archive" if q["archived"].as_bool().ok_or("invalid archived")? => {
                        cat::DriveAction::Archive
                    }
                    "archive" => cat::DriveAction::Unarchive,
                    "trash" => cat::DriveAction::Trash,
                    _ => cat::DriveAction::Restore,
                };
                cat::apply_action(&mut next, &[id.to_string()], act);
            }
            "delete" => {
                if !next.iter().any(|f| f.id() == id && f.flag("trashed")) {
                    return Err("move the item to trash before deletion".into());
                }
                let (kept, removed) = cat::partition_delete(next, &[id.to_string()]);
                for f in &removed {
                    if !f.text("nativeBlob").is_empty()
                        && !kept
                            .iter()
                            .any(|r| r.text("nativeBlob") == f.text("nativeBlob"))
                    {
                        if let Ok(p) = blobs::path(&self.profile, f) {
                            purge.push(p)
                        }
                    }
                }
                next = kept;
            }
            _ => return Err("unsupported action".into()),
        }
        self.save(next).await?;
        for p in purge {
            if std::fs::remove_file(p).is_err() {
                eprintln!("A removed item's local payload could not be purged.");
            }
        }
        Ok(json!({"ok":true}))
    }
    async fn save(&mut self, next: Vec<cat::TeleFile>) -> Result<(), E> {
        if let Some(t) = &self.telegram {
            if !self.writable {
                return Err("remote is read-only".into());
            }
            let c = self.channel.as_ref().ok_or("no channel")?;
            match crate::commit::save(t, c, &self.snapshot, &next).await {
                Ok(s) => self.snapshot = s,
                Err(e) => {
                    self.loaded = false;
                    return Err(e);
                }
            }
        } else {
            storage::file_json(&self.profile, "catalog.json", &serde_json::to_value(&next)?)?;
        }
        self.files = next;
        Ok(())
    }
}
async fn api(
    State(s): State<Shared>,
    Json(q): Json<Value>,
) -> Result<Json<Value>, (StatusCode, &'static str)> {
    let mut a = s.lock().await;
    a.run(&q).await.map(Json).map_err(|_| {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            "Operation could not be confirmed. Refresh before retrying.",
        )
    })
}
async fn guard(
    State(authority): State<Arc<String>>,
    req: axum::http::Request<Body>,
    next: Next,
) -> Result<Response, StatusCode> {
    let h = req.headers();
    let auth = authority.as_str();
    if h.get(header::HOST).and_then(|x| x.to_str().ok()) != Some(auth) {
        return Err(StatusCode::FORBIDDEN);
    }
    if matches!(req.uri().path(), "/api" | "/upload") {
        if !valid_origin(h, auth) {
            return Err(StatusCode::FORBIDDEN);
        }
    } else if req.uri().path().starts_with("/files/") || req.uri().path().starts_with("/media/") {
        if h.get("sec-fetch-site").is_some_and(|x| x != "same-origin") {
            return Err(StatusCode::FORBIDDEN);
        }
    } else if !allowed_asset(req.uri().path()) {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut r = next.run(req).await;
    let h = r.headers_mut();
    for (k, v) in [
        ("x-content-type-options", "nosniff"),
        ("cache-control", "no-store"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cross-origin-resource-policy", "same-origin"),
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; media-src 'self'; connect-src 'self'; font-src 'self'; object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'none'",
        ),
    ] {
        h.insert(
            axum::http::HeaderName::from_static(k),
            axum::http::HeaderValue::from_static(v),
        );
    }
    Ok(r)
}
fn valid_origin(h: &HeaderMap, authority: &str) -> bool {
    h.get("x-re-teledrive").is_some_and(|x| x == "1")
        && h.get(header::ORIGIN)
            .and_then(|x| x.to_str().ok())
            .is_some_and(|s| s.strip_prefix("http://") == Some(authority))
        && h.get("sec-fetch-site").is_none_or(|x| x == "same-origin")
}
fn allowed_asset(p: &str) -> bool {
    if matches!(p, "/" | "/index.html") {
        return true;
    }
    let Some(n) = p.strip_prefix('/') else {
        return false;
    };
    !n.is_empty()
        && n.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        && !n.starts_with('.')
        && [".wasm", ".js", ".css", ".png", ".ico", ".woff2"]
            .iter()
            .any(|e| n.ends_with(e))
}
pub async fn serve(
    profile: PathBuf,
    assets: PathBuf,
    port: u16,
    live: bool,
    writable: bool,
    stop_stdin: bool,
) -> Result<(), E> {
    let assets = assets.canonicalize()?;
    if !assets.join("index.html").is_file() {
        return Err("build the Rust/WASM UI (Trunk) and specify its dist directory".into());
    }
    if live {
        storage::session_dir(&profile)?;
        if profile.join("catalog.json").try_exists()? {
            return Err(
                "use a separate private live profile, not your local working catalog".into(),
            );
        }
    }
    let lock = storage::lock(&profile)?;
    let (telegram, files, auth) = if live {
        let t = remote::open(&profile)?;
        let state = if t.is_authorized().await? {
            "ready"
        } else {
            "phone"
        };
        (Some(Arc::new(t)), vec![], state)
    } else {
        (None, storage::files(&profile)?, "ready")
    };
    let prefs = storage::preferences(&profile)?;
    let shared = Arc::new(Mutex::new(App {
        media: Default::default(),
        writable,
        snapshot: vec![],
        profile,
        tickets: Default::default(),
        telegram,
        channel: None,
        auth,
        files,
        prefs,
        loaded: !live,
        _lock: lock,
    }));
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).await?;
    let address = listener.local_addr()?.to_string();
    let r = Router::new()
        .route("/api", post(api))
        .route("/upload", post(blobs::upload))
        .route("/files/{ticket}", axum::routing::get(blobs::download))
        .route("/media/{ticket}", axum::routing::get(media::get))
        .fallback_service(ServeDir::new(assets))
        .with_state(shared)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(middleware::from_fn_with_state(
            Arc::new(address.clone()),
            guard,
        ));
    println!("Open http://{address}/ in a local browser. Press Ctrl-C to stop.");
    axum::serve(listener, r)
        .with_graceful_shutdown(async move {
            if stop_stdin {
                let (tx, rx) = tokio::sync::oneshot::channel();
                std::thread::spawn(move || {
                    use std::io::Read;
                    let mut buf = [0u8; 128];
                    let mut stdin = std::io::stdin().lock();
                    while matches!(stdin.read(&mut buf),Ok(n) if n>0) {}
                    let _ = tx.send(());
                });
                tokio::select! {_=rx=>{},_=tokio::signal::ctrl_c()=>{}}
            } else {
                let _ = tokio::signal::ctrl_c().await;
            }
        })
        .await?;
    Ok(())
}
pub async fn fetch(profile: PathBuf, id: &str, out: &Path) -> Result<(), E> {
    storage::session_dir(&profile)?;
    let _lock = storage::lock(&profile)?;
    let t = remote::open(&profile)?;
    if !t.is_authorized().await? {
        return Err("sign in from the native preview first".into());
    }
    let (c, files) = remote::catalog(&t).await?;
    let f = files
        .iter()
        .find(|f| f.id() == id)
        .ok_or("catalog entry not found")?;
    if out.try_exists()? {
        return Err("destination already exists".into());
    }
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let tmp = tempfile::NamedTempFile::new_in(parent)?;
    let mut file = tokio::fs::File::from_std(tmp.reopen()?);
    remote::stream_item(&t, &c, f, &mut file, None).await?;
    file.flush().await?;
    file.sync_all().await?;
    drop(file);
    tmp.persist_noclobber(out)?;
    Ok(())
}
pub fn print_preview(path: &Path) -> Result<(), E> {
    let data = storage::read_limited(path, re_teledrive_content::archive::MAX_BYTES as u64)?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid file name")?;
    let p = re_teledrive_content::preview::preview(name, &data)?;
    println!("{}", serde_json::to_string_pretty(&p)?);
    Ok(())
}
