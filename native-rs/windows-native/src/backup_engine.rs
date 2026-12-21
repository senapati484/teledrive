// SPDX-License-Identifier: GPL-3.0-only
//! Local stage of opt-in device backups. The native actor owns the private profile
//! lock. Blocking calls here belong on a worker, not the window thread.
//! Snapshots are plain local bytes, protected by their per-user directory;
//! only a separately confirmed binding permits the actor to mirror them.
#[path = "backup_mirror.rs"]
pub(crate) mod mirror;

use cap_primitives::fs::{FollowSymlinks, OpenOptions, open, open_dir_nofollow};
use cap_std::{ambient_authority, fs::Dir};
use re_teledrive_content::backup::{
    Entry, IncrementalBackend, ManifestStore, RunOptions, WalkedFile, content_sha256,
    manifest_segment,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs::{self, File, Metadata},
    io::{self, ErrorKind, Read, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};
use tempfile::NamedTempFile;

const CHANNEL: &str = "windows-native-local-backup-v1";
const FOLDER: &str = "device_backup";
const OBJECTS: &str = "objects";
const MANIFESTS: &str = "backup_manifests";
const SETTINGS: &str = "settings.json";
const MAX_ROOTS: usize = 16;
const MAX_DEPTH: usize = 48;
const MAX_ENTRIES: usize = 25_000;
const MAX_PATH_BYTES: usize = 4096;
const MAX_WALK_PATH_BYTES: usize = 16 * 1024 * 1024;
const MAX_SETTINGS_BYTES: u64 = 128 * 1024;
const GIB: u64 = 1024 * 1024 * 1024;
const MAX_FILE_BYTES: u64 = 8 * GIB;
const MAX_RUN_BYTES: u64 = 64 * GIB;
const MAX_STORE_BYTES: u64 = 128 * GIB;
const MAX_OBJECTS: usize = 100_000;

fn bad(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}
fn interrupted() -> io::Error {
    io::Error::new(ErrorKind::Interrupted, "local backup cancelled")
}
fn is_cancelled(flag: &AtomicBool) -> bool {
    flag.load(Ordering::Relaxed)
}
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|v| u64::try_from(v.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}
fn unix_ms(time: SystemTime) -> f64 {
    // The reused manifest stores an f64 and compares it exactly on reload.
    // Default JSON parsing can round fractional milliseconds by one ULP.
    // Keep whole, exactly representable milliseconds in the common format;
    // the native source stamp separately retains full filesystem precision.
    const MAX_EXACT_MS: u128 = (1 << 53) - 1;
    time.duration_since(UNIX_EPOCH).map_or_else(
        |e| -(e.duration().as_millis().min(MAX_EXACT_MS) as f64),
        |v| v.as_millis().min(MAX_EXACT_MS) as f64,
    )
}

#[derive(Debug, Copy, Clone, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Schedule {
    #[default]
    Off,
    /// Poll the selected trees for changes while the app is open.
    OnChange,
    Hours6,
    Hours12,
    Hours24,
}
impl Schedule {
    pub const fn from_hours(hours: u32) -> Option<Self> {
        match hours {
            0 => Some(Self::Off),
            6 => Some(Self::Hours6),
            12 => Some(Self::Hours12),
            24 => Some(Self::Hours24),
            _ => None,
        }
    }
    pub const fn hours(self) -> u32 {
        match self {
            Self::Off | Self::OnChange => 0,
            Self::Hours6 => 6,
            Self::Hours12 => 12,
            Self::Hours24 => 24,
        }
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct BackupSource {
    pub id: u64,
    pub path: PathBuf,
}
pub use re_teledrive_content::backup::Status as BackupStatus;

#[derive(Debug, Clone)]
pub struct BackupRun {
    pub status: BackupStatus,
    pub copied: u64,
    pub skipped: u64,
    pub failed: u64,
    pub missing_roots: u64,
    pub completed_unix_ms: u64,
    pub warning: Option<String>,
}

#[derive(Debug, Clone)]
pub struct BackupView {
    /// Selected private channel, or local copies only.
    pub mirror_channel: Option<i64>,
    /// Delete unchanged originals only after downloading and verifying each remote copy.
    pub cleanup: bool,
    /// User-defined glob patterns relative to each source.
    pub exclusions: Vec<String>,
    pub sources: Vec<BackupSource>,
    pub schedule: Schedule,
    pub output: PathBuf,
    pub output_ready: bool,
    pub last_run: Option<BackupRun>,
    pub next_due_unix_ms: Option<u64>,
}
impl BackupView {
    pub fn is_due(&self, unix_ms: u64) -> bool {
        self.next_due_unix_ms.is_some_and(|due| due <= unix_ms)
    }
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct FileIdentity {
    pub(crate) volume: u64,
    file: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Source {
    id: u64,
    path: PathBuf,
    identity: FileIdentity,
}
#[derive(Debug, Serialize, Deserialize)]
struct Config {
    #[serde(default)]
    mirror_channel: Option<i64>,
    #[serde(default)]
    device: String,
    #[serde(default)]
    cleanup: bool,
    #[serde(default)]
    exclusions: Vec<String>,
    version: u8,
    next_id: u64,
    sources: Vec<Source>,
    schedule: Schedule,
    schedule_changed_unix_ms: u64,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            mirror_channel: None,
            device: String::new(),
            cleanup: false,
            exclusions: Vec::new(),
            version: 1,
            next_id: 1,
            sources: vec![],
            schedule: Schedule::Off,
            schedule_changed_unix_ms: 0,
        }
    }
}

fn exclusion_set(patterns: &[String]) -> io::Result<globset::GlobSet> {
    if patterns.len() > 20 {
        return Err(bad("too many exclusion patterns"));
    }
    let mut rules = globset::GlobSetBuilder::new();
    for pattern in patterns {
        if pattern.is_empty() || pattern.len() > 240 || pattern.chars().any(char::is_control) {
            return Err(bad("invalid exclusion pattern"));
        }
        let glob = globset::GlobBuilder::new(&pattern.replace('\\', "/"))
            .case_insensitive(cfg!(windows))
            .build()
            .map_err(io::Error::other)?;
        rules.add(glob);
    }
    rules.build().map_err(io::Error::other)
}

#[derive(Clone)]
pub struct BackupEngine {
    profile: PathBuf,
    protection: Vec<FileIdentity>,
    gate: Arc<Mutex<()>>,
}
impl BackupEngine {
    pub fn open(profile: &Path) -> io::Result<Self> {
        let profile = open_chain(profile)?;
        #[cfg(windows)]
        {
            let local = known_local_app_data()?.identity();
            if profile.identity() == local || !profile.chain.contains(&local) {
                return Err(bad(
                    "local backups require a profile under the current user's LocalAppData",
                ));
            }
        }
        Ok(Self {
            profile: profile.path,
            protection: profile.chain,
            gate: Default::default(),
        })
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, ()>> {
        self.gate
            .lock()
            .map_err(|_| io::Error::other("local backup worker failed"))
    }
    fn base(&self) -> PathBuf {
        self.profile.join(FOLDER)
    }
    fn prepare(&self, include_objects: bool) -> io::Result<Vec<File>> {
        let profile = open_chain(&self.profile)?;
        if profile.chain != self.protection {
            return Err(bad("private profile moved"));
        }
        let base = self.base();
        private_dir(&base)?;
        let base_file = open_directory(&profile.file, OsStr::new(FOLDER))?;
        let mut children = Vec::new();
        if include_objects {
            for name in [OBJECTS, MANIFESTS] {
                private_dir(&base.join(name))?;
                children.push(open_directory(&base_file, OsStr::new(name))?);
            }
        }
        // Windows directory handles above don't share deletion. Keep them
        // alive across this app-owned destination's ambient-path transaction.
        children.push(base_file);
        children.push(profile.file);
        Ok(children)
    }
    fn config(&self) -> io::Result<Config> {
        let path = self.base().join(SETTINGS);
        if !checked_optional_dir(&self.base())? || checked_optional_file(&path)?.is_none() {
            return Ok(Config::default());
        }
        let file = File::open(path)?;
        if file.metadata()?.len() > MAX_SETTINGS_BYTES {
            return Err(bad("local backup configuration exceeds limit"));
        }
        let config: Config = serde_json::from_reader(file.take(MAX_SETTINGS_BYTES + 1))
            .map_err(|_| bad("invalid local backup configuration"))?;
        let mut ids = HashSet::new();
        let mut roots = HashSet::new();
        if config.version != 1
            || (config.cleanup && config.mirror_channel.is_none())
            || (config.mirror_channel.is_some()
                && (config.device.len() != 16
                    || !config.device.bytes().all(|b| b.is_ascii_hexdigit())))
            || config.next_id == 0
            || config.sources.len() > MAX_ROOTS
            || config.sources.iter().any(|s| {
                s.id == 0
                    || s.id >= config.next_id
                    || !ids.insert(s.id)
                    || !roots.insert(s.identity)
                    || !valid_absolute(&s.path)
            })
        {
            return Err(bad("invalid local backup configuration"));
        }
        exclusion_set(&config.exclusions)?;
        Ok(config)
    }
    fn write_config(&self, config: &Config) -> io::Result<()> {
        let _protected = self.prepare(false)?;
        let dir = self.base();
        let bytes = serde_json::to_vec(config).map_err(io::Error::other)?;
        if bytes.len() as u64 > MAX_SETTINGS_BYTES {
            return Err(bad("local backup configuration exceeds limit"));
        }
        let mut tmp = NamedTempFile::new_in(&dir)?;
        tmp.write_all(&bytes)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(SETTINGS)).map_err(|e| e.error)?;
        sync_dir(&dir)
    }
    fn manifest_exists(&self) -> io::Result<bool> {
        let dir = self.base().join(MANIFESTS);
        if !checked_optional_dir(&self.base())? || !checked_optional_dir(&dir)? {
            return Ok(false);
        }
        // ManifestStore uses ambient paths in its own private directory. Never
        // hand it a linked database, journal, or locking file.
        checked_optional_file(&dir.join(".re-teledrive.lock"))?;
        let prefix = manifest_segment(CHANNEL);
        let mut exists = false;
        for suffix in ["json", "journal.jsonl", "run.lock"] {
            let present = checked_optional_file(&dir.join(format!("{prefix}.{suffix}")))?.is_some();
            exists |= present && suffix != "run.lock";
        }
        Ok(exists)
    }
    fn view_config(&self, config: Config) -> io::Result<BackupView> {
        let output = self.base().join(OBJECTS);
        let output_ready = checked_optional_dir(&self.base())? && checked_optional_dir(&output)?;
        let last_run = if self.manifest_exists()? {
            let manifest = ManifestStore::new(self.base()).load(CHANNEL)?;
            manifest
                .last_result
                .zip(manifest.last_attempt_at)
                .map(|(run, finished)| BackupRun {
                    status: run.status,
                    copied: run.uploaded,
                    skipped: run.skipped,
                    failed: run.failed,
                    missing_roots: run.missing_roots.len() as u64,
                    completed_unix_ms: finished,
                    warning: if run.failed > 0 || !run.missing_roots.is_empty() {
                        Some("Some sources could not be copied. No source file was deleted.".into())
                    } else {
                        None
                    },
                })
        } else {
            None
        };
        let next_due_unix_ms = if config.schedule == Schedule::Off || config.sources.is_empty() {
            None
        } else {
            let last = last_run.as_ref().map_or(0, |run| run.completed_unix_ms);
            Some(last.max(config.schedule_changed_unix_ms).saturating_add(
                if config.schedule == Schedule::OnChange {
                    30_000
                } else {
                    u64::from(config.schedule.hours()) * 3_600_000
                },
            ))
        };
        Ok(BackupView {
            mirror_channel: config.mirror_channel,
            cleanup: config.cleanup,
            exclusions: config.exclusions,
            sources: config
                .sources
                .into_iter()
                .map(|s| BackupSource {
                    id: s.id,
                    path: s.path,
                })
                .collect(),
            schedule: config.schedule,
            output,
            output_ready,
            last_run,
            next_due_unix_ms,
        })
    }

    pub fn view(&self) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        self.view_config(self.config()?)
    }

    pub fn add_source(&self, directory: &Path) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let mut config = self.config()?;
        let dir = self.check_source(directory)?;
        if config.sources.len() >= MAX_ROOTS {
            return Err(bad("too many local backup folders"));
        }
        for saved in &config.sources {
            if dir.chain.contains(&saved.identity)
                || open_chain(&saved.path).is_ok_and(|old| old.chain.contains(&dir.identity()))
            {
                return Err(bad("local backup sources must not overlap"));
            }
        }
        let id = config.next_id;
        config.next_id = id
            .checked_add(1)
            .ok_or_else(|| bad("too many local backup sources"))?;
        if config.sources.is_empty() {
            config.schedule_changed_unix_ms = now_unix_ms();
        }
        config.sources.push(Source {
            id,
            identity: dir.identity(),
            path: dir.path,
        });
        config.cleanup = false;
        self.write_config(&config)?;
        self.view_config(config)
    }

