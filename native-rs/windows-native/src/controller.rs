//! The Win32 surface only enqueues commands and polls prepared snapshots. The
//! session, runtime, file data, sorting and all storage/Telegram I/O stay on
//! one background actor. Captured path and data never cross through an HWND.
use crate::backup_runtime::{BackupRuntime, wait_tick};
use crate::file_info_model::{FileInfo, FileInfoIssue, FileInfoReply, project_file_info};
use crate::proxy_config::ProxyRoute;
use crate::state::{
    AccountPresentation, Action, Auth, Language, LoginIssue, LoginStartupCase, Mode, Model,
    Preview, ProxyChange, ProxyFeedback, QrCode, Row, Scope, SearchSuggestions, Snapshot,
};
use crate::state::{DesktopPrefs, StorageSummary, SyncInterval, TransferNotice};
use crate::thumbnail_cache::ThumbnailQueue;
use re_teledrive::native_avatar::CurrentAccount;
use re_teledrive::native_session::{
    LocalFolderImportError, NativeConnectIssue, NativeTelegramSettings, NativeWriteIssue,
    OwnedConnectionRoute, ProfileOpenIssue, Session, TelegramApplication, classify_profile_open,
};
use re_teledrive_catalog::{self as cat, TeleFile};
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::sync::{mpsc, watch};

const QUEUE_LIMIT: usize = 32;
const PROFILE_LOCK_GRACE: Duration = Duration::from_millis(1500);
const PROFILE_LOCK_POLL: Duration = Duration::from_millis(80);
const MAX_LOCAL_BATCH: usize = 1000;
const MAX_LIVE_BATCH: usize = 100;
const MAX_UPLOAD_BATCH: usize = 64;

#[derive(Default)]
struct Mailbox {
    frame: Option<Snapshot>,
    progress: Option<String>,
    completed_io: bool,
    completed_views: usize,
    thumbnails_done: Option<u64>,
}
impl Mailbox {
    fn has_delivery(&self) -> bool {
        self.frame.is_some()
            || self.progress.is_some()
            || self.completed_io
            || self.completed_views != 0
            || self.thumbnails_done.is_some()
    }
}

type MailboxWake = Arc<dyn Fn() + Send + Sync>;
#[derive(Default)]
struct MailSlot {
    pending: Mailbox,
    wake: Option<MailboxWake>,
}
type Shared = Arc<Mutex<MailSlot>>;

fn wake_mailbox(wake: Option<MailboxWake>) {
    if let Some(wake) = wake {
        wake();
    }
}
fn install_mailbox_wake(shared: &Shared, wake: Option<MailboxWake>) {
    let (old, ready) = {
        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
        let ready = if m.pending.has_delivery() {
            wake.clone()
        } else {
            None
        };
        (std::mem::replace(&mut m.wake, wake), ready)
    };
    // Concurrent worker publication cannot slip between observing old mail
    // and installing the callback: both are serialized by the same mutex.
    drop(old);
    wake_mailbox(ready);
}
fn publish(shared: &Shared, frame: Snapshot, completed_io: bool, completed_views: usize) {
    // Move the old frame and callback out. UI notification and potentially
    // expensive old row destruction must never hold the mailbox mutex.
    let (old, wake) = {
        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
        m.pending.progress = None;
        m.pending.completed_io |= completed_io;
        m.pending.completed_views = m.pending.completed_views.saturating_add(completed_views);
        (m.pending.frame.replace(frame), m.wake.clone())
    };
    wake_mailbox(wake);
    drop(old);
}
fn progress(shared: &Shared, text: String) {
    let (old, wake) = {
        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
        (m.pending.progress.replace(text), m.wake.clone())
    };
    wake_mailbox(wake);
    drop(old);
}
fn thumbnails_done(shared: &Shared, serial: u64) {
    let wake = {
        let mut m = shared.lock().unwrap_or_else(|e| e.into_inner());
        m.pending.thumbnails_done = Some(
            m.pending
                .thumbnails_done
                .map_or(serial, |prior| prior.max(serial)),
        );
        m.wake.clone()
    };
    wake_mailbox(wake);
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

const QUICK_RESULTS: usize = 5;

struct QuickRequest {
    serial: u64,
    query: Option<String>,
}
struct QuickOffer {
    request: Arc<QuickRequest>,
    catalog_generation: u64,
    rows: Vec<Row>,
}
type QuickInbox = Arc<Mutex<Option<Arc<QuickOffer>>>>;

// A public Action never supplies an authorization. Only dispatch can convert
// an exact, delivered actor offer into this private one-shot reservation.
enum QueueItem {
    Action(Action),
    CreateFolderAt {
        target: FolderCreateTarget,
        name: String,
    },
    OpenSuggested {
        offer: Arc<QuickOffer>,
        id: String,
        preview: bool,
    },
}
impl QueueItem {
    fn is_io(&self) -> bool {
        match self {
            Self::Action(action) => action.is_io(),
            Self::CreateFolderAt { .. } => true,
            Self::OpenSuggested { preview, .. } => *preview,
        }
    }
}

/// Parent pinned before showing the native name dialog. The fields are not
/// caller-controlled, and the actor must still recheck them before writing.
#[derive(Clone, PartialEq, Eq)]
pub struct FolderCreateTarget {
    mode: Mode,
    path: String,
    id: Option<String>,
}

pub struct Controller {
    snapshot: Snapshot,
    sender: Option<mpsc::Sender<QueueItem>>,
    quick_tx: watch::Sender<Option<Arc<QuickRequest>>>,
    quick_inbox: QuickInbox,
    quick_current: Option<Arc<QuickRequest>>,
    quick_displayed: Option<Arc<QuickOffer>>,
    quick_pending: bool,
    info_request: Option<(u64, String)>,
    stop: watch::Sender<bool>,
    mailbox: Shared,
    worker: Option<JoinHandle<()>>,
    worker_failed: bool,
    pending_io: bool,
    pending_logout: bool,
    pending_views: usize,
    visible_thumbnails: Vec<String>,
    thumbnail_serial: u64,
    pending_thumbnails: bool,
    closing: bool,
}
impl Controller {
    pub fn start(profile: PathBuf, live: bool, writable: bool) -> Result<Self, String> {
        Self::start_worker(profile, live, writable, None)
    }
    #[cfg(windows)]
    pub fn start_login_fixture(profile: PathBuf, case: LoginStartupCase) -> Result<Self, String> {
        Self::start_worker(profile, true, false, Some(case))
    }
    fn start_worker(
        profile: PathBuf,
        live: bool,
        writable: bool,
        fixture: Option<LoginStartupCase>,
    ) -> Result<Self, String> {
        let mode = Mode::from_flags(live, writable)?;
        let (sender, rx) = mpsc::channel(QUEUE_LIMIT);
        let (stop, halt) = watch::channel(false);
        let (quick_tx, quick_rx) = watch::channel(None);
        let quick_inbox = Arc::new(Mutex::new(None));
        let quick_out = Arc::clone(&quick_inbox);
        let mailbox = Arc::new(Mutex::new(MailSlot::default()));
        let out = Arc::clone(&mailbox);
        let worker = thread::Builder::new()
            .name("RE-TeleDrive Session".into())
            .spawn(move || {
                match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(rt) => {
                        if let Some(case) = fixture {
                            rt.block_on(run_login_fixture(case, rx, halt, &out));
                        } else {
                            rt.block_on(run_actor(
                                profile, mode, rx, halt, &out, quick_rx, &quick_out,
                            ));
                        }
                    }
                    Err(_) => {
                        let mut s = Snapshot::starting(mode);
                        s.auth = Auth::Unavailable;
                        s.login_issue =
                            mode.is_telegram().then_some(LoginIssue::ProfileUnavailable);
                        s.busy = false;
                        s.status = "Could not start the storage worker".into();
                        publish(&out, s, true, 0);
                    }
                }
            })
            .map_err(|_| "Could not start the storage worker".to_owned())?;
        Ok(Self {
            snapshot: Snapshot::starting(mode),
            sender: Some(sender),
            quick_tx,
            quick_inbox,
            quick_current: None,
            quick_displayed: None,
            quick_pending: false,
            info_request: None,
            stop,
            mailbox,
            worker: Some(worker),
            worker_failed: false,
            pending_io: true,
            pending_logout: false,
            pending_views: 0,
            visible_thumbnails: Vec::new(),
            thumbnail_serial: 0,
            pending_thumbnails: false,
            closing: false,
        })
    }
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn set_visible_thumbnails(&mut self, ids: Vec<String>) -> bool {
        if self.closing || ids.len() > 12 || ids == self.visible_thumbnails {
            return self.pending_thumbnails;
        }
        let serial = self.thumbnail_serial.saturating_add(1);
        if self.sender.as_ref().is_some_and(|sender| {
            sender
                .try_send(QueueItem::Action(Action::RequestThumbnails {
                    serial,
                    ids: ids.clone(),
                }))
                .is_ok()
        }) {
            self.pending_thumbnails = !ids.is_empty();
            self.visible_thumbnails = ids;
            self.thumbnail_serial = serial;
        }
        self.pending_thumbnails
    }
    /// Send only the most recent draft through a dedicated actor lane.
    /// Neither a committed view nor storage progress is touched by typing.
    pub fn request_search_suggestions(&mut self, serial: u64, query: Option<String>) -> bool {
        if self.closing
            || self
                .quick_current
                .as_ref()
                .is_some_and(|q| q.serial >= serial)
        {
            return false;
        }
        let query = query
            .map(|text| {
                text.chars()
                    .filter(|c| !c.is_control())
                    .take(256)
                    .collect::<String>()
            })
            .filter(|text| !text.trim().is_empty());
        let request = Arc::new(QuickRequest { serial, query });
        if self.quick_tx.send(Some(Arc::clone(&request))).is_err() {
            return false;
        }
        self.quick_pending = request.query.is_some();
        self.quick_current = Some(request);
        self.quick_displayed = None;
        true
    }

    /// Independent result polling: the actor replaces, rather than queues,
    /// a result. A late result for an old draft is never delivered.
    pub fn take_search_suggestions(&mut self) -> Option<SearchSuggestions> {
        let offer = self.quick_inbox.try_lock().ok()?.take()?;
        let current = self.quick_current.as_ref()?;
        if self.closing || !Arc::ptr_eq(current, &offer.request) || current.query.is_none() {
            return None;
        }
        self.quick_pending = false;
        let result = SearchSuggestions {
            serial: current.serial,
            rows: offer.rows.clone(),
        };
        self.quick_displayed = Some(offer);
        Some(result)
    }

    pub fn capture_folder_create_target(&self) -> Result<FolderCreateTarget, String> {
        let frame = &self.snapshot;
        folder_creation_allowed(frame)?;
        let path = cat::normalize_path(frame.path());
        let id = if path == "/" {
            None
        } else {
            Some(
                frame
                    .folders
                    .iter()
                    .find(|row| row.path == path)
                    .map(|row| row.id.clone())
                    .ok_or_else(|| folder_target_changed(frame.language).to_owned())?,
            )
        };
        Ok(FolderCreateTarget {
            mode: frame.mode,
            path,
            id,
        })
    }

    pub fn dispatch_folder_create_at(
        &mut self,
        target: FolderCreateTarget,
        name: String,
    ) -> Result<(), String> {
        if self.capture_folder_create_target()? != target {
            return Err(folder_target_changed(self.snapshot.language).into());
        }
        self.enqueue(QueueItem::CreateFolderAt { target, name })
    }

    pub fn dispatch(&mut self, action: Action) -> Result<(), String> {
        if matches!(action, Action::Backup(crate::state::BackupRequest::Cancel))
            && let Some(cancel) = &self.snapshot.backup.cancel
        {
            cancel.store(true, std::sync::atomic::Ordering::Release);
        }
        if self.closing {
            return Err("RE-TeleDrive is closing".into());
        }
        if let Action::InspectFileInfo { id, serial } = &action {
            let l = self.snapshot.language;
            if !self.snapshot.ready || !self.snapshot.catalog_loaded {
                return Err(l
                    .text(
                        "Information is not available until the catalog is loaded.",
                        "Сведения недоступны, пока каталог не загружен.",
                    )
                    .into());
            }
            if *serial == 0 || id.is_empty() || id.len() > 4096 || self.snapshot.row(id).is_none() {
                return Err(l
                    .text(
                        "This item is no longer visible.",
                        "Этот элемент больше не виден.",
                    )
                    .into());
            }
        }
        if matches!(&action, Action::PrepareRemoteWrites)
            && !self.snapshot.can_request_native_write()
        {
            return Err(native_write_feedback(
                self.snapshot.language,
                NativeWriteIssue::Unavailable,
            )
            .into());
        }
        if matches!(&action, Action::LoginCode(_)) {
            // A form must attach the generation for which it accepted input.
            return Err("The verification form must be opened again".into());
        }
        if let Action::VerifyPhoneCode { challenge, .. } | Action::ChangePhone { challenge } =
            &action
            && !self.snapshot.current_phone_challenge(*challenge)
        {
            return Err("This verification attempt has ended".into());
        }
        let action = if let Action::Open(id) = action {
            match self.snapshot.row(&id) {
                Some(f) if f.is_dir => Action::Open(id),
                Some(_) if self.snapshot.permits("preview") => Action::Preview(id),
                Some(_) => return Err("Preview unavailable; use Download".into()),
                None => return Err("This item is no longer visible".into()),
            }
        } else {
            action
        };
        let queued = match action {
            Action::CreateFolder(name) => QueueItem::CreateFolderAt {
                target: self.capture_folder_create_target()?,
                name,
            },
            Action::OpenSearchSuggestion { serial, id } => {
                let locale = self.snapshot.language;
                let stale = || no_suggestion(locale);
                let offer = self
                    .quick_displayed
                    .as_ref()
                    .filter(|offer| {
                        offer.request.serial == serial
                            && self
                                .quick_current
                                .as_ref()
                                .is_some_and(|q| Arc::ptr_eq(q, &offer.request))
                            && can_suggest(&self.snapshot)
                    })
                    .ok_or_else(stale)?;
                let row = offer
                    .rows
                    .iter()
                    .find(|row| row.id == id)
                    .ok_or_else(stale)?;
                if !row.is_dir && !self.snapshot.capabilities.preview {
                    return Err(stale());
                }
                QueueItem::OpenSuggested {
                    preview: !row.is_dir,
                    offer: Arc::clone(offer),
                    id,
                }
            }
            action => QueueItem::Action(action),
        };
        self.enqueue(queued)
    }

    fn enqueue(&mut self, queued: QueueItem) -> Result<(), String> {
        if self.closing {
            return Err("RE-TeleDrive is closing".into());
        }
        let proxy_change = matches!(&queued, QueueItem::Action(Action::SetProxy(_)));
        let logout = matches!(&queued, QueueItem::Action(Action::Logout));
        let clear_info = !matches!(&queued, QueueItem::Action(Action::RequestThumbnails { .. }));
        let info_request = match &queued {
            QueueItem::Action(Action::InspectFileInfo { serial, id }) => {
                Some((*serial, id.clone()))
            }
            _ => None,
        };
        let used_offer = matches!(&queued, QueueItem::OpenSuggested { .. });
        let io = queued.is_io();
        if io && self.pending_io {
            return Err("Another storage operation is still running".into());
        }
        self.sender
            .as_ref()
            .ok_or("Storage worker is not available")?
            .try_send(queued)
            .map_err(|e| match e {
                mpsc::error::TrySendError::Full(_) => "Storage worker queue is full".to_owned(),
                mpsc::error::TrySendError::Closed(_) => {
                    "Storage worker is not available".to_owned()
                }
            })?;
        if used_offer {
            self.quick_displayed = None;
        }
        if clear_info {
            self.info_request = info_request;
            self.snapshot.file_info = None;
        }
        if logout {
            self.pending_logout = true;
            self.snapshot.account = None;
        }
        if io {
            self.pending_io = true;
            self.snapshot.busy = true;
            self.snapshot.status = self
                .snapshot
                .language
                .text("Working…", "Выполняется…")
                .into();
            if proxy_change {
                self.snapshot.proxy.feedback = None;
            }
        } else {
            self.pending_views = self.pending_views.saturating_add(1);
        }
        Ok(())
    }
    /// True while another paint pulse will be needed, even when no disk task is busy.
    pub fn has_pending(&self) -> bool {
        if self.closing {
            !self.shutdown_ready()
        } else {
            self.pending_io
                || self.pending_views > 0
                || self.pending_thumbnails
                || self.quick_pending
                || self.snapshot.backup.running
        }
    }
    /// Optional nonblocking notification for the host's wait set. The wake
    /// may run on either thread, repeats are harmless, and an already taken
    /// worker callback may run after replacement or clearing. It must not
    /// block or unwind; use a coalescing signal and keep fallback polling.
    /// The callback carries no capabilities or payload; poll remains the
    /// only way to receive and apply the actor's mailbox.
    pub fn set_mailbox_wake(&self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        install_mailbox_wake(&self.mailbox, wake);
    }

    /// Synchronous and nonblocking: call after a wake or a fallback pulse.
    pub fn poll(&mut self) -> bool {
        // A just-finished worker may have published after an earlier mailbox
        // read. Sample termination first so its final diagnostics are drained.
        let worker_finished = self.worker.as_ref().is_some_and(JoinHandle::is_finished);
        let update = self
            .mailbox
            .try_lock()
            .ok()
            .map(|mut m| std::mem::take(&mut m.pending));
        let mailbox_read = update.is_some();
        let mut change = false;
        if let Some(Mailbox {
            frame,
            progress,
            completed_io,
            completed_views,
            thumbnails_done,
        }) = update
        {
            let suppress_account = self.pending_logout || self.closing;
            if completed_io {
                self.pending_io = false;
                self.pending_logout = false;
            }
            self.pending_views = self.pending_views.saturating_sub(completed_views);
            if thumbnails_done == Some(self.thumbnail_serial) {
                self.pending_thumbnails = false;
            }
            if let Some(mut frame) = frame {
                // An older actor reply may already have been published before
                // the UI's newer navigation reached the worker. Never adopt it
                // once the requesting view/action has been superseded locally.
                if !frame.file_info.as_ref().is_some_and(|reply| {
                    self.info_request
                        .as_ref()
                        .is_some_and(|(serial, id)| *serial == reply.serial && id == &reply.id)
                }) {
                    frame.file_info = None;
                }
                // A photo delivered just before the actor services an accepted
                // logout must not reappear in the already-cleared native UI.
                if suppress_account {
                    frame.account = None;
                }
                self.snapshot = frame;
                change = true;
            }
            if let Some(text) = progress {
                self.snapshot.status = text;
                change = true;
            }
            if self.closing {
                let closed = self
                    .snapshot
                    .language
                    .text("Closing storage…", "Закрывается хранилище…");
                if self.snapshot.status != closed {
                    self.snapshot.status = closed.into();
                    change = true;
                }
            }
            let busy = self.pending_io || self.closing;
            if self.snapshot.busy != busy {
                self.snapshot.busy = busy;
                change = true;
            }
        }
        if worker_finished && mailbox_read {
            let panicked = self.worker.take().is_some_and(|w| w.join().is_err());
            self.sender = None;
            self.snapshot.login_recovery = false;
            self.snapshot.file_info = None;
            self.snapshot.account = None;
            self.info_request = None;
            self.pending_logout = false;
            self.pending_views = 0;
            self.pending_thumbnails = false;
            self.quick_pending = false;
            self.quick_displayed = None;
            if !self.closing && (panicked || self.snapshot.auth != Auth::Unavailable) {
                self.worker_failed = true;
                self.snapshot.auth = Auth::Unavailable;
                self.snapshot.login_challenge = 0;
                self.snapshot.login_issue = self
                    .snapshot
                    .mode
                    .is_telegram()
                    .then_some(LoginIssue::ProfileUnavailable);
                self.snapshot.ready = false;
                self.snapshot.catalog_loaded = false;
                self.snapshot.capabilities = Default::default();
                self.snapshot.rows.clear();
                self.snapshot.selected.clear();
                self.snapshot.folders.clear();
                self.snapshot.preview = None;
                self.snapshot.qr = None;
                self.snapshot.status = self
                    .snapshot
                    .language
                    .text("The storage worker stopped", "Модуль хранилища остановился")
                    .into();
                self.snapshot.busy = false;
                self.pending_io = false;
                change = true;
            }
        }
        change
    }
    /// Stop admitting commands. An already executing write finishes normally
    /// (or reports uncertainty); don't block the window waiting for it.
    pub fn request_shutdown(&mut self) {
        if !self.closing {
            self.closing = true;
            self.sender = None;
            self.quick_pending = false;
            self.quick_displayed = None;
            self.quick_current = None;
            self.quick_tx.send_replace(None);
            self.snapshot.file_info = None;
            self.snapshot.account = None;
            self.info_request = None;
            self.stop.send_replace(true);
            self.snapshot.status = self
                .snapshot
                .language
                .text("Closing storage…", "Закрывается хранилище…")
                .into();
            self.snapshot.busy = true;
        }
    }
    /// The worker ended unexpectedly and the controller reported it. Normal
    /// window shutdown and expected login recovery/profile errors are excluded.
    pub fn worker_failed(&self) -> bool {
        self.worker_failed
    }

    pub fn shutdown_ready(&self) -> bool {
        self.worker.as_ref().is_none_or(JoinHandle::is_finished)
    }
}
impl Drop for Controller {
    fn drop(&mut self) {
        self.request_shutdown();
    }
}

