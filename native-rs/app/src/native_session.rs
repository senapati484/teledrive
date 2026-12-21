//! Direct desktop session. No listener, URL, WebView, or runtime asset bundle.
pub use crate::storage::SyncInterval;
#[path = "native_download.rs"]
mod native_download;
#[path = "native_folder.rs"]
pub(crate) mod native_folder;
pub use native_folder::{
    LOCAL_FOLDER_MAX_DEPTH, LOCAL_FOLDER_MAX_ENTRIES, LOCAL_FOLDER_MAX_FILE_BYTES,
    LOCAL_FOLDER_MAX_TOTAL_BYTES, LocalFolderEntry, LocalFolderImportError,
    LocalFolderImportReport, LocalFolderTree, valid_local_folder_component,
};
#[cfg(feature = "native-thumbnails")]
#[path = "native_thumbnail.rs"]
mod native_thumbnail;
use crate::{host::App, storage};
#[cfg(feature = "native-thumbnails")]
pub use native_thumbnail::Thumbnail;
use re_teledrive_catalog::TeleFile;
use re_teledrive_content::preview::{self, Preview};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

pub type SessionError = Box<dyn std::error::Error + Send + Sync>;

/// Which transport route a new live native session must use. This is separate
/// from Telegram application credentials and never affects an offline profile.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum ConnectionRoute<'a> {
    /// Preserve the original TELEDRIVE_SOCKS5 process configuration.
    #[default]
    Environment,
    /// Do not consult the process's proxy setting.
    Direct,
    /// A validated, anonymous socks5://host:port endpoint. A failing proxy
    /// is never retried using a direct route.
    Socks5(&'a str),
}
impl std::fmt::Debug for ConnectionRoute<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Environment => "Environment",
            Self::Direct => "Direct",
            Self::Socks5(_) => "Socks5(<redacted>)",
        })
    }
}

/// The caller may select and own a route from a private configuration file
/// after acquisition of the new session's exclusive local profile lock.
#[derive(Clone, Default, PartialEq, Eq)]
pub enum OwnedConnectionRoute {
    #[default]
    Environment,
    Direct,
    Socks5(String),
}
impl OwnedConnectionRoute {
    pub fn as_route(&self) -> ConnectionRoute<'_> {
        match self {
            Self::Environment => ConnectionRoute::Environment,
            Self::Direct => ConnectionRoute::Direct,
            Self::Socks5(s) => ConnectionRoute::Socks5(s),
        }
    }
}
impl std::fmt::Debug for OwnedConnectionRoute {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.as_route(), f)
    }
}

/// Non-sensitive native Telegram startup outcome. No original SDK or OS error
/// text, credentials, proxy addresses, paths, or identifiers reach the UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeConnectIssue {
    MissingConfiguration,
    InvalidConfiguration,
    ConfigurationUnavailable,
    RouteUnavailable,
    SessionUnavailable,
    ConnectionUnavailable,
    ApplicationRejected,
}
impl NativeConnectIssue {
    pub fn needs_configuration(self) -> bool {
        matches!(
            self,
            Self::MissingConfiguration
                | Self::InvalidConfiguration
                | Self::ConfigurationUnavailable
        )
    }
}

/// Application API settings, not the Telegram user's login password or code.
/// Intentionally not Debug or Serialize.
pub struct TelegramApplication {
    pub(crate) id: i32,
    hash: Option<String>,
}
impl TelegramApplication {
    pub fn parse(input: &str) -> Result<Self, NativeConnectIssue> {
        let (id, hash) = input
            .trim()
            .split_once(':')
            .ok_or(NativeConnectIssue::InvalidConfiguration)?;
        Self::from_parts(id.trim(), Some(hash.trim()))
    }
    pub fn from_environment() -> Result<Self, NativeConnectIssue> {
        use std::env::{VarError, var};
        match (var("TELEGRAM_API_ID"), var("TELEGRAM_API_HASH")) {
            (Ok(id), Ok(hash)) => Self::from_parts(id.trim(), Some(hash.trim())),
            (Ok(id), Err(VarError::NotPresent)) => Self::from_parts(id.trim(), None),
            (Err(VarError::NotPresent), Err(VarError::NotPresent)) => {
                Err(NativeConnectIssue::MissingConfiguration)
            }
            (Err(VarError::NotPresent), Ok(_)) => Err(NativeConnectIssue::MissingConfiguration),
            _ => Err(NativeConnectIssue::InvalidConfiguration),
        }
    }
    fn from_parts(id: &str, hash: Option<&str>) -> Result<Self, NativeConnectIssue> {
        if id.is_empty() || id.len() > 10 || !id.bytes().all(|b| b.is_ascii_digit()) {
            return Err(NativeConnectIssue::InvalidConfiguration);
        }
        let id: i32 = id
            .parse()
            .ok()
            .filter(|id| *id > 0)
            .ok_or(NativeConnectIssue::InvalidConfiguration)?;
        let hash = match hash {
            Some(hash) if hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit()) => {
                Some(hash.to_owned())
            }
            Some(_) => return Err(NativeConnectIssue::InvalidConfiguration),
            None => None,
        };
        Ok(Self { id, hash })
    }
    pub fn hash(&self) -> Option<&str> {
        self.hash.as_deref()
    }
    /// Canonical encoding for the OS-managed credential only.
    pub fn for_credential_store(&self) -> Option<String> {
        Some(format!("{}:{}", self.id, self.hash()?))
    }
}

