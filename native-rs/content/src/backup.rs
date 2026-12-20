//! V2 backup manifests, compatible channel filenames, incremental journal and file diff.
//! No function in this module deletes a backed-up source or a Telegram message.
use crate::invalid;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs::{self, File, OpenOptions},
    hash::{Hash, Hasher},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};
pub const KEEP_VERSIONS: usize = 5;
const MAX_LINE: u64 = 8 * 1024 * 1024;
type Extra = BTreeMap<String, serde_json::Value>;
#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Success,
    Partial,
    Failed,
    Cancelled,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    pub status: Status,
    pub uploaded: u64,
    pub skipped: u64,
    pub failed: u64,
    #[serde(default)]
    pub missing_roots: Vec<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub message_id: u64,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Version {
    pub message_id: u64,
    pub size: u64,
    pub uploaded_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub mtime_ms: f64,
    pub size: u64,
    pub message_id: u64,
    pub folder_path: String,
    pub uploaded_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<Segment>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub source_missing: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_message_ids: Vec<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Version>,
    #[serde(default, flatten)]
    pub extra: Extra,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Garbage {
    pub message_id: u64,
    pub folder_path: String,
    pub since: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub version: u8,
    pub generation: u64,
    pub channel_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub device_os: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_root: Option<String>,
    pub last_attempt_at: Option<u64>,
    pub last_success_at: Option<u64>,
    pub last_result: Option<RunSummary>,
    pub entries: BTreeMap<String, Entry>,
    #[serde(default)]
    pub garbage: Vec<Garbage>,
    #[serde(default, flatten)]
    pub extra: Extra,
    #[serde(skip)]
    journal_cursor: u64,
}
impl Manifest {
    pub fn empty(channel: &str) -> Self {
        Self {
            version: 2,
            generation: 0,
            channel_id: channel.into(),
            device_name: String::new(),
            device_os: String::new(),
            device_root: None,
            last_attempt_at: None,
            last_success_at: None,
            last_result: None,
            entries: BTreeMap::new(),
            garbage: vec![],
            extra: Extra::new(),
            journal_cursor: 0,
        }
    }
    pub fn versions(&self, id: u64) -> &[Version] {
        self.entries
            .values()
            .find(|e| e.message_id == id)
            .map_or(&[], |e| e.versions.as_slice())
    }
    /// Mark absence only after a complete, non-cancelled walk. Never deletes anything.
    pub fn mark_missing(&mut self, walk: &[WalkedFile], complete: bool) {
        if !complete {
            return;
        }
        let seen: HashSet<&str> = walk.iter().map(|f| f.abs_path.as_str()).collect();
        for (p, e) in &mut self.entries {
            e.source_missing = !seen.contains(p.as_str());
        }
    }
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    generation: u64,
    abs_path: String,
    entry: Entry,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecordRef<'a> {
    generation: u64,
    abs_path: &'a str,
    entry: &'a Entry,
}

fn check_entry(e: &Entry) -> io::Result<()> {
    if e.message_id == 0 || !e.mtime_ms.is_finite() {
        Err(invalid("invalid backup entry"))
    } else {
        Ok(())
    }
}
fn checked_channel(id: &str) -> io::Result<()> {
    if id.is_empty() || id.len() > 512 || id.chars().any(char::is_control) {
        Err(invalid("invalid channel id"))
    } else {
        Ok(())
    }
}
/// Exactly the legacy std DefaultHasher convention, not a content authentication mechanism.
pub fn manifest_segment(id: &str) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    let clean: String = id
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!(
        "{}-{:016x}",
        if clean.is_empty() { "channel" } else { &clean },
        h.finish()
    )
}
#[derive(Clone, Debug)]
pub struct ManifestStore {
    dir: PathBuf,
    #[cfg(unix)]
    cache: std::sync::Arc<std::sync::Mutex<BTreeMap<String, ([u64; 6], u64)>>>,
}
fn opt_file(p: &Path) -> io::Result<Option<File>> {
    match File::open(p) {
        Ok(f) => Ok(Some(f)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
fn sync_dir(_dir: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(_dir)?.sync_all()?;
    }
    Ok(())
}
impl ManifestStore {
    /// Takes the app-data root, not the backup_manifests child directory.
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        Self {
            dir: app_data_dir.as_ref().join("backup_manifests"),
            #[cfg(unix)]
            cache: Default::default(),
        }
    }
    fn path(&self, channel: &str, suffix: &str) -> PathBuf {
        self.dir
            .join(format!("{}.{}", manifest_segment(channel), suffix))
    }
    fn lock(&self) -> io::Result<File> {
        fs::create_dir_all(&self.dir)?;
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.dir.join(".re-teledrive.lock"))?;
        FileExt::lock_exclusive(&f)?;
        Ok(f)
    }
    fn generation(&self, id: &str) -> io::Result<u64> {
        #[derive(Deserialize)]
        struct Header {
            generation: u64,
            version: u8,
        }
        if let Some(f) = opt_file(&self.path(id, "json"))? {
            #[cfg(unix)]
            let stamp = {
                use std::os::unix::fs::MetadataExt;
                let m = f.metadata()?;
                [
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.ctime() as u64,
                    m.ctime_nsec() as u64,
                    m.mtime_nsec() as u64,
                ]
            };
            #[cfg(unix)]
            if let Some((old, g)) = self
                .cache
                .lock()
                .map_err(|_| invalid("generation cache poisoned"))?
                .get(id)
            {
                if *old == stamp {
                    return Ok(*g);
                }
            }
            let h: Header = serde_json::from_reader(BufReader::new(f)).map_err(invalid)?;
            if h.version != 2 {
                return Err(invalid("unexpected manifest version"));
            }
            #[cfg(unix)]
            {
                let mut cache = self
                    .cache
                    .lock()
                    .map_err(|_| invalid("generation cache poisoned"))?;
                if cache.len() >= 64 {
                    cache.clear();
                }
                cache.insert(id.to_owned(), (stamp, h.generation));
            }
            Ok(h.generation)
        } else {
            Ok(0)
        }
    }
    fn load_inner(&self, id: &str) -> io::Result<(Manifest, bool)> {
        let mut exists = false;
        let mut m = if let Some(f) = opt_file(&self.path(id, "json"))? {
            exists = true;
            let m: Manifest = serde_json::from_reader(BufReader::new(f)).map_err(invalid)?;
            if m.version != 2 || m.channel_id != id {
                return Err(invalid(
                    "wrong manifest version or channel; original was not modified",
                ));
            }
            for e in m.entries.values() {
                check_entry(e)?;
            }
            m
        } else {
            Manifest::empty(id)
        };
        if let Some(f) = opt_file(&self.path(id, "journal.jsonl"))? {
            let mut r = BufReader::new(f);
            let mut line = Vec::new();
            loop {
                line.clear();
                let n = Read::by_ref(&mut r)
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line)?;
                if n == 0 {
                    break;
                }
                if n as u64 > MAX_LINE {
                    return Err(invalid("oversized backup journal record"));
                }
                m.journal_cursor += n as u64;
                if let Ok(record) = serde_json::from_slice::<Record>(&line) {
                    if record.generation == m.generation
                        && !record.abs_path.is_empty()
                        && check_entry(&record.entry).is_ok()
                    {
                        exists = true;
                        m.entries.insert(record.abs_path, record.entry);
                    }
                }
            }
        }
        Ok((m, exists))
    }
    pub fn load(&self, channel: &str) -> io::Result<Manifest> {
        checked_channel(channel)?;
        let _lock = self.lock()?;
        let (m, exists) = self.load_inner(channel)?;
        if !exists {
            if let Some(raw) = channel
                .strip_prefix("-100")
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            {
                let (mut old, found) = self.load_inner(raw)?;
                if found {
                    old.channel_id = channel.into();
                    old.generation = 0;
                    old.journal_cursor = m.journal_cursor;
                    self.save_inner(&mut old)?;
                    return Ok(old);
                }
            }
        }
        Ok(m)
    }
    /// Append acknowledged upload only; fsync precedes success. Re-load before a standalone save.
    pub fn append(&self, channel: &str, generation: u64, path: &str, e: &Entry) -> io::Result<()> {
        checked_channel(channel)?;
        check_entry(e)?;
        if path.is_empty() {
            return Err(invalid("empty path"));
        }
        let _lock = self.lock()?;
        if self.generation(channel)? != generation {
            return Err(invalid("manifest generation changed"));
        }
        let line = serde_json::to_vec(&RecordRef {
            generation,
            abs_path: path,
            entry: e,
        })
        .map_err(invalid)?;
        if line.len() as u64 + 1 > MAX_LINE {
            return Err(invalid("oversized backup journal record"));
        }
        let mut f = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(self.path(channel, "journal.jsonl"))?;
        if f.metadata()?.len() > 0 {
            f.seek(SeekFrom::End(-1))?;
            let mut c = [0];
            f.read_exact(&mut c)?;
            if c[0] != b'\n' {
                f.write_all(b"\n")?;
            }
        }
        f.write_all(&line)?;
        f.write_all(b"\n")?;
        f.sync_all()?;
        sync_dir(&self.dir)
    }
    fn save_inner(&self, m: &mut Manifest) -> io::Result<()> {
        if m.version != 2 || self.generation(&m.channel_id)? != m.generation {
            return Err(invalid(
                "manifest generation changed or unsupported version",
            ));
        }
        let jp = self.path(&m.channel_id, "journal.jsonl");
        let cursor = opt_file(&jp)?
            .map(|f| f.metadata().map(|md| md.len()))
            .transpose()?
            .unwrap_or(0);
        if cursor != m.journal_cursor {
            return Err(invalid("journal has newly appended records: reload and reapply metadata changes before saving"));
        }
        let next = m
            .generation
            .checked_add(1)
            .ok_or_else(|| invalid("manifest generation overflow"))?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.dir)?;
        let old = m.generation;
        m.generation = next;
        let result = (|| -> io::Result<()> {
            serde_json::to_writer(&mut tmp, &m).map_err(invalid)?;
            tmp.as_file().sync_all()?;
            tmp.persist(self.path(&m.channel_id, "json"))
                .map_err(|e| e.error)?;
            Ok(())
        })();
        if let Err(e) = result {
            m.generation = old;
            return Err(e);
        }
        sync_dir(&self.dir)?;
        let f = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(jp)?;
        f.sync_all()?;
        m.journal_cursor = 0;
        Ok(())
    }
    pub fn save(&self, m: &mut Manifest) -> io::Result<()> {
        checked_channel(&m.channel_id)?;
        let _lock = self.lock()?;
        self.save_inner(m)
    }
    /// Migrates a V1 vault JSON value only after a supplied Telegram verifier confirms sampled IDs.
    /// Never alters the legacy vault. Existing V2 metadata takes precedence.
    pub fn import_v1(
        &self,
        channel: &str,
        raw: &str,
        verify: impl FnOnce(&[u64]) -> io::Result<BTreeSet<u64>>,
    ) -> io::Result<Manifest> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Legacy {
            version: u8,
            #[serde(default)]
            device_name: String,
            #[serde(default)]
            device_os: String,
            last_run_at: Option<u64>,
            entries: BTreeMap<String, serde_json::Value>,
        }
        checked_channel(channel)?;
        let old: Legacy = serde_json::from_str(raw).map_err(invalid)?;
        if old.version != 1 {
            return Err(invalid("not a legacy V1 manifest"));
        }
        let mut m = Manifest::empty(channel);
        for (p, val) in old.entries {
            if let Ok(e) = serde_json::from_value::<Entry>(val) {
                if check_entry(&e).is_ok() {
                    m.entries.insert(p, e);
                }
            }
        }
        let ids: Vec<_> = m
            .entries
            .values()
            .map(|e| e.message_id)
            .collect::<BTreeSet<_>>()
            .into_iter()
            .take(5)
            .collect();
        if !ids.is_empty() {
            let live = verify(&ids)?;
            if !ids.iter().all(|id| live.contains(id)) {
                return Err(invalid("legacy channel membership not verified"));
            }
            m.last_result = Some(RunSummary {
                status: Status::Success,
                uploaded: 0,
                skipped: 0,
                failed: 0,
                missing_roots: vec![],
            });
        }
        m.device_name = old.device_name;
        m.device_os = old.device_os;
        m.last_attempt_at = old.last_run_at;
        m.last_success_at = old.last_run_at;
        let current = self.load(channel)?;
        if current.generation != 0 || !current.entries.is_empty() {
            return Ok(current);
        }
        self.save(&mut m)?;
        Ok(m)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkedFile {
    pub abs_path: String,
    pub rel_path: String,
    pub size: u64,
    pub mtime_ms: f64,
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Diff {
    pub to_upload: Vec<WalkedFile>,
    pub unchanged: Vec<String>,
    pub missing: Vec<String>,
}
fn key(path: &str, windows: bool) -> String {
    let s = path.replace('\\', "/");
    let s = if s.starts_with('/') && s.bytes().all(|b| b == b'/') {
        "/"
    } else {
        s.trim_end_matches('/')
    };
    if windows {
        s.to_lowercase()
    } else {
        s.into()
    }
}
pub fn diff(manifest: &Manifest, walk: &[WalkedFile], changed: &[String], windows: bool) -> Diff {
    let changed: HashSet<_> = changed.iter().map(|p| key(p, windows)).collect();
    let mut seen = HashSet::new();
    let mut out = Diff::default();
    for f in walk {
        if !seen.insert(f.abs_path.as_str()) {
            continue;
        }
        let k = key(&f.abs_path, windows);
        let mut part = k.as_str();
        let force = loop {
            if changed.contains(part) {
                break true;
            }
            match part.rsplit_once('/') {
                Some((p, _)) if !p.is_empty() => part = p,
                Some(("", _)) if part.starts_with('/') => break changed.contains("/"),
                _ => break false,
            }
        };
        if !force
            && manifest
                .entries
                .get(&f.abs_path)
                .is_some_and(|e| e.mtime_ms == f.mtime_ms && e.size == f.size)
        {
            out.unchanged.push(f.abs_path.clone());
        } else {
            out.to_upload.push(f.clone());
        }
    }
    out.missing.extend(
        manifest
            .entries
            .keys()
            .filter(|p| !seen.contains(p.as_str()))
            .cloned(),
    );
    out
}
pub fn content_sha256(r: impl Read) -> io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    let mut r = BufReader::with_capacity(128 * 1024, r);
    loop {
        let b = r.fill_buf()?;
        if b.is_empty() {
            break;
        }
        h.update(b);
        let n = b.len();
        r.consume(n);
    }
    Ok(format!("{:x}", h.finalize()))
}
/// Called with the server-confirmed upload; preserve five restorable prior versions. Returns only metadata.
pub fn record_upload(prior: Option<&Entry>, mut new: Entry) -> Entry {
    if let Some(p) = prior {
        let mut seen = HashSet::from([new.message_id]);
        let mut keep: HashSet<u64> = new.segments.iter().map(|s| s.message_id).collect();
        keep.insert(new.message_id);
        let mut past = Vec::new();
        let latest = Version {
            message_id: p.message_id,
            size: p.size,
            uploaded_at: p.uploaded_at.clone(),
            hash: p.hash.clone(),
            segments: p.segments.clone(),
        };
        new.versions.clear();
        for v in std::iter::once(latest)
            .chain(p.versions.iter().cloned())
            .filter(|v| seen.insert(v.message_id))
        {
            if new.versions.len() < KEEP_VERSIONS {
                keep.insert(v.message_id);
                keep.extend(v.segments.iter().map(|s| s.message_id));
                new.versions.push(v);
            } else {
                past.push(v.message_id);
                past.extend(v.segments.iter().map(|s| s.message_id));
            }
        }
        past.extend(p.previous_message_ids.iter().copied());
        new.previous_message_ids = past.into_iter().filter(|id| keep.insert(*id)).collect();
    }
    new
}