    pub fn remove_source(&self, id: u64) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let mut config = self.config()?;
        let idx = config
            .sources
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| bad("local backup source does not exist"))?;
        config.sources.remove(idx);
        self.write_config(&config)?;
        self.view_config(config)
    }

    pub(crate) fn set_exclusions(&self, patterns: Vec<String>) -> io::Result<BackupView> {
        exclusion_set(&patterns)?;
        let _guard = self.lock()?;
        let mut config = self.config()?;
        config.exclusions = patterns;
        config.cleanup = false;
        self.write_config(&config)?;
        self.view_config(config)
    }

    pub fn set_schedule(&self, schedule: Schedule) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let mut config = self.config()?;
        if schedule != config.schedule {
            config.schedule = schedule;
            config.schedule_changed_unix_ms = now_unix_ms();
            self.write_config(&config)?;
        }
        self.view_config(config)
    }

    fn check_source(&self, path: &Path) -> io::Result<OpenedDirectory> {
        let dir = open_chain(path)?;
        if dir.chain.len() < 2
            || self.protection.contains(&dir.identity())
            || dir
                .chain
                .contains(self.protection.last().expect("profile has an identity"))
        {
            return Err(bad(
                "select a local folder outside the private profile, not an entire drive",
            ));
        }
        Ok(dir)
    }

    pub fn run(&self, cancel: &AtomicBool) -> io::Result<BackupView> {
        self.copy_sources(cancel, false, false)
    }

    pub(crate) fn copy_sources(
        &self,
        cancel: &AtomicBool,
        verify: bool,
        on_change: bool,
    ) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let config = self.config()?;
        if config.sources.is_empty() {
            return Err(bad("select a local backup folder first"));
        }
        let _protected = self.prepare(true)?;
        self.manifest_exists()?;
        let store = ManifestStore::new(self.base());
        let manifest = store.load(CHANNEL)?;
        let output = self.base().join(OBJECTS);
        let mut walk = Walk {
            exclusions: Some(exclusion_set(&config.exclusions)?),
            ..Walk::default()
        };
        let mut roots = BTreeMap::new();
        for source in &config.sources {
            if is_cancelled(cancel) || walk.at_limit {
                break;
            }
            match self.check_source(&source.path) {
                Ok(dir) if dir.identity() == source.identity => {
                    walk.visit(
                        &dir.file,
                        Path::new(""),
                        source,
                        &self.protection,
                        cancel,
                        0,
                    );
                    roots.insert(source.id, dir.file);
                }
                _ => walk.missing.push(source.path.display().to_string()),
            }
        }
        let mut changed = Vec::new();
        for file in &mut walk.files {
            if is_cancelled(cancel) {
                break;
            }
            if let Some(entry) = manifest.entries.get(&file.abs_path) {
                let current = &walk.candidates[&file.abs_path];
                let same_source = !entry.source_missing
                    && entry.size == file.size
                    && entry
                        .extra
                        .get("nativeSourceStamp")
                        .and_then(|v| v.as_str())
                        == Some(current.stamp.as_str());
                let object_present = checked_optional_file(&object_path(&output, entry.message_id))
                    .is_ok_and(|m| m.is_some_and(|m| m.len() == entry.size));
                let intact = !verify
                    || (object_present
                        && entry.hash.as_ref().is_some_and(|expected| {
                            File::open(object_path(&output, entry.message_id))
                                .and_then(content_sha256)
                                .is_ok_and(|actual| actual == *expected)
                        }));
                if same_source && object_present && intact {
                    // Match the already loaded number for older local manifests
                    // containing sub-millisecond values. Exact native identity,
                    // timestamps, size and the copy are all verified above.
                    file.mtime_ms = entry.mtime_ms;
                } else {
                    changed.push(file.abs_path.clone());
                }
            }
        }
        if on_change
            && changed.is_empty()
            && walk.failed == 0
            && walk.missing.is_empty()
            && !walk.at_limit
            && !is_cancelled(cancel)
            && manifest.last_attempt_at.is_some()
            && walk.files.len()
                == manifest
                    .entries
                    .values()
                    .filter(|e| !e.source_missing)
                    .count()
            && walk
                .files
                .iter()
                .all(|file| manifest.entries.contains_key(&file.abs_path))
        {
            // Leave the manifest, version history and last actual run time untouched.
            let mut view = self.view_config(config)?;
            view.next_due_unix_ms = Some(now_unix_ms().saturating_add(30_000));
            return Ok(view);
        }
        let existing_bytes = storage_bytes(&output, cancel);
        let mut backend = LocalBackend {
            roots,
            candidates: &walk.candidates,
            output,
            cancel,
            run_bytes: 0,
            store_bytes: if is_cancelled(cancel) {
                Usage::default()
            } else {
                existing_bytes?
            },
            next_object: u64::max(1, now_unix_ms().saturating_mul(100_000)),
        };
        let report = store.run_incremental(
            CHANNEL,
            &walk.files,
            RunOptions {
                changed_paths: &changed,
                missing_roots: &walk.missing,
                walk_complete: walk.failed == 0 && !walk.at_limit && !is_cancelled(cancel),
                // One pass: hash the copied bytes rather than pre-hashing input.
                hash_size_cap: 0,
                ..RunOptions::default()
            },
            &mut backend,
            now_unix_ms,
        )?;
        if walk.failed != 0 {
            let mut current = store.load(CHANNEL)?;
            let mut result = report.summary;
            result.failed = result.failed.saturating_add(walk.failed);
            current.last_result = Some(result);
            store.save(&mut current)?;
        }
        self.view_config(config)
    }
}