#[cfg(feature = "native-proxy")]
pub use re_teledrive_telegram::{Connector, Stream};

/// Configuration is selected while the native process holds the profile lock.
pub struct NativeTelegramSettings {
    /// A custom dialer replaces environment/direct selection for every DC.
    #[cfg(feature = "native-proxy")]
    pub connector: Option<std::sync::Arc<dyn Connector>>,
    pub route: OwnedConnectionRoute,
    pub application: TelegramApplication,
}

/// Typed, non-sensitive failures for the local owner of a native live session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWriteIssue {
    Unavailable,
    OwnershipRequired,
    VerificationUnavailable,
    CatalogUnavailable,
    CatalogMissing,
    CatalogIncomplete,
    CatalogUnsupported,
    CatalogReadFailed,
    StaleOffer,
}
impl std::fmt::Display for NativeWriteIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "Telegram editing is not available for this session",
            Self::OwnershipRequired => "The selected storage must be a private channel you own",
            Self::VerificationUnavailable => {
                "Ownership or current Telegram account could not be verified"
            }
            Self::CatalogUnavailable => {
                "A complete supported writable catalog could not be verified"
            }
            Self::CatalogMissing => "No established catalog was found; storage was unchanged",
            Self::CatalogIncomplete => "The complete current catalog could not be verified",
            Self::CatalogUnsupported => "The original catalog contains unsupported entries",
            Self::CatalogReadFailed => "The catalog could not be read from Telegram",
            Self::StaleOffer => "The storage confirmation has expired or the session changed",
        })
    }
}
impl std::error::Error for NativeWriteIssue {}

/// Maximum scope of a verified native session. Protected catalogs never
/// permit changes to existing entries. Only explicit opt-out permits new media.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeWriteLevel {
    Full,
    AppendOnly,
    FoldersOnly,
}
impl NativeWriteLevel {
    pub(crate) fn allows(self, action: &str) -> bool {
        match self {
            Self::Full => matches!(
                action,
                "create_folder"
                    | "rename"
                    | "move"
                    | "star"
                    | "archive"
                    | "trash"
                    | "restore"
                    | "load_file"
                    | "upload"
            ),
            Self::AppendOnly => matches!(action, "create_folder" | "upload"),
            Self::FoldersOnly => action == "create_folder",
        }
    }
}

/// One opaque consent candidate minted by the connected native Session.
/// Kept in the actor; the window may display only its title and channel ID.
/// No serialized token, credentials, or remote authority are created here.
pub struct NativeWriteAccess {
    pub(crate) scope: std::sync::Arc<()>,
    pub(crate) account_id: i64,
    pub(crate) channel_id: i64,
    pub(crate) title: String,
    pub(crate) level: NativeWriteLevel,
    pub(crate) until: std::time::Instant,
}
impl NativeWriteAccess {
    pub fn channel_id(&self) -> i64 {
        self.channel_id
    }
    pub fn title(&self) -> &str {
        &self.title
    }
    pub fn level(&self) -> NativeWriteLevel {
        self.level
    }
    pub fn is_expired(&self) -> bool {
        std::time::Instant::now() >= self.until
    }
    pub(crate) fn matches(&self, scope: &std::sync::Arc<()>, channel_id: i64) -> bool {
        std::sync::Arc::ptr_eq(&self.scope, scope)
            && self.channel_id == channel_id
            && !self.is_expired()
    }
}

/// Non-sensitive diagnostics for opening a profile. Only a conflicting
/// operating-system lock may be retried automatically by a frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileOpenIssue {
    InUse,
    AccessDenied,
    InvalidMetadata,
    Unavailable,
}