/// Hooks only see caller-scoped walk entries. The app may use its authorized Telegram session;
/// no Telegram credentials or arbitrary filesystem permissions belong in this module.
pub trait IncrementalBackend {
    /// Opt in only when a pre-upload digest can link a new path to an already existing remote.
    /// An ordinary newly discovered file can be hashed while streaming it in upload().
    fn needs_new_file_prehash(&self) -> bool {
        false
    }

    /// Host must recheck the source is an authorized, unchanged, regular file before reading.
    fn hash(&mut self, file: &WalkedFile) -> io::Result<String>;
    /// Return metadata ONLY after server acknowledgement (or verified exact remote relink).
    fn upload(&mut self, file: &WalkedFile, hash: Option<&str>) -> io::Result<Entry>;
    fn cancelled(&self) -> bool {
        false
    }
}
pub struct RunOptions<'a> {
    pub changed_paths: &'a [String],
    pub windows: bool,
    pub walk_complete: bool,
    pub missing_roots: &'a [String],
    pub hash_size_cap: u64,
}
impl Default for RunOptions<'_> {
    fn default() -> Self {
        Self {
            changed_paths: &[],
            windows: cfg!(windows),
            walk_complete: true,
            missing_roots: &[],
            hash_size_cap: 2 * 1024 * 1024 * 1024,
        }
    }
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunReport {
    pub summary: RunSummary,
    pub first_error: Option<String>,
}
impl ManifestStore {
    /// One incremental run. Failed uploads never overwrite the last good version; successfully
    /// acknowledged files are journaled individually so interruption cannot lose the whole run.
    /// Use one runner per device/channel. The cross-process lease is released even on panic.
    pub fn run_incremental(
        &self,
        channel: &str,
        files: &[WalkedFile],
        opts: RunOptions<'_>,
        backend: &mut impl IncrementalBackend,
        now: impl Fn() -> u64,
    ) -> io::Result<RunReport> {
        checked_channel(channel)?;
        fs::create_dir_all(&self.dir)?;
        let lease = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.path(channel, "run.lock"))?;
        FileExt::try_lock_exclusive(&lease)?;
        let manifest = self.load(channel)?;
        let pending = diff(&manifest, files, opts.changed_paths, opts.windows);
        let gen = manifest.generation;
        let mut uploaded = 0;
        let mut failed = 0;
        let mut skipped = pending.unchanged.len() as u64;
        let mut first_error = None;
        for file in &pending.to_upload {
            if backend.cancelled() {
                break;
            }
            let old = manifest.entries.get(&file.abs_path);
            let hash = if file.size <= opts.hash_size_cap
                && (old.is_some() || backend.needs_new_file_prehash())
            {
                backend.hash(file).ok()
            } else {
                None
            };
            let (result, is_upload) = match (old, hash.as_deref()) {
                (Some(prior), Some(h)) if prior.hash.as_deref() == Some(h) => {
                    let mut touched = prior.clone();
                    touched.size = file.size;
                    touched.mtime_ms = file.mtime_ms;
                    touched.source_missing = false;
                    (Ok(touched), false)
                }
                _ => (
                    backend.upload(file, hash.as_deref()).and_then(|mut new| {
                        if new.size != file.size {
                            return Err(invalid("acknowledged size differs from local walk"));
                        }
                        check_entry(&new)?;
                        new.hash = hash.or(new.hash);
                        new.source_missing = false;
                        new.mtime_ms = file.mtime_ms;
                        Ok(record_upload(old, new))
                    }),
                    true,
                ),
            };
            match result {
                Ok(entry) => {
                    self.append(channel, gen, &file.abs_path, &entry)?;
                    if is_upload {
                        uploaded += 1
                    } else {
                        skipped += 1
                    }
                }
                Err(e) => {
                    failed += 1;
                    if first_error.is_none() {
                        first_error = Some(e.to_string());
                    }
                }
            }
        }
        let cancelled = backend.cancelled();
        let healthy = opts.walk_complete && opts.missing_roots.is_empty();
        let status = if cancelled {
            Status::Cancelled
        } else if failed > 0 && uploaded > 0 {
            Status::Partial
        } else if failed > 0 {
            Status::Failed
        } else if !healthy {
            if files.is_empty() {
                Status::Failed
            } else {
                Status::Partial
            }
        } else {
            Status::Success
        };
        let summary = RunSummary {
            status,
            uploaded,
            skipped,
            failed,
            missing_roots: opts.missing_roots.to_vec(),
        };
        let mut latest = self.load(channel)?;
        if latest.generation != gen {
            return Err(invalid(
                "manifest changed during run; successful files remain in journal",
            ));
        }
        latest.mark_missing(files, healthy && !cancelled);
        let finished = now();
        latest.last_attempt_at = Some(finished);
        if matches!(status, Status::Success | Status::Partial) {
            latest.last_success_at = Some(finished)
        }
        latest.last_result = Some(summary.clone());
        self.save(&mut latest)?;
        Ok(RunReport {
            summary,
            first_error,
        })
    }
}