fn valid_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path
            .to_str()
            .is_some_and(|s| s.len() <= MAX_PATH_BYTES && !s.contains('\0'))
        && path.components().all(|part| match part {
            Component::Prefix(_) | Component::RootDir => true,
            Component::Normal(name) => plain_name(name),
            _ => false,
        })
}
fn plain_name(name: &OsStr) -> bool {
    name.to_str().is_some_and(|s| {
        !s.is_empty()
            && !s.chars().any(char::is_control)
            && (!cfg!(windows) || (!s.contains(':') && !s.ends_with([' ', '.'])))
    }) && matches!(Path::new(name).components().next(), Some(Component::Normal(n)) if n == name)
}
pub(crate) struct OpenedDirectory {
    pub(crate) path: PathBuf,
    pub(crate) file: File,
    pub(crate) chain: Vec<FileIdentity>,
}
impl OpenedDirectory {
    pub(crate) fn identity(&self) -> FileIdentity {
        *self.chain.last().expect("directory has an identity")
    }
}
pub(crate) fn open_chain(path: &Path) -> io::Result<OpenedDirectory> {
    if !valid_absolute(path) {
        return Err(bad("invalid local backup folder"));
    }
    let (base, components) = split_base(path)?;
    let mut file = cap_primitives::fs::open_ambient_dir(&base, ambient_authority())?;
    let mut chain = vec![directory_identity(&file)?];
    let mut canonical = base;
    for component in components {
        if chain.len() > MAX_DEPTH {
            return Err(bad("local backup folder is too deeply nested"));
        }
        file = open_directory(&file, component)?;
        chain.push(directory_identity(&file)?);
        canonical.push(component);
    }
    Ok(OpenedDirectory {
        path: canonical,
        file,
        chain,
    })
}