pub fn classify_profile_open(error: &(dyn std::error::Error + 'static)) -> ProfileOpenIssue {
    let mut cause = Some(error);
    while let Some(e) = cause {
        if matches!(
            e.downcast_ref::<storage::ProfileLockError>(),
            Some(storage::ProfileLockError::InUse)
        ) {
            return ProfileOpenIssue::InUse;
        }
        if e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == ErrorKind::PermissionDenied)
        {
            return ProfileOpenIssue::AccessDenied;
        }
        if e.downcast_ref::<serde_json::Error>()
            .is_some_and(|e| e.is_syntax() || e.is_data() || e.is_eof())
        {
            return ProfileOpenIssue::InvalidMetadata;
        }
        cause = e.source();
    }
    ProfileOpenIssue::Unavailable
}
/// An exclusive view of a dedicated local or Telegram profile. Call on an
/// application-owned Tokio runtime, never on the Windows drawing thread.
pub struct Session {
    app: App,
    #[cfg(feature = "native-thumbnails")]
    offline: bool,
}

impl Session {
    /// Offline never consults Telegram configuration or contacts a remote service.
    /// Use a new profile under the caller's private application-data directory.
    /// Live write access is an explicit opt-in plus existing channel ownership.
    pub async fn open(profile: PathBuf, live: bool, writable: bool) -> Result<Self, SessionError> {
        Self::open_with_route(profile, live, writable, ConnectionRoute::Environment).await
    }