async fn sync_catalog(session: &mut Session, m: &mut Model) -> Result<(), String> {
    m.frame.catalog_loaded = false;
    session
        .command(json!({"action":"sync"}))
        .await
        .map_err(|_| "Could not read the complete catalog; no changes were made".to_owned())?;
    m.frame.catalog_loaded = true;
    if m.frame.mode.is_telegram() {
        storage_summary(session, m).await;
        // Verification is read-only. Failure must not hide a readable drive.
        // The Create menu can retry and report the specific verification error.
        if !session.native_write_enabled() && verify_drive(session, &m.frame).await.is_ok() {
            state(session, m).await?;
        }
    }
    Ok(())
}
async fn state(session: &mut Session, m: &mut Model) -> Result<(), String> {
    let v = session
        .command(json!({"action":"state"}))
        .await
        .map_err(|_| "Could not read the private profile".to_owned())?;
    if m.frame.mode.is_telegram() {
        m.frame.mode = if session.native_write_enabled() {
            Mode::TelegramWritable
        } else {
            Mode::TelegramReadOnly
        };
    }
    m.refresh_state(&v);
    if !m.frame.ready {
        m.frame.storage_summary = None;
    }
    let (issue, attempt) = session.native_login_outcome();
    m.frame.login_issue = issue.map(login_issue);
    m.frame.login_attempt = attempt;
    if m.frame.auth == Auth::Unavailable {
        // The native recovery view holds the exclusive profile but exposes
        // no catalog/read/write commands to the client.
        return Ok(());
    }
    let prefs = session
        .command(json!({"action":"windows_settings"}))
        .await
        .map_err(|_| "Could not read native preferences".to_owned())?;
    m.frame.sync_interval = prefs["syncIntervalMs"]
        .as_u64()
        .and_then(SyncInterval::from_millis)
        .unwrap_or_default();
    m.frame.desktop = DesktopPrefs {
        start_minimized: prefs["startMinimizedToTray"].as_bool().unwrap_or(false),
        notifications_enabled: prefs["notificationsEnabled"].as_bool().unwrap_or(true),
        notifications_background_only: prefs["notificationsBackgroundOnly"]
            .as_bool()
            .unwrap_or(true),
    };
    if m.frame.scope == Scope::Settings {
        storage_summary(session, m).await;
    }
    Ok(())
}
async fn storage_summary(session: &mut Session, m: &mut Model) {
    m.frame.storage_summary = if m.frame.ready {
        session
            .command(json!({"action":"windows_storage_summary"}))
            .await
            .ok()
            .and_then(|value| StorageSummary::from_native(&value))
    } else {
        None
    };
}

#[derive(Default)]
struct SyncClock {
    interval: Option<Duration>,
    next: Option<tokio::time::Instant>,
}
impl SyncClock {
    fn configure(&mut self, frame: &Snapshot, now: tokio::time::Instant) {
        let interval = if frame.mode.is_telegram() && frame.auth == Auth::Ready && frame.ready {
            frame.sync_interval.delay()
        } else {
            None
        };
        if self.interval != interval {
            self.interval = interval;
            self.next = interval.map(|delay| now + delay);
        }
    }

    fn ran(&mut self, now: tokio::time::Instant, successful: bool) {
        self.next = self.interval.map(|delay| {
            // A transient service failure must not become a rapid retry loop.
            now + if successful {
                delay
            } else {
                delay.max(Duration::from_secs(90))
            }
        });
    }
}
async fn wait_for_sync(next: Option<tokio::time::Instant>) {
    if let Some(next) = next {
        tokio::time::sleep_until(next).await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn startup_language() -> Language {
    #[cfg(windows)]
    {
        // The lock may prevent opening preferences. Use the Windows user UI
        // language without opening another profile file or revealing a path.
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetUserDefaultUILanguage() -> u16;
        }
        // Microsoft LANGID uses the low ten bits for the primary language.
        const PRIMARY_LANGUAGE_MASK: u16 = 0x03ff;
        const LANG_RUSSIAN: u16 = 0x19;
        if unsafe { GetUserDefaultUILanguage() } & PRIMARY_LANGUAGE_MASK == LANG_RUSSIAN {
            return Language::Russian;
        }
    }
    Language::English
}
fn startup_failure(l: Language, issue: ProfileOpenIssue) -> &'static str {
    match issue {
        ProfileOpenIssue::InUse=>l.text("Profile already in use. Close the other RE-TeleDrive window and reopen.", "Профиль уже используется. Закройте другое окно RE-TeleDrive и откройте приложение снова."),
        ProfileOpenIssue::AccessDenied=>l.text("Access to the private profile was denied. Nothing was deleted.", "Нет доступа к локальному профилю. Ничего не удалено."),
        ProfileOpenIssue::InvalidMetadata=>l.text("Profile catalog or settings could not be read. Nothing was reset.", "Не удалось прочитать каталог или настройки профиля. Данные не сброшены."),
        ProfileOpenIssue::Unavailable=>l.text("Could not open the selected private profile.", "Не удалось открыть выбранный локальный профиль."),
    }
}

async fn open_profile(
    profile: &std::path::Path,
    mode: Mode,
    stop: &mut watch::Receiver<bool>,
    out: &Shared,
    language: Language,
) -> Option<Result<(Session, Option<ProxyRoute>), ProfileOpenIssue>> {
    let mut wait_until = None;
    loop {
        if *stop.borrow() {
            return None;
        }
        let mut loaded = None;
        let attempt = Session::open_native_login(
            profile.to_path_buf(),
            mode.is_telegram(),
            mode == Mode::TelegramWritable,
            |locked_profile| select_login(locked_profile, &mut loaded),
        );
        let result = tokio::select! {biased;_=stop.changed()=>return None,r=attempt=>r};
        match result {
            Ok(session) => return Some(Ok((session, loaded))),
            Err(e) => {
                let issue = classify_profile_open(e.as_ref());
                if issue != ProfileOpenIssue::InUse {
                    return Some(Err(issue));
                }
                let until = *wait_until.get_or_insert_with(|| {
                    progress(
                        out,
                        language
                            .text(
                                "Waiting for the other window to release this profile…",
                                "Ожидание освобождения профиля другим окном…",
                            )
                            .into(),
                    );
                    tokio::time::Instant::now() + PROFILE_LOCK_GRACE
                });
                let now = tokio::time::Instant::now();
                if now >= until {
                    return Some(Err(issue));
                }
                tokio::select! {biased;_=stop.changed()=>return None,_=tokio::time::sleep_until((now+PROFILE_LOCK_POLL).min(until))=>{}}
            }
        }
    }
}
fn login_issue(issue: NativeConnectIssue) -> LoginIssue {
    match issue {
        NativeConnectIssue::MissingConfiguration => LoginIssue::MissingConfiguration,
        NativeConnectIssue::InvalidConfiguration => LoginIssue::InvalidConfiguration,
        NativeConnectIssue::ConfigurationUnavailable => LoginIssue::ConfigurationUnavailable,
        NativeConnectIssue::RouteUnavailable => LoginIssue::RouteUnavailable,
        NativeConnectIssue::SessionUnavailable => LoginIssue::SessionUnavailable,
        NativeConnectIssue::ApplicationRejected => LoginIssue::ApplicationRejected,
        NativeConnectIssue::ConnectionUnavailable => LoginIssue::ConnectionUnavailable,
    }
}

fn select_login(
    path: &std::path::Path,
    loaded: &mut Option<ProxyRoute>,
) -> Result<NativeTelegramSettings, NativeConnectIssue> {
    let route = ProxyRoute::load(path).map_err(|_| NativeConnectIssue::RouteUnavailable)?;
    let (selected, connector): (_, Option<Arc<dyn re_teledrive::native_session::Connector>>) =
        match &route {
            ProxyRoute::Environment => (OwnedConnectionRoute::Environment, None),
            ProxyRoute::Direct => (OwnedConnectionRoute::Direct, None),
            // Custom connectors take precedence in the host; never consult legacy environment settings.
            ProxyRoute::Custom(endpoint) => (
                OwnedConnectionRoute::Direct,
                Some(Arc::new(endpoint.clone())),
            ),
        };
    *loaded = Some(route);
    let application = crate::telegram_setup::load(path)?;
    Ok(NativeTelegramSettings {
        connector,
        route: selected,
        application,
    })
}

fn login_proxy_state(frame: &mut Snapshot, route: Option<ProxyRoute>) {
    if !frame.mode.is_telegram() {
        return;
    }
    frame.proxy.editable = route.is_some();
    frame.proxy.saved = route;
    frame.proxy.feedback = match frame.login_issue {
        Some(LoginIssue::RouteUnavailable) => Some(ProxyFeedback::Unreadable),
        Some(LoginIssue::ConnectionUnavailable) => Some(ProxyFeedback::NoConnection),
        _ => None,
    };
    if matches!(frame.auth, Auth::Ready | Auth::Phone) {
        frame.proxy.running = frame.proxy.saved.clone();
    }
}