#[cfg(windows)]
pub(crate) fn known_local_app_data() -> io::Result<OpenedDirectory> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, ptr::null_mut, slice};
    use windows_sys::Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath},
    };
    let mut out = null_mut();
    // Request the current account's real local app directory, without
    // creating any shell folders or trusting a mutable environment setting.
    let code = unsafe { SHGetKnownFolderPath(&FOLDERID_LocalAppData, 0, null_mut(), &mut out) };
    let result = if code >= 0 && !out.is_null() {
        // The Shell documents a NUL-terminated UTF-16 allocation. Read just
        // through that terminator, bounded by the Win32 maximum path size.
        let length = (0..32_768).find(|&i| unsafe { *out.add(i) == 0 });
        length
            .ok_or_else(|| bad("invalid Windows LocalAppData path"))
            .map(|n| {
                PathBuf::from(OsString::from_wide(unsafe {
                    slice::from_raw_parts(out, n)
                }))
            })
    } else {
        Err(bad("Windows LocalAppData is unavailable"))
    };
    // SHGetKnownFolderPath assigns a CoTaskMem allocation when non-null.
    if !out.is_null() {
        unsafe { CoTaskMemFree(out.cast()) };
    }
    open_chain(&result?)
}

#[cfg(windows)]
fn split_base(path: &Path) -> io::Result<(PathBuf, Vec<&OsStr>)> {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let mut parts = path.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) => b,
            _ => {
                return Err(bad(
                    "backup requires a local drive, not a network or device path",
                ));
            }
        },
        _ => return Err(bad("backup requires an absolute local drive")),
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(bad("invalid drive root"));
    }
    let root = PathBuf::from(format!("{}:\\", char::from(drive.to_ascii_uppercase())));
    let wide: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    // NUL-terminated drive-root string; only fixed, removable, and RAM drives.
    // The Win32 documented drive types 2, 3, 6 exclude mapped network drives.
    if !matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 6) {
        return Err(bad("backup requires a local drive"));
    }
    Ok((
        root,
        parts
            .filter_map(|p| match p {
                Component::Normal(n) => Some(n),
                _ => None,
            })
            .collect(),
    ))
}
#[cfg(not(windows))]
fn split_base(path: &Path) -> io::Result<(PathBuf, Vec<&OsStr>)> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(bad("invalid local root"));
    }
    Ok((
        PathBuf::from("/"),
        parts
            .filter_map(|p| match p {
                Component::Normal(n) => Some(n),
                _ => None,
            })
            .collect(),
    ))
}