    /// Open a dedicated profile with a single selected route. Explicit routes
    /// apply before the first Telegram request; an offline profile ignores even
    /// an invalid route, with no authentication or network setup.
    pub async fn open_with_route(
        profile: PathBuf,
        live: bool,
        writable: bool,
        route: ConnectionRoute<'_>,
    ) -> Result<Self, SessionError> {
        if !live && !writable {
            match std::fs::symlink_metadata(&profile) {
                Err(e) if e.kind() == ErrorKind::NotFound => storage::create(&profile, Vec::new())?,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
        }
        Ok(Self {
            app: App::open_with_route(profile, live, writable, route).await?,
            #[cfg(feature = "native-thumbnails")]
            offline: !live && !writable,
        })
    }

    /// Use the native UI's persisted route. The callback runs only after the
    /// requested live profile is confirmed private and exclusively locked.
    /// If the route or connection fails, retain that lock and expose only an
    /// unavailable state so the owner can correct the route without races.
    /// Offline uses the existing local path and never calls the selector.
    pub async fn open_native_configured<F>(
        profile: PathBuf,
        live: bool,
        writable: bool,
        select: F,
    ) -> Result<Self, SessionError>
    where
        F: FnOnce(&Path) -> Result<OwnedConnectionRoute, SessionError>,
    {
        if !live {
            return Self::open(profile, false, writable).await;
        }
        Ok(Self {
            app: App::open_native_configured(profile, writable, select).await?,
            #[cfg(feature = "native-thumbnails")]
            offline: false,
        })
    }

    /// Connect using typed settings (including an OS-backed app credential).
    /// A live profile stays locked and intact on any recoverable failure.
    pub async fn open_native_login<F>(
        profile: PathBuf,
        live: bool,
        writable: bool,
        select: F,
    ) -> Result<Self, SessionError>
    where
        F: FnOnce(&Path) -> Result<NativeTelegramSettings, NativeConnectIssue>,
    {
        if !live {
            return Self::open(profile, false, writable).await;
        }
        Ok(Self {
            app: App::open_native_login(profile, writable, select).await?,
            #[cfg(feature = "native-thumbnails")]
            offline: false,
        })
    }

    pub async fn retry_native_login<F>(&mut self, select: F)
    where
        F: FnOnce(&Path) -> Result<NativeTelegramSettings, NativeConnectIssue>,
    {
        self.app.retry_native_login(select).await;
    }
    #[cfg(feature = "native-thumbnails")]
    pub fn current_account_read(&self) -> Option<crate::native_avatar::CurrentAccountRead> {
        self.app.current_account_read()
    }
    #[cfg(feature = "native-thumbnails")]
    pub fn current_account_matches(&self, result: &crate::native_avatar::CurrentAccount) -> bool {
        self.app.current_account_matches(result)
    }

    pub fn native_login_outcome(&self) -> (Option<NativeConnectIssue>, u64) {
        self.app.native_login_outcome()
    }

    /// Leave native phone-code verification and allow the caller to enter a
    /// different number. This only discards the current local SDK challenge;
    /// requesting another code still requires a separate, explicit command.
    pub async fn change_native_login_phone(&mut self) -> Result<(), SessionError> {
        self.app.change_native_login_phone().await
    }

    /// Prepare a read-only permission check for the exact currently loaded
    /// Telegram storage. This cannot authorize a write on its own.
    pub async fn prepare_native_write_access(
        &mut self,
    ) -> Result<NativeWriteAccess, NativeWriteIssue> {
        self.app.prepare_native_write_access().await
    }

    /// Consume the session-bound verification result. Verify the same account,
    /// exact owned channel and complete compatible catalog before changing
    /// policy. This action itself never publishes anything to Telegram.
    pub async fn enable_native_write_access(
        &mut self,
        offer: NativeWriteAccess,
    ) -> Result<(), NativeWriteIssue> {
        self.app.enable_native_write_access(offer).await
    }

    pub fn native_write_enabled(&self) -> bool {
        self.app.native_write_enabled()
    }

    /// Publish an immutable device snapshot to its explicitly bound private drive.
    ///
    /// # Errors
    /// Returns an error for a stale drive, invalid destination, failed transfer,
    /// catalog conflict, or failed read-back when cleanup was requested.
    pub async fn mirror_backup(
        &mut self,
        channel: i64,
        relative: &str,
        hash: &str,
        file: std::fs::File,
        verify: bool,
    ) -> Result<(), SessionError> {
        self.app
            .mirror_backup(channel, relative, hash, file, verify)
            .await
    }

    /// Snapshot of the current catalog. Until an explicit live sync, it may be empty.
    pub fn files(&self) -> &[TeleFile] {
        self.app.native_files()
    }

    /// Shared core actions for auth, snapshot, listing, operations and preferences.
    /// No web tickets are created and no browser URLs are returned.
    pub async fn command(&mut self, request: Value) -> Result<Value, SessionError> {
        let action = request["action"].as_str();
        if self.app.route_recovery_only() && action != Some("state") {
            return Err("Telegram connection is unavailable; check the selected route".into());
        }
        match action {
            Some("windows_scan_recovery") => {
                return tokio::time::timeout(
                    std::time::Duration::from_secs(120),
                    self.app.scan_recovery(),
                )
                .await?;
            }
            Some("windows_restore_missing") => return self.app.restore_missing(&request).await,
            Some("windows_list_channels") => {
                return tokio::time::timeout(
                    std::time::Duration::from_secs(30),
                    self.app.native_channel_choices(),
                )
                .await?;
            }
            Some("windows_switch_channel") => {
                let target = request["target"]
                    .as_str()
                    .filter(|s| !s.trim().is_empty() && s.len() <= 256)
                    .ok_or("invalid channel target")?;
                return tokio::time::timeout(
                    std::time::Duration::from_secs(60),
                    self.app.switch_native_channel(target),
                )
                .await?;
            }
            Some("windows_settings") => return self.app.native_windows_settings(),
            Some("set_windows_setting") => return self.app.native_set_windows_setting(&request),
            Some("windows_storage_summary") => {
                return Ok(self.app.native_windows_storage_summary());
            }
            Some("preview") => {
                let id = request["id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 4096)
                    .ok_or("invalid item identity")?;
                return self.preview(id).await;
            }
            Some("download_url" | "media_url") => {
                return Err("select a new output file and call download_path".into());
            }
            _ => {}
        }
        let mut out = self.app.run(&request).await?;
        if let Some(caps) = out.get_mut("capabilities").and_then(Value::as_array_mut) {
            for c in caps.iter_mut() {
                if c.as_str() == Some("download_url") {
                    *c = json!("download_path");
                }
            }
        }
        Ok(out)
    }

    /// Copies from the selected regular file, then commits its catalog entry.
    /// Does not change the source. None means the drive root.
    pub async fn upload_path(
        &mut self,
        local_read_path: &Path,
        folder_id: Option<&str>,
    ) -> Result<Value, SessionError> {
        self.app.native_upload(local_read_path, folder_id).await
    }

    /// Stage the whole selection before sending to a verified owned channel.
    pub async fn upload_folder(
        &mut self,
        tree: LocalFolderTree,
        folder_id: Option<&str>,
    ) -> Result<LocalFolderImportReport, SessionError> {
        self.app.native_upload_folder(tree, folder_id).await
    }

    /// Atomically adds a complete tree and its empty folders to the local
    /// catalog. The selected sources are consumed open handles, never paths.
    /// Live (including recovery) rejects this before inspecting the tree.
    pub async fn import_local_folder(
        &mut self,
        tree: LocalFolderTree,
        folder_id: Option<&str>,
    ) -> Result<LocalFolderImportReport, SessionError> {
        self.app.native_import_local_folder(tree, folder_id).await
    }

    fn download_target(&self, new_destination: &Path) -> Result<(PathBuf, PathBuf), SessionError> {
        if self.app.route_recovery_only() {
            return Err("Telegram connection is unavailable; check the selected route".into());
        }
        let name = new_destination
            .file_name()
            .ok_or("select a new output file")?;
        let dir = new_destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        if dir.starts_with(self.app.native_profile().canonicalize()?) {
            return Err("select a destination outside the private drive profile".into());
        }
        let destination = dir.join(name);
        match std::fs::symlink_metadata(&destination) {
            Ok(_) => return Err("destination already exists".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        Ok((dir, destination))
    }

    /// Streams to a disposable file in the chosen directory then publishes
    /// it only once complete. A symlink or existing destination is never replaced.
    pub async fn download_path(
        &mut self,
        id: &str,
        new_destination: &Path,
    ) -> Result<(), SessionError> {
        let (dir, destination) = self.download_target(new_destination)?;
        let item = self.app.native_file(id).await?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        let mut output = tokio::fs::File::from_std(tmp.reopen()?);
        self.app.native_copy(&item, &mut output, None).await?;
        output.flush().await?;
        output.sync_all().await?;
        drop(output);
        tmp.persist_noclobber(destination)?;
        #[cfg(unix)]
        std::fs::File::open(&dir)?.sync_all()?;
        Ok(())
    }

    /// Decode a small still thumbnail of a protected, already-local object.
    ///
    /// Deliberately unavailable in every live mode, before any catalog lookup
    /// or file read. This API never accepts paths, URLs, Telegram files or keys.
    /// A failed/unsupported decode produces no thumbnail and no side effects.
    #[cfg(feature = "native-thumbnails")]
    pub async fn thumbnail(&mut self, id: &str) -> Option<Thumbnail> {
        if !self.offline || id.is_empty() || id.len() > 4096 {
            return None;
        }
        let item = self.app.native_file(id).await.ok()?;
        let format = native_thumbnail::eligible(&item)?;
        let size = item.number("size");
        let expected = usize::try_from(size).ok()?;
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(expected).ok()?;
        let actual = self
            .app
            .native_copy(&item, &mut encoded, Some(size))
            .await
            .ok()?;
        if actual != size || encoded.len() != expected {
            return None;
        }
        tokio::task::spawn_blocking(move || native_thumbnail::decode(&encoded, format))
            .await
            .ok()
            .flatten()
    }

    /// Allows bounded inert text and document summaries, or file metadata for
    /// unsupported formats. Does not render a document, request remote assets,
    /// construct a media URL, execute formulas, or open an external application.
    pub async fn preview(&mut self, id: &str) -> Result<Value, SessionError> {
        const TEXT_BYTES: u64 = 256 * 1024;
        const DOCUMENT_BYTES: u64 = 8 * 1024 * 1024;
        let item = self.app.native_file(id).await?;
        let size = item.number("size");
        let metadata = |reason: &str| json!({"kind":"metadata","name":item.name(),"mime":item.mime(),"size":size,"reason":reason});
        if item.is_encrypted() {
            return Ok(metadata("encrypted"));
        }
        let extension = item
            .name()
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        let rich = matches!(
            extension.as_str(),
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
        let textual = item.mime().starts_with("text/")
            || matches!(item.mime(), "application/json" | "application/xml")
            || matches!(
                extension.as_str(),
                "md" | "toml" | "yaml" | "yml" | "rs" | "py" | "js" | "ts" | "log" | "txt"
            );
        if !rich && !textual {
            return Ok(metadata("native preview not available for this format"));
        }
        if rich && size > DOCUMENT_BYTES {
            return Ok(metadata("document exceeds the preview limit"));
        }
        let limit = if rich { DOCUMENT_BYTES } else { TEXT_BYTES };
        let mut data = Vec::new();
        self.app.native_copy(&item, &mut data, Some(limit)).await?;
        let partial = size > data.len() as u64;
        let info = if rich {
            let name = item.name().to_owned();
            match tokio::task::spawn_blocking(move || document_text(&name, &data)).await? {
                Ok(data) => data,
                Err(_) => return Ok(metadata("document could not be previewed safely")),
            }
        } else {
            let text = decode_text(&data);
            ("text", text, false)
        };
        let (plain, limited) = safe_text(&info.1);
        let truncated = partial || limited || info.2;
        Ok(
            json!({"kind":info.0,"text":plain,"name":item.name(),"mime":item.mime(),"size":size,"truncated":truncated}),
        )
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|v| {
                let pair = [v[0], v[1]];
                if bytes[0] == 0xff {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .into_owned()
    }
}
fn safe_text(text: &str) -> (String, bool) {
    const MAX: usize = 256 * 1024;
    let mut data = String::with_capacity(text.len().min(MAX));
    for c in text.chars() {
        let c = if c.is_control() && !matches!(c, '\n' | '\t' | '\r') {
            '\u{fffd}'
        } else {
            c
        };
        if data.len() + c.len_utf8() > MAX {
            return (data, true);
        }
        data.push(c);
    }
    (data, false)
}
fn document_text(name: &str, data: &[u8]) -> Result<(&'static str, String, bool), SessionError> {
    use std::fmt::Write;
    let mut text = String::new();
    match preview::preview(name, data)? {
        Preview::Text { content } => Ok(("text", content, false)),
        Preview::Document { html } => {
            let mut tag = false;
            for c in html.chars() {
                match c {
                    '<' => tag = true,
                    '>' if tag => {
                        tag = false;
                        if !text.ends_with('\n') {
                            text.push('\n')
                        }
                    }
                    c if !tag => text.push(c),
                    _ => {}
                }
            }
            Ok((
                "documentText",
                text.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&amp;", "&"),
                false,
            ))
        }
        Preview::Spreadsheet { sheets } => {
            let mut limited = sheets.len() > 16;
            for sheet in sheets.iter().take(16) {
                writeln!(text, "{}", sheet.name)?;
                limited |= sheet.rows.len() > 256;
                for row in sheet.rows.iter().take(256) {
                    limited |= row.len() > 32;
                    writeln!(
                        text,
                        "{}",
                        row.iter()
                            .take(32)
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join("\t")
                    )?;
                }
                text.push('\n');
            }
            Ok(("documentText", text, limited))
        }
        Preview::Presentation { slides } => {
            let limited = slides.len() > 100;
            for s in slides.iter().take(100) {
                writeln!(text, "#{}\n{}\n", s.index, s.lines.join("\n"))?;
            }
            Ok(("documentText", text, limited))
        }
        Preview::Archive { entries } => {
            // Only metadata from the read-only archive parser; never extract files.
            let limited = entries.len() > 512;
            for entry in entries.iter().take(512) {
                let label = if entry.is_dir {
                    "folder".to_owned()
                } else {
                    format!("{} B", entry.size)
                };
                writeln!(text, "{}  {}", entry.path, label)?;
            }
            Ok(("documentText", text, limited))
        }
    }
}

#[cfg(all(test, feature = "native-thumbnails"))]
mod thumbnail_session_tests {
    use super::*;

    #[tokio::test]
    async fn thumbnail_session_reads_only_the_stored_offline_image() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let mut session = Session::open(profile, false, false).await.unwrap();
        let picture = root.path().join("synthetic.png");
        let mut encoded = Vec::new();
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(&[50, 100, 150, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(&picture, &encoded).unwrap();
        let item = session.upload_path(&picture, None).await.unwrap();
        assert_eq!(std::fs::read(&picture).unwrap(), encoded);
        let id = item["id"].as_str().unwrap();
        std::fs::write(&picture, b"the original is not the stored payload").unwrap();
        assert_eq!(
            session.thumbnail(id).await,
            Some(Thumbnail {
                width: 1,
                height: 1,
                bgra: vec![150, 100, 50, 255]
            }),
        );
        assert!(session.thumbnail("").await.is_none());
        assert!(session.thumbnail("missing").await.is_none());
        assert_eq!(
            std::fs::read(&picture).unwrap(),
            b"the original is not the stored payload"
        );

        // Exercise the live-mode gate without opening any live session,
        // network connection, application ID, or real account.
        session.offline = false;
        assert!(session.thumbnail(id).await.is_none());
    }
}

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn telegram_application_pair_is_exact_and_never_needed_for_legacy_id_parse() {
        let synthetic = "A1a1A1a1A1a1A1a1A1a1A1a1A1a1A1a1";
        let conf = TelegramApplication::parse(&format!("17:{synthetic}")).unwrap();
        assert_eq!(conf.id, 17);
        assert!(conf.hash() == Some(synthetic));
        assert!(
            TelegramApplication::from_parts("17", None)
                .unwrap()
                .hash()
                .is_none()
        );
        for bad in ["1:", "0:ABCDEFGHIJKLMNOPQRSTUVWXZY012345", "1:abc", "2:3:4"] {
            assert!(matches!(
                TelegramApplication::parse(bad),
                Err(NativeConnectIssue::InvalidConfiguration)
            ));
        }
        assert!(TelegramApplication::parse(&format!("+17:{synthetic}")).is_err());
        assert!(TelegramApplication::parse(&format!("2147483648:{synthetic}")).is_err());
    }

    #[tokio::test]
    async fn native_login_retry_preserves_lock_and_typed_no_transport_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("isolated-live-test");
        let mut session = Session::open_native_login(target.clone(), true, false, |_| {
            Err(NativeConnectIssue::MissingConfiguration)
        })
        .await
        .unwrap();
        let initial = session.command(json!({"action":"state"})).await.unwrap();
        assert_eq!(initial["auth"], "unavailable");
        assert_eq!(
            session.native_login_outcome(),
            (Some(NativeConnectIssue::MissingConfiguration), 0)
        );
        session
            .retry_native_login(|p| {
                assert_eq!(p, target.as_path());
                assert!(storage::lock(p).is_err());
                Err(NativeConnectIssue::InvalidConfiguration)
            })
            .await;
        assert_eq!(
            session.native_login_outcome(),
            (Some(NativeConnectIssue::InvalidConfiguration), 0)
        );
        assert!(!target.join("account").exists());
        assert!(!target.join("catalog.json").exists());
        assert!(session.command(json!({"action":"login_qr"})).await.is_err());
    }

    #[tokio::test]
    async fn edit_login_phone_cannot_start_a_session_or_change_an_offline_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("offline");
        let mut offline = Session::open(local.clone(), false, false).await.unwrap();
        let state = json!({"action":"state"});
        let original = offline.command(state.clone()).await.unwrap();
        assert!(offline.change_native_login_phone().await.is_err());
        assert!(
            offline
                .command(json!({"action":"change_native_login_phone"}))
                .await
                .is_err()
        );
        assert_eq!(offline.command(state.clone()).await.unwrap(), original);
        assert!(!local.join("account").exists());

        let profile = tmp.path().join("recovery");
        let mut recovery = Session::open_native_login(profile.clone(), true, false, |_| {
            Err(NativeConnectIssue::MissingConfiguration)
        })
        .await
        .unwrap();
        let original = recovery.command(state.clone()).await.unwrap();
        assert!(recovery.change_native_login_phone().await.is_err());
        assert_eq!(recovery.command(state).await.unwrap(), original);
        assert_eq!(
            recovery.native_login_outcome(),
            (Some(NativeConnectIssue::MissingConfiguration), 0)
        );
        assert!(storage::lock(&profile).is_err());
        assert!(!profile.join("account").exists());
    }

    #[tokio::test]
    async fn granting_native_writes_requires_the_same_live_session_channel_and_unexpired_offer() {
        use std::{
            sync::Arc,
            time::{Duration, Instant},
        };
        let channel_id = -1_123_456_789_012i64;
        let scope = Arc::new(());
        let now = Instant::now();
        let offer = NativeWriteAccess {
            scope: scope.clone(),
            account_id: 1,
            channel_id,
            title: "Synthetic".into(),
            level: NativeWriteLevel::FoldersOnly,
            until: now + Duration::from_secs(60),
        };
        assert!(offer.matches(&scope, channel_id));
        assert!(!offer.matches(&scope, channel_id + 1));
        assert!(!offer.matches(&Arc::new(()), channel_id));
        let tmp = tempfile::tempdir().unwrap();
        let local = tmp.path().join("local");
        let mut s = Session::open(local.clone(), false, false).await.unwrap();
        assert!(matches!(
            s.prepare_native_write_access().await,
            Err(NativeWriteIssue::Unavailable)
        ));
        assert_eq!(
            s.enable_native_write_access(offer).await,
            Err(NativeWriteIssue::Unavailable)
        );
        assert!(!s.native_write_enabled());
        assert!(!local.join("account").exists());
        let expired = NativeWriteAccess {
            scope: scope.clone(),
            account_id: 1,
            channel_id,
            title: String::new(),
            level: NativeWriteLevel::Full,
            until: now,
        };
        assert!(!expired.matches(&scope, channel_id));

        let profile = tmp.path().join("live-recovery");
        let mut s = Session::open_native_login(profile.clone(), true, false, |_| {
            Err(NativeConnectIssue::MissingConfiguration)
        })
        .await
        .unwrap();
        assert!(matches!(
            s.prepare_native_write_access().await,
            Err(NativeWriteIssue::Unavailable)
        ));
        assert_eq!(
            s.enable_native_write_access(expired).await,
            Err(NativeWriteIssue::Unavailable)
        );
        assert!(!s.native_write_enabled());
        assert_eq!(
            s.native_login_outcome(),
            (Some(NativeConnectIssue::MissingConfiguration), 0)
        );
        assert!(!profile.join("account").exists());
    }

    #[tokio::test]
    async fn route_offline_is_ignored_and_never_opens_an_account() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("local");
        // Intentionally invalid even for the strict explicit-route parser.
        let mut a = Session::open_with_route(
            target.clone(),
            false,
            false,
            ConnectionRoute::Socks5("invalid"),
        )
        .await
        .unwrap();
        let state = a.command(json!({"action":"state"})).await.unwrap();
        assert_eq!(state["mode"], "local");
        assert_eq!(state["auth"], "ready");
        assert!(
            a.command(json!({"action":"windows_list_channels"}))
                .await
                .is_err()
        );
        assert!(!target.join("account").exists());
        assert!(target.join("catalog.json").is_file());
        drop(a);
        let original = std::fs::read(target.join("catalog.json")).unwrap();
        // Refuse before the live client is constructed or any endpoint is contacted.
        let e = Session::open_with_route(target.clone(), true, false, ConnectionRoute::Direct)
            .await
            .err()
            .unwrap();
        assert!(e.to_string().contains("separate private live profile"));
        assert_eq!(
            std::fs::read(target.join("catalog.json")).unwrap(),
            original
        );
        assert!(!target.join("account").exists());
    }

    #[tokio::test]
    async fn invalid_explicit_live_route_fails_before_any_profile_artifact() {
        let tmp = tempfile::tempdir().unwrap();
        let target = tmp.path().join("new-live");
        let bad = "socks5://credential:private@proxy.invalid:1080";
        let route = ConnectionRoute::Socks5(bad);
        let e = Session::open_with_route(target.clone(), true, false, route)
            .await
            .err()
            .unwrap();
        assert_eq!(
            e.to_string(),
            "Use an anonymous SOCKS5 endpoint: socks5://host:port."
        );
        assert!(!target.exists());
        assert!(!format!("{route:?}").contains("private"));
    }
    #[tokio::test]
    async fn configured_failure_retains_exclusive_lock_and_only_state() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("recovery");
        let mut selected = false;
        let mut a = Session::open_native_configured(profile.clone(), true, true, |locked| {
            selected = true;
            assert_eq!(locked, profile);
            assert!(locked.join("instance.lock").is_file());
            let err = storage::lock(locked).unwrap_err();
            assert_eq!(classify_profile_open(&err), ProfileOpenIssue::InUse);
            Err("deliberately unavailable test configuration".into())
        })
        .await
        .unwrap();
        assert!(selected);
        let state = a.command(json!({"action":"state"})).await.unwrap();
        assert_eq!(state["auth"], "unavailable");
        assert_eq!(state["mode"], "telegram");
        assert_eq!(state["capabilities"], json!([]));
        assert!(a.files().is_empty());
        for command in [
            "windows_settings",
            "set_windows_setting",
            "windows_storage_summary",
            "list",
            "sync",
            "preview",
            "login_qr",
            "logout",
        ] {
            assert!(a.command(json!({"action":command})).await.is_err());
        }
        assert!(!profile.join("account").exists());
        assert!(!profile.join("catalog.json").exists());
        let error = Session::open_native_configured(profile.clone(), true, false, |_| {
            panic!("callback must not access a locked profile")
        })
        .await
        .err()
        .unwrap();
        assert_eq!(
            classify_profile_open(error.as_ref()),
            ProfileOpenIssue::InUse
        );
        drop(a);
        assert!(storage::lock(&profile).is_ok());
    }

    #[tokio::test]
    async fn configured_open_never_selects_route_for_offline_or_corrupt_preferences() {
        let tmp = tempfile::tempdir().unwrap();
        let offline = tmp.path().join("offline");
        let mut owned = Session::open_native_configured(offline.clone(), false, false, |_| {
            panic!("offline cannot inspect a live route")
        })
        .await
        .unwrap();
        assert_eq!(
            owned.command(json!({"action":"state"})).await.unwrap()["mode"],
            "local"
        );
        assert!(!offline.join("account").exists());

        let invalid = tmp.path().join("corrupt-prefs");
        storage::session_dir(&invalid).unwrap();
        std::fs::write(invalid.join("settings.json"), b"{").unwrap();
        let e = Session::open_native_configured(invalid.clone(), true, false, |_| {
            panic!("route selector must not load when the profile cannot be opened")
        })
        .await
        .err()
        .unwrap();
        assert_eq!(
            classify_profile_open(e.as_ref()),
            ProfileOpenIssue::InvalidMetadata
        );
        assert!(!invalid.join("account").exists());
    }

    #[tokio::test]
    async fn configured_socks_rejects_unvalidated_proxy_before_installing_client() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("invalid-route");
        let mut a = Session::open_native_configured(profile.clone(), true, false, |_| {
            Ok(OwnedConnectionRoute::Socks5(
                "http://proxy.invalid:8080".to_owned(),
            ))
        })
        .await
        .unwrap();
        assert_eq!(
            a.command(json!({"action":"state"})).await.unwrap()["auth"],
            "unavailable"
        );
        assert!(!profile.join("account").exists());
    }
}