// This packaged fixture is never an SDK, credential-store, or profile
// emulation. It only injects closed outcomes and uses the real UI actor queue
// and paint paths. Main admits it on specially named disposable local roots.
async fn run_login_fixture(
    case: LoginStartupCase,
    mut rx: mpsc::Receiver<QueueItem>,
    mut stop: watch::Receiver<bool>,
    out: &Shared,
) {
    let mut m = Model::new(Mode::TelegramReadOnly);
    m.frame.language = startup_language();
    m.frame.login_recovery = true;
    let settle = |m: &mut Model| {
        let (issue, auth) = match case {
            LoginStartupCase::MissingConfigFresh => {
                (Some(LoginIssue::MissingConfiguration), Auth::Unavailable)
            }
            LoginStartupCase::InvalidConfigExistingLocal => {
                (Some(LoginIssue::InvalidConfiguration), Auth::Unavailable)
            }
            LoginStartupCase::TransportFailureRetry => {
                (Some(LoginIssue::ConnectionUnavailable), Auth::Unavailable)
            }
            LoginStartupCase::PhoneReady | LoginStartupCase::PhoneReadyDark => (None, Auth::Phone),
        };
        m.refresh_state(&json!({"auth":auth.as_str(),"mode":"telegram","language":m.frame.language.as_str(),
            "theme": if case == LoginStartupCase::PhoneReady { "light" } else { "dark" }, "capabilities":if auth == Auth::Phone { vec!["login_qr"] } else { vec![] }}));
        m.frame.login_issue = issue;
        m.frame.busy = false;
        m.frame.status = ready_text(m);
        publish(out, m.frame.clone(), true, 0);
    };
    if matches!(
        case,
        LoginStartupCase::TransportFailureRetry
            | LoginStartupCase::PhoneReady
            | LoginStartupCase::PhoneReadyDark
    ) {
        m.frame.login_attempt = 1;
    }
    settle(&mut m);
    loop {
        match tokio::select! { biased; _=stop.changed()=>None, value=rx.recv()=>value } {
            None => return,
            Some(QueueItem::Action(Action::RetryTelegram))
                if case == LoginStartupCase::TransportFailureRetry =>
            {
                m.frame.login_attempt += 1;
                m.frame.auth = Auth::Starting;
                m.frame.login_issue = None;
                m.frame.busy = true;
                publish(out, m.frame.clone(), false, 0);
                tokio::select! { biased; _=stop.changed()=>return, _=tokio::time::sleep(Duration::from_millis(250))=>{} }
                settle(&mut m);
            }
            Some(QueueItem::Action(Action::LoginPhone(number)))
                if case.is_phone_trial() && m.frame.auth == Auth::Phone =>
            {
                // These exact hypothetical numbers are accepted by this
                // guarded local UI fixture, never dialed or sent to Telegram.
                let expected = match m.frame.login_attempt {
                    1 => "+12025550107",
                    2 => "+12025550108",
                    _ => "",
                };
                if expected.is_empty() || number != expected {
                    m.frame.status =
                        "The isolated phone input did not match the normalized fixture".into();
                } else {
                    m.frame.login_attempt += 1;
                    m.refresh_state(&json!({
                        "auth":"code", "theme":m.frame.theme.as_str(), "language":m.frame.language.as_str(),
                        "mode":"telegram", "capabilities":[],
                    }));
                    m.frame.status = ready_text(&m);
                }
                m.frame.busy = false;
                publish(out, m.frame.clone(), true, 0);
            }
            Some(QueueItem::Action(Action::ChangePhone { challenge }))
                if case.is_phone_trial() && m.frame.current_phone_challenge(challenge) =>
            {
                settle(&mut m);
            }
            _ => publish(out, m.frame.clone(), true, 0),
        }
    }
}

async fn change_proxy(
    profile: &std::path::Path,
    m: &mut Model,
    change: ProxyChange,
) -> Result<(), ProxyFeedback> {
    if !m.frame.mode.is_telegram() || !m.frame.proxy.editable {
        return Err(ProxyFeedback::BadRoute);
    }
    let failed = m.failed_proxy.take();
    m.frame.proxy.latency = None;
    let mut latency = None;
    let route = match change {
        ProxyChange::SaveFailedCandidate
            if m.frame.proxy.feedback == Some(ProxyFeedback::ProbeFailed) =>
        {
            ProxyRoute::Custom(failed.ok_or(ProxyFeedback::BadRoute)?)
        }
        ProxyChange::SaveFailedCandidate => return Err(ProxyFeedback::BadRoute),
        ProxyChange::Direct => ProxyRoute::Direct,
        ProxyChange::TestAndSave(endpoint) => {
            let Ok(elapsed) = crate::proxy_probe::probe(&endpoint).await else {
                m.failed_proxy = Some(endpoint);
                return Err(ProxyFeedback::ProbeFailed);
            };
            latency = Some(elapsed);
            ProxyRoute::Custom(endpoint)
        }
    };
    let saved = route.clone();
    let target = profile.to_path_buf();
    tokio::task::spawn_blocking(move || saved.save(&target))
        .await
        .map_err(|_| ProxyFeedback::SaveFailed)?
        .map_err(|_| ProxyFeedback::SaveFailed)?;
    m.frame.proxy.saved = Some(route);
    m.frame.proxy.latency = latency;
    Ok(())
}
const CURRENT_ACCOUNT_LIMIT: Duration = Duration::from_secs(9);
type CurrentAccountFuture =
    std::pin::Pin<Box<dyn std::future::Future<Output = Option<CurrentAccount>> + Send>>;

#[derive(Default)]
struct CurrentAccountFlow {
    attempted: bool,
    pending: Option<CurrentAccountFuture>,
}
impl CurrentAccountFlow {
    fn reconcile(&mut self, session: &Session, frame: &mut Snapshot) {
        if !frame.ready || frame.auth != Auth::Ready || !frame.mode.is_telegram() {
            self.reset();
            frame.account = None;
            return;
        }
        if frame
            .account
            .as_ref()
            .is_some_and(|account| !session.current_account_matches(&account.0))
        {
            self.reset();
            frame.account = None;
        }
        self.arm(|| {
            let read = session.current_account_read()?;
            Some(Box::pin(async move {
                tokio::time::timeout(CURRENT_ACCOUNT_LIMIT, read.fetch())
                    .await
                    .ok()
                    .flatten()
            }))
        });
    }

    fn arm(&mut self, make: impl FnOnce() -> Option<CurrentAccountFuture>) {
        if !self.attempted {
            self.attempted = true;
            self.pending = make();
        }
    }

    async fn result(&mut self) -> Option<CurrentAccount> {
        let Some(job) = self.pending.as_mut() else {
            return std::future::pending().await;
        };
        let value = job.as_mut().await;
        self.pending = None;
        value
    }

    fn reset(&mut self) {
        self.pending = None;
        self.attempted = false;
    }

    fn logout(&mut self, frame: &mut Snapshot) {
        frame.account = None;
        self.pending = None;
        // Failing/canceling sign-out does not initiate another network read
        // unless a subsequent ready authorization is actually established.
        self.attempted = true;
    }
}

async fn run_actor(
    profile: PathBuf,
    mode: Mode,
    mut rx: mpsc::Receiver<QueueItem>,
    mut stop: watch::Receiver<bool>,
    out: &Shared,
    mut quick_rx: watch::Receiver<Option<Arc<QuickRequest>>>,
    quick_out: &QuickInbox,
) {
    let mut m = Model::new(mode);
    let language = startup_language();
    let (mut session, loaded_route) =
        match open_profile(&profile, mode, &mut stop, out, language).await {
            Some(Ok(opened)) => opened,
            None => return,
            Some(Err(issue)) => {
                m.frame.language = language;
                m.frame.status = startup_failure(language, issue).into();
                m.frame.auth = Auth::Unavailable;
                m.frame.login_issue = mode.is_telegram().then_some(LoginIssue::ProfileUnavailable);
                m.frame.busy = false;
                publish(out, m.frame, true, 0);
                return;
            }
        };
    m.frame.login_recovery = mode.is_telegram();
    let boot = async {
        state(&mut session, &mut m).await?;
        if m.frame.ready {
            if mode.is_telegram() {
                sync_catalog(&mut session, &mut m).await?
            } else {
                m.frame.catalog_loaded = true;
            }
        }
        Ok::<_, String>(())
    };
    let result = tokio::select! {biased;_=stop.changed()=>return,r=boot=>r};
    login_proxy_state(&mut m.frame, loaded_route);
    let mut backup = BackupRuntime::open(profile.clone()).await;
    m.frame.backup = backup.snapshot.clone();
    m.frame.busy = false;
    m.frame.status = result.err().unwrap_or_else(|| ready_text(&m));
    let _ = m.project(session.files(), now());
    m.project_folders(session.files());
    publish(out, m.frame.clone(), true, 0);
    let mut deferred = None;
    let mut sync = SyncClock::default();
    let mut quick_catalog = QuickCatalog::default();
    let mut thumbnails = ThumbnailQueue::default();
    let mut thumbnail_serial = 0;
    let mut native_write = NativeWriteFlow::default();
    let mut self_account = CurrentAccountFlow::default();
    // Initial catalog publication above never waits on optional identity/photo.
    while !*stop.borrow() {
        self_account.reconcile(&session, &mut m.frame);
        sync.configure(&m.frame, tokio::time::Instant::now());
        let backup_delay = backup.delay();
        let next = if let Some(a) = deferred.take() {
            Some(a)
        } else {
            tokio::select! {
                biased;
                _=stop.changed()=>break,
                a=rx.recv()=>a,
                result=backup.completed()=>{
                    backup.finished(result,&mut session).await;
                    if backup.snapshot.view.as_ref().is_some_and(|v|v.mirror_channel.is_some()) {
                        storage_summary(&mut session,&mut m).await;
                        m.project_folders(session.files());
                        quick_catalog.invalidate();
                        if m.project(session.files(),now()).is_err() { m.frame.rows.clear(); }
                    }
                    m.frame.backup = backup.snapshot.clone();
                    publish(out, m.frame.clone(), false, 0);
                    continue;
                },
                _=wait_tick(backup_delay)=>{
                    if backup.tick() {
                        m.frame.backup = backup.snapshot.clone();
                        publish(out, m.frame.clone(), false, 0);
                    }
                    continue;
                },
                _=wait_for_sync(sync.next)=>{
                    let previous_catalog = m.frame.catalog_loaded;
                    m.frame.file_info = None;
                    let result = tokio::select! {
                        biased;
                        _=stop.changed()=>break,
                        r=sync_catalog(&mut session, &mut m)=>r,
                    };
                    sync.ran(tokio::time::Instant::now(), result.is_ok());
                    if result.is_err() {
                        m.frame.catalog_loaded = previous_catalog;
                    }
                    let _ = state(&mut session, &mut m).await;
                    quick_catalog.invalidate();
                    m.frame.status = result.err().unwrap_or_else(|| ready_text(&m));
                    m.project_folders(session.files());
                    if m.project(session.files(), now()).is_err() {
                        m.frame.rows.clear();
                        m.clear_selection();
                    }
                    self_account.reconcile(&session, &mut m.frame);
                    publish(out, m.frame.clone(), false, 0);
                    continue;
                },
                changed=quick_rx.changed()=>{
                    if changed.is_err() { break; }
                    // Never hold the watch lock across ranking or allocation.
                    let request = quick_rx.borrow_and_update().clone();
                    if let Some(request) = request && let Some(query) = request.query.as_deref() {
                        let rows = if can_suggest(&m.frame) {
                            quick_catalog.rows(session.files(), query)
                        } else { Vec::new() };
                        let offer = Arc::new(QuickOffer { request, rows, catalog_generation: quick_catalog.generation });
                        let previous = quick_out.lock().unwrap_or_else(|p| p.into_inner()).replace(offer);
                        drop(previous);
                    } else {
                        // Empty drafts free the rank projection without
                        // revoking an independently queued, reserved click.
                        quick_catalog.ranking = None;
                        let previous = quick_out.lock().unwrap_or_else(|p| p.into_inner()).take();
                        drop(previous);
                    }
                    continue;
                },
                result=self_account.result()=>{
                    if let Some(account) = result {
                        // App verifies both the exact current transport's weak
                        // pointer and the authorization scope before adoption.
                        if m.frame.ready && m.frame.auth == Auth::Ready && session.current_account_matches(&account) {
                            m.frame.account = Some(AccountPresentation(Arc::new(account)));
                            publish(out, m.frame.clone(), false, 0);
                        } else {
                            // A genuine authorization change may have happened
                            // while this result was pending. Only it may rearm.
                            self_account.reset();
                        }
                    }
                    // Missing/unreadable identity or a valid account without
                    // a photo are terminal for the current ready authorization.
                    continue;
                },
                _=std::future::ready(()), if thumbnails.has_pending()=>{
                    if let Some(id) = thumbnails.next() {
                        let thumb = tokio::select! {
                            biased;
                            _=stop.changed()=>break,
                            ready=session.thumbnail(&id)=>ready,
                        };
                        if let Some(next) = thumbnails.insert(id, thumb) {
                            m.frame.thumbnails = next;
                            publish(out, m.frame.clone(), false, 0);
                        }
                    }
                    if !thumbnails.has_pending() {
                        thumbnails_done(out, thumbnail_serial);
                    }
                    continue;
                }
            }
        };
        let Some(item) = next else {
            break;
        };
        if *stop.borrow() {
            break;
        }
        if matches!(&item, QueueItem::Action(Action::Logout)) {
            self_account.logout(&mut m.frame);
        }
        if !matches!(&item, QueueItem::Action(Action::RequestThumbnails { .. })) {
            m.frame.file_info = None;
        }
        let (mut action, folder_target) = match item {
            QueueItem::OpenSuggested { offer, id, preview } => {
                let result =
                    open_suggestion(&offer, &id, &mut session, &mut m, quick_catalog.generation)
                        .await;
                if preview {
                    // Session::preview can reload an offline catalog.
                    quick_catalog.invalidate();
                }
                match result {
                    Ok(true) => {
                        m.frame.status = ready_text(&m);
                        if let Err(error) = m.project(session.files(), now()) {
                            m.frame.rows.clear();
                            m.clear_selection();
                            m.frame.status = error;
                        }
                    }
                    Ok(false) => {
                        m.frame.status = m
                            .frame
                            .language
                            .text("Preview ready", "Предпросмотр готов")
                            .into()
                    }
                    Err(error) => m.frame.status = error,
                }
                m.frame.busy = false;
                publish(out, m.frame.clone(), preview, usize::from(!preview));
                continue;
            }
            QueueItem::Action(action) => (action, None),
            QueueItem::CreateFolderAt { target, name } => {
                (Action::CreateFolder(name), Some(target))
            }
        };
        action = match action {
            Action::InspectFileInfo { id, serial } => {
                let result = inspect_file_info(&m.frame, session.files(), &id);
                m.frame.file_info = Some(FileInfoReply { id, serial, result });
                // Local metadata projection only: no ready/busy change or
                // Session command, detail request, refresh, preview, or I/O.
                publish(out, m.frame.clone(), false, 1);
                continue;
            }
            Action::RetryTelegram | Action::ConfigureTelegram { .. } => {
                if !m.frame.login_recovery || m.frame.auth != Auth::Unavailable {
                    publish(out, m.frame.clone(), true, 0);
                    continue;
                }
                if let Action::ConfigureTelegram { input } = action {
                    let configured = TelegramApplication::parse(&input)
                        .and_then(|settings| crate::telegram_setup::save(&profile, &settings));
                    if let Err(issue) = configured {
                        m.frame.login_issue = Some(login_issue(issue));
                        m.frame.status = ready_text(&m);
                        m.frame.busy = false;
                        publish(out, m.frame.clone(), true, 0);
                        continue;
                    }
                }
                m.frame.auth = Auth::Starting;
                m.frame.login_issue = None;
                m.frame.busy = true;
                publish(out, m.frame.clone(), false, 0);
                let mut route = None;
                tokio::select! {biased; _=stop.changed()=>break, _=session.retry_native_login(|locked| select_login(locked, &mut route))=>{}}
                let mut result = state(&mut session, &mut m).await;
                if result.is_ok() && m.frame.auth == Auth::Ready {
                    result = tokio::select! {biased; _=stop.changed()=>break, result=sync_catalog(&mut session,&mut m)=>result};
                }
                login_proxy_state(&mut m.frame, route);
                m.project_folders(session.files());
                let view = m.project(session.files(), now());
                quick_catalog.invalidate();
                m.frame.status = result.and(view).err().unwrap_or_else(|| ready_text(&m));
                m.frame.busy = false;
                publish(out, m.frame.clone(), true, 0);
                continue;
            }
            Action::CheckUpdates => {
                let result = tokio::select! {
                    _ = stop.changed() => break,
                    latest = crate::updates::latest_build() => latest,
                };
                m.frame.latest_build = Some(result.map_err(|error| error.kind()));
                m.frame.busy = false;
                publish(out, m.frame.clone(), true, 0);
                continue;
            }
            Action::SetProxy(change) => {
                // Testing does not replace or close the current SDK session.
                // A proxy rejection must leave the previous choice unchanged.
                let result = change_proxy(&profile, &mut m, change).await;
                let feedback = result.err().unwrap_or(ProxyFeedback::SavedForRestart);
                m.frame.proxy.feedback = Some(feedback);
                m.frame.busy = false;
                publish(out, m.frame.clone(), true, 0);
                continue;
            }
            Action::Backup(request) => {
                backup.request(request).await;
                m.frame.backup = backup.snapshot.clone();
                publish(out, m.frame.clone(), false, 1);
                continue;
            }
            Action::RequestThumbnails { serial, ids } => {
                thumbnail_serial = serial;
                thumbnails.visible(if !mode.is_telegram() { ids } else { Vec::new() });
                if !thumbnails.has_pending() {
                    thumbnails_done(out, thumbnail_serial);
                }
                continue;
            }
            other => other,
        };
        // Drop intermediate search strings while preserving the order of
        // navigation/mutation barriers in the same queue.
        let mut count = 1;
        if matches!(action, Action::Search(_)) {
            while let Ok(a) = rx.try_recv() {
                match a {
                    QueueItem::Action(Action::Search(q)) => {
                        action = Action::Search(q);
                        count += 1;
                    }
                    item => {
                        deferred = Some(item);
                        break;
                    }
                }
            }
        }
        let io = action.is_io();
        let refresh = matches!(action, Action::Refresh | Action::RecalculateStorage);
        let transfer = match &action {
            Action::Upload(_) | Action::UploadFolder(_) => Some(TransferNotice::Uploaded),
            Action::Download { .. } | Action::DownloadSelection { .. } => {
                Some(TransferNotice::Downloaded)
            }
            _ => None,
        };
        let opens_settings = matches!(action, Action::Navigate(Scope::Settings));
        if io {
            progress(
                out,
                m.frame.language.text("Working…", "Выполняется…").into(),
            );
        }
        let rebuild = match action {
            action if action.is_io() => {
                let result = match action {
                    Action::CreateFolder(name) if folder_target.is_some() => {
                        create_folder_at(
                            &mut session,
                            &mut m,
                            folder_target.expect("captured target"),
                            &name,
                        )
                        .await
                    }
                    Action::PrepareRemoteWrites => {
                        m.frame.native_write_notice = None;
                        let result = tokio::select! { biased; _ = stop.changed() => break, r = verify_drive(&mut session, &m.frame) => r };
                        result
                            .map(|_| String::new())
                            .map_err(|issue| native_write.notice(&mut m.frame, issue))
                    }
                    other => io_action(other, &mut session, &mut m, &profile, out).await,
                };
                if refresh {
                    sync.ran(tokio::time::Instant::now(), result.is_ok());
                }
                if let Some(notice) = transfer.filter(|_| result.is_ok()) {
                    let next = m
                        .frame
                        .transfer_notice
                        .map_or(1, |(seq, _)| seq.saturating_add(1));
                    m.frame.transfer_notice = Some((next, notice));
                }
                if let Err(e) = state(&mut session, &mut m).await {
                    m.frame.status = e;
                } else {
                    m.frame.status = result.unwrap_or_else(|e| e);
                }
                m.project_folders(session.files());
                quick_catalog.invalidate();
                true
            }
            action => match view_action(action, &mut m) {
                Ok(rebuild) => rebuild,
                Err(e) => {
                    m.frame.status = e;
                    false
                }
            },
        };
        if opens_settings {
            storage_summary(&mut session, &mut m).await;
        }
        if rebuild {
            if let Err(e) = m.project(session.files(), now()) {
                m.frame.rows.clear();
                m.clear_selection();
                m.frame.status = e;
            }
        }
        m.frame.busy = false;
        self_account.reconcile(&session, &mut m.frame);
        publish(out, m.frame.clone(), io, if io { 0 } else { count });
    }
    backup.shutdown().await;
    // Session drop closes only this app's profile/connection; no remote
    // logout, deletion, implicit backup, or additional write on close.
}
fn can_suggest(frame: &Snapshot) -> bool {
    frame.ready
        && frame.auth == Auth::Ready
        && frame.catalog_loaded
        && frame.scope != Scope::Settings
}
fn no_suggestion(language: Language) -> String {
    language
        .text(
            "Search suggestion is no longer available",
            "Подсказка поиска больше недоступна",
        )
        .into()
}

