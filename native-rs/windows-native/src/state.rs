//! UI-facing state. No paths to account files, session credentials, telegram
//! calls, window handles, or catalog mutations belong in this projection.
pub use crate::backup_runtime::{BackupRequest, BackupSnapshot};
use crate::proxy_config::{ProxyEndpoint, ProxyRoute};
use crate::thumbnail_cache::ThumbnailCatalog;
pub use re_teledrive::native_session::SyncInterval;
use re_teledrive::native_session::Thumbnail;
use re_teledrive_catalog::{self as cat, TeleFile, ViewOptions, ViewScope};
pub use re_teledrive_catalog::{DateRange, FileCategory, SearchFilters, SizeRange, ViewSort};
use serde_json::Value;
use std::{
    collections::{BTreeSet, HashSet},
    path::PathBuf,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    #[default]
    Drive,
    Recent,
    Starred,
    Archived,
    Trash,
    Backups,
    Search,
    Settings,
}
impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Drive => "drive",
            Self::Recent => "recent",
            Self::Starred => "starred",
            Self::Archived => "archived",
            Self::Trash => "trash",
            Self::Backups => "backups",
            Self::Search => "search",
            Self::Settings => "settings",
        }
    }
    pub(crate) fn root(self) -> &'static str {
        if self == Self::Backups {
            cat::BACKUP_ROOT
        } else {
            "/"
        }
    }
    fn view(self) -> Option<ViewScope> {
        Some(match self {
            Self::Drive => ViewScope::Drive,
            Self::Recent => ViewScope::Recent,
            Self::Starred => ViewScope::Starred,
            Self::Archived => ViewScope::Archive,
            Self::Trash => ViewScope::Trash,
            Self::Backups => ViewScope::Backups,
            Self::Search => ViewScope::Search,
            Self::Settings => return None,
        })
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Offline,
    TelegramReadOnly,
    TelegramWritable,
}
impl Mode {
    pub fn from_flags(live: bool, writable: bool) -> Result<Self, String> {
        match (live, writable) {
            (false, false) => Ok(Self::Offline),
            (true, false) => Ok(Self::TelegramReadOnly),
            (true, true) => Ok(Self::TelegramWritable),
            _ => Err("Remote write requires Telegram mode".into()),
        }
    }
    pub fn is_telegram(self) -> bool {
        self != Self::Offline
    }
    pub fn can_write(self) -> bool {
        self != Self::TelegramReadOnly
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
impl Theme {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
    fn from_wire(s: &str) -> Self {
        match s {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    BrazilianPortuguese,
    Spanish,
    TraditionalChinese,
    SimplifiedChinese,
    Hindi,
    French,
    Indonesian,
    Japanese,
    German,
    Russian,
}
impl Language {
    pub const ALL: [Self; 11] = [
        Self::English,
        Self::BrazilianPortuguese,
        Self::Spanish,
        Self::TraditionalChinese,
        Self::SimplifiedChinese,
        Self::Hindi,
        Self::French,
        Self::Indonesian,
        Self::Japanese,
        Self::German,
        Self::Russian,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::BrazilianPortuguese => "pt-BR",
            Self::Spanish => "es",
            Self::TraditionalChinese => "zh-TW",
            Self::SimplifiedChinese => "zh-CN",
            Self::Hindi => "hi",
            Self::French => "fr",
            Self::Indonesian => "id",
            Self::Japanese => "ja",
            Self::German => "de",
            Self::Russian => "ru",
        }
    }

    pub fn endonym(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::BrazilianPortuguese => "Português (Brasil)",
            Self::Spanish => "Español",
            Self::TraditionalChinese => "繁體中文",
            Self::SimplifiedChinese => "简体中文",
            Self::Hindi => "हिन्दी",
            Self::French => "Français",
            Self::Indonesian => "Bahasa Indonesia",
            Self::Japanese => "日本語",
            Self::German => "Deutsch",
            Self::Russian => "Русский",
        }
    }

    pub fn text<'a>(self, en: &'a str, ru: &'a str) -> &'a str {
        let i = match self {
            Self::English => return en,
            Self::Russian => return ru,
            Self::BrazilianPortuguese => 0,
            Self::Spanish => 1,
            Self::TraditionalChinese => 2,
            Self::SimplifiedChinese => 3,
            Self::Hindi => 4,
            Self::French => 5,
            Self::Indonesian => 6,
            Self::Japanese => 7,
            Self::German => 8,
        };
        crate::localization::lookup(en, i).unwrap_or(en)
    }

    pub fn settings_key(self, key: &str) -> Option<&'static str> {
        let locale = Self::ALL.into_iter().position(|lang| self == lang)?;
        crate::localization::setting(key, locale)
    }

    pub fn from_wire(s: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|lang| lang.as_str() == s)
            .unwrap_or_default()
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginIssue {
    MissingConfiguration,
    InvalidConfiguration,
    ConfigurationUnavailable,
    RouteUnavailable,
    SessionUnavailable,
    ConnectionUnavailable,
    ApplicationRejected,
    ProfileUnavailable,
}
impl LoginIssue {
    pub fn needs_configuration(self) -> bool {
        matches!(
            self,
            Self::MissingConfiguration
                | Self::InvalidConfiguration
                | Self::ConfigurationUnavailable
                | Self::ApplicationRejected
        )
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginStartupCase {
    MissingConfigFresh,
    InvalidConfigExistingLocal,
    TransportFailureRetry,
    PhoneReady,
    PhoneReadyDark,
}
impl LoginStartupCase {
    pub fn from_fixture_value(value: &std::ffi::OsStr) -> Option<Self> {
        Some(match value.to_str()? {
            "missing-config-fresh" => Self::MissingConfigFresh,
            "invalid-config-existing" => Self::InvalidConfigExistingLocal,
            "transport-failure-retry" => Self::TransportFailureRetry,
            "phone-ready" => Self::PhoneReady,
            "phone-ready-dark" => Self::PhoneReadyDark,
            _ => return None,
        })
    }
    pub fn is_phone_trial(self) -> bool {
        matches!(self, Self::PhoneReady | Self::PhoneReadyDark)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::MissingConfigFresh => "missing-config-fresh",
            Self::InvalidConfigExistingLocal => "invalid-config-existing",
            Self::TransportFailureRetry => "transport-failure-retry",
            Self::PhoneReady => "phone-ready",
            Self::PhoneReadyDark => "phone-ready-dark",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Auth {
    #[default]
    Starting,
    Phone,
    Code,
    Password,
    Ready,
    Unavailable,
}
impl Auth {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::Phone => "phone",
            Self::Code => "code",
            Self::Password => "password",
            Self::Ready => "ready",
            Self::Unavailable => "unavailable",
        }
    }
    fn from_wire(s: &str) -> Self {
        match s {
            "phone" => Self::Phone,
            "code" => Self::Code,
            "password" => Self::Password,
            "ready" => Self::Ready,
            _ => Self::Unavailable,
        }
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    pub create_folder: bool,
    pub rename: bool,
    pub move_items: bool,
    pub star: bool,
    pub archive: bool,
    pub trash: bool,
    pub restore: bool,
    pub upload: bool,
    pub download: bool,
    pub preview: bool,
    pub refresh: bool,
    pub settings: bool,
    pub delete: bool,
    pub logout: bool,
    pub login_qr: bool,
}
impl Capabilities {
    pub fn allows(self, key: &str) -> bool {
        match key {
            "create_folder" => self.create_folder,
            "rename" => self.rename,
            "move" => self.move_items,
            "star" => self.star,
            "archive" => self.archive,
            "trash" => self.trash,
            "restore" => self.restore,
            "upload" | "load_file" => self.upload,
            "download" | "download_url" | "download_path" => self.download,
            "preview" => self.preview,
            "refresh" | "sync" => self.refresh,
            "settings" | "set_setting" => self.settings,
            "delete" => self.delete,
            "logout" => self.logout,
            "login_qr" => self.login_qr,
            _ => false,
        }
    }
    pub(crate) fn from_wire(data: &Value, mode: Mode, auth: Auth) -> Self {
        let mut set = HashSet::new();
        if let Some(tags) = data.as_array() {
            set.extend(tags.iter().filter_map(Value::as_str));
        }
        let any = |tags: &[&str]| tags.iter().any(|t| set.contains(t));
        let ready = auth == Auth::Ready;
        let write = ready && mode.can_write();
        Self {
            create_folder: write && any(&["create_folder"]),
            rename: write && any(&["rename"]),
            move_items: write && any(&["move"]),
            star: write && any(&["star"]),
            archive: write && any(&["archive"]),
            trash: write && any(&["trash"]),
            restore: write && any(&["restore"]),
            upload: write && any(&["upload", "load_file"]),
            download: ready && any(&["download", "download_url", "download_path"]),
            preview: ready && any(&["preview"]),
            refresh: ready && (mode == Mode::Offline || any(&["sync", "refresh"])),
            settings: ready && any(&["set_setting", "settings"]),
            delete: ready && mode == Mode::Offline && any(&["delete"]),
            logout: ready && mode.is_telegram() && any(&["logout"]),
            login_qr: auth == Auth::Phone && mode.is_telegram() && any(&["login_qr"]),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
    pub mime: String,
    pub starred: bool,
    pub archived: bool,
    pub trashed: bool,
}
/// Local, profile-owned quick-search results, independent of the committed
/// search route, the projected category, and the main Snapshot mailbox.
#[derive(Clone)]
pub struct SearchSuggestions {
    pub serial: u64,
    pub rows: Vec<Row>,
}

impl Row {
    pub(crate) fn from_file(f: &TeleFile) -> Self {
        let last = f.number("lastOpenedAt");
        Self {
            id: f.id().to_owned(),
            name: f.name().to_owned(),
            path: if f.is_dir() {
                f.full_path()
            } else {
                cat::normalize_path(f.folder_path())
            },
            is_dir: f.is_dir(),
            size: f.number("size"),
            modified: if last > 0 {
                last
            } else {
                f.number("uploadedAt")
            },
            mime: f.mime().to_owned(),
            starred: f.flag("starred"),
            archived: f.flag("archived"),
            trashed: f.flag("trashed"),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub name: String,
    pub path: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrCode {
    pub matrix: Vec<Vec<bool>>,
    pub expires_at: u64,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Preview {
    /// Exact previewed catalog item, never inferred from a display name.
    pub id: String,
    pub name: String,
    pub content: Value,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeWriteNotice {
    pub serial: u64,
    pub body: &'static str,
    pub next: &'static str,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StorageSummary {
    pub total_bytes: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub trashed_count: u64,
    pub channel_id: Option<i64>,
}
impl StorageSummary {
    /// Decode a response from the in-process session used by the Windows host.
    pub fn from_native(v: &Value) -> Option<Self> {
        if v["ready"].as_bool() != Some(true) {
            return None;
        }
        Some(Self {
            total_bytes: v["totalBytes"].as_u64()?,
            file_count: v["fileCount"].as_u64()?,
            folder_count: v["folderCount"].as_u64()?,
            trashed_count: v["trashedCount"].as_u64()?,
            // The session protocol uses a decimal string for Telegram IDs.
            channel_id: v["channelId"].as_str().and_then(|id| id.parse().ok()),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopPrefs {
    pub start_minimized: bool,
    pub notifications_enabled: bool,
    pub notifications_background_only: bool,
}
impl Default for DesktopPrefs {
    fn default() -> Self {
        Self {
            start_minimized: false,
            notifications_enabled: true,
            notifications_background_only: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopPreference {
    StartMinimized,
    NotificationsEnabled,
    NotificationsBackgroundOnly,
}
impl DesktopPreference {
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::StartMinimized => "startMinimizedToTray",
            Self::NotificationsEnabled => "notificationsEnabled",
            Self::NotificationsBackgroundOnly => "notificationsBackgroundOnly",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferNotice {
    Uploaded,
    Downloaded,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProxyFeedback {
    Unreadable,
    NoConnection,
    BadRoute,
    ProbeFailed,
    SaveFailed,
    SavedForRestart,
}

#[derive(Clone, Debug, Default)]
pub struct ProxySnapshot {
    /// Elapsed test time, only for a successfully tested and saved route.
    pub latency: Option<std::time::Duration>,
    /// Only set when the current process opened an SDK session successfully.
    pub running: Option<ProxyRoute>,
    /// An explicit direct or custom route is saved for the *next* launch.
    pub saved: Option<ProxyRoute>,
    pub editable: bool,
    pub feedback: Option<ProxyFeedback>,
}

pub enum ProxyChange {
    TestAndSave(ProxyEndpoint),
    /// Accept only the actor-owned candidate from the most recent failed test.
    SaveFailedCandidate,
    Direct,
}

/// Process-local verified self identity for native display only; the wrapper
/// intentionally does not expose private metadata or picture bytes in Debug.
#[derive(Clone)]
pub struct AccountPresentation(pub std::sync::Arc<re_teledrive::native_avatar::CurrentAccount>);
impl std::fmt::Debug for AccountPresentation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AccountPresentation")
            .field("portrait_available", &self.0.portrait().is_some())
            .finish_non_exhaustive()
    }
}

/// Display metadata in the exact order of the session's restore candidates.
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
pub struct RecoveryEntry {
    /// Original catalog path, used only as display text.
    pub path: String,
    /// Original file size in bytes.
    pub bytes: u64,
    /// Snapshot time in milliseconds, or None for an unindexed channel document.
    pub snapshot: Option<u64>,
    /// The newest complete snapshot recorded this file in the trash.
    pub trashed: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Recovery {
    pub(crate) token: String,
    pub entries: std::sync::Arc<[RecoveryEntry]>,
    pub selected: std::sync::Arc<std::collections::BTreeSet<usize>>,
    /// Trashed entries require explicit opt-in and are never selected implicitly.
    pub show_trashed: bool,
    pub start: usize,
}
impl Recovery {
    /// Number of ordinary candidates preceding the hidden trash group.
    pub fn ordinary_count(&self) -> usize {
        self.entries.partition_point(|entry| !entry.trashed)
    }

    /// Visible prefix, retaining the session's original candidate indices.
    pub fn visible(&self) -> &[RecoveryEntry] {
        if self.show_trashed {
            &self.entries
        } else {
            &self.entries[..self.ordinary_count()]
        }
    }

    /// Entire snapshot, even when the displayed page cuts through it.
    pub fn group(&self, index: usize) -> Option<std::ops::Range<usize>> {
        let entries = self.visible();
        let entry = entries.get(index)?;
        if entry.trashed {
            return Some(self.ordinary_count()..entries.len());
        }
        let ordinary = &entries[..self.ordinary_count()];
        let start = ordinary.partition_point(|f| f.snapshot > entry.snapshot);
        let end = ordinary.partition_point(|f| f.snapshot >= entry.snapshot);
        Some(start..end)
    }

    /// Total selected bytes across all pages.
    pub fn selected_bytes(&self) -> u64 {
        let entries = self.visible();
        self.selected
            .iter()
            .filter_map(|&i| entries.get(i))
            .fold(0, |sum, entry| sum.saturating_add(entry.bytes))
    }

    pub(crate) fn toggle(&mut self, range: std::ops::Range<usize>) {
        let selected = std::sync::Arc::make_mut(&mut self.selected);
        if range.clone().all(|i| selected.contains(&i)) {
            for i in range {
                selected.remove(&i);
            }
        } else {
            selected.extend(range);
        }
    }

    pub(crate) fn confirms(&self, shown: &Self) -> bool {
        self.token == shown.token
            && !self.selected.is_empty()
            && self.selected == shown.selected
            && self
                .selected
                .last()
                .is_some_and(|&i| i < self.visible().len())
    }
}
#[derive(Clone, Debug)]
pub struct Snapshot {
    /// Read-only choices from the current Telegram account, never persisted.
    pub channel_choices: Option<std::sync::Arc<[(i64, String)]>>,
    /// First displayed channel in the current page.
    pub channel_start: usize,
    /// Localized outcome of channel discovery or selection.
    pub channel_notice: Option<&'static str>,
    pub storage_notice: Option<&'static str>,
    /// Result of an explicit check for a successful native Windows build.
    pub latest_build: Option<Result<u64, std::io::ErrorKind>>,
    pub recovery: Option<Recovery>,
    pub scope: Scope,
    pub rows: Vec<Row>,
    pub breadcrumbs: Vec<Crumb>,
    pub folders: Vec<Row>,
    pub selected: Vec<String>,
    pub grid: bool,
    pub query: String,
    pub status: String,
    pub busy: bool,
    pub ready: bool,
    pub catalog_loaded: bool,
    pub mode: Mode,
    pub capabilities: Capabilities,
    pub theme: Theme,
    pub language: Language,
    pub usage_bytes: u64,
    pub sync_interval: SyncInterval,
    pub storage_summary: Option<StorageSummary>,
    pub native_write_notice: Option<NativeWriteNotice>,
    pub backup: BackupSnapshot,
    pub proxy: ProxySnapshot,
    pub(crate) thumbnails: ThumbnailCatalog,
    pub desktop: DesktopPrefs,
    pub transfer_notice: Option<(u64, TransferNotice)>,
    pub auth: Auth,
    pub login_issue: Option<LoginIssue>,
    pub login_attempt: u64,
    /// Active phone-code form generation, or zero outside that form.
    pub login_challenge: u64,
    pub login_recovery: bool,
    pub category: Option<FileCategory>,
    pub filters: SearchFilters,
    pub sort: ViewSort,
    pub preview: Option<Preview>,
    pub file_info: Option<crate::file_info_model::FileInfoReply>,
    pub account: Option<AccountPresentation>,
    pub qr: Option<QrCode>,
}
impl Snapshot {
    pub fn starting(mode: Mode) -> Self {
        Self {
            scope: Scope::Drive,
            rows: vec![],
            breadcrumbs: vec![Crumb {
                name: "My Drive".into(),
                path: "/".into(),
            }],
            folders: vec![],
            selected: vec![],
            grid: false,
            query: String::new(),
            status: "Opening the private profile…".into(),
            busy: true,
            ready: false,
            catalog_loaded: false,
            mode,
            capabilities: Capabilities::default(),
            theme: Theme::System,
            language: Language::English,
            usage_bytes: 0,
            sync_interval: SyncInterval::default(),
            storage_summary: None,
            recovery: None,
            channel_choices: None,
            channel_start: 0,
            channel_notice: None,
            storage_notice: None,
            latest_build: None,
            native_write_notice: None,
            backup: BackupSnapshot::default(),
            proxy: ProxySnapshot::default(),
            thumbnails: ThumbnailCatalog::default(),
            desktop: DesktopPrefs::default(),
            transfer_notice: None,
            auth: Auth::Starting,
            login_issue: None,
            login_attempt: 0,
            login_challenge: 0,
            login_recovery: false,
            category: None,
            filters: SearchFilters::default(),
            sort: ViewSort::NameAsc,
            preview: None,
            file_info: None,
            account: None,
            qr: None,
        }
    }
    pub fn permits(&self, key: &str) -> bool {
        if !self.capabilities.allows(key) {
            return false;
        }
        if !self.catalog_loaded
            && matches!(
                key,
                "create_folder"
                    | "rename"
                    | "move"
                    | "star"
                    | "archive"
                    | "trash"
                    | "restore"
                    | "upload"
                    | "load_file"
                    | "download"
                    | "download_url"
                    | "download_path"
                    | "preview"
                    | "delete"
            )
        {
            return false;
        }
        match key {
            "delete" | "restore" => self.scope == Scope::Trash,
            "rename" | "move" | "star" | "archive" | "trash" => {
                !matches!(self.scope, Scope::Trash | Scope::Backups | Scope::Settings)
            }
            "create_folder" | "upload" | "load_file" => self.scope == Scope::Drive,
            "download" | "download_url" | "download_path" | "preview" => {
                !matches!(self.scope, Scope::Trash | Scope::Settings)
            }
            _ => true,
        }
    }
    pub fn row(&self, id: &str) -> Option<&Row> {
        self.rows.iter().find(|f| f.id == id)
    }
    pub fn can_request_native_write(&self) -> bool {
        self.mode == Mode::TelegramReadOnly
            && self.ready
            && self.catalog_loaded
            && !self.busy
            && self.scope == Scope::Drive
            && self
                .storage_summary
                .and_then(|storage| storage.channel_id)
                .is_some()
    }
    pub fn can_upload_folder(&self) -> bool {
        self.mode.can_write()
            && self.ready
            && !self.busy
            && self.permits("create_folder")
            && self.permits("upload")
    }
    pub fn can_open_login_network_settings(&self) -> bool {
        self.mode.is_telegram()
            && !self.ready
            && !self.busy
            && (self.proxy.editable || self.proxy.feedback.is_some())
    }
    pub fn current_phone_challenge(&self, expected: u64) -> bool {
        self.mode.is_telegram()
            && self.auth == Auth::Code
            && expected != 0
            && expected == self.login_challenge
    }
    pub fn thumbnail(&self, id: &str) -> Option<&Thumbnail> {
        self.thumbnails.get(id)
    }
    /// Let the owned modal hold only the specific bounded raster after
    /// releasing the live UI state and catalog borrow.
    pub fn retained_thumbnail(&self, id: &str) -> Option<std::sync::Arc<Thumbnail>> {
        self.thumbnails.retained(id)
    }
    pub fn path(&self) -> &str {
        self.breadcrumbs
            .last()
            .map_or(self.scope.root(), |f| f.path.as_str())
    }
}

// Intentionally not Debug: login actions contain sensitive input.
pub enum Action {
    /// Request existing private channels for explicit selection.
    ListChannels,
    /// Show another part of the current channel list.
    PageChannels(usize),
    /// Read the public workflow status without modifying the installed build.
    CheckUpdates,
    ScanRecovery,
    /// Refresh totals and offer a verified recovery preview without writing.
    RecalculateStorage,
    SelectRecovery(usize),
    SelectRecoveryGroup(usize),
    SelectAllRecovery,
    ToggleRecoveryTrash,
    CancelRecovery,
    PageRecovery(usize),
    RestoreMissing(Recovery),
    Backup(BackupRequest),
    SetProxy(ProxyChange),
    RequestThumbnails {
        serial: u64,
        ids: Vec<String>,
    },
    Navigate(Scope),
    Open(String),
    OpenSearchSuggestion {
        serial: u64,
        id: String,
    },
    Breadcrumb(usize),
    Select {
        id: String,
        toggle: bool,
        extend: bool,
    },
    SelectAll,
    ClearSelection,
    Search(String),
    SetGrid(bool),
    SetSort(ViewSort),
    SetCategory(Option<FileCategory>),
    SetFilters(SearchFilters),
    Refresh,
    CreateFolder(String),
    PrepareRemoteWrites,
    Rename {
        id: String,
        name: String,
    },
    Move {
        ids: Vec<String>,
        target: String,
    },
    Star {
        id: String,
        starred: bool,
    },
    Archive {
        ids: Vec<String>,
        archived: bool,
    },
    Trash(Vec<String>),
    Restore(Vec<String>),
    Delete(Vec<String>),
    Upload(Vec<PathBuf>),
    UploadFolder(PathBuf),
    DownloadSelection {
        ids: Vec<String>,
        path: PathBuf,
    },
    Download {
        id: String,
        path: PathBuf,
    },
    Preview(String),
    /// Read the complete in-memory catalog; never ask a transport to refresh.
    InspectFileInfo {
        id: String,
        serial: u64,
    },
    DismissPreview,
    SetTheme(Theme),
    SetLanguage(Language),
    SetSyncInterval(SyncInterval),
    /// Select an existing owned private channel after checking its catalog.
    SwitchChannel(String),
    SetDesktopPreference(DesktopPreference, bool),
    ConfigureTelegram {
        input: String,
    },
    RetryTelegram,
    LoginPhone(String),
    /// Local form's validated draft; never reaches the storage actor.
    LoginCode(String),
    VerifyPhoneCode {
        code: String,
        challenge: u64,
    },
    ChangePhone {
        challenge: u64,
    },
    LoginPassword(String),
    LoginQr,
    Logout,
}
impl Action {
    pub(crate) fn is_io(&self) -> bool {
        matches!(
            self,
            Self::Refresh
                | Self::CheckUpdates
                | Self::SetProxy(_)
                | Self::CreateFolder(_)
                | Self::PrepareRemoteWrites
                | Self::Rename { .. }
                | Self::Move { .. }
                | Self::Star { .. }
                | Self::Archive { .. }
                | Self::Trash(_)
                | Self::Restore(_)
                | Self::Delete(_)
                | Self::Upload(_)
                | Self::UploadFolder(_)
                | Self::DownloadSelection { .. }
                | Self::Download { .. }
                | Self::Preview(_)
                | Self::SetTheme(_)
                | Self::SetLanguage(_)
                | Self::SetSyncInterval(_)
                | Self::SwitchChannel(_)
                | Self::ListChannels
                | Self::ScanRecovery
                | Self::RecalculateStorage
                | Self::RestoreMissing(_)
                | Self::SetDesktopPreference(_, _)
                | Self::ConfigureTelegram { .. }
                | Self::RetryTelegram
                | Self::LoginPhone(_)
                | Self::VerifyPhoneCode { .. }
                | Self::ChangePhone { .. }
                | Self::LoginPassword(_)
                | Self::LoginQr
                | Self::Logout
        )
    }
}
pub(crate) struct Model {
    pub(crate) failed_proxy: Option<ProxyEndpoint>,
    pub(crate) frame: Snapshot,
    anchor: Option<String>,
    phone_challenge_cursor: u64,
    selected: BTreeSet<String>,
}
impl Model {
    pub(crate) fn new(mode: Mode) -> Self {
        Self {
            frame: Snapshot::starting(mode),
            failed_proxy: None,
            anchor: None,
            phone_challenge_cursor: 0,
            selected: BTreeSet::new(),
        }
    }
    pub(crate) fn refresh_state(&mut self, v: &Value) {
        let now = Auth::from_wire(v["auth"].as_str().unwrap_or_default());
        if self.frame.auth == Auth::Ready && now != Auth::Ready {
            self.navigate(Scope::Drive);
        }
        if now == Auth::Code && self.frame.auth != Auth::Code {
            // Never recycle a form ID (including on overflow).
            self.frame.login_challenge = self.phone_challenge_cursor.checked_add(1).unwrap_or(0);
            if self.frame.login_challenge != 0 {
                self.phone_challenge_cursor = self.frame.login_challenge;
            }
        } else if now != Auth::Code {
            self.frame.login_challenge = 0;
        }
        self.frame.auth = now;
        self.frame.ready = now == Auth::Ready;
        if !self.frame.ready {
            self.frame.catalog_loaded = false;
        }
        self.frame.capabilities = Capabilities::from_wire(&v["capabilities"], self.frame.mode, now);
        self.frame.theme = Theme::from_wire(v["theme"].as_str().unwrap_or_default());
        self.frame.language = Language::from_wire(v["language"].as_str().unwrap_or_default());
        self.frame.usage_bytes = if self.frame.ready {
            v["usageBytes"].as_u64().unwrap_or(0)
        } else {
            0
        };
        if now != Auth::Phone {
            self.frame.qr = None;
        }
    }
    pub(crate) fn navigate(&mut self, scope: Scope) {
        self.frame.recovery = None;
        self.frame.channel_choices = None;
        self.frame.channel_start = 0;
        self.frame.channel_notice = None;
        self.frame.storage_notice = None;
        self.frame.scope = scope;
        self.frame.query.clear();
        self.frame.preview = None;
        self.frame.file_info = None;
        self.frame.category = None;
        self.frame.filters = SearchFilters::default();
        self.frame.sort = if scope == Scope::Recent {
            ViewSort::DateDesc
        } else {
            ViewSort::NameAsc
        };
        self.frame.breadcrumbs = root_crumbs(scope, self.frame.language);
        self.frame.rows.clear();
        self.clear_selection();
    }
    pub(crate) fn search(&mut self, text: String) {
        let text: String = text.chars().filter(|c| !c.is_control()).take(256).collect();
        if text.trim().is_empty() {
            if self.frame.scope == Scope::Search {
                self.navigate(Scope::Drive);
            }
            return;
        }
        if self.frame.scope != Scope::Search {
            self.navigate(Scope::Search);
        }
        self.frame.query = text;
        self.clear_selection();
    }
    pub(crate) fn visit(&mut self, path: &str) {
        self.frame.breadcrumbs = crumbs(self.frame.scope, path, self.frame.language);
        self.frame.preview = None;
        self.frame.file_info = None;
        self.clear_selection();
    }
    pub(crate) fn crumb(&mut self, i: usize) -> Result<(), String> {
        if i >= self.frame.breadcrumbs.len() {
            return Err("This folder is no longer visible".into());
        }
        self.frame.breadcrumbs.truncate(i + 1);
        self.clear_selection();
        Ok(())
    }
    pub(crate) fn select(&mut self, id: &str, toggle: bool, extend: bool) -> Result<(), String> {
        let i = self
            .frame
            .rows
            .iter()
            .position(|f| f.id == id)
            .ok_or("This item is no longer visible")?;
        if extend {
            if !toggle {
                self.selected.clear();
            }
            let origin = self
                .anchor
                .as_deref()
                .and_then(|a| self.frame.rows.iter().position(|f| f.id == a))
                .unwrap_or(i);
            for f in &self.frame.rows[i.min(origin)..=i.max(origin)] {
                if self.selected.len() >= self.selection_limit() {
                    break;
                }
                self.selected.insert(f.id.clone());
            }
        } else {
            if !toggle {
                self.selected.clear();
            }
            if toggle && self.selected.remove(id) {
            } else if self.selected.len() < self.selection_limit() {
                self.selected.insert(id.into());
            }
            self.anchor = Some(id.into());
        }
        self.sync_selected();
        Ok(())
    }
    pub(crate) fn select_all(&mut self) {
        self.selected = self
            .frame
            .rows
            .iter()
            .take(self.selection_limit())
            .map(|r| r.id.clone())
            .collect();
        self.sync_selected();
    }
    fn selection_limit(&self) -> usize {
        if self.frame.mode.is_telegram() {
            100
        } else {
            1000
        }
    }
    pub(crate) fn clear_selection(&mut self) {
        self.selected.clear();
        self.anchor = None;
        self.frame.selected.clear();
    }
    fn sync_selected(&mut self) {
        self.frame.selected = self
            .frame
            .rows
            .iter()
            .filter(|r| self.selected.contains(&r.id))
            .map(|r| r.id.clone())
            .collect();
    }
    pub(crate) fn project(&mut self, files: &[TeleFile], now: u64) -> Result<(), String> {
        let path = self.frame.path().to_owned();
        self.frame.breadcrumbs = crumbs(self.frame.scope, &path, self.frame.language);
        self.frame.rows = if !self.frame.catalog_loaded {
            vec![]
        } else if let Some(scope) = self.frame.scope.view() {
            cat::list_view(
                files,
                ViewOptions {
                    scope,
                    path: &path,
                    query: &self.frame.query,
                    filters: self.frame.filters,
                    category: self.frame.category,
                    sort: self.frame.sort,
                },
                now,
            )
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(Row::from_file)
            .collect()
        } else {
            vec![]
        };
        let visible: HashSet<_> = self.frame.rows.iter().map(|r| r.id.as_str()).collect();
        self.selected.retain(|i| visible.contains(i.as_str()));
        if self
            .anchor
            .as_ref()
            .is_some_and(|id| !visible.contains(id.as_str()))
        {
            self.anchor = None;
        }
        self.sync_selected();
        Ok(())
    }
    pub(crate) fn project_folders(&mut self, files: &[TeleFile]) {
        self.frame.folders = if self.frame.catalog_loaded && self.frame.capabilities.move_items {
            let mut seen = HashSet::new();
            let mut out = files
                .iter()
                .filter(|f| f.is_dir() && f.active() && !f.is_backup())
                .map(Row::from_file)
                .collect::<Vec<_>>();
            out.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.id.cmp(&b.id)));
            out.retain(|r| r.path != "/" && seen.insert(r.path.clone()));
            out
        } else {
            vec![]
        };
    }
}
fn root_crumbs(scope: Scope, l: Language) -> Vec<Crumb> {
    let name = match scope {
        Scope::Drive => l.text("My Drive", "Мой диск"),
        Scope::Recent => l.text("Recent", "Недавние"),
        Scope::Starred => l.text("Starred", "Избранное"),
        Scope::Archived => l.text("Archive", "Архив"),
        Scope::Trash => l.text("Trash", "Корзина"),
        Scope::Backups => l.text("Backups", "Резервные копии"),
        Scope::Search => l.text("Search", "Поиск"),
        Scope::Settings => l.text("Settings", "Настройки"),
    };
    vec![Crumb {
        name: name.into(),
        path: scope.root().into(),
    }]
}
fn crumbs(scope: Scope, path: &str, l: Language) -> Vec<Crumb> {
    let mut crumbs = root_crumbs(scope, l);
    let path = cat::normalize_path(path);
    let root = scope.root();
    if path == root || !cat::within(&path, root) {
        return crumbs;
    }
    let mut walking = if root == "/" {
        String::new()
    } else {
        root.to_owned()
    };
    for n in path[root.len()..].split('/').filter(|s| !s.is_empty()) {
        walking.push('/');
        walking.push_str(n);
        crumbs.push(Crumb {
            name: n.into(),
            path: walking.clone(),
        });
    }
    crumbs
}

#[cfg(test)]
mod tests {
    use super::*;
    fn files() -> Vec<TeleFile> {
        let mut rows = vec![
            cat::folder_record("/", "Документы", "local", 5),
            cat::folder_record("/Документы", "Work", "local", 6),
        ];
        for n in ["a", "b", "c"] {
            let mut item = cat::folder_record("/Документы/Work", n, "local", 7);
            item.set("mime", "text/plain");
            item.set("size", 30);
            rows.push(item);
        }
        rows
    }
    #[test]
    fn breadcrumbs_selection_and_filter_stay_with_the_visible_view() {
        let mut m = Model::new(Mode::Offline);
        m.frame.ready = true;
        m.frame.catalog_loaded = true;
        m.visit("/Документы/Work");
        m.project(&files(), 100).unwrap();
        assert_eq!(m.frame.breadcrumbs[2].path, "/Документы/Work");
        assert_eq!(m.frame.rows.len(), 3);
        let ids = m
            .frame
            .rows
            .iter()
            .map(|f| f.id.clone())
            .collect::<Vec<_>>();
        m.select(&ids[0], false, false).unwrap();
        m.select(&ids[2], false, true).unwrap();
        assert_eq!(m.frame.selected.len(), 3);
        m.crumb(1).unwrap();
        m.project(&files(), 100).unwrap();
        assert!(m.frame.selected.is_empty());
        assert_eq!(m.frame.rows[0].name, "Work");
    }
    #[test]
    fn verified_telegram_drive_supports_both_uploads_but_not_existing_item_edits() {
        let mut model = Model::new(Mode::TelegramWritable);
        model.refresh_state(&serde_json::json!({
            "auth":"ready","capabilities":["create_folder","upload"]
        }));
        let f = &mut model.frame;
        f.busy = false;
        f.catalog_loaded = true;
        assert!(f.permits("upload") && f.can_upload_folder());
        assert!(!f.permits("rename"));
        f.busy = true;
        assert!(!f.can_upload_folder());
        f.busy = false;
        f.scope = Scope::Backups;
        assert!(!f.can_upload_folder());
        f.scope = Scope::Drive;
        f.mode = Mode::TelegramReadOnly;
        assert!(!f.can_upload_folder());
        f.mode = Mode::TelegramWritable;
        f.catalog_loaded = false;
        assert!(!f.can_upload_folder());
    }

    #[test]
    fn signed_storage_id_keeps_write_request_available_without_default_write_access() {
        let id = -1_123_456_789_012i64;
        let summary = StorageSummary::from_native(&serde_json::json!({
            "ready": true, "totalBytes": 0, "fileCount": 0, "folderCount": 0,
            "trashedCount": 0, "channelId": id.to_string()
        }))
        .unwrap();
        assert_eq!(summary.channel_id, Some(id));
        let corrupt = StorageSummary::from_native(&serde_json::json!({
            "ready": true, "totalBytes": 0, "fileCount": 0, "folderCount": 0,
            "trashedCount": 0, "channelId": "not-a-telegram-id"
        }))
        .unwrap();
        assert_eq!(corrupt.channel_id, None);
        let mut model = Model::new(Mode::TelegramReadOnly);
        model.frame.auth = Auth::Ready;
        model.frame.ready = true;
        model.frame.catalog_loaded = true;
        model.frame.busy = false;
        model.frame.storage_summary = Some(summary);
        assert!(model.frame.can_request_native_write());
        assert!(!model.frame.permits("create_folder"));
        model.frame.busy = true;
        assert!(!model.frame.can_request_native_write());
        model.frame.busy = false;
        model.frame.storage_summary = Some(StorageSummary {
            channel_id: None,
            ..summary
        });
        assert!(!model.frame.can_request_native_write());
    }

    #[test]
    fn unknown_caps_and_readonly_actions_are_never_advertised() {
        let v = serde_json::json!({"auth":"ready","capabilities":["write","star","download_path","delete","x"],"theme":"dark","language":"ru","usageBytes":42});
        let mut m = Model::new(Mode::TelegramReadOnly);
        m.refresh_state(&v);
        m.frame.catalog_loaded = true;
        assert!(!m.frame.permits("star") && !m.frame.permits("x") && !m.frame.permits("delete"));
        assert!(m.frame.permits("download"));
        assert_eq!(m.frame.theme, Theme::Dark);
        assert_eq!(m.frame.usage_bytes, 42);
        m.navigate(Scope::Trash);
        assert!(!m.frame.permits("download"));
        assert_eq!(m.frame.breadcrumbs[0].name, "Корзина");
    }
}