fn unsafe_link(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || m.file_type().is_symlink()
    }
    #[cfg(not(windows))]
    {
        m.file_type().is_symlink()
    }
}
fn checked_optional_dir(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() && !unsafe_link(&m) => Ok(true),
        Ok(_) => Err(bad("unsafe local backup directory")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
fn checked_optional_file(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && !unsafe_link(&m) => Ok(Some(m)),
        Ok(_) => Err(bad("unsafe local backup file")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn private_dir(path: &Path) -> io::Result<()> {
    if !checked_optional_dir(path)? {
        let builder = fs::DirBuilder::new();
        #[cfg(unix)]
        let builder = {
            use std::os::unix::fs::DirBuilderExt;
            let mut builder = builder;
            builder.mode(0o700);
            builder
        };
        match builder.create(path) {
            Ok(()) => {}
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        if !checked_optional_dir(path)? {
            return Err(bad("local backup folder disappeared"));
        }
    }
    Ok(())
}
fn sync_dir(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
pub(crate) fn open_directory(parent: &File, leaf: &OsStr) -> io::Result<File> {
    if !plain_name(leaf) {
        return Err(bad("invalid local backup directory component"));
    }
    let file = open_dir_nofollow(parent, Path::new(leaf))?;
    directory_identity(&file)?;
    Ok(file)
}
pub(crate) fn directory_identity(file: &File) -> io::Result<FileIdentity> {
    let m = file.metadata()?;
    if !m.is_dir() || unsafe_link(&m) {
        return Err(bad("linked local backup directory"));
    }
    Ok(identity(file, &m)?.0)
}
pub(crate) fn open_regular(parent: &File, leaf: &OsStr) -> io::Result<File> {
    if !plain_name(leaf) {
        return Err(bad("invalid local backup file component"));
    }
    let mut options = OpenOptions::new();
    options.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_primitives::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use cap_primitives::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        // Deny concurrent writes and deletion while copying; no privilege elevation.
        options.share_mode(FILE_SHARE_READ);
    }
    let f = open(parent, Path::new(leaf), &options)?;
    let m = f.metadata()?;
    if !m.is_file() || unsafe_link(&m) || identity(&f, &m)?.1 != 1 {
        return Err(bad("only regular, unlinked files can be backed up"));
    }
    Ok(f)
}
#[cfg(unix)]
pub(crate) fn identity(_f: &File, m: &Metadata) -> io::Result<(FileIdentity, u64)> {
    use std::os::unix::fs::MetadataExt;
    Ok((
        FileIdentity {
            volume: m.dev(),
            file: m.ino(),
        },
        m.nlink(),
    ))
}
#[cfg(windows)]
pub(crate) fn identity(f: &File, _m: &Metadata) -> io::Result<(FileIdentity, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // The handle is borrowed from a live File, info is a correctly sized output value.
    if unsafe { GetFileInformationByHandle(f.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok((
        FileIdentity {
            volume: u64::from(info.dwVolumeSerialNumber),
            file: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
        },
        u64::from(info.nNumberOfLinks),
    ))
}
fn source_stamp(f: &File) -> io::Result<(FileIdentity, u64, f64, String)> {
    let m = f.metadata()?;
    let (id, links) = identity(f, &m)?;
    if !m.is_file() || unsafe_link(&m) || links != 1 {
        return Err(bad("backup source changed"));
    }
    #[cfg(unix)]
    let stamp = {
        use std::os::unix::fs::MetadataExt;
        format!(
            "{}:{}:{}:{}:{}:{}",
            id.volume,
            id.file,
            m.mtime(),
            m.mtime_nsec(),
            m.ctime(),
            m.ctime_nsec()
        )
    };
    #[cfg(windows)]
    let stamp = {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_BASIC_INFO, FileBasicInfo, GetFileInformationByHandleEx,
        };
        let mut info = FILE_BASIC_INFO::default();
        // The File and the sized FILE_BASIC_INFO output remain live for this read.
        if unsafe {
            GetFileInformationByHandleEx(
                f.as_raw_handle(),
                FileBasicInfo,
                (&mut info as *mut FILE_BASIC_INFO).cast(),
                size_of::<FILE_BASIC_INFO>() as u32,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        format!(
            "{}:{}:{}:{}:{}",
            id.volume, id.file, info.CreationTime, info.LastWriteTime, info.ChangeTime
        )
    };
    Ok((id, m.len(), unix_ms(m.modified()?), stamp))
}

#[derive(Default)]
struct Walk {
    exclusions: Option<globset::GlobSet>,
    seen: usize,
    path_bytes: usize,
    files: Vec<WalkedFile>,
    candidates: BTreeMap<String, Candidate>,
    missing: Vec<String>,
    failed: u64,
    at_limit: bool,
}
struct Candidate {
    source: u64,
    relative: PathBuf,
    stamp: String,
}
impl Walk {
    fn visit(
        &mut self,
        directory: &File,
        relative: &Path,
        source: &Source,
        private: &[FileIdentity],
        cancel: &AtomicBool,
        depth: usize,
    ) {
        if depth >= MAX_DEPTH {
            self.failed += 1;
            return;
        }
        if self.at_limit || is_cancelled(cancel) {
            return;
        }
        // cap-std's enumeration is handle-relative; all recursive opens use
        // exactly one validated component and disallow following the last link.
        let dir = match directory.try_clone() {
            Ok(dir) => Dir::from_std_file(dir),
            Err(_) => {
                self.failed += 1;
                return;
            }
        };
        let entries = match dir.entries() {
            Ok(iter) => iter,
            Err(_) => {
                self.failed += 1;
                return;
            }
        };
        for entry in entries {
            if self.at_limit || is_cancelled(cancel) {
                return;
            }
            if self.seen == MAX_ENTRIES {
                self.at_limit = true;
                self.failed += 1;
                return;
            }
            self.seen += 1;
            let name = match entry {
                Ok(entry) => entry.file_name(),
                Err(_) => {
                    self.failed += 1;
                    continue;
                }
            };
            if !plain_name(&name) {
                self.failed += 1;
                continue;
            }
            let ty = match dir.symlink_metadata(&name) {
                Ok(m) => {
                    #[cfg(windows)]
                    {
                        use cap_std::fs::MetadataExt;
                        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
                        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                            self.failed += 1;
                            continue;
                        }
                    }
                    m.file_type()
                }
                Err(_) => {
                    self.failed += 1;
                    continue;
                }
            };
            let nested = relative.join(&name);
            if self.exclusions.as_ref().is_some_and(|patterns| {
                patterns.is_match(&nested) || patterns.is_match(Path::new(&name))
            }) {
                continue;
            }
            if ty.is_dir() {
                if name == ".git" || name == "node_modules" {
                    continue;
                }
                match open_directory(directory, &name).and_then(|child| {
                    let id = directory_identity(&child)?;
                    if id.volume != source.identity.volume || private.contains(&id) {
                        return Err(bad(
                            "backup will not cross a mount or enter the private profile",
                        ));
                    }
                    Ok(child)
                }) {
                    Ok(child) => self.visit(&child, &nested, source, private, cancel, depth + 1),
                    Err(_) => self.failed += 1,
                }
            } else if ty.is_file() {
                let scanned = open_regular(directory, &name).and_then(|f| source_stamp(&f));
                let Ok((id, size, mtime_ms, stamp)) = scanned else {
                    self.failed += 1;
                    continue;
                };
                if id.volume != source.identity.volume || size > MAX_FILE_BYTES {
                    self.failed += 1;
                    continue;
                }
                let absolute = source.path.join(&nested);
                let (Some(absolute), Some(rel)) = (absolute.to_str(), nested.to_str()) else {
                    self.failed += 1;
                    continue;
                };
                if absolute.len() > MAX_PATH_BYTES {
                    self.failed += 1;
                    continue;
                }
                self.path_bytes = self.path_bytes.saturating_add(absolute.len() + rel.len());
                if self.path_bytes > MAX_WALK_PATH_BYTES {
                    self.at_limit = true;
                    self.failed += 1;
                    return;
                }
                if self.candidates.contains_key(absolute) {
                    continue;
                }
                let file = WalkedFile {
                    abs_path: absolute.into(),
                    rel_path: rel.into(),
                    size,
                    mtime_ms,
                };
                self.candidates.insert(
                    absolute.into(),
                    Candidate {
                        source: source.id,
                        relative: nested,
                        stamp,
                    },
                );
                self.files.push(file);
            } else {
                // Symlinks, junctions, devices, sockets, and special files
                // never become successful copies.
                self.failed += 1;
            }
        }
    }
}

fn object_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:020}.snapshot"))
}
fn is_object_name(name: &OsStr) -> bool {
    name.to_str()
        .and_then(|s| s.strip_suffix(".snapshot"))
        .is_some_and(|s| s.len() == 20 && s.bytes().all(|b| b.is_ascii_digit()))
}
#[derive(Default)]
struct Usage {
    bytes: u64,
    objects: usize,
}
fn storage_bytes(dir: &Path, cancel: &AtomicBool) -> io::Result<Usage> {
    let mut usage = Usage::default();
    for item in dir.read_dir()?.take(MAX_OBJECTS + 1) {
        if is_cancelled(cancel) {
            return Err(interrupted());
        }
        usage.objects += 1;
        if usage.objects > MAX_OBJECTS {
            return Err(bad(
                "local backup object limit reached; no files were deleted",
            ));
        }
        let item = item?;
        if !is_object_name(&item.file_name()) {
            // A crash can leave a private tempfile. Count its bytes too.
            if !item
                .file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(".tmp"))
            {
                return Err(bad("unrecognized item in the local backup object folder"));
            }
        }
        let m =
            checked_optional_file(&item.path())?.ok_or_else(|| bad("backup storage changed"))?;
        usage.bytes = usage
            .bytes
            .checked_add(m.len())
            .ok_or_else(|| bad("local backup storage exceeds limit"))?;
    }
    Ok(usage)
}

struct LocalBackend<'a> {
    roots: BTreeMap<u64, File>,
    candidates: &'a BTreeMap<String, Candidate>,
    output: PathBuf,
    cancel: &'a AtomicBool,
    run_bytes: u64,
    store_bytes: Usage,
    next_object: u64,
}
impl LocalBackend<'_> {
    fn open_candidate(&self, c: &Candidate) -> io::Result<File> {
        let mut file = self
            .roots
            .get(&c.source)
            .ok_or_else(|| bad("backup source is no longer open"))?
            .try_clone()?;
        let mut path = c.relative.components().peekable();
        while let Some(component) = path.next() {
            if self.cancelled() {
                return Err(interrupted());
            }
            let Component::Normal(leaf) = component else {
                return Err(bad("invalid local backup file path"));
            };
            if path.peek().is_none() {
                return open_regular(&file, leaf);
            }
            file = open_directory(&file, leaf)?;
        }
        Err(bad("local backup source path is empty"))
    }
}
impl IncrementalBackend for LocalBackend<'_> {
    fn hash(&mut self, _: &WalkedFile) -> io::Result<String> {
        // Force vanished local objects to be copied even when their source
        // bytes (including empty files) are unchanged.
        Err(bad("local backup hashes only during copy"))
    }
    fn upload(&mut self, walked: &WalkedFile, _: Option<&str>) -> io::Result<Entry> {
        if self.cancelled() {
            return Err(interrupted());
        }
        if walked.size > MAX_FILE_BYTES
            || self.run_bytes.saturating_add(walked.size) > MAX_RUN_BYTES
            || self.store_bytes.bytes.saturating_add(walked.size) > MAX_STORE_BYTES
            || self.store_bytes.objects >= MAX_OBJECTS
        {
            return Err(bad(
                "local backup size or object limit reached; no files were deleted",
            ));
        }
        let candidate = self
            .candidates
            .get(&walked.abs_path)
            .ok_or_else(|| bad("unknown local backup file"))?;
        let source = self.open_candidate(candidate)?;
        let (_, size, _, stamp) = source_stamp(&source)?;
        if size != walked.size || stamp != candidate.stamp {
            return Err(bad("source changed during local backup"));
        }

        let mut tmp = NamedTempFile::new_in(&self.output)?;
        let mut stream = CopyReader {
            input: &source,
            output: &mut tmp,
            cancel: self.cancel,
            remaining: size,
        };
        let digest = content_sha256(&mut stream)?;
        if stream.remaining != 0 || source_stamp(&source)?.3 != stamp {
            return Err(bad("source changed during local backup"));
        }
        if self.cancelled() {
            return Err(interrupted());
        }
        tmp.as_file().sync_all()?;
        // Do not resolve via the ambient source pathname. Reopen from its
        // selected root and recheck after streaming, before acknowledging.
        if source_stamp(&self.open_candidate(candidate)?)?.3 != stamp || self.cancelled() {
            return Err(bad("source changed or local backup was cancelled"));
        }
        let mut committed_id = None;
        for _ in 0..1024 {
            let id = self.next_object;
            self.next_object = id
                .checked_add(1)
                .ok_or_else(|| bad("local backup version IDs exhausted"))?;
            match tmp.persist_noclobber(object_path(&self.output, id)) {
                Ok(_) => {
                    committed_id = Some(id);
                    break;
                }
                Err(err) if err.error.kind() == ErrorKind::AlreadyExists => {
                    tmp = err.file;
                }
                Err(err) => return Err(err.error),
            }
        }
        let id =
            committed_id.ok_or_else(|| bad("unable to allocate a distinct local backup object"))?;
        self.run_bytes += size;
        self.store_bytes.bytes += size;
        self.store_bytes.objects += 1;
        sync_dir(&self.output)?;
        Ok(Entry {
            mtime_ms: walked.mtime_ms,
            size,
            message_id: id,
            folder_path: OBJECTS.into(),
            uploaded_at: now_unix_ms().to_string(),
            hash: Some(digest),
            segments: vec![],
            source_missing: false,
            previous_message_ids: vec![],
            versions: vec![],
            extra: BTreeMap::from([
                ("nativeSourceStamp".into(), candidate.stamp.clone().into()),
                ("nativeSourceId".into(), candidate.source.into()),
                ("nativeRelativePath".into(), walked.rel_path.clone().into()),
            ]),
        })
    }
    fn cancelled(&self) -> bool {
        is_cancelled(self.cancel)
    }
}
struct CopyReader<'a, R, W> {
    input: R,
    output: W,
    cancel: &'a AtomicBool,
    remaining: u64,
}
impl<R: Read, W: Write> Read for CopyReader<'_, R, W> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if is_cancelled(self.cancel) {
            return Err(interrupted());
        }
        let n = self.input.read(buffer)?;
        if n as u64 > self.remaining {
            return Err(bad("source grew during local backup"));
        }
        self.output.write_all(&buffer[..n])?;
        self.remaining -= n as u64;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn setup() -> (tempfile::TempDir, BackupEngine, PathBuf) {
        #[cfg(windows)]
        let tmp = tempfile::tempdir_in(known_local_app_data().unwrap().path).unwrap();
        #[cfg(not(windows))]
        let tmp = tempfile::tempdir().unwrap();
        // Some host environments place the temporary root behind an OS link.
        let root = tmp.path().canonicalize().unwrap();
        let profile = root.join("profile");
        let source = root.join("source");
        fs::create_dir(&profile).unwrap();
        fs::create_dir(&source).unwrap();
        (tmp, BackupEngine::open(&profile).unwrap(), source)
    }

    #[test]
    fn clearing_the_last_exclusion_restores_matching_files_on_the_next_run() {
        let (_tmp, engine, source) = setup();
        fs::write(source.join("report.tmp"), b"test").unwrap();
        engine.add_source(&source).unwrap();
        engine.set_exclusions(vec!["*.tmp".into()]).unwrap();
        let cancel = AtomicBool::new(false);
        assert_eq!(engine.run(&cancel).unwrap().last_run.unwrap().copied, 0);

        engine.set_exclusions(Vec::new()).unwrap();
        assert!(engine.view().unwrap().exclusions.is_empty());
        assert_eq!(engine.run(&cancel).unwrap().last_run.unwrap().copied, 1);
    }

    #[test]
    fn change_scan_respects_globs_skips_unchanged_runs_and_repairs_bad_bytes() {
        let (_tmp, engine, source) = setup();
        fs::write(source.join("keep"), b"good").unwrap();
        fs::write(source.join("omit.tmp"), b"scratch").unwrap();
        fs::create_dir(source.join("cache")).unwrap();
        fs::write(source.join("cache/child"), b"cached").unwrap();
        engine.add_source(&source).unwrap();
        engine
            .set_exclusions(vec!["*.tmp".into(), "cache".into()])
            .unwrap();
        assert!(engine.set_exclusions(vec!["[".into()]).is_err());
        assert_eq!(engine.view().unwrap().exclusions.len(), 2);
        engine.set_schedule(Schedule::OnChange).unwrap();
        let cancel = AtomicBool::new(false);
        let first = engine.run(&cancel).unwrap();
        assert_eq!(first.last_run.unwrap().copied, 1);
        let store = ManifestStore::new(engine.base());
        let manifest = store.load(CHANNEL).unwrap();
        let entry = manifest.entries.values().next().unwrap();
        let copy = object_path(&first.output, entry.message_id);
        engine.copy_sources(&cancel, false, true).unwrap();
        assert_eq!(store.load(CHANNEL).unwrap().generation, manifest.generation);
        fs::write(&copy, b"oops").unwrap();
        engine.copy_sources(&cancel, true, false).unwrap();
        let fixed = store.load(CHANNEL).unwrap();
        let latest = fixed.entries.values().next().unwrap();
        assert_ne!(latest.message_id, entry.message_id);
        assert_eq!(
            fs::read(object_path(&first.output, latest.message_id)).unwrap(),
            b"good"
        );
        fs::write(source.join("keep"), b"updated").unwrap();
        let changed = engine.copy_sources(&cancel, false, true).unwrap();
        assert_eq!(changed.last_run.unwrap().copied, 1);
    }

    #[test]
    fn default_disabled_and_cadence_persists() {
        let (_tmp, engine, source) = setup();
        let v = engine.view().unwrap();
        assert_eq!(v.schedule, Schedule::Off);
        assert!(!v.output_ready && v.next_due_unix_ms.is_none() && !engine.base().exists());
        assert!(engine.run(&AtomicBool::new(false)).is_err());
        let source_id = engine.add_source(&source).unwrap().sources[0].id;
        let due = engine
            .set_schedule(Schedule::Hours6)
            .unwrap()
            .next_due_unix_ms
            .unwrap();
        let engine = BackupEngine::open(&engine.profile).unwrap();
        let v = engine.view().unwrap();
        assert_eq!(v.sources[0].id, source_id);
        assert_eq!(v.schedule, Schedule::Hours6);
        assert!(!v.is_due(due - 1));
        assert!(v.is_due(due));
        assert!(
            engine
                .remove_source(source_id)
                .unwrap()
                .next_due_unix_ms
                .is_none()
        );
        assert!(source.exists());
    }

    #[test]
    fn exact_bytes_incremental_versions_and_no_source_delete() {
        let (_tmp, engine, source) = setup();
        let doc = source.join("document.bin");
        fs::write(&doc, b" \x00 before \xFF").unwrap();
        let source_id = engine.add_source(&source).unwrap().sources[0].id;
        let cancel = AtomicBool::new(false);
        let first = engine.run(&cancel).unwrap();
        assert!(first.output_ready);
        assert_eq!(first.last_run.unwrap().copied, 1);
        let store = ManifestStore::new(engine.base());
        let m = store.load(CHANNEL).unwrap();
        let old = m.entries.values().next().unwrap().message_id;
        assert_eq!(
            fs::read(object_path(&first.output, old)).unwrap(),
            b" \x00 before \xFF"
        );
        let res = engine.run(&cancel).unwrap().last_run.unwrap();
        assert_eq!(
            (res.status, res.copied, res.skipped, res.failed),
            (BackupStatus::Success, 0, 1, 0)
        );
        fs::write(&doc, b"changed content").unwrap();
        let res = engine.run(&cancel).unwrap().last_run.unwrap();
        assert_eq!(res.copied, 1);
        let m = store.load(CHANNEL).unwrap();
        let entry = m.entries.values().next().unwrap();
        assert_eq!(entry.versions[0].message_id, old);
        assert_ne!(entry.message_id, old);
        assert_eq!(
            fs::read(object_path(&first.output, entry.message_id)).unwrap(),
            b"changed content"
        );
        assert_eq!(
            fs::read(object_path(&first.output, old)).unwrap(),
            b" \x00 before \xFF"
        );
        let v = engine.remove_source(source_id).unwrap();
        assert!(v.output_ready && v.sources.is_empty());
        assert_eq!(fs::read(doc).unwrap(), b"changed content");
    }

    #[test]
    fn fractional_timestamp_is_stable_and_legacy_manifest_is_reused() {
        use std::{fs::FileTimes, time::Duration};

        let timestamp = UNIX_EPOCH + Duration::new(1_787_226_711, 1_332);
        let current = unix_ms(timestamp);
        assert_eq!(current, 1_787_226_711_000.0);
        assert_eq!(
            serde_json::from_str::<f64>(&serde_json::to_string(&current).unwrap()).unwrap(),
            current
        );

        let (_tmp, engine, source) = setup();
        let file_path = source.join("stable.bin");
        fs::write(&file_path, b"one copy").unwrap();
        fs::OpenOptions::new()
            .write(true)
            .open(&file_path)
            .unwrap()
            .set_times(FileTimes::new().set_modified(timestamp))
            .unwrap();
        engine.add_source(&source).unwrap();
        let cancel = AtomicBool::new(false);
        let first = engine.run(&cancel).unwrap();
        assert_eq!(first.last_run.unwrap().copied, 1);
        let store = ManifestStore::new(engine.base());
        let mut manifest = store.load(CHANNEL).unwrap();
        let old = manifest.entries.values_mut().next().unwrap();
        old.mtime_ms = 1_787_226_711_000.0015;
        let old_id = old.message_id;
        store.save(&mut manifest).unwrap();

        let restarted = BackupEngine::open(&engine.profile).unwrap();
        let again = restarted.run(&cancel).unwrap().last_run.unwrap();
        assert_eq!((again.copied, again.skipped, again.failed), (0, 1, 0));
        assert_eq!(
            fs::read(object_path(&first.output, old_id)).unwrap(),
            b"one copy"
        );
        assert_eq!(first.output.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn preserves_last_good_copy_when_source_replaced_and_cancelled() {
        let (_tmp, engine, source) = setup();
        fs::write(source.join("a"), b"original").unwrap();
        engine.add_source(&source).unwrap();
        let v = engine.run(&AtomicBool::new(false)).unwrap();
        let count = v.output.read_dir().unwrap().count();
        let moved = source.with_extension("moved");
        fs::rename(&source, &moved).unwrap();
        fs::create_dir(&source).unwrap();
        fs::write(source.join("a"), b"not selected").unwrap();
        assert_eq!(
            engine
                .run(&AtomicBool::new(false))
                .unwrap()
                .last_run
                .unwrap()
                .missing_roots,
            1
        );
        assert_eq!(v.output.read_dir().unwrap().count(), count);
        let cancelled = engine
            .run(&AtomicBool::new(true))
            .unwrap()
            .last_run
            .unwrap();
        assert_eq!(
            (cancelled.status, cancelled.copied),
            (BackupStatus::Cancelled, 0)
        );
        assert_eq!(fs::read(moved.join("a")).unwrap(), b"original");
    }

    #[test]
    fn no_private_profile_overlap_or_overlapping_source() {
        let (_tmp, engine, source) = setup();
        assert!(engine.add_source(&engine.profile).is_err());
        assert!(engine.add_source(engine.profile.parent().unwrap()).is_err());
        assert!(engine.add_source(Path::new("source")).is_err());
        let nested = source.join("sub");
        fs::create_dir(&nested).unwrap();
        engine.add_source(&source).unwrap();
        assert!(engine.add_source(&nested).is_err());
        assert!(engine.add_source(&source).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn no_symlink_hardlink_or_symlinked_output() {
        use std::os::unix::fs::symlink;
        let (_tmp, engine, source) = setup();
        let sibling = engine.profile.with_file_name("sibling");
        fs::create_dir(&sibling).unwrap();
        fs::write(sibling.join("private"), b"not selected").unwrap();
        let shortcut = source.join("shortcut");
        symlink(&sibling, &shortcut).unwrap();
        symlink(sibling.join("private"), source.join("linked")).unwrap();
        fs::hard_link(sibling.join("private"), source.join("same-inode")).unwrap();
        assert!(engine.add_source(&shortcut).is_err());
        engine.add_source(&source).unwrap();
        fs::write(source.join("good"), b"safe").unwrap();
        let v = engine.run(&AtomicBool::new(false)).unwrap();
        assert_eq!(v.output.read_dir().unwrap().count(), 1);
        let r = v.last_run.unwrap();
        assert_eq!(
            (r.status, r.copied, r.failed),
            (BackupStatus::Partial, 1, 3)
        );
        fs::rename(&v.output, v.output.with_extension("untouched")).unwrap();
        symlink(&sibling, &v.output).unwrap();
        assert!(engine.view().is_err());
        assert!(engine.run(&AtomicBool::new(false)).is_err());
        assert_eq!(sibling.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn changed_size_or_cancellation_does_not_publish_a_stream() {
        let flag = AtomicBool::new(false);
        let mut out = Vec::new();
        let mut stream = CopyReader {
            input: &b"extra"[..],
            output: &mut out,
            cancel: &flag,
            remaining: 2,
        };
        assert!(content_sha256(&mut stream).is_err());
        assert_eq!(stream.remaining, 2);
        flag.store(true, Ordering::Relaxed);
        assert_eq!(
            content_sha256(stream).unwrap_err().kind(),
            ErrorKind::Interrupted
        );
        assert!(out.is_empty());
    }
}