#[derive(Default)]
struct QuickCatalog {
    generation: u64,
    ranking: Option<Vec<TeleFile>>,
}
impl QuickCatalog {
    fn invalidate(&mut self) {
        self.generation = self.generation.saturating_add(1);
        self.ranking = None;
    }
    fn rows(&mut self, files: &[TeleFile], query: &str) -> Vec<Row> {
        // search() takes a contiguous slice. Keep a small field projection
        // rather than copying attachments, segments or cryptographic metadata.
        // Pinned global autocomplete excludes Trash *before* fuzzy capping;
        // normal Drive Search (list_view) excludes archived and backups too.
        let ranking = self.ranking.get_or_insert_with(|| {
            files
                .iter()
                .enumerate()
                .filter(|(_, f)| !f.flag("trashed") && !f.id().is_empty())
                .map(|(ordinal, f)| {
                    TeleFile(
                        match json!({
                            "id": f.id(), "name": f.name(), "folderPath": f.folder_path(),
                            "mime": f.mime(), "ordinal": ordinal
                        }) {
                            Value::Object(map) => map,
                            _ => unreachable!(),
                        },
                    )
                })
                .collect()
        });
        cat::search(ranking, query, cat::SearchFilters::default(), 0)
            .into_iter()
            .filter_map(|candidate| {
                let f = files.get(usize::try_from(candidate.number("ordinal")).ok()?)?;
                (!f.flag("trashed") && f.id() == candidate.id()).then(|| Row::from_file(f))
            })
            .take(QUICK_RESULTS)
            .collect()
    }
}

fn current_suggestion<'a>(files: &'a [TeleFile], offered: &Row) -> Option<&'a TeleFile> {
    let mut same = files.iter().filter(|f| f.id() == offered.id);
    let current = same.next()?;
    if same.next().is_some() || current.flag("trashed") {
        return None;
    }
    let row = Row::from_file(current);
    (row.name == offered.name && row.path == offered.path && row.is_dir == offered.is_dir)
        .then_some(current)
}

async fn open_suggestion(
    offer: &QuickOffer,
    id: &str,
    session: &mut Session,
    m: &mut Model,
    generation: u64,
) -> Result<bool, String> {
    let locale = m.frame.language;
    let invalid = || no_suggestion(locale);
    if !can_suggest(&m.frame)
        || offer.catalog_generation != generation
        || offer.request.query.is_none()
    {
        return Err(invalid());
    }
    let offered = offer
        .rows
        .iter()
        .find(|row| row.id == id)
        .ok_or_else(invalid)?;
    let current = current_suggestion(session.files(), offered).ok_or_else(invalid)?;
    if offered.is_dir {
        let path = current.full_path();
        let scope = if current.is_backup() {
            if !cat::under_backup(&path) {
                return Err(invalid());
            }
            Scope::Backups
        } else if current.flag("archived") {
            Scope::Archived
        } else {
            Scope::Drive
        };
        m.navigate(scope);
        m.visit(&path);
        return Ok(true);
    }
    // The current tab (e.g. Trash) is not the scope of this nontrashed
    // result. Preserve that tab and still enforce the actual read capability.
    if !m.frame.capabilities.preview {
        return Err(invalid());
    }
    let preview = safe_preview(session, id, offered.name.clone()).await?;
    current_suggestion(session.files(), offered).ok_or_else(invalid)?;
    m.frame.preview = Some(preview);
    Ok(false)
}

fn ready_text(m: &Model) -> String {
    let l = m.frame.language;
    match m.frame.auth {
        Auth::Phone => l.text("Sign in to Telegram", "Войдите в Telegram"),
        Auth::Code => l.text("A login code was requested", "Запрошен код для входа"),
        Auth::Password => l.text(
            "Telegram requires your cloud password",
            "Telegram запрашивает облачный пароль",
        ),
        Auth::Ready if !m.frame.catalog_loaded => l.text(
            "Catalog unavailable. Refresh to retry.",
            "Каталог недоступен. Обновите, чтобы повторить.",
        ),
        Auth::Ready if m.frame.mode == Mode::Offline => {
            l.text("Local profile · offline", "Локальный профиль · офлайн")
        }
        Auth::Ready if m.frame.mode == Mode::TelegramReadOnly => {
            l.text("Telegram · read only", "Telegram · только чтение")
        }
        Auth::Ready if m.frame.permits("create_folder") && !m.frame.permits("upload") => l.text(
            "Only folders are available. Use the original client for encrypted uploads.",
            "Можно создавать папки. Для загрузки с шифрованием нужен оригинальный клиент.",
        ),
        Auth::Ready => l.text("Telegram · write enabled", "Telegram · запись разрешена"),
        Auth::Unavailable
            if m.frame
                .login_issue
                .is_some_and(LoginIssue::needs_configuration) =>
        {
            l.text(
                "Telegram application settings required",
                "Нужны настройки приложения Telegram",
            )
        }
        Auth::Unavailable if m.frame.mode.is_telegram() && m.frame.proxy.feedback.is_some() => l
            .text(
                "Telegram connection unavailable",
                "Подключение к Telegram недоступно",
            ),
        _ => l.text("Private profile unavailable", "Профиль недоступен"),
    }
    .into()
}
fn view_action(action: Action, m: &mut Model) -> Result<bool, String> {
    match action {
        Action::PageChannels(start) => {
            if !m
                .frame
                .channel_choices
                .as_ref()
                .is_some_and(|list| start < list.len())
            {
                return Err("Refresh the channel list".into());
            }
            m.frame.channel_start = start;
            Ok(false)
        }
        Action::CancelRecovery => {
            m.frame.recovery = None;
            Ok(false)
        }
        Action::SelectAllRecovery => {
            let view = m.frame.recovery.as_mut().ok_or("Scan again")?;
            view.toggle(0..view.visible().len());
            Ok(false)
        }
        Action::ToggleRecoveryTrash => {
            let view = m.frame.recovery.as_mut().ok_or("Scan again")?;
            view.show_trashed = !view.show_trashed;
            let count = view.visible().len();
            Arc::make_mut(&mut view.selected).retain(|&i| i < count);
            view.start = if view.show_trashed && count > view.ordinary_count() {
                view.ordinary_count() / 10 * 10
            } else {
                0
            };
            Ok(false)
        }
        Action::SelectRecoveryGroup(index) => {
            let view = m.frame.recovery.as_mut().ok_or("Scan again")?;
            view.toggle(view.group(index).ok_or("Scan again")?);
            Ok(false)
        }
        Action::SelectRecovery(index) | Action::PageRecovery(index) => {
            let view = m
                .frame
                .recovery
                .as_mut()
                .filter(|r| index < r.visible().len())
                .ok_or("Scan again")?;
            if matches!(action, Action::PageRecovery(_)) {
                view.start = index;
            } else {
                view.toggle(index..index + 1);
            }
            Ok(false)
        }
        Action::Navigate(s) => {
            m.navigate(s);
            m.frame.status = ready_text(m);
            Ok(true)
        }
        Action::Open(id) => {
            let f = m
                .frame
                .row(&id)
                .filter(|f| f.is_dir)
                .ok_or("This folder is no longer visible")?;
            let path = f.path.clone();
            if matches!(
                m.frame.scope,
                Scope::Recent | Scope::Starred | Scope::Search
            ) {
                m.navigate(Scope::Drive);
            }
            m.visit(&path);
            Ok(true)
        }
        Action::Breadcrumb(i) => {
            m.crumb(i)?;
            Ok(true)
        }
        Action::Select { id, toggle, extend } => {
            m.select(&id, toggle, extend)?;
            Ok(false)
        }
        Action::SelectAll => {
            m.select_all();
            Ok(false)
        }
        Action::ClearSelection => {
            m.clear_selection();
            Ok(false)
        }
        Action::Search(q) => {
            m.search(q);
            Ok(true)
        }
        Action::SetGrid(grid) => {
            m.frame.grid = grid;
            Ok(false)
        }
        Action::SetSort(sort) => {
            m.frame.sort = sort;
            Ok(true)
        }
        Action::SetCategory(kind) => {
            m.frame.category = kind;
            Ok(true)
        }
        Action::SetFilters(f) => {
            m.frame.filters = f;
            Ok(true)
        }
        Action::DismissPreview => {
            m.frame.preview = None;
            Ok(false)
        }
        _ => Err("Unsupported local view action".into()),
    }
}
fn permits(m: &Model, key: &str) -> Result<(), String> {
    if m.frame.permits(key) {
        Ok(())
    } else {
        Err(m
            .frame
            .language
            .text(
                "Not available in this view or mode",
                "Недоступно в этом разделе или режиме",
            )
            .into())
    }
}
fn inspect_file_info(
    frame: &Snapshot,
    files: &[TeleFile],
    id: &str,
) -> Result<FileInfo, FileInfoIssue> {
    if !frame.ready || !frame.catalog_loaded || frame.scope == Scope::Settings {
        return Err(FileInfoIssue::Unavailable);
    }
    let row = frame.row(id).ok_or(FileInfoIssue::Missing)?;
    let mut matching = files.iter().filter(|f| f.id() == id);
    let item = matching.next().ok_or(FileInfoIssue::Missing)?;
    if id.is_empty() || matching.next().is_some() || Row::from_file(item) != *row {
        return Err(FileInfoIssue::Missing);
    }
    Ok(project_file_info(item, files))
}

fn visible(m: &Model, id: &str) -> Result<(), String> {
    if m.frame.row(id).is_some() {
        Ok(())
    } else {
        Err("This item is no longer visible".into())
    }
}
fn selected(m: &Model, ids: &[String]) -> Result<(), String> {
    let limit = if m.frame.mode.is_telegram() {
        MAX_LIVE_BATCH
    } else {
        MAX_LOCAL_BATCH
    };
    if ids.is_empty() || ids.len() > limit {
        return Err("Invalid selection size".into());
    }
    let set = ids.iter().collect::<std::collections::HashSet<_>>();
    if set.len() != ids.len() {
        return Err("Duplicate item in selection".into());
    }
    for id in ids {
        visible(m, id)?;
    }
    Ok(())
}
fn folder_id(files: &[TeleFile], path: &str) -> Result<Option<String>, String> {
    let p = cat::normalize_path(path);
    if p == "/" {
        return Ok(None);
    }
    if cat::under_backup(&p) {
        return Err("Backups are read only".into());
    }
    let mut rows = files
        .iter()
        .filter(|f| f.active() && f.is_dir() && !f.is_backup() && f.full_path() == p);
    let id = rows
        .next()
        .ok_or("Target folder unavailable")?
        .id()
        .to_owned();
    if rows.next().is_some() {
        return Err("Ambiguous target folder".into());
    }
    Ok(Some(id))
}
fn native_write_feedback(l: Language, issue: NativeWriteIssue) -> &'static str {
    match issue {
        NativeWriteIssue::Unavailable => l.text("Telegram editing is not available here.", "В этом режиме нельзя изменять диск Telegram."),
        NativeWriteIssue::OwnershipRequired => l.text("You must own the selected private Telegram channel.", "Вы должны быть владельцем выбранного закрытого канала Telegram."),
        NativeWriteIssue::VerificationUnavailable => l.text("Could not verify the current Telegram account or channel. Editing is still disabled.", "Не удалось проверить аккаунт или канал Telegram. Изменения по-прежнему отключены."),
        NativeWriteIssue::CatalogUnavailable => l.text("This channel does not have a complete, supported catalog for editing. Nothing was changed.", "В канале нет полного поддерживаемого каталога для записи. Ничего не изменилось."),
        NativeWriteIssue::CatalogMissing => l.text("No established catalog was found. Storage was not changed.", "Каталог хранилища не найден. Ничего не изменено."),
        NativeWriteIssue::CatalogIncomplete => l.text("The latest complete catalog could not be verified. Storage was not changed.", "Не удалось проверить последнюю полную версию каталога. Ничего не изменено."),
        NativeWriteIssue::CatalogUnsupported => l.text("This catalog contains entries the app cannot safely edit. Storage was not changed.", "В каталоге есть записи, которые приложение не может безопасно изменить. Ничего не изменено."),
        NativeWriteIssue::CatalogReadFailed => l.text("Telegram did not return the catalog. Storage was not changed.", "Не удалось прочитать каталог из Telegram. Ничего не изменено."),
        NativeWriteIssue::StaleOffer => l.text("This confirmation expired or the drive changed. Open it again.", "Подтверждение устарело или диск изменился. Откройте его заново."),
    }
}

fn native_write_next(l: Language, issue: NativeWriteIssue) -> &'static str {
    match issue {
        NativeWriteIssue::CatalogMissing | NativeWriteIssue::CatalogIncomplete |
        NativeWriteIssue::CatalogUnavailable | NativeWriteIssue::CatalogUnsupported => l.text(
            "Open this drive in the original TeleDrive and check that its files and folders are available. Do not reinitialize this channel or turn off encryption.",
            "Откройте этот диск в оригинальном TeleDrive и проверьте, доступны ли файлы и папки. Не переинициализируйте канал и не отключайте шифрование.",
        ),
        NativeWriteIssue::OwnershipRequired => l.text(
            "Only the owner of the exact selected private storage can allow writing.",
            "Разрешить запись может только владелец именно этого закрытого хранилища.",
        ),
        _ => l.text(
            "Return to My Drive and retry Create after the storage has loaded.",
            "Когда хранилище загрузится, откройте «Мой диск» и снова нажмите «Создать».",
        )
    }
}

#[derive(Default)]
struct NativeWriteFlow {
    notice_serial: u64,
}
impl NativeWriteFlow {
    fn notice(&mut self, frame: &mut Snapshot, issue: NativeWriteIssue) -> String {
        self.notice_serial = self.notice_serial.saturating_add(1);
        let body = native_write_feedback(frame.language, issue);
        frame.native_write_notice = Some(crate::state::NativeWriteNotice {
            serial: self.notice_serial,
            body,
            next: native_write_next(frame.language, issue),
        });
        body.into()
    }
}

async fn verify_drive(session: &mut Session, frame: &Snapshot) -> Result<(), NativeWriteIssue> {
    let channel = frame
        .storage_summary
        .and_then(|s| s.channel_id)
        .ok_or(NativeWriteIssue::Unavailable)?;
    let access = session.prepare_native_write_access().await?;
    if channel != access.channel_id() {
        return Err(NativeWriteIssue::StaleOffer);
    }
    session.enable_native_write_access(access).await
}

fn folder_target_changed(l: Language) -> &'static str {
    l.text(
        "The destination changed. Open the intended folder and try again.",
        "Место назначения изменилось. Откройте нужную папку и повторите попытку.",
    )
}

fn folder_creation_allowed(frame: &Snapshot) -> Result<(), String> {
    let l = frame.language;
    if frame.mode == Mode::TelegramReadOnly {
        return Err(l
            .text(
                "This Telegram Drive is read-only. No folder was created.",
                "Диск Telegram открыт только для чтения. Папка не создана.",
            )
            .into());
    }
    if !frame.ready || !frame.catalog_loaded || !frame.permits("create_folder") {
        return Err(l
            .text(
                "Creating folders is unavailable in this location.",
                "В этом разделе нельзя создавать папки.",
            )
            .into());
    }
    Ok(())
}

fn validate_folder_target(
    frame: &Snapshot,
    files: &[TeleFile],
    target: &FolderCreateTarget,
) -> Result<(), String> {
    folder_creation_allowed(frame)?;
    if frame.mode != target.mode
        || cat::normalize_path(frame.path()) != target.path
        || !folder_id(files, &target.path).is_ok_and(|id| id == target.id)
    {
        return Err(folder_target_changed(frame.language).into());
    }
    Ok(())
}

fn invalid_folder_name(l: Language) -> &'static str {
    l.text(
        "Enter a valid folder name.",
        "Введите допустимое имя папки.",
    )
}

fn folder_creation_error(m: &mut Model, error: &(dyn std::error::Error + 'static)) -> String {
    let l = m.frame.language;
    if let Some(cat::Error(kind)) = error.downcast_ref::<cat::Error>() {
        // These exact errors precede publication in the catalog core, so the
        // last verified remote catalog remains valid and the user can retry.
        if let Some(message) = match *kind {
            "already_exists" | "id_conflict" => Some(l.text(
                "A folder with this name already exists here.",
                "Здесь уже есть папка с таким именем.",
            )),
            "empty" | "slash" | "invalid_name" => Some(invalid_folder_name(l)),
            "backup_readonly" => Some(l.text(
                "The backup folder is read-only.",
                "Папка резервных копий доступна только для чтения.",
            )),
            _ => None,
        } {
            return message.into();
        }
    }
    if m.frame.mode.is_telegram() {
        // Unknown errors can occur after a journal write; do not retry or
        // keep mutating the old projection until the catalog is reverified.
        m.frame.catalog_loaded = false;
        l.text(
            "Folder creation could not be confirmed. Refresh before retrying.",
            "Не удалось подтвердить создание папки. Обновите диск перед повторной попыткой.",
        )
        .into()
    } else {
        l.text(
            "Could not update the local catalog. Check write access and available disk space.",
            "Не удалось обновить локальный каталог. Проверьте доступ на запись и свободное место.",
        )
        .into()
    }
}

async fn create_folder_at(
    session: &mut Session,
    m: &mut Model,
    target: FolderCreateTarget,
    input: &str,
) -> Result<String, String> {
    validate_folder_target(&m.frame, session.files(), &target)?;
    let l = m.frame.language;
    if input.len() > 4096 {
        return Err(invalid_folder_name(l).into());
    }
    let name = cat::normalized_name(input);
    if name.is_empty()
        || name.chars().count() > 255
        || matches!(name.as_str(), "." | "..")
        || name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
    {
        return Err(invalid_folder_name(l).into());
    }
    session
        .command(json!({"action":"create_folder","folderId":target.id,"name":name}))
        .await
        .map_err(|error| folder_creation_error(m, error.as_ref()))?;
    // All category and non-All size filters exclude every directory. Reveal
    // this confirmed creation in the original parent without changing sort,
    // date filtering, or scope. Never touch filters on an unsuccessful write.
    use cat::SizeRange;
    let hidden = m.frame.category.is_some() || !matches!(m.frame.filters.size, SizeRange::All);
    if hidden {
        m.frame.category = None;
        m.frame.filters.size = SizeRange::All;
        Ok(l.text(
            "Folder created. File filters were cleared to show it.",
            "Папка создана. Фильтры файлов сброшены, чтобы её показать.",
        )
        .into())
    } else {
        Ok(l.text("Folder created", "Папка создана").into())
    }
}

fn auth_value(s: &str) -> Result<&str, String> {
    let max = 512;
    if s.is_empty() || s.len() > max || s.chars().any(char::is_control) {
        return Err("Invalid sign-in input".into());
    }
    Ok(s)
}
fn qr_from(v: &Value) -> Option<QrCode> {
    let rows = v["qrMatrix"].as_array()?;
    let n = rows.len();
    if !(21..=177).contains(&n) {
        return None;
    }
    let matrix = rows
        .iter()
        .map(|r| {
            let a = r.as_array()?;
            if a.len() != n {
                return None;
            }
            a.iter().map(Value::as_bool).collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let expires_at = v["expiresAt"].as_u64().filter(|x| *x > 0)?;
    Some(QrCode { matrix, expires_at })
}
async fn command(session: &mut Session, q: Value) -> Result<Value, String> {
    session
        .command(q)
        .await
        .map_err(|_| "Operation could not be confirmed; refresh before retrying".into())
}
async fn edit(session: &mut Session, m: &mut Model, q: Value) -> Result<(), String> {
    let result = command(session, q).await;
    if result.is_err() && m.frame.mode.is_telegram() {
        m.frame.catalog_loaded = false;
    }
    result.map(drop)
}
async fn safe_preview(session: &mut Session, id: &str, name: String) -> Result<Preview, String> {
    let content = session
        .preview(id)
        .await
        .map_err(|_| "A safe preview is not available for this file")?;
    if !matches!(
        content["kind"].as_str(),
        Some("text" | "documentText" | "metadata")
    ) {
        return Err("This file cannot be previewed natively; use Download".into());
    }
    Ok(Preview {
        id: id.to_owned(),
        name,
        content,
    })
}

async fn auth(session: &mut Session, m: &mut Model, q: Value) -> Result<String, String> {
    let result = session
        .command(q)
        .await
        .map_err(|_| "Sign-in step could not be completed".to_owned())?;
    m.refresh_state(&result);
    if let Some(qr) = qr_from(&result) {
        m.frame.qr = Some(qr);
    }
    if m.frame.ready && m.frame.mode.is_telegram() {
        sync_catalog(session, m).await?;
    }
    Ok(ready_text(m))
}
async fn io_action(
    action: Action,
    session: &mut Session,
    m: &mut Model,
    profile: &std::path::Path,
    out: &Shared,
) -> Result<String, String> {
    let l = m.frame.language;
    match action {
        Action::Refresh => {
            permits(m, "refresh")?;
            sync_catalog(session, m).await?;
            // The refresh control's busy appearance is sufficient. Do not
            // add a success caption absent from the original Drive.
            Ok(String::new())
        }
        Action::Rename { id, name } => {
            permits(m, "rename")?;
            visible(m, &id)?;
            edit(session, m, json!({"action":"rename","id":id,"name":name})).await?;
            Ok(l.text("Item renamed", "Имя изменено").into())
        }
        Action::Move { ids, target } => {
            permits(m, "move")?;
            selected(m, &ids)?;
            let folder = folder_id(session.files(), &target)?;
            edit(
                session,
                m,
                json!({"action":"move","ids":ids,"folderId":folder}),
            )
            .await?;
            Ok(l.text("Selection moved", "Выбранные объекты перемещены")
                .into())
        }
        Action::Star { id, starred } => {
            permits(m, "star")?;
            visible(m, &id)?;
            edit(
                session,
                m,
                json!({"action":"star","id":id,"starred":starred}),
            )
            .await?;
            Ok(l.text("Star updated", "Избранное обновлено").into())
        }
        Action::Archive { ids, archived } => {
            permits(m, "archive")?;
            selected(m, &ids)?;
            edit(
                session,
                m,
                json!({"action":"archive","ids":ids,"archived":archived}),
            )
            .await?;
            Ok(l.text("Archive updated", "Архив обновлён").into())
        }
        Action::Trash(ids) => {
            permits(m, "trash")?;
            selected(m, &ids)?;
            edit(session, m, json!({"action":"trash","ids":ids})).await?;
            Ok(l.text("Moved to Trash", "Перемещено в корзину").into())
        }
        Action::Restore(ids) => {
            permits(m, "restore")?;
            selected(m, &ids)?;
            edit(session, m, json!({"action":"restore","ids":ids})).await?;
            Ok(l.text("Restored", "Восстановлено").into())
        }
        Action::Delete(ids) => {
            permits(m, "delete")?;
            selected(m, &ids)?;
            edit(session, m, json!({"action":"delete","ids":ids})).await?;
            Ok(l.text(
                "Deleted from the local profile",
                "Удалено из локального профиля",
            )
            .into())
        }
        Action::Upload(paths) => {
            permits(m, "upload")?;
            if paths.is_empty() || paths.len() > MAX_UPLOAD_BATCH {
                return Err("Choose 1–64 files per upload".into());
            }
            let folder = folder_id(session.files(), m.frame.path())?;
            let total = paths.len();
            for (i, path) in paths.iter().enumerate() {
                progress(
                    out,
                    format!("{} {}/{total}", l.text("Uploading", "Загрузка"), i + 1),
                );
                if let Err(err) = session.upload_path(path, folder.as_deref()).await {
                    let reason = match err.downcast_ref::<LocalFolderImportError>() {
                        Some(LocalFolderImportError::RemoteFileLimit) => l.text(
                            "Telegram requires nonempty files up to 2 GiB each.",
                            "Для Telegram нужны непустые файлы до 2 ГиБ каждый.",
                        ),
                        Some(LocalFolderImportError::RemoteUnverified) => {
                            m.frame.catalog_loaded = false;
                            l.text(
                                "Check the channel and refresh before retrying.",
                                "Проверьте канал и обновите диск перед повтором.",
                            )
                        }
                        _ => l.text(
                            "The next upload could not be confirmed.",
                            "Следующую загрузку не удалось подтвердить.",
                        ),
                    };
                    return Err(format!(
                        "{} {i}/{total}. {reason}",
                        l.text("Uploaded", "Загружено")
                    ));
                }
            }
            Ok(format!(
                "{} {total}",
                l.text("Files uploaded:", "Файлов загружено:")
            ))
        }
        Action::UploadFolder(source) => {
            if !m.frame.can_upload_folder() {
                return Err(l
                    .text(
                        "Folder upload is unavailable in this view.",
                        "Загрузка папки недоступна в этом разделе.",
                    )
                    .into());
            }
            let folder = folder_id(session.files(), m.frame.path())?;
            let profile = profile.to_path_buf();
            progress(
                out,
                l.text(
                    "Checking the selected folder…",
                    "Проверяем выбранную папку…",
                )
                .into(),
            );
            use crate::folder_source::FolderSourceError;
            let tree = match tokio::task::spawn_blocking(move || crate::folder_source::preflight(&source, &profile)).await {
                Ok(Ok(tree)) => tree,
                Ok(Err(FolderSourceError::Limit)) => return Err(l.text(
                    "Folder limit: 256 entries, 24 levels, 4 GiB per file and 8 GiB total. Nothing was copied.",
                    "Лимит: 256 файлов и папок, 24 уровня, 4 ГиБ на файл и 8 ГиБ всего. Ничего не скопировано.",
                ).into()),
                Ok(Err(FolderSourceError::ProtectedOverlap)) => return Err(l.text(
                    "Choose a folder outside RE-TeleDrive's profile. Nothing was copied.",
                    "Выберите папку вне профиля RE-TeleDrive. Ничего не скопировано.",
                ).into()),
                _failure => {
                    #[cfg(test)]
                    match _failure {
                        Ok(Err(error)) => eprintln!("synthetic folder source preflight: {error:?}"),
                        Err(error) => eprintln!("synthetic folder source worker: {error}"),
                        Ok(Ok(_)) => unreachable!(),
                    }
                    return Err(l.text(
                        "The source folder could not be imported safely. Nothing was copied.",
                        "Не удалось безопасно импортировать исходную папку. Ничего не скопировано.",
                    ).into());
                }
            };
            let result = if m.frame.mode.is_telegram() {
                progress(out, l.text("Uploading folder…", "Загружаем папку…").into());
                session.upload_folder(tree, folder.as_deref()).await
            } else {
                progress(out, l.text("Copying the folder…", "Копируем папку…").into());
                session.import_local_folder(tree, folder.as_deref()).await
            };
            let report = result.map_err(|err| {
                #[cfg(test)]
                eprintln!("synthetic folder transaction error: {err:?}");
                match err.downcast_ref::<LocalFolderImportError>() {
                    Some(LocalFolderImportError::DestinationConflict) => l.text(
                        "The destination already has a folder or file with this name. Nothing was replaced.",
                        "В месте назначения уже есть папка или файл с таким именем. Ничего не заменено.",
                    ),
                    Some(LocalFolderImportError::RemoteUnverified) => {
                        m.frame.catalog_loaded = false;
                        l.text(
                            "Some documents may already be in Telegram. Check the channel and refresh before retrying.",
                            "Часть документов уже может быть в Telegram. Проверьте канал и обновите диск перед повтором.",
                        )
                    }
                    Some(LocalFolderImportError::RemoteFileLimit) => l.text(
                        "Telegram requires nonempty files up to 2 GiB each. Nothing was sent.",
                        "Для Telegram нужны непустые файлы до 2 ГиБ каждый. Ничего не отправлено.",
                    ),
                    Some(LocalFolderImportError::PublicationUnverified) => l.text(
                        "Could not confirm the catalog update. Reopen the Drive before retrying.",
                        "Не удалось подтвердить обновление каталога. Перезапустите приложение перед повторной попыткой.",
                    ),
                    _ => l.text(
                        "Could not copy the full folder. The source was not changed.",
                        "Не удалось скопировать всю папку. Исходные файлы не изменены.",
                    ),
                }.to_owned()
            })?;
            Ok(match l {
                Language::Russian => format!("Папок: {}, файлов: {}", report.folders, report.files),
                _ => format!("Folders: {}, files: {}", report.folders, report.files),
            })
        }
        Action::DownloadSelection { ids, path } => {
            permits(m, "download")?;
            selected(m, &ids)?;
            if m.frame.selected != ids {
                return Err(l.text("Selection changed", "Выделение изменилось").into());
            }
            let result = match ids.as_slice() {
                [id] if m.frame.row(id).is_some_and(|row| !row.is_dir) => {
                    session.download_path(id, &path).await
                }
                _ => session.download_zip(&ids, &path).await,
            };
            result.map_err(|_| {
                l.text(
                    "Could not download the selection. No file was overwritten.",
                    "Не удалось скачать выбранное. Существующие файлы не изменены.",
                )
            })?;
            m.clear_selection();
            Ok(l.text("Download finished", "Скачивание завершено").into())
        }
        Action::Download { id, path } => {
            permits(m, "download")?;
            let f = m
                .frame
                .row(&id)
                .filter(|f| !f.is_dir)
                .ok_or("Select a downloadable file")?;
            session
                .download_path(&f.id, &path)
                .await
                .map_err(|_| "Download did not complete; no file was overwritten")?;
            Ok(l.text("Download finished", "Скачивание завершено").into())
        }
        Action::Preview(id) => {
            permits(m, "preview")?;
            let name = m
                .frame
                .row(&id)
                .filter(|f| !f.is_dir)
                .ok_or("Select a file to preview")?
                .name
                .clone();
            m.frame.preview = Some(safe_preview(session, &id, name).await?);
            Ok(l.text("Preview ready", "Предпросмотр готов").into())
        }
        Action::SetTheme(theme) => {
            permits(m, "settings")?;
            command(
                session,
                json!({"action":"set_windows_setting","key":"theme","value":theme.as_str()}),
            )
            .await?;
            Ok(l.text("Appearance saved", "Оформление сохранено").into())
        }
        Action::SetLanguage(lang) => {
            permits(m, "settings")?;
            command(
                session,
                json!({"action":"set_windows_setting","key":"language","value":lang.as_str()}),
            )
            .await?;
            Ok(lang.text("Language saved", "Язык сохранён").into())
        }
        Action::RecalculateStorage | Action::ScanRecovery => {
            let recalculate = matches!(action, Action::RecalculateStorage);
            if recalculate {
                permits(m, "refresh")?;
                if !m.frame.mode.is_telegram() || m.frame.backup.running {
                    return Err(l
                        .text(
                            "Wait for backup to finish and connect to Telegram.",
                            "Дождитесь завершения копирования и подключитесь к Telegram.",
                        )
                        .into());
                }
            }
            m.frame.recovery = None;
            m.frame.storage_notice = None;
            if recalculate {
                let loaded = m.frame.catalog_loaded;
                if let Err(error) = sync_catalog(session, m).await {
                    m.frame.catalog_loaded = loaded;
                    m.frame.storage_notice = Some(l.text(
                        "Could not refresh the complete catalog. Try again.",
                        "Не удалось обновить каталог целиком. Повторите попытку.",
                    ));
                    return Err(error);
                }
                if !m.frame.capabilities.restore {
                    m.frame.storage_notice = Some(l.text(
                        "Totals updated. A recovery scan requires write access.",
                        "Объём пересчитан. Для поиска пропущенных файлов нужна запись.",
                    ));
                    return Ok(String::new());
                }
            }
            m.frame.storage_notice = Some(if recalculate {
                l.text(
                    "Totals updated, but the recovery scan failed. Retry the scan.",
                    "Объём пересчитан, но поиск файлов не завершён. Повторите поиск.",
                )
            } else {
                l.text(
                    "Could not scan. Sync and check write access.",
                    "Поиск не выполнен. Синхронизируйте каталог и проверьте право записи.",
                )
            });
            let mut result = session
                .command(json!({"action":"windows_scan_recovery"}))
                .await
                .map_err(|_| {
                    l.text(
                        "Sync and check write access before scanning.",
                        "Синхронизируйте каталог и проверьте право записи.",
                    )
                })?;
            m.frame.recovery = Some(crate::state::Recovery {
                token: result["token"]
                    .as_str()
                    .ok_or("Missing scan ID")?
                    .to_owned(),
                entries: serde_json::from_value::<Vec<crate::state::RecoveryEntry>>(
                    result["entries"].take(),
                )
                .map_err(|_| "Invalid scan")?
                .into(),
                ..Default::default()
            });
            m.frame.storage_notice = None;
            Ok(String::new())
        }
        Action::RestoreMissing(shown) => {
            if !m
                .frame
                .recovery
                .as_ref()
                .is_some_and(|view| view.confirms(&shown))
            {
                return Err(l
                    .text(
                        "Selection changed. Review the files again.",
                        "Выбор изменился. Проверьте файлы ещё раз.",
                    )
                    .into());
            }
            m.frame.recovery = None;
            session.command(json!({"action":"windows_restore_missing","token":shown.token,"selected":shown.selected.as_ref()})).await
                .map_err(|_| l.text("Could not confirm restore. Sync and scan again.", "Восстановление не подтверждено. Повторите синхронизацию и поиск."))?;
            storage_summary(session, m).await;
            Ok(l.text("Files restored", "Файлы восстановлены").into())
        }
        Action::ListChannels => {
            permits(m, "refresh")?;
            m.frame.channel_choices = None;
            m.frame.channel_start = 0;
            let failed = l.text(
                "Could not load channels. Retry or enter the ID manually.",
                "Не удалось загрузить каналы. Повторите попытку или введите ID вручную.",
            );
            m.frame.channel_notice = Some(failed);
            let result = session
                .command(json!({"action":"windows_list_channels"}))
                .await
                .map_err(|_| failed)?;
            let channels: Vec<(i64, String)> =
                serde_json::from_value(result).map_err(|_| failed)?;
            m.frame.channel_notice = channels.is_empty().then_some(l.text(
                "No private broadcast channels owned by this account were found.",
                "У этого аккаунта не найдено собственных закрытых каналов.",
            ));
            m.frame.channel_choices = Some(channels.into());
            Ok(String::new())
        }
        Action::SwitchChannel(target) => {
            m.frame.storage_notice = None;
            m.frame.recovery = None;
            permits(m, "refresh")?;
            let failed = l.text("Choose your own private channel with a complete TeleDrive index. The current drive was not changed.", "Нужен ваш личный закрытый канал с полным индексом TeleDrive. Текущий диск не изменён.");
            m.frame.channel_notice = Some(failed);
            session
                .command(json!({"action":"windows_switch_channel","target":target}))
                .await
                .map_err(|_| failed)?;
            m.navigate(Scope::Settings);
            m.frame.catalog_loaded = true;
            m.frame.native_write_notice = None;
            storage_summary(session, m).await;
            // Reload is read-only until the new channel passes the normal write checks.
            if let Err(issue) = verify_drive(session, &m.frame).await {
                m.frame.channel_notice = Some(native_write_feedback(l, issue));
                return Ok(native_write_feedback(l, issue).into());
            }
            m.frame.channel_notice =
                Some(l.text("Storage channel changed", "Канал хранения изменён"));
            Ok(l.text("Storage channel changed", "Канал хранения изменён")
                .into())
        }
        Action::SetSyncInterval(interval) => {
            if !m.frame.mode.is_telegram() || m.frame.auth != Auth::Ready {
                return Err(l
                    .text(
                        "Automatic sync requires a connected Telegram profile",
                        "Для автосинхронизации нужен подключённый профиль Telegram",
                    )
                    .into());
            }
            command(session, json!({"action":"set_windows_setting","key":"syncIntervalMs","value":interval.as_millis()})).await?;
            Ok(
                l.text("Sync interval saved", "Интервал синхронизации сохранён")
                    .into(),
            )
        }
        Action::SetDesktopPreference(preference, value) => {
            permits(m, "settings")?;
            command(
                session,
                json!({"action":"set_windows_setting","key":preference.key(),"value":value}),
            )
            .await?;
            Ok(
                l.text("Windows preference saved", "Настройка Windows сохранена")
                    .into(),
            )
        }
        Action::LoginPhone(phone) if m.frame.auth == Auth::Phone => {
            auth(
                session,
                m,
                json!({"action":"login_phone","phone":auth_value(&phone)?}),
            )
            .await
        }
        Action::ChangePhone { challenge } if m.frame.current_phone_challenge(challenge) => {
            // Locally invalidate the SDK token without asking Telegram to
            // send another code or changing any authorization already made.
            session.change_native_login_phone().await.map_err(|_| {
                l.text(
                    "Could not reopen the phone form",
                    "Не удалось вернуться к номеру",
                )
                .to_owned()
            })?;
            Ok(l.text("Enter another number", "Введите другой номер")
                .into())
        }
        Action::VerifyPhoneCode { code, challenge }
            if m.frame.current_phone_challenge(challenge) =>
        {
            auth(
                session,
                m,
                json!({"action":"login_code","code":auth_value(&code)?}),
            )
            .await
        }
        Action::LoginPassword(password) if m.frame.auth == Auth::Password => {
            auth(
                session,
                m,
                json!({"action":"login_password","password":auth_value(&password)?}),
            )
            .await
        }
        Action::LoginQr => {
            permits(m, "login_qr")?;
            auth(session, m, json!({"action":"login_qr"})).await
        }
        Action::Logout => {
            m.frame.recovery = None;
            permits(m, "logout")?;
            auth(session, m, json!({"action":"logout"})).await
        }
        _ => Err("This action is not available".into()),
    }
}

#[cfg(test)]
#[path = "controller_folder_tests.rs"]
mod folder_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recovery_groups_cross_pages_without_confirming_hidden_or_stale_selections() {
        let mut model = Model::new(Mode::TelegramReadOnly);
        model.navigate(Scope::Settings);
        model.frame.recovery = Some(crate::state::Recovery {
            entries: (0..14)
                .map(|i| crate::state::RecoveryEntry {
                    path: format!("/{i}"),
                    bytes: i + 1,
                    snapshot: match i {
                        0..=10 => Some(500),
                        11 | 13 => Some(200),
                        _ => None,
                    },
                    trashed: i == 13,
                })
                .collect(),
            ..Default::default()
        });
        let view = |m: &Model| m.frame.recovery.clone().unwrap();
        view_action(Action::PageRecovery(10), &mut model).unwrap();
        view_action(Action::SelectRecoveryGroup(10), &mut model).unwrap();
        let shown = view(&model);
        assert_eq!(shown.selected.len(), 11);
        assert_eq!(shown.selected_bytes(), 66);
        assert!(shown.confirms(&shown));
        assert!(view_action(Action::SelectRecovery(13), &mut model).is_err());
        assert!(view_action(Action::SelectRecoveryGroup(usize::MAX), &mut model).is_err());
        view_action(Action::SelectRecovery(0), &mut model).unwrap();
        assert!(!view(&model).confirms(&shown));
        view_action(Action::SelectAllRecovery, &mut model).unwrap();
        assert_eq!(view(&model).selected_bytes(), 91);
        view_action(Action::ToggleRecoveryTrash, &mut model).unwrap();
        view_action(Action::SelectRecoveryGroup(13), &mut model).unwrap();
        assert_eq!(view(&model).selected_bytes(), 105);
        view_action(Action::ToggleRecoveryTrash, &mut model).unwrap();
        assert_eq!(view(&model).selected_bytes(), 91);
        view_action(Action::SelectAllRecovery, &mut model).unwrap();
        assert!(view(&model).selected.is_empty());
        view_action(Action::CancelRecovery, &mut model).unwrap();
        assert!(model.frame.recovery.is_none());
        assert!(view_action(Action::SelectAllRecovery, &mut model).is_err());
    }

    #[test]
    fn channel_pages_reject_stale_offsets_and_disappear_on_navigation() {
        let mut model = Model::new(Mode::TelegramReadOnly);
        model.navigate(Scope::Settings);
        model.frame.channel_choices =
            Some(Arc::from([(-10, "First".into()), (-20, "Second".into())]));
        view_action(Action::PageChannels(1), &mut model).unwrap();
        assert!(view_action(Action::PageChannels(usize::MAX), &mut model).is_err());
        assert_eq!(model.frame.channel_start, 1);
        model.navigate(Scope::Drive);
        assert!(model.frame.channel_choices.is_none());
        assert!(view_action(Action::PageChannels(0), &mut model).is_err());
    }

    #[tokio::test]
    async fn late_phone_code_actions_never_reach_another_challenge() {
        // Passive local Session is deliberately used so no SDK account or
        // network can exist; the real IO entry must reject stale actions
        // before trying to verify or clear anything on that session.
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("isolated");
        let mut session = Session::open(profile.clone(), false, false).await.unwrap();
        let out = Arc::new(Mutex::new(MailSlot::default()));
        let mut model = Model::new(Mode::TelegramReadOnly);
        let phone = json!({"auth":"phone", "mode":"telegram"});
        let code = json!({"auth":"code", "mode":"telegram"});
        model.refresh_state(&phone);
        model.refresh_state(&code);
        let old = model.frame.login_challenge;
        assert!(model.frame.current_phone_challenge(old));
        model.refresh_state(&code);
        assert_eq!(old, model.frame.login_challenge);
        model.refresh_state(&phone); // user went back before trying the next number
        assert_eq!(model.frame.login_challenge, 0);
        assert!(!model.frame.current_phone_challenge(old));
        model.refresh_state(&code);
        let new = model.frame.login_challenge;
        assert_ne!(old, new);
        assert!(model.frame.current_phone_challenge(new));
        for stale in [
            Action::VerifyPhoneCode {
                code: String::new(),
                challenge: old,
            },
            Action::ChangePhone { challenge: old },
        ] {
            assert_eq!(
                io_action(stale, &mut session, &mut model, &profile, &out)
                    .await
                    .err()
                    .as_deref(),
                Some("This action is not available")
            );
            assert_eq!(model.frame.login_challenge, new);
        }
        model.refresh_state(&json!({"auth":"ready","mode":"telegram"}));
        assert!(!model.frame.current_phone_challenge(new));
        assert!(!profile.join("account").exists());
    }
    #[test]
    fn qr_never_exposes_an_auth_url_or_non_boolean_data() {
        assert!(
            qr_from(&json!({"qrMatrix":[[true]],"expiresAt":42,"url":"do not display"})).is_none()
        );
        let rows = vec![vec![true; 21]; 21];
        let result =
            qr_from(&json!({"qrMatrix":rows,"expiresAt":42,"url":"do not display"})).unwrap();
        assert_eq!(result.matrix.len(), 21);
        assert_eq!(result.expires_at, 42);
    }
    #[test]
    fn real_offline_actor_reads_exact_file_and_recursive_folder_info_without_mutation() {
        let work = tempfile::tempdir().unwrap();
        let profile = work.path().join("profile");
        let source = work.path().join("actor-info.txt");
        let payload = b"synthetic data must never appear in a metadata reply";
        std::fs::write(&source, payload).unwrap();
        let mut c = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut c, |s| s.catalog_loaded && !s.busy);
        c.dispatch(Action::CreateFolder("Parent".into())).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "Parent")
        });
        let folder_id = c.snapshot().rows[0].id.clone();
        c.dispatch(Action::Open(folder_id.clone())).unwrap();
        wait_for(&mut c, |s| s.path() == "/Parent");
        c.dispatch(Action::CreateFolder("Nested".into())).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "Nested")
        });
        let nested_id = c.snapshot().rows[0].id.clone();
        c.dispatch(Action::Open(nested_id)).unwrap();
        wait_for(&mut c, |s| s.path() == "/Parent/Nested");
        c.dispatch(Action::Upload(vec![source])).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "actor-info.txt")
        });
        let before = std::fs::read(profile.join("catalog.json")).unwrap();
        let file_id = c.snapshot().rows[0].id.clone();
        c.dispatch(Action::InspectFileInfo {
            id: file_id.clone(),
            serial: 1,
        })
        .unwrap();
        assert!(!c.snapshot().busy);
        wait_for(&mut c, |s| {
            s.file_info.as_ref().is_some_and(|r| r.serial == 1)
        });
        let file = c
            .snapshot()
            .file_info
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .unwrap();
        assert_eq!(file.name, "actor-info.txt");
        assert_eq!(file.parent, "/Parent/Nested");
        assert_eq!(file.total_bytes, Some(payload.len() as u64));
        assert!(file.modified_ms.is_some() && !file.encrypted && file.folder.is_none());
        assert!(!format!("{file:?}").contains("never appear"));

        c.dispatch(Action::Navigate(Scope::Drive)).unwrap();
        wait_for(&mut c, |s| s.path() == "/" && s.file_info.is_none());
        c.dispatch(Action::InspectFileInfo {
            id: folder_id.clone(),
            serial: 2,
        })
        .unwrap();
        wait_for(&mut c, |s| {
            s.file_info.as_ref().is_some_and(|r| r.serial == 2)
        });
        let folder = c
            .snapshot()
            .file_info
            .as_ref()
            .unwrap()
            .result
            .as_ref()
            .unwrap();
        assert_eq!(folder.total_bytes, Some(payload.len() as u64));
        let contents = folder.folder.as_ref().unwrap();
        assert_eq!((contents.files, contents.folders), (1, 1));
        assert_eq!(contents.breakdown[0].percent_tenths, Some(1000));
        assert_eq!(std::fs::read(profile.join("catalog.json")).unwrap(), before);

        // Controller still sees Drive, but queued Archive navigation wins at
        // the actor. Its exact row lookup must refuse the obsolete id.
        c.dispatch(Action::Navigate(Scope::Archived)).unwrap();
        c.dispatch(Action::InspectFileInfo {
            id: folder_id.clone(),
            serial: 3,
        })
        .unwrap();
        wait_for(&mut c, |s| {
            s.scope == Scope::Archived && s.file_info.as_ref().is_some_and(|r| r.serial == 3)
        });
        assert_eq!(
            c.snapshot().file_info.as_ref().unwrap().result,
            Err(FileInfoIssue::Missing)
        );
        assert!(
            c.dispatch(Action::InspectFileInfo {
                id: file_id,
                serial: 4
            })
            .is_err()
        );
        c.dispatch(Action::Navigate(Scope::Drive)).unwrap();
        wait_for(&mut c, |s| {
            s.scope == Scope::Drive && s.row(&folder_id).is_some()
        });
        c.dispatch(Action::InspectFileInfo {
            id: folder_id,
            serial: 5,
        })
        .unwrap();
        c.dispatch(Action::Navigate(Scope::Archived)).unwrap();
        wait_for(&mut c, |s| {
            assert!(
                s.file_info.is_none(),
                "an obsolete reply was adopted during navigation"
            );
            s.scope == Scope::Archived
        });
        c.request_shutdown();
        let until = std::time::Instant::now() + Duration::from_secs(5);
        while !c.shutdown_ready() && std::time::Instant::now() < until {
            c.poll();
            thread::sleep(Duration::from_millis(5));
        }
        assert!(c.shutdown_ready());
    }

    #[tokio::test]
    async fn self_account_attempt_is_terminal_until_a_new_ready_generation() {
        let mut flow = CurrentAccountFlow::default();
        flow.arm(|| Some(Box::pin(async { None })));
        assert!(flow.result().await.is_none());
        assert!(flow.pending.is_none());
        flow.arm(|| panic!("a missing photo or failed identity must not retry"));
        let mut frame = Snapshot::starting(Mode::TelegramReadOnly);
        flow.logout(&mut frame);
        flow.arm(|| panic!("do not rearm while processing logout"));
        assert!(frame.account.is_none());
        flow.reset();
        flow.arm(|| Some(Box::pin(async { None })));
        assert!(flow.result().await.is_none());
    }

    #[test]
    fn info_lookup_fails_closed_for_unloaded_or_ambiguous_records() {
        let f = cat::folder_record("/", "Synthetic", "local", 13);
        let mut m = Model::new(Mode::Offline);
        m.refresh_state(&json!({"auth":"ready","language":"en"}));
        assert_eq!(
            inspect_file_info(&m.frame, std::slice::from_ref(&f), f.id()),
            Err(FileInfoIssue::Unavailable)
        );
        m.frame.catalog_loaded = true;
        m.project(std::slice::from_ref(&f), 13).unwrap();
        assert!(inspect_file_info(&m.frame, std::slice::from_ref(&f), f.id()).is_ok());
        assert_eq!(
            inspect_file_info(&m.frame, &[f.clone(), f.clone()], f.id()),
            Err(FileInfoIssue::Missing)
        );
    }

    #[test]
    fn mail_is_latest_and_retains_completion_flag() {
        let m = Arc::new(Mutex::new(MailSlot::default()));
        let mut a = Snapshot::starting(Mode::Offline);
        a.status = "old".into();
        publish(&m, a, true, 0);
        let mut b = Snapshot::starting(Mode::Offline);
        b.status = "new".into();
        publish(&m, b, false, 2);
        progress(&m, "progress".into());
        let merged = std::mem::take(&mut m.lock().unwrap().pending);
        assert_eq!(merged.frame.unwrap().status, "new");
        assert!(merged.completed_io);
        assert_eq!(merged.completed_views, 2);
        assert_eq!(merged.progress.as_deref(), Some("progress"));
    }
    #[test]
    fn mailbox_wakes_pending_delivery_and_never_calls_the_host_under_its_lock() {
        let slot = Arc::new(Mutex::new(MailSlot::default()));
        let weak = Arc::downgrade(&slot);
        let (notify, received) = std::sync::mpsc::channel();
        let wake: MailboxWake = Arc::new(move || {
            let slot = weak.upgrade().unwrap();
            assert!(
                slot.try_lock().is_ok(),
                "notification held the mailbox lock"
            );
            notify.send(()).unwrap();
        });

        // Even a completion-only registration race gets a wake. Delivery
        // and the callback are separate; polling must not consume the latter.
        thumbnails_done(&slot, 4);
        install_mailbox_wake(&slot, Some(Arc::clone(&wake)));
        received.try_recv().unwrap();
        let merged = std::mem::take(&mut slot.lock().unwrap().pending);
        assert_eq!(merged.thumbnails_done, Some(4));
        install_mailbox_wake(&slot, Some(wake));
        assert!(received.try_recv().is_err());

        let mut first = Snapshot::starting(Mode::Offline);
        first.status = "first".into();
        publish(&slot, first, true, 1);
        progress(&slot, "coalesced interim".into());
        let mut final_frame = Snapshot::starting(Mode::Offline);
        final_frame.status = "final".into();
        publish(&slot, final_frame, false, 2);
        assert_eq!(received.try_iter().count(), 3);
        let delivery = std::mem::take(&mut slot.lock().unwrap().pending);
        assert_eq!(delivery.frame.unwrap().status, "final");
        assert_eq!(delivery.completed_views, 3);
        assert!(delivery.completed_io);
        assert!(delivery.progress.is_none());

        progress(&slot, "still attached".into());
        received.try_recv().unwrap();
        install_mailbox_wake(&slot, None);
        thumbnails_done(&slot, 5);
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn actual_offline_actor_notifies_on_start_and_navigation_without_timer_polling() {
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().canonicalize().unwrap().join("profile");
        let mut c = Controller::start(profile, false, false).unwrap();
        let (signal, wakes) = std::sync::mpsc::sync_channel(1);
        c.set_mailbox_wake(Some(Arc::new(move || {
            // Just like an auto-reset host event: multiple actor deliveries
            // may accumulate before one nonblocking frontend poll.
            let _ = signal.try_send(());
        })));
        let adopt = |c: &mut Controller, predicate: &dyn Fn(&Snapshot) -> bool| {
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            loop {
                assert!(
                    wakes
                        .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
                        .is_ok(),
                    "worker did not signal ready mail; last auth={:?}, scope={:?}",
                    c.snapshot().auth,
                    c.snapshot().scope,
                );
                c.poll();
                assert_ne!(
                    c.snapshot().auth,
                    Auth::Unavailable,
                    "synthetic worker initialization failed: {}",
                    c.snapshot().status
                );
                if predicate(c.snapshot()) {
                    return;
                }
            }
        };
        adopt(&mut c, &|s| s.ready && s.catalog_loaded);
        let start = std::time::Instant::now();
        c.dispatch(Action::Navigate(Scope::Recent)).unwrap();
        adopt(&mut c, &|s| s.scope == Scope::Recent);
        eprintln!(
            "offline synthetic navigation dispatch→mailbox adoption: {:?}",
            start.elapsed()
        );
        c.set_mailbox_wake(None);
    }

    fn wait_for(c: &mut Controller, test: impl Fn(&Snapshot) -> bool) {
        let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
        loop {
            c.poll();
            if test(c.snapshot()) {
                return;
            }
            assert!(
                std::time::Instant::now() < until,
                "condition never arrived: {}",
                c.snapshot().status
            );
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    fn wait_for_quick(c: &mut Controller, serial: u64) -> SearchSuggestions {
        let deadline = std::time::Instant::now() + Duration::from_secs(12);
        loop {
            c.poll();
            if let Some(offer) = c.take_search_suggestions() {
                assert_eq!(offer.serial, serial);
                return offer;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "suggestions never arrived"
            );
            std::thread::sleep(Duration::from_millis(8));
        }
    }

    #[test]
    fn quick_suggestions_prefilter_all_trash_before_ranking_and_cap_at_five() {
        fn file(id: &str, name: &str, folder: &str, trashed: bool, archived: bool) -> TeleFile {
            serde_json::from_value(json!({
                "id": id, "name": name, "folderPath": folder, "mime": "text/plain",
                "trashed": trashed, "archived": archived
            }))
            .unwrap()
        }
        let mut files = (0..70)
            .map(|i| file(&format!("trash-{i}"), "needle", "/", true, false))
            .collect::<Vec<_>>();
        files.extend([
            file("backup", "needle Alpha", "/TeleDrive Backups", false, false),
            file("archived", "needle Beta", "/", false, true),
            file("full", "needle", "/", false, false),
            file("D", "needle Delta", "/", false, false),
            file("E", "needle Echo", "/", false, false),
            file("F", "needle Foxtrot", "/", false, false),
            file("Z", "needle Zulu", "/", false, false),
        ]);
        let mut ranking = QuickCatalog::default();
        let rows = ranking.rows(&files, "needle");
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["full", "backup", "archived", "D", "E"]
        );
        assert!(rows[2].archived);
        let selected = &rows[0];
        assert!(current_suggestion(&files, selected).is_some());
        let index = files.iter().position(|f| f.id() == "full").unwrap();
        files[index].set("trashed", true);
        assert!(current_suggestion(&files, selected).is_none());
        files[index].set("trashed", false);
        files[index].set("name", "renamed needle");
        assert!(current_suggestion(&files, selected).is_none());
        files[index].set("name", "needle");
        files.push(files[index].clone());
        assert!(current_suggestion(&files, selected).is_none());
    }

    #[test]
    fn quick_suggestions_are_independent_and_only_current_offers_open_off_view() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("suggestions");
        let local = dir.path().join("needle-motion.txt");
        std::fs::write(&local, "Synthetic preview text").unwrap();
        let mut c = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut c, |s| s.ready && s.catalog_loaded && !s.busy);
        c.dispatch(Action::CreateFolder("Collection".into()))
            .unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "Collection")
        });
        let parent = c
            .snapshot()
            .rows
            .iter()
            .find(|r| r.name == "Collection")
            .unwrap()
            .id
            .clone();
        c.dispatch(Action::Open(parent)).unwrap();
        wait_for(&mut c, |s| s.path() == "/Collection");
        c.dispatch(Action::CreateFolder("needle folder".into()))
            .unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "needle folder")
        });
        let dir_id = c
            .snapshot()
            .rows
            .iter()
            .find(|r| r.name == "needle folder")
            .unwrap()
            .id
            .clone();
        c.dispatch(Action::Upload(vec![local])).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "needle-motion.txt")
        });
        let file_id = c
            .snapshot()
            .rows
            .iter()
            .find(|r| r.name == "needle-motion.txt")
            .unwrap()
            .id
            .clone();
        c.dispatch(Action::Search("committed-xyz".into())).unwrap();
        c.dispatch(Action::SetCategory(Some(cat::FileCategory::Images)))
            .unwrap();
        wait_for(&mut c, |s| {
            s.scope == Scope::Search && s.category == Some(cat::FileCategory::Images)
        });
        assert!(c.snapshot().rows.is_empty());
        let pre_catalog = std::fs::read(profile.join("catalog.json")).unwrap();
        let before = c.snapshot().status.clone();
        assert_eq!(c.pending_views, 0);
        assert!(c.request_search_suggestions(1, Some("needle".into())));
        assert!(!c.snapshot().busy && !c.pending_io && c.pending_views == 0);
        assert!(c.has_pending());
        let offer = wait_for_quick(&mut c, 1);
        assert_eq!(offer.rows.len(), 2);
        assert!(offer.rows.iter().any(|r| r.id == dir_id));
        assert!(offer.rows.iter().any(|r| r.id == file_id));
        assert_eq!(c.snapshot().query, "committed-xyz");
        assert_eq!(c.snapshot().category, Some(cat::FileCategory::Images));
        assert_eq!(c.snapshot().status, before);
        assert_eq!(
            std::fs::read(profile.join("catalog.json")).unwrap(),
            pre_catalog
        );
        assert_eq!(c.pending_views, 0);
        assert!(!c.snapshot().busy && !c.quick_pending);
        assert!(c.dispatch(Action::Open(dir_id.clone())).is_err());
        assert!(
            c.dispatch(Action::OpenSearchSuggestion {
                serial: 1,
                id: "forged".into()
            })
            .is_err()
        );

        assert!(c.request_search_suggestions(2, Some("".into())));
        assert!(c.take_search_suggestions().is_none());
        assert!(
            c.dispatch(Action::OpenSearchSuggestion {
                serial: 1,
                id: dir_id.clone()
            })
            .is_err()
        );
        assert!(!c.request_search_suggestions(1, Some("needle".into())));
        // Coalesced drafts cannot leak the superseded serial or alter the
        // committed query, regardless of how far the earlier CPU work got.
        assert!(c.request_search_suggestions(3, Some("old needle".into())));
        assert!(c.request_search_suggestions(4, Some("needle folder".into())));
        let _ = wait_for_quick(&mut c, 4);
        assert!(
            c.dispatch(Action::OpenSearchSuggestion {
                serial: 3,
                id: dir_id.clone()
            })
            .is_err()
        );

        c.dispatch(Action::Navigate(Scope::Trash)).unwrap();
        wait_for(&mut c, |s| s.scope == Scope::Trash);
        assert!(!c.snapshot().permits("preview"));
        assert!(c.request_search_suggestions(5, Some("needle-motion".into())));
        let preview_offer = wait_for_quick(&mut c, 5);
        assert!(preview_offer.rows.iter().any(|r| r.id == file_id));
        c.dispatch(Action::OpenSearchSuggestion {
            serial: 5,
            id: file_id,
        })
        .unwrap();
        // The presenter's post-click clearing must not race the queued open.
        assert!(c.request_search_suggestions(6, None));
        wait_for(&mut c, |s| s.preview.is_some() && !s.busy);
        assert_eq!(c.snapshot().scope, Scope::Trash);
        assert_eq!(
            c.snapshot().preview.as_ref().unwrap().content["text"],
            "Synthetic preview text"
        );

        assert!(c.request_search_suggestions(7, Some("needle folder".into())));
        let folder_offer = wait_for_quick(&mut c, 7);
        assert!(folder_offer.rows.iter().any(|r| r.id == dir_id));
        c.dispatch(Action::OpenSearchSuggestion {
            serial: 7,
            id: dir_id,
        })
        .unwrap();
        assert!(c.request_search_suggestions(8, None));
        wait_for(&mut c, |s| {
            s.scope == Scope::Drive && s.path() == "/Collection/needle folder"
        });
        assert!(c.snapshot().preview.is_none());
        assert!(c.snapshot().query.is_empty());
    }

    #[test]
    fn corrupt_proxy_leaves_live_settings_available_but_preserves_the_file() {
        let work = tempfile::tempdir().unwrap();
        let profile = work.path().join("recovery");
        std::fs::create_dir(&profile).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&profile, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let sidecar = profile.join("telegram-proxy.json");
        let bad = b"invalid synthetic configuration";
        std::fs::write(&sidecar, bad).unwrap();
        let mut c = Controller::start(profile.clone(), true, false).unwrap();
        wait_for(&mut c, |s| s.auth == Auth::Unavailable && !s.busy);
        assert_eq!(c.snapshot().proxy.feedback, Some(ProxyFeedback::Unreadable));
        assert!(c.snapshot().can_open_login_network_settings());
        assert!(!c.snapshot().proxy.editable);
        c.dispatch(Action::Navigate(Scope::Settings)).unwrap();
        wait_for(&mut c, |s| s.scope == Scope::Settings);
        c.dispatch(Action::SetProxy(ProxyChange::Direct)).unwrap();
        wait_for(&mut c, |s| {
            s.proxy.feedback == Some(ProxyFeedback::BadRoute)
        });
        assert_eq!(std::fs::read(&sidecar).unwrap(), bad);
        assert!(!profile.join("account").exists());
    }

    #[test]
    fn proxy_probe_saves_only_on_success_and_changes_route_only_after_restart() {
        use crate::proxy_config::ProxyEndpoint;
        use tokio::{
            io::{AsyncReadExt, AsyncWriteExt},
            net::TcpListener,
        };
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let work = tempfile::tempdir().unwrap();
            let profile = work.path();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(profile, std::fs::Permissions::from_mode(0o700)).unwrap();
            }
            let mut model = Model::new(Mode::TelegramReadOnly);
            let sentinel =
                ProxyRoute::Custom(ProxyEndpoint::parse("socks5://127.0.0.1:1080").unwrap());
            sentinel.save(profile).unwrap();
            model.frame.proxy.running = Some(sentinel.clone());
            model.frame.proxy.saved = Some(sentinel.clone());
            model.frame.proxy.editable = true;
            for outcome in [5, 0] {
                // A loopback-only canned SOCKS response. This fixture never
                // opens a connection to the requested target or reads an account.
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let endpoint =
                    ProxyEndpoint::parse(&format!("socks5://{}", listener.local_addr().unwrap()))
                        .unwrap();
                let fixture = tokio::spawn(async move {
                    let (mut socket, _) = listener.accept().await.unwrap();
                    let mut greeting = [0; 3];
                    socket.read_exact(&mut greeting).await.unwrap();
                    assert_eq!(greeting, [5, 1, 0]);
                    socket.write_all(&[5, 0]).await.unwrap();
                    let mut request = [0; 10];
                    socket.read_exact(&mut request).await.unwrap();
                    assert_eq!(&request[..4], &[5, 1, 0, 1]);
                    socket
                        .write_all(&[5, outcome, 0, 1, 127, 0, 0, 1, 0, 0])
                        .await
                        .unwrap();
                });
                let expected = ProxyRoute::Custom(endpoint.clone());
                let got =
                    change_proxy(profile, &mut model, ProxyChange::TestAndSave(endpoint)).await;
                tokio::time::timeout(Duration::from_secs(3), fixture)
                    .await
                    .unwrap()
                    .unwrap();
                if outcome == 0 {
                    assert_eq!(got, Ok(()));
                    assert!(model.frame.proxy.latency.is_some());
                    assert_eq!(model.frame.proxy.saved.as_ref(), Some(&expected));
                    assert_eq!(ProxyRoute::load(profile).unwrap(), expected);
                } else {
                    assert_eq!(got, Err(ProxyFeedback::ProbeFailed));
                    assert!(model.frame.proxy.latency.is_none());
                    assert_eq!(model.frame.proxy.saved.as_ref(), Some(&sentinel));
                    assert_eq!(ProxyRoute::load(profile).unwrap(), sentinel);
                    model.frame.proxy.feedback = Some(ProxyFeedback::ProbeFailed);
                    change_proxy(profile, &mut model, ProxyChange::SaveFailedCandidate)
                        .await
                        .unwrap();
                    assert!(model.frame.proxy.latency.is_none());
                    assert_eq!(ProxyRoute::load(profile).unwrap(), expected);
                    assert_eq!(
                        change_proxy(profile, &mut model, ProxyChange::SaveFailedCandidate).await,
                        Err(ProxyFeedback::BadRoute)
                    );
                }
                assert_eq!(model.frame.proxy.running.as_ref(), Some(&sentinel));
            }
            change_proxy(profile, &mut model, ProxyChange::Direct)
                .await
                .unwrap();
            assert_eq!(ProxyRoute::load(profile).unwrap(), ProxyRoute::Direct);
            assert!(model.frame.proxy.latency.is_none());
            assert_eq!(model.frame.proxy.running.as_ref(), Some(&sentinel));
            let mut offline = Model::new(Mode::Offline);
            offline.frame.proxy.editable = true; // defense in depth against a bad UI capability
            assert_eq!(
                change_proxy(profile, &mut offline, ProxyChange::Direct).await,
                Err(ProxyFeedback::BadRoute)
            );
            assert!(!profile.join("account").exists());
        });
    }
    #[test]
    fn real_offline_actor_uploads_lists_previews_downloads_and_closes_safely() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("independent-profile");
        let source = root.path().join("hello.txt");
        let sink = root.path().join("downloaded.txt");
        let body = b"Real local Session through the Windows worker";
        std::fs::write(&source, body).unwrap();
        let mut c = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut c, |s| s.ready && s.catalog_loaded && !s.busy);
        assert_eq!(c.snapshot().mode, Mode::Offline);
        assert!(c.snapshot().permits("download"));
        c.dispatch(Action::CreateFolder("Docs".into())).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|f| f.name == "Docs")
        });
        let folder = c
            .snapshot()
            .rows
            .iter()
            .find(|f| f.name == "Docs")
            .unwrap()
            .id
            .clone();
        c.dispatch(Action::Open(folder)).unwrap();
        assert!(c.has_pending());
        wait_for(&mut c, |s| s.path() == "/Docs");
        assert!(!c.has_pending());
        c.dispatch(Action::Upload(vec![source])).unwrap();
        wait_for(&mut c, |s| {
            !s.busy && s.rows.iter().any(|f| f.name == "hello.txt")
        });
        let id = c
            .snapshot()
            .rows
            .iter()
            .find(|f| f.name == "hello.txt")
            .unwrap()
            .id
            .clone();
        c.dispatch(Action::Open(id.clone())).unwrap();
        wait_for(&mut c, |s| s.preview.is_some() && !s.busy);
        assert_eq!(
            c.snapshot().preview.as_ref().unwrap().content["text"],
            std::str::from_utf8(body).unwrap()
        );
        c.dispatch(Action::Download {
            id: id.clone(),
            path: sink.clone(),
        })
        .unwrap();
        wait_for(&mut c, |s| !s.busy);
        assert_eq!(std::fs::read(&sink).unwrap(), body);
        c.dispatch(Action::Star { id, starred: true }).unwrap();
        wait_for(&mut c, |s| !s.busy && s.rows.iter().any(|f| f.starred));
        c.request_shutdown();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
        while !c.shutdown_ready() {
            c.poll();
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        assert!(c.dispatch(Action::Refresh).is_err());
        // Reopen proves the original profile lock was released, not leaked.
        let mut next = Controller::start(profile, false, false).unwrap();
        wait_for(&mut next, |s| s.ready && s.catalog_loaded && !s.busy);
        next.request_shutdown();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
        while !next.shutdown_ready() {
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    fn close(c: &mut Controller) {
        c.request_shutdown();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(12);
        while !c.shutdown_ready() {
            c.poll();
            assert!(std::time::Instant::now() < until);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }
    #[test]
    fn same_profile_is_exclusive_then_reopens_unchanged() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let mut a = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut a, |s| s.ready && s.catalog_loaded && !s.busy);
        a.dispatch(Action::CreateFolder("Keep this".into()))
            .unwrap();
        wait_for(&mut a, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "Keep this")
        });
        let snapshot = std::fs::read(profile.join("catalog.json")).unwrap();

        let mut b = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut b, |s| s.auth == Auth::Unavailable && !s.busy);
        assert_eq!(
            b.snapshot().status,
            startup_failure(startup_language(), ProfileOpenIssue::InUse)
        );
        assert!(!b.snapshot().ready);
        assert_eq!(
            std::fs::read(profile.join("catalog.json")).unwrap(),
            snapshot
        );
        close(&mut b);

        let mut c = Controller::start(profile.clone(), false, false).unwrap();
        let waiting = startup_language().text(
            "Waiting for the other window to release this profile…",
            "Ожидание освобождения профиля другим окном…",
        );
        wait_for(&mut c, |s| s.status == waiting);
        close(&mut a);
        wait_for(&mut c, |s| {
            s.ready && !s.busy && s.rows.iter().any(|r| r.name == "Keep this")
        });
        assert_eq!(
            std::fs::read(profile.join("catalog.json")).unwrap(),
            snapshot
        );
        close(&mut c);
    }
    #[test]
    fn sync_clock_is_live_only_reschedulable_and_backs_off() {
        let begin = tokio::time::Instant::now();
        let mut frame = Snapshot::starting(Mode::Offline);
        frame.ready = true;
        frame.auth = Auth::Ready;
        let mut clock = SyncClock::default();
        clock.configure(&frame, begin);
        assert!(clock.next.is_none());
        frame.mode = Mode::TelegramReadOnly;
        clock.configure(&frame, begin);
        assert_eq!(clock.next, Some(begin + Duration::from_secs(30)));
        clock.ran(begin, false);
        assert_eq!(clock.next, Some(begin + Duration::from_secs(90)));
        frame.sync_interval = SyncInterval::Seconds15;
        clock.configure(&frame, begin);
        assert_eq!(clock.next, Some(begin + Duration::from_secs(15)));
        frame.sync_interval = SyncInterval::Manual;
        clock.configure(&frame, begin);
        assert!(clock.next.is_none());
        frame.sync_interval = SyncInterval::Seconds30;
        frame.auth = Auth::Phone;
        clock.configure(&frame, begin);
        assert!(clock.next.is_none());
    }

    fn isolated_profile_root() -> tempfile::TempDir {
        #[cfg(windows)]
        {
            let base = std::env::var_os("LOCALAPPDATA").expect("runner per-user data folder");
            tempfile::tempdir_in(base).unwrap()
        }
        #[cfg(not(windows))]
        tempfile::tempdir().unwrap()
    }
    #[test]
    fn actor_backs_up_a_selected_temp_folder_and_reopens_its_schedule() {
        use crate::backup_engine::{BackupStatus, Schedule};
        use crate::state::BackupRequest;
        let root = isolated_profile_root();
        let profile = root.path().join("profile");
        let input = root.path().join("selected");
        std::fs::create_dir(&input).unwrap();
        let source = input.join("note.txt");
        std::fs::write(&source, b"Only this synthetic document").unwrap();
        let mut actor = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut actor, |s| s.ready && s.backup.view.is_some());
        actor
            .dispatch(Action::Backup(BackupRequest::Add(input)))
            .unwrap();
        wait_for(&mut actor, |s| {
            s.backup.view.as_ref().is_some_and(|v| v.sources.len() == 1)
        });
        actor
            .dispatch(Action::Backup(BackupRequest::SetSchedule(Schedule::Hours6)))
            .unwrap();
        wait_for(&mut actor, |s| {
            s.backup
                .view
                .as_ref()
                .is_some_and(|v| v.schedule == Schedule::Hours6)
        });
        actor.dispatch(Action::Backup(BackupRequest::Run)).unwrap();
        wait_for(&mut actor, |s| {
            !s.backup.running
                && s.backup
                    .view
                    .as_ref()
                    .and_then(|v| v.last_run.as_ref())
                    .is_some_and(|run| run.status == BackupStatus::Success && run.copied == 1)
        });
        let view = actor.snapshot().backup.view.as_ref().unwrap();
        let saved = std::fs::read_dir(&view.output)
            .unwrap()
            .filter_map(Result::ok)
            .find(|file| file.path().extension().is_some_and(|x| x == "snapshot"))
            .unwrap();
        assert_eq!(
            std::fs::read(saved.path()).unwrap(),
            b"Only this synthetic document"
        );
        assert_eq!(
            std::fs::read(source).unwrap(),
            b"Only this synthetic document"
        );
        close(&mut actor);
        let mut reopened = Controller::start(profile, false, false).unwrap();
        wait_for(&mut reopened, |s| {
            s.ready
                && s.backup
                    .view
                    .as_ref()
                    .is_some_and(|v| v.schedule == Schedule::Hours6 && v.last_run.is_some())
        });
        close(&mut reopened);
    }

    #[test]
    fn visible_thumbnail_queue_uses_the_protected_offline_copy() {
        let root = isolated_profile_root();
        let profile = root.path().join("profile");
        let path = root.path().join("fixture.png");
        let original = [
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 2, 0, 0, 0, 2,
            8, 6, 0, 0, 0, 114, 182, 13, 36, 0, 0, 0, 18, 73, 68, 65, 84, 120, 156, 99, 248, 207,
            192, 240, 31, 12, 129, 52, 24, 0, 0, 73, 200, 9, 247, 249, 171, 182, 13, 0, 0, 0, 0,
            73, 69, 78, 68, 174, 66, 96, 130,
        ];
        std::fs::write(&path, original).unwrap();
        let mut actor = Controller::start(profile, false, false).unwrap();
        wait_for(&mut actor, |s| s.ready && !s.busy);
        actor.dispatch(Action::Upload(vec![path.clone()])).unwrap();
        wait_for(&mut actor, |s| {
            !s.busy && s.rows.iter().any(|r| r.name == "fixture.png")
        });
        let id = actor
            .snapshot()
            .rows
            .iter()
            .find(|r| r.name == "fixture.png")
            .unwrap()
            .id
            .clone();
        std::fs::write(&path, b"changed after local import").unwrap();
        assert!(actor.set_visible_thumbnails(vec![id.clone()]));
        wait_for(&mut actor, |s| s.thumbnail(&id).is_some());
        let thumb = actor.snapshot().thumbnail(&id).unwrap();
        assert_eq!((thumb.width, thumb.height), (2, 2));
        assert_eq!(&thumb.bgra[..4], &[0, 0, 255, 255]);
        close(&mut actor);
    }

    #[test]
    fn invalid_catalog_is_not_misdiagnosed_or_replaced() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let mut a = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut a, |s| s.ready && s.catalog_loaded && !s.busy);
        close(&mut a);
        let invalid = b"{ incomplete json";
        std::fs::write(profile.join("catalog.json"), invalid).unwrap();
        let mut b = Controller::start(profile.clone(), false, false).unwrap();
        wait_for(&mut b, |s| s.auth == Auth::Unavailable && !s.busy);
        assert_eq!(
            b.snapshot().status,
            startup_failure(startup_language(), ProfileOpenIssue::InvalidMetadata)
        );
        assert_eq!(
            std::fs::read(profile.join("catalog.json")).unwrap(),
            invalid
        );
        close(&mut b);
    }
}
