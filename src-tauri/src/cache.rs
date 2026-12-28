//! Optional local disk cache for WebDAV/WinFsp file reads and 1 MB preview slices.
//!
//! - Disabled by default (`enabled: false`), creating no local cache files.
//! - Cache keys are namespaced per `(account_id, channel_id)` scope so switching
//!   accounts or channels never collides or leaks cached bytes across scopes.
//! - Stores full cached files under `<cache_dir>/<sha256(scope + path)>.bin` with
//!   LRU eviction bounded by `max_size_mb` (default 1024 MB).
//! - Separately caches first/last 1 MB slices (`PREVIEW_SLICE_BYTES`) under
//!   `<cache_dir>/previews/` up to `PREVIEW_MAX_BYTES` (100 MB) for fast media
//!   headers, thumbnails, and WinFsp probes.
//! - Every entry carries the file's ETag and size so stale data is never served;
//!   mutations (`PUT`, `DELETE`, `MOVE`, `COPY`) and catalog updates also
//!   invalidate affected paths/subtrees.
//! - Blocking filesystem I/O never runs under the in-memory metadata mutex and
//!   async Tauri commands offload disk I/O via `spawn_blocking`.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

const SETTINGS_FILE: &str = "cache_settings.json";
const INDEX_FILE: &str = "cache_index.json";
const PREVIEWS_DIR: &str = "previews";
const WEBDAV_TEMP_DIR_NAME: &str = "webdav_tmp";

pub const DEFAULT_MAX_SIZE_MB: u64 = 1024;
pub const PREVIEW_SLICE_BYTES: u64 = 1024 * 1024; // 1 MiB
pub const PREVIEW_MAX_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

const INDEX_FLUSH_HIT_THRESHOLD: u64 = 20;
const INDEX_FLUSH_INTERVAL: Duration = Duration::from_secs(30);

static TMP_COPY_SEQ: AtomicU64 = AtomicU64::new(0);
static BLOB_REV_SEQ: AtomicU64 = AtomicU64::new(1);

fn next_blob_rev() -> String {
    let seq = BLOB_REV_SEQ.fetch_add(1, Ordering::Relaxed);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{}-{}-{}", std::process::id(), ms, seq)
}

pub fn is_valid_blob_file_name(name: &str, expected_ext: &str) -> bool {
    if name.is_empty()
        || name.contains('\0')
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
    {
        return false;
    }
    let Some(stem) = name
        .strip_suffix(expected_ext)
        .and_then(|s| s.strip_suffix('.'))
    else {
        return false;
    };
    is_valid_blob_stem(stem)
}

fn is_valid_blob_stem(stem: &str) -> bool {
    if stem.len() < 64 || !stem.is_ascii() {
        return false;
    }
    let (hash, rest) = stem.split_at(64);
    if !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return false;
    }
    if rest.is_empty() {
        return true;
    }
    let Some(rev_part) = rest.strip_prefix('-') else {
        return false;
    };
    let mut count = 0usize;
    for seg in rev_part.split('-') {
        count += 1;
        if count > 3 || seg.is_empty() || seg.len() > 24 || !seg.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
    }
    true
}

fn safe_blob_path(dir: &Path, file_name: &str, expected_ext: &str) -> Option<PathBuf> {
    if !is_valid_blob_file_name(file_name, expected_ext) {
        return None;
    }
    // Reject a symlinked root (including a symlinked `previews/` subdirectory).
    if fs::symlink_metadata(dir).ok().is_some_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
        return None;
    }
    if expected_ext == "preview" {
        if let Some(parent) = dir.parent() {
            if !is_within_dir(parent, dir) {
                return None;
            }
        }
    }
    let candidate = dir.join(file_name);
    if !is_within_dir(dir, &candidate) {
        return None;
    }
    if let Ok(meta) = fs::symlink_metadata(&candidate) {
        if meta.file_type().is_symlink() {
            return None;
        }
    }
    Some(candidate)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CacheSettings {
    pub enabled: bool,
    pub max_size_mb: u64,
    pub cache_dir: String,
}

impl Default for CacheSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            max_size_mb: DEFAULT_MAX_SIZE_MB,
            cache_dir: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheStats {
    pub used_bytes: u64,
    pub file_count: usize,
    pub preview_used_bytes: u64,
    pub preview_file_count: usize,
    pub cache_dir: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheEntry {
    #[serde(default)]
    pub scope: String,
    pub path: String,
    pub etag: String,
    pub size: u64,
    pub last_access: u64,
    pub file_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewEntry {
    pub key: String,
    #[serde(default)]
    pub scope: String,
    pub path: String,
    pub etag: String,
    pub file_size: u64,
    pub offset: u64,
    pub length: u64,
    pub last_access: u64,
    pub file_name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CacheIndex {
    entries: HashMap<String, CacheEntry>,
    previews: HashMap<String, PreviewEntry>,
    access_seq: u64,
}

struct CacheData {
    default_cache_dir: PathBuf,
    settings_path: PathBuf,
    settings: CacheSettings,
    index: CacheIndex,
    index_dirty: bool,
    dirty_seq: u64,
    pending_access_updates: u64,
    last_index_flush: Instant,
    generation: u64,
}

impl CacheData {
    fn mark_dirty(&mut self, count_access_hit: bool) {
        self.index_dirty = true;
        self.dirty_seq = self.dirty_seq.saturating_add(1);
        if count_access_hit {
            self.pending_access_updates = self.pending_access_updates.saturating_add(1);
        }
    }

    fn cache_dir(&self) -> PathBuf {
        let trimmed = self.settings.cache_dir.trim();
        if trimmed.is_empty() {
            self.default_cache_dir.clone()
        } else {
            PathBuf::from(trimmed)
        }
    }

    fn next_access(&mut self) -> u64 {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.index.access_seq = self.index.access_seq.saturating_add(1).max(now_ms);
        self.index.access_seq
    }

    fn evict_lru_if_needed(&mut self) -> Vec<PathBuf> {
        let max_bytes = self.settings.max_size_mb.saturating_mul(1024 * 1024);
        let dir = self.cache_dir();
        let mut total: u64 = self.index.entries.values().map(|e| e.size).sum();
        if total <= max_bytes {
            return Vec::new();
        }
        let mut ordered: Vec<(String, u64, u64, String)> = self
            .index
            .entries
            .iter()
            .map(|(k, e)| (k.clone(), e.last_access, e.size, e.file_name.clone()))
            .collect();
        ordered.sort_by_key(|(_, last_access, _, _)| *last_access);

        let mut removed_files = Vec::new();
        for (key, _, size, file_name) in ordered {
            if total <= max_bytes {
                break;
            }
            if let Some(p) = safe_blob_path(&dir, &file_name, "bin") {
                removed_files.push(p);
            }
            self.index.entries.remove(&key);
            total = total.saturating_sub(size);
        }
        removed_files
    }

    fn evict_preview_lru_if_needed(&mut self) -> Vec<PathBuf> {
        let previews_dir = self.cache_dir().join(PREVIEWS_DIR);
        let mut total: u64 = self.index.previews.values().map(|e| e.length).sum();
        if total <= PREVIEW_MAX_BYTES {
            return Vec::new();
        }
        let mut ordered: Vec<(String, u64, u64, String)> = self
            .index
            .previews
            .values()
            .map(|e| (e.key.clone(), e.last_access, e.length, e.file_name.clone()))
            .collect();
        ordered.sort_by_key(|(_, last_access, _, _)| *last_access);

        let mut removed_files = Vec::new();
        for (key, _, length, file_name) in ordered {
            if total <= PREVIEW_MAX_BYTES {
                break;
            }
            if let Some(p) = safe_blob_path(&previews_dir, &file_name, "preview") {
                removed_files.push(p);
            }
            self.index.previews.remove(&key);
            total = total.saturating_sub(length);
        }
        removed_files
    }
}

pub struct CacheManager {
    data: Mutex<CacheData>,
    /// Serializes `cache_index.json` writes outside `data` so concurrent
    /// flushes never overwrite newer index snapshots out of order.
    index_write_lock: Mutex<()>,
}

impl CacheManager {
    pub fn new(default_cache_dir: PathBuf, settings_path: PathBuf) -> Self {
        let mut settings = load_settings_from_path(&settings_path);
        let trimmed = settings.cache_dir.trim().to_string();
        if trimmed.is_empty() || validate_cache_dir(Path::new(&trimmed)).is_err() {
            settings.cache_dir = default_cache_dir.to_string_lossy().to_string();
        } else {
            settings.cache_dir = trimmed;
        }
        settings.max_size_mb = settings.max_size_mb.max(1);
        let index = if settings.enabled {
            load_index_from_dir(Path::new(&settings.cache_dir))
        } else {
            CacheIndex::default()
        };
        Self {
            data: Mutex::new(CacheData {
                default_cache_dir,
                settings_path,
                settings,
                index,
                index_dirty: false,
                dirty_seq: 0,
                pending_access_updates: 0,
                last_index_flush: Instant::now(),
                generation: 0,
            }),
            index_write_lock: Mutex::new(()),
        }
    }

    pub fn generation(&self) -> Result<u64, String> {
        Ok(self.lock_data()?.generation)
    }

    fn lock_data(&self) -> Result<std::sync::MutexGuard<'_, CacheData>, String> {
        self.data
            .lock()
            .map_err(|_| "Cache state lock poisoned".to_string())
    }

    fn lock_index_io(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.index_write_lock
            .lock()
            .map_err(|_| "Cache index write lock poisoned".to_string())
    }

    fn flush_index_snapshot(&self, force: bool) -> Result<(), String> {
        let _io_guard = self.lock_index_io()?;
        let snapshot = {
            let mut data = self.lock_data()?;
            if !force {
                let due_by_hits = data.pending_access_updates >= INDEX_FLUSH_HIT_THRESHOLD;
                let due_by_time = data.last_index_flush.elapsed() >= INDEX_FLUSH_INTERVAL;
                if !data.index_dirty || (!due_by_hits && !due_by_time) {
                    return Ok(());
                }
            }
            if !data.settings.enabled
                && data.index.entries.is_empty()
                && data.index.previews.is_empty()
            {
                data.index_dirty = false;
                data.pending_access_updates = 0;
                return Ok(());
            }
            (
                data.cache_dir(),
                data.settings.enabled,
                data.index.clone(),
                data.dirty_seq,
                data.pending_access_updates,
                data.generation,
            )
        };
        let (dir, enabled, index, snapshot_seq, snapshot_hits, snapshot_gen) = snapshot;
        if !enabled && !dir.exists() {
            let mut data = self.lock_data()?;
            if data.dirty_seq == snapshot_seq && data.generation == snapshot_gen {
                data.index_dirty = false;
                data.pending_access_updates = 0;
            }
            return Ok(());
        }
        let path = dir.join(INDEX_FILE);
        if let Ok(meta) = fs::symlink_metadata(&path) {
            if meta.file_type().is_symlink() {
                return Err("Refusing to write cache index through a symlink".to_string());
            }
        }
        let payload = serde_json::to_vec_pretty(&index)
            .map_err(|e| format!("Failed to serialize cache index: {e}"))?;
        crate::atomic_write_with_perms(&path, &payload, true)?;

        let mut data = self.lock_data()?;
        data.last_index_flush = Instant::now();
        if data.dirty_seq == snapshot_seq && data.generation == snapshot_gen {
            data.index_dirty = false;
            data.pending_access_updates = 0;
        } else {
            data.pending_access_updates = data.pending_access_updates.saturating_sub(snapshot_hits);
            data.index_dirty = true;
        }
        Ok(())
    }

    pub fn flush_if_dirty(&self) -> Result<(), String> {
        let dirty = {
            let data = self.lock_data()?;
            data.index_dirty
        };
        if dirty {
            self.flush_index_snapshot(true)?;
        }
        Ok(())
    }

    pub fn settings(&self) -> Result<CacheSettings, String> {
        Ok(self.lock_data()?.settings.clone())
    }

    pub fn set_settings(&self, mut next: CacheSettings) -> Result<CacheSettings, String> {
        next.cache_dir = next.cache_dir.trim().to_string();
        next.max_size_mb = next.max_size_mb.max(1);

        let default_dir = { self.lock_data()?.default_cache_dir.clone() };
        if next.cache_dir.is_empty() {
            next.cache_dir = default_dir.to_string_lossy().to_string();
        } else {
            validate_cache_dir(Path::new(&next.cache_dir))?;
        }

        let _io_guard = self.lock_index_io()?;
        let preloaded_index = if next.enabled {
            Some(load_index_from_dir(Path::new(&next.cache_dir)))
        } else {
            None
        };

        let (settings_path, old_dir_to_clean, files_to_remove, need_save_index) = {
            let mut data = self.lock_data()?;
            let dir_changed = next.cache_dir != data.settings.cache_dir;
            let mut old_clean = None;
            let mut to_remove = Vec::new();

            if dir_changed {
                if data.settings.enabled {
                    let old_dir = data.cache_dir();
                    let old_previews = old_dir.join(PREVIEWS_DIR);
                    for entry in data.index.entries.values() {
                        if let Some(p) = safe_blob_path(&old_dir, &entry.file_name, "bin") {
                            to_remove.push(p);
                        }
                    }
                    for entry in data.index.previews.values() {
                        if let Some(p) = safe_blob_path(&old_previews, &entry.file_name, "preview") {
                            to_remove.push(p);
                        }
                    }
                    old_clean = Some(old_dir);
                }
                data.index = preloaded_index.unwrap_or_default();
                data.generation = data.generation.saturating_add(1);
            } else if next.enabled != data.settings.enabled {
                if next.enabled {
                    data.index = preloaded_index.unwrap_or_default();
                }
                data.generation = data.generation.saturating_add(1);
            }

            data.settings = next.clone();
            if data.settings.enabled {
                to_remove.extend(data.evict_lru_if_needed());
                to_remove.extend(data.evict_preview_lru_if_needed());
            }
            let index_snapshot = if data.settings.enabled {
                let seq = data.dirty_seq;
                Some((data.cache_dir(), data.index.clone(), seq))
            } else {
                data.index_dirty = false;
                data.pending_access_updates = 0;
                data.last_index_flush = Instant::now();
                None
            };
            (data.settings_path.clone(), old_clean, to_remove, index_snapshot)
        };

        // Perform all filesystem mutations outside `self.data` lock.
        for path in files_to_remove {
            let _ = fs::remove_file(path);
        }
        if let Some(old_dir) = old_dir_to_clean {
            remove_hashed_cache_blobs(&old_dir);
            let old_index = old_dir.join(INDEX_FILE);
            if old_index.exists() {
                let _ = fs::remove_file(old_index);
            }
        }

        let settings_payload = serde_json::to_vec_pretty(&next)
            .map_err(|e| format!("Failed to serialize cache settings: {e}"))?;
        crate::atomic_write_with_perms(&settings_path, &settings_payload, true)?;

        if let Some((dir, index, seq)) = need_save_index {
            let path = dir.join(INDEX_FILE);
            let payload = serde_json::to_vec_pretty(&index)
                .map_err(|e| format!("Failed to serialize cache index: {e}"))?;
            crate::atomic_write_with_perms(&path, &payload, true)?;
            let mut data = self.lock_data()?;
            if data.dirty_seq == seq {
                data.index_dirty = false;
                data.pending_access_updates = 0;
                data.last_index_flush = Instant::now();
            }
        }

        Ok(next)
    }

    pub fn stats(&self) -> Result<CacheStats, String> {
        let (dir, entries, previews) = {
            let data = self.lock_data()?;
            let dir = data.cache_dir();
            let entries: Vec<(String, u64)> = data
                .index
                .entries
                .values()
                .map(|e| (e.file_name.clone(), e.size))
                .collect();
            let previews: Vec<(String, u64)> = data
                .index
                .previews
                .values()
                .map(|e| (e.file_name.clone(), e.length))
                .collect();
            (dir, entries, previews)
        };

        let mut used_bytes = 0u64;
        let mut file_count = 0usize;
        for (file_name, size) in entries {
            if let Some(path) = safe_blob_path(&dir, &file_name, "bin") {
                if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                    used_bytes = used_bytes.saturating_add(size);
                    file_count += 1;
                }
            }
        }
        let previews_dir = dir.join(PREVIEWS_DIR);
        let mut preview_used_bytes = 0u64;
        let mut preview_file_count = 0usize;
        for (file_name, length) in previews {
            if let Some(path) = safe_blob_path(&previews_dir, &file_name, "preview") {
                if fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
                    preview_used_bytes = preview_used_bytes.saturating_add(length);
                    preview_file_count += 1;
                }
            }
        }
        Ok(CacheStats {
            used_bytes,
            file_count,
            preview_used_bytes,
            preview_file_count,
            cache_dir: dir.to_string_lossy().to_string(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn lookup_range(
        &self,
        scope: &str,
        path: &str,
        etag: &str,
        file_size: u64,
        start: u64,
        end: u64,
        output_path: &Path,
    ) -> Result<Option<u64>, String> {
        let scope = scope.trim();
        if scope.is_empty() || file_size == 0 || end < start || end >= file_size {
            return Ok(None);
        }
        let norm_path = normalize_virtual_path(path);
        let entry_key = scoped_entry_key(scope, &norm_path);
        let needed = end - start + 1;

        enum Candidate {
            Full {
                file_name: String,
                file_path: PathBuf,
                offset: u64,
                expected_disk_len: u64,
            },
            Preview {
                pkey: String,
                file_name: String,
                file_path: PathBuf,
                offset: u64,
                expected_disk_len: u64,
            },
        }

        let (generation, candidate, stale_removals, mut purged_invalid) = {
            let mut data = self.lock_data()?;
            if !data.settings.enabled {
                return Ok(None);
            }
            let cache_dir = data.cache_dir();
            let mut stale_files = Vec::new();
            let mut cand = None;
            let mut invalid_removed = false;

            if let Some(entry) = data.index.entries.get(&entry_key).cloned() {
                if entry.scope == scope && entry.etag == etag && entry.size == file_size {
                    if let Some(file_path) = safe_blob_path(&cache_dir, &entry.file_name, "bin") {
                        cand = Some(Candidate::Full {
                            file_name: entry.file_name,
                            file_path,
                            offset: start,
                            expected_disk_len: file_size,
                        });
                    } else {
                        data.index.entries.remove(&entry_key);
                        data.mark_dirty(false);
                        invalid_removed = true;
                    }
                } else {
                    if let Some(stale) = safe_blob_path(&cache_dir, &entry.file_name, "bin") {
                        stale_files.push(stale);
                    }
                    data.index.entries.remove(&entry_key);
                    data.mark_dirty(false);
                    invalid_removed = true;
                }
            }

            if cand.is_none() {
                let previews_dir = cache_dir.join(PREVIEWS_DIR);
                for suffix in ["head", "tail"] {
                    let pkey = scoped_preview_key(scope, &norm_path, suffix);
                    if let Some(preview) = data.index.previews.get(&pkey).cloned() {
                        let same_identity = preview.scope == scope
                            && preview.etag == etag
                            && preview.file_size == file_size;
                        let covers_range = same_identity
                            && start >= preview.offset
                            && end < preview.offset.saturating_add(preview.length);
                        if covers_range {
                            if let Some(file_path) =
                                safe_blob_path(&previews_dir, &preview.file_name, "preview")
                            {
                                cand = Some(Candidate::Preview {
                                    pkey,
                                    file_name: preview.file_name,
                                    file_path,
                                    offset: start - preview.offset,
                                    expected_disk_len: preview.length,
                                });
                                break;
                            } else {
                                data.index.previews.remove(&pkey);
                                data.mark_dirty(false);
                                invalid_removed = true;
                            }
                        } else if !same_identity {
                            if let Some(stale) =
                                safe_blob_path(&previews_dir, &preview.file_name, "preview")
                            {
                                stale_files.push(stale);
                            }
                            data.index.previews.remove(&pkey);
                            data.mark_dirty(false);
                            invalid_removed = true;
                        }
                    }
                }
            }

            (data.generation, cand, stale_files, invalid_removed)
        };

        let had_stale = !stale_removals.is_empty() || purged_invalid;
        for stale in stale_removals {
            let _ = fs::remove_file(stale);
        }
        if had_stale {
            let _ = self.flush_index_snapshot(true);
        }

        let Some(candidate) = candidate else {
            return Ok(None);
        };

        let (cand_file_name, file_path, offset, expected_disk_len) = match &candidate {
            Candidate::Full {
                file_name,
                file_path,
                offset,
                expected_disk_len,
            }
            | Candidate::Preview {
                file_name,
                file_path,
                offset,
                expected_disk_len,
                ..
            } => (file_name, file_path, *offset, *expected_disk_len),
        };

        // Perform all disk I/O outside `self.data` mutex.
        let disk_len = fs::symlink_metadata(file_path)
            .ok()
            .filter(|m| !m.file_type().is_symlink() && m.is_file())
            .map(|m| m.len());
        let copy_ok = if disk_len == Some(expected_disk_len) {
            match copy_file_slice(file_path, offset, needed, output_path) {
                Ok(()) => true,
                Err(SliceCopyError::SourceUnavailable(_)) => false,
                Err(SliceCopyError::OutputFailed(msg)) => return Err(msg),
            }
        } else {
            false
        };

        if !copy_ok {
            purged_invalid = false;
            let mut safe_to_remove = false;
            {
                let mut data = self.lock_data()?;
                if data.generation == generation {
                    match &candidate {
                        Candidate::Full { .. } => {
                            if let Some(e) = data.index.entries.get(&entry_key) {
                                if e.file_name == *cand_file_name
                                    && e.etag == etag
                                    && e.size == file_size
                                {
                                    data.index.entries.remove(&entry_key);
                                    data.mark_dirty(false);
                                    purged_invalid = true;
                                    safe_to_remove = true;
                                }
                            }
                        }
                        Candidate::Preview { pkey, .. } => {
                            if let Some(p) = data.index.previews.get(pkey) {
                                if p.file_name == *cand_file_name
                                    && p.etag == etag
                                    && p.file_size == file_size
                                {
                                    data.index.previews.remove(pkey);
                                    data.mark_dirty(false);
                                    purged_invalid = true;
                                    safe_to_remove = true;
                                }
                            }
                        }
                    }
                }
            }
            if safe_to_remove
                && fs::symlink_metadata(file_path).is_ok_and(|m| !m.file_type().is_symlink())
            {
                let _ = fs::remove_file(file_path);
            }
            if purged_invalid {
                let _ = self.flush_index_snapshot(true);
            }
            return Ok(None);
        }

        // Hit! Update `last_access` in memory and debounce `cache_index.json` writes.
        let should_flush = {
            let mut data = self.lock_data()?;
            if data.generation == generation {
                let seq = data.next_access();
                match &candidate {
                    Candidate::Full { .. } => {
                        if let Some(e) = data.index.entries.get_mut(&entry_key) {
                            if e.file_name == *cand_file_name
                                && e.etag == etag
                                && e.size == file_size
                            {
                                e.last_access = seq;
                                data.mark_dirty(true);
                            }
                        }
                    }
                    Candidate::Preview { pkey, .. } => {
                        if let Some(p) = data.index.previews.get_mut(pkey) {
                            if p.file_name == *cand_file_name
                                && p.etag == etag
                                && p.file_size == file_size
                            {
                                p.last_access = seq;
                                data.mark_dirty(true);
                            }
                        }
                    }
                }
            }
            data.index_dirty
                && (data.pending_access_updates >= INDEX_FLUSH_HIT_THRESHOLD
                    || data.last_index_flush.elapsed() >= INDEX_FLUSH_INTERVAL)
        };

        if should_flush {
            let _ = self.flush_index_snapshot(false);
        }

        Ok(Some(needed))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn store_from_range(
        &self,
        scope: &str,
        path: &str,
        etag: &str,
        file_size: u64,
        start: u64,
        end: u64,
        source_path: &Path,
    ) -> Result<(), String> {
        self.store_from_range_with_generation(
            scope,
            path,
            etag,
            file_size,
            start,
            end,
            source_path,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn store_from_range_with_generation(
        &self,
        scope: &str,
        path: &str,
        etag: &str,
        file_size: u64,
        start: u64,
        end: u64,
        source_path: &Path,
        expected_generation: Option<u64>,
    ) -> Result<(), String> {
        let scope = scope.trim();
        if scope.is_empty() || file_size == 0 || end < start || end >= file_size {
            return Ok(());
        }
        let expected_len = end - start + 1;
        let norm_path = normalize_virtual_path(path);
        let head_key = scoped_preview_key(scope, &norm_path, "head");
        let tail_key = scoped_preview_key(scope, &norm_path, "tail");

        let (cache_dir, max_bytes, generation, head_cand, tail_cand) = {
            let data = self.lock_data()?;
            if !data.settings.enabled {
                return Ok(());
            }
            if expected_generation.is_some_and(|exp| exp != data.generation) {
                return Ok(());
            }
            let dir = data.cache_dir();
            let head_cand = data
                .index
                .previews
                .get(&head_key)
                .filter(|p| p.scope == scope && p.etag == etag && p.file_size == file_size)
                .map(|p| (p.offset, p.length, p.file_name.clone()));
            let tail_cand = data
                .index
                .previews
                .get(&tail_key)
                .filter(|p| p.scope == scope && p.etag == etag && p.file_size == file_size)
                .map(|p| (p.offset, p.length, p.file_name.clone()));
            (
                dir,
                data.settings.max_size_mb.saturating_mul(1024 * 1024),
                data.generation,
                head_cand,
                tail_cand,
            )
        };

        let previews_dir = cache_dir.join(PREVIEWS_DIR);
        let existing_head_len = head_cand.and_then(|(off, len, fname)| {
            safe_blob_path(&previews_dir, &fname, "preview")
                .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
                .map(|_| (off, len))
        });
        let existing_tail_len = tail_cand.and_then(|(off, len, fname)| {
            safe_blob_path(&previews_dir, &fname, "preview")
                .filter(|p| fs::symlink_metadata(p).is_ok_and(|m| m.is_file()))
                .map(|_| (off, len))
        });

        let Ok(meta) = fs::symlink_metadata(source_path) else {
            return Ok(());
        };
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() != expected_len {
            return Ok(());
        }

        let entry_key = scoped_entry_key(scope, &norm_path);
        let is_full_file = start == 0 && end + 1 == file_size;

        struct StagedFull {
            file_name: String,
            dest_path: PathBuf,
        }
        struct StagedPreview {
            key: String,
            file_name: String,
            dest_path: PathBuf,
            offset: u64,
            length: u64,
        }

        let mut staged_full: Option<StagedFull> = None;
        let mut staged_previews: Vec<StagedPreview> = Vec::new();

        if is_full_file {
            if file_size <= max_bytes {
                let file_name = format!("{entry_key}-{}.bin", next_blob_rev());
                let dest_path = cache_dir.join(&file_name);
                atomic_copy_slice(source_path, 0, file_size, &dest_path)?;
                staged_full = Some(StagedFull {
                    file_name,
                    dest_path,
                });
            }
            if file_size > PREVIEW_SLICE_BYTES {
                if existing_head_len != Some((0, PREVIEW_SLICE_BYTES)) {
                    let file_name = format!("{head_key}-{}.preview", next_blob_rev());
                    let dest_path = previews_dir.join(&file_name);
                    atomic_copy_slice(source_path, 0, PREVIEW_SLICE_BYTES, &dest_path)?;
                    staged_previews.push(StagedPreview {
                        key: head_key,
                        file_name,
                        dest_path,
                        offset: 0,
                        length: PREVIEW_SLICE_BYTES,
                    });
                }
                let tail_offset = file_size - PREVIEW_SLICE_BYTES;
                if existing_tail_len != Some((tail_offset, PREVIEW_SLICE_BYTES)) {
                    let file_name = format!("{tail_key}-{}.preview", next_blob_rev());
                    let dest_path = previews_dir.join(&file_name);
                    atomic_copy_slice(
                        source_path,
                        tail_offset,
                        PREVIEW_SLICE_BYTES,
                        &dest_path,
                    )?;
                    staged_previews.push(StagedPreview {
                        key: tail_key,
                        file_name,
                        dest_path,
                        offset: tail_offset,
                        length: PREVIEW_SLICE_BYTES,
                    });
                }
            }
        } else if start == 0 && expected_len <= PREVIEW_SLICE_BYTES {
            let skip = existing_head_len
                .is_some_and(|(off, len)| off == 0 && len > expected_len);
            if !skip {
                let file_name = format!("{head_key}-{}.preview", next_blob_rev());
                let dest_path = previews_dir.join(&file_name);
                atomic_copy_slice(source_path, 0, expected_len, &dest_path)?;
                staged_previews.push(StagedPreview {
                    key: head_key,
                    file_name,
                    dest_path,
                    offset: 0,
                    length: expected_len,
                });
            }
        } else if end + 1 == file_size && expected_len <= PREVIEW_SLICE_BYTES {
            let skip = existing_tail_len
                .is_some_and(|(off, len)| off == start && len > expected_len);
            if !skip {
                let file_name = format!("{tail_key}-{}.preview", next_blob_rev());
                let dest_path = previews_dir.join(&file_name);
                atomic_copy_slice(source_path, 0, expected_len, &dest_path)?;
                staged_previews.push(StagedPreview {
                    key: tail_key,
                    file_name,
                    dest_path,
                    offset: start,
                    length: expected_len,
                });
            }
        }

        if staged_full.is_none() && staged_previews.is_empty() {
            return Ok(());
        }

        // Serialize blob publication against `clear_cache`'s directory sweep
        // (lock order: `index_io` -> `data`).
        let (rejected, superseded_and_evicted, stale_staged) = {
            let _io_guard = self.lock_index_io()?;
            let mut data = self.lock_data()?;
            if !data.settings.enabled
                || data.generation != generation
                || expected_generation.is_some_and(|exp| exp != data.generation)
                || data.cache_dir() != cache_dir
            {
                let mut cleanup = Vec::new();
                if let Some(full) = staged_full {
                    cleanup.push(full.dest_path);
                }
                for p in staged_previews {
                    cleanup.push(p.dest_path);
                }
                (true, Vec::new(), cleanup)
            } else {
                let mut to_remove = Vec::new();
                if let Some(full) = staged_full {
                    let seq = data.next_access();
                    if let Some(prev) = data.index.entries.insert(
                        entry_key,
                        CacheEntry {
                            scope: scope.to_string(),
                            path: norm_path.clone(),
                            etag: etag.to_string(),
                            size: file_size,
                            last_access: seq,
                            file_name: full.file_name.clone(),
                        },
                    ) {
                        if prev.file_name != full.file_name {
                            if let Some(old_path) =
                                safe_blob_path(&cache_dir, &prev.file_name, "bin")
                            {
                                to_remove.push(old_path);
                            }
                        }
                    }
                }
                for p in staged_previews {
                    let seq = data.next_access();
                    if let Some(prev) = data.index.previews.insert(
                        p.key.clone(),
                        PreviewEntry {
                            key: p.key,
                            scope: scope.to_string(),
                            path: norm_path.clone(),
                            etag: etag.to_string(),
                            file_size,
                            offset: p.offset,
                            length: p.length,
                            last_access: seq,
                            file_name: p.file_name.clone(),
                        },
                    ) {
                        if prev.file_name != p.file_name {
                            if let Some(old_path) =
                                safe_blob_path(&previews_dir, &prev.file_name, "preview")
                            {
                                to_remove.push(old_path);
                            }
                        }
                    }
                }
                to_remove.extend(data.evict_lru_if_needed());
                to_remove.extend(data.evict_preview_lru_if_needed());
                data.mark_dirty(false);
                (false, to_remove, Vec::new())
            }
        };

        for path in stale_staged {
            let _ = fs::remove_file(path);
        }
        for path in superseded_and_evicted {
            let _ = fs::remove_file(path);
        }
        if rejected {
            return Ok(());
        }

        self.flush_index_snapshot(true)
    }

    pub fn invalidate_path(&self, scope: &str, path: &str) -> Result<(), String> {
        let scope = scope.trim();
        if scope.is_empty() {
            return Ok(());
        }
        let norm = normalize_virtual_path(path);
        let prefix = if norm == "/" {
            "/".to_string()
        } else {
            format!("{norm}/")
        };

        let (files_to_remove, had_index_change) = {
            let mut data = self.lock_data()?;
            data.generation = data.generation.saturating_add(1);
            let dir = data.cache_dir();
            let previews_dir = dir.join(PREVIEWS_DIR);
            let mut removed = Vec::new();
            let mut changed = false;

            let to_remove: Vec<String> = data
                .index
                .entries
                .iter()
                .filter(|(_, e)| {
                    e.scope == scope
                        && (norm == "/" || e.path == norm || e.path.starts_with(&prefix))
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in to_remove {
                if let Some(entry) = data.index.entries.remove(&key) {
                    changed = true;
                    if let Some(p) = safe_blob_path(&dir, &entry.file_name, "bin") {
                        removed.push(p);
                    }
                }
            }

            let previews_to_remove: Vec<String> = data
                .index
                .previews
                .iter()
                .filter(|(_, p)| {
                    p.scope == scope
                        && (norm == "/" || p.path == norm || p.path.starts_with(&prefix))
                })
                .map(|(k, _)| k.clone())
                .collect();
            for key in previews_to_remove {
                if let Some(entry) = data.index.previews.remove(&key) {
                    changed = true;
                    if let Some(p) = safe_blob_path(&previews_dir, &entry.file_name, "preview") {
                        removed.push(p);
                    }
                }
            }

            if changed {
                data.mark_dirty(false);
            }
            (removed, changed)
        };

        for file in files_to_remove {
            let _ = fs::remove_file(file);
        }
        if had_index_change {
            self.flush_index_snapshot(true)?;
        }
        Ok(())
    }

    pub fn clear_cache(&self) -> Result<(), String> {
        let _io_guard = self.lock_index_io()?;
        let (dir, files_to_remove) = {
            let mut data = self.lock_data()?;
            let dir = data.cache_dir();
            let previews_dir = dir.join(PREVIEWS_DIR);
            let mut files = Vec::new();
            for entry in data.index.entries.values() {
                if let Some(p) = safe_blob_path(&dir, &entry.file_name, "bin") {
                    files.push(p);
                }
            }
            for entry in data.index.previews.values() {
                if let Some(p) = safe_blob_path(&previews_dir, &entry.file_name, "preview") {
                    files.push(p);
                }
            }
            data.index.entries.clear();
            data.index.previews.clear();
            data.index_dirty = false;
            data.dirty_seq = data.dirty_seq.saturating_add(1);
            data.pending_access_updates = 0;
            data.last_index_flush = Instant::now();
            data.generation = data.generation.saturating_add(1);
            (dir, files)
        };

        for file in files_to_remove {
            let _ = fs::remove_file(file);
        }
        remove_hashed_cache_blobs(&dir);
        let index_path = dir.join(INDEX_FILE);
        if is_within_dir(&dir, &index_path)
            && fs::symlink_metadata(&index_path).is_ok_and(|m| m.is_file())
        {
            let _ = fs::remove_file(index_path);
        }
        Ok(())
    }
}

fn remove_hashed_cache_blobs(dir: &Path) {
    if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink() || !m.is_dir()) {
        return;
    }
    let previews_dir = dir.join(PREVIEWS_DIR);
    if let Ok(read_dir) = fs::read_dir(dir) {
        for item in read_dir.flatten() {
            if item.file_type().is_ok_and(|ft| ft.is_file()) {
                let p = item.path();
                if is_hashed_cache_blob(&p, "bin") {
                    let _ = fs::remove_file(p);
                }
            }
        }
    }
    if fs::symlink_metadata(&previews_dir).is_ok_and(|m| !m.file_type().is_symlink() && m.is_dir())
    {
        if let Ok(read_dir) = fs::read_dir(&previews_dir) {
            for item in read_dir.flatten() {
                if item.file_type().is_ok_and(|ft| ft.is_file()) {
                    let p = item.path();
                    if is_hashed_cache_blob(&p, "preview") {
                        let _ = fs::remove_file(p);
                    }
                }
            }
        }
    }
}

fn is_hashed_cache_blob(path: &Path, expected_ext: &str) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    is_valid_blob_file_name(name, expected_ext)
}

pub fn canonical_channel_id(channel_id: &str) -> String {
    let trimmed = channel_id.trim();
    if trimmed.is_empty() || trimmed == "0" {
        return String::new();
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return format!("-100{trimmed}");
    }
    trimmed.to_string()
}

pub fn build_scope(account_id: &str, channel_id: &str) -> String {
    let acct = account_id.trim();
    let chan = canonical_channel_id(channel_id);
    if acct.is_empty() || chan.is_empty() {
        return String::new();
    }
    format!("{acct}::{chan}")
}

pub fn sha256_hex_prefix(bytes: &[u8], hex_len: usize) -> String {
    let mut hex = sha256_hex(bytes);
    hex.truncate(hex_len);
    hex
}

fn normalize_virtual_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn scoped_entry_key(scope: &str, norm_path: &str) -> String {
    sha256_hex(format!("{scope}\0{norm_path}").as_bytes())
}

fn scoped_preview_key(scope: &str, norm_path: &str, kind: &str) -> String {
    sha256_hex(format!("{scope}\0{norm_path}\0{kind}").as_bytes())
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

enum SliceCopyError {
    SourceUnavailable(String),
    OutputFailed(String),
}

fn copy_file_slice_internal(
    src_path: &Path,
    offset: u64,
    len: u64,
    output_path: &Path,
    create_new_output: bool,
) -> Result<(), SliceCopyError> {
    if let Ok(meta) = fs::symlink_metadata(src_path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(SliceCopyError::SourceUnavailable(
                "Refusing non-regular or symlink cache source".to_string(),
            ));
        }
    }
    if let Ok(meta) = fs::symlink_metadata(output_path) {
        if meta.file_type().is_symlink() {
            return Err(SliceCopyError::OutputFailed(
                "Refusing symlink output path".to_string(),
            ));
        }
    }
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| SliceCopyError::OutputFailed(format!("Failed to create output parent dir: {e}")))?;
        if let Ok(meta) = fs::symlink_metadata(parent) {
            if meta.file_type().is_symlink() {
                return Err(SliceCopyError::OutputFailed(
                    "Refusing symlink output parent directory".to_string(),
                ));
            }
        }
    }
    let mut src = File::open(src_path).map_err(|e| {
        if e.kind() == ErrorKind::NotFound {
            SliceCopyError::SourceUnavailable(format!("Cached file missing: {e}"))
        } else {
            SliceCopyError::SourceUnavailable(format!("Failed to open cached file: {e}"))
        }
    })?;
    src.seek(SeekFrom::Start(offset))
        .map_err(|e| SliceCopyError::SourceUnavailable(format!("Failed to seek cached file: {e}")))?;
    let mut out_opts = fs::OpenOptions::new();
    out_opts.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        out_opts.mode(0o600);
    }
    if create_new_output {
        out_opts.create_new(true);
    } else {
        out_opts.create(true).truncate(true);
    }
    let mut out = out_opts
        .open(output_path)
        .map_err(|e| SliceCopyError::OutputFailed(format!("Failed to create output temp file: {e}")))?;
    let mut remaining = len;
    let mut buf = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = src
            .read(&mut buf[..want])
            .map_err(|e| SliceCopyError::SourceUnavailable(format!("Failed to read cached file: {e}")))?;
        if n == 0 {
            return Err(SliceCopyError::SourceUnavailable(
                "Cached file truncated".to_string(),
            ));
        }
        out.write_all(&buf[..n])
            .map_err(|e| SliceCopyError::OutputFailed(format!("Failed to write output file: {e}")))?;
        remaining -= n as u64;
    }
    out.flush()
        .map_err(|e| SliceCopyError::OutputFailed(format!("Failed to flush output file: {e}")))?;
    Ok(())
}

fn copy_file_slice(
    src_path: &Path,
    offset: u64,
    len: u64,
    output_path: &Path,
) -> Result<(), SliceCopyError> {
    copy_file_slice_internal(src_path, offset, len, output_path, false)
}

fn atomic_copy_slice(
    src_path: &Path,
    offset: u64,
    len: u64,
    dest_path: &Path,
) -> Result<(), String> {
    let parent = dest_path
        .parent()
        .ok_or_else(|| "Missing destination parent dir".to_string())?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed to create cache dir: {e}"))?;
    if fs::symlink_metadata(parent).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Refusing symlink cache directory".to_string());
    }
    if fs::symlink_metadata(dest_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Refusing symlink cache destination".to_string());
    }
    let seq = TMP_COPY_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_name = format!(
        "{}.{}.{}.tmp",
        dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("cache"),
        std::process::id(),
        seq
    );
    let tmp_path = parent.join(tmp_name);
    if fs::symlink_metadata(&tmp_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err("Refusing symlink temp cache file".to_string());
    }
    if let Err(err) = copy_file_slice_internal(src_path, offset, len, &tmp_path, true) {
        let _ = fs::remove_file(&tmp_path);
        let msg = match err {
            SliceCopyError::SourceUnavailable(m) | SliceCopyError::OutputFailed(m) => m,
        };
        return Err(msg);
    }
    if fs::symlink_metadata(dest_path).is_ok_and(|m| m.file_type().is_symlink()) {
        let _ = fs::remove_file(&tmp_path);
        return Err("Refusing symlink cache destination".to_string());
    }
    if let Err(err) = fs::rename(&tmp_path, dest_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!("Failed to finalize cache file: {err}"));
    }
    Ok(())
}

fn load_settings_from_path(path: &Path) -> CacheSettings {
    let Ok(contents) = fs::read_to_string(path) else {
        return CacheSettings::default();
    };
    serde_json::from_str::<CacheSettings>(&contents).unwrap_or_default()
}

fn load_index_from_dir(dir: &Path) -> CacheIndex {
    let index_path = dir.join(INDEX_FILE);
    if !is_within_dir(dir, &index_path) {
        return CacheIndex::default();
    }
    if !fs::symlink_metadata(&index_path).is_ok_and(|m| !m.file_type().is_symlink() && m.is_file()) {
        return CacheIndex::default();
    }
    let Ok(contents) = fs::read_to_string(index_path) else {
        return CacheIndex::default();
    };
    let mut index = serde_json::from_str::<CacheIndex>(&contents).unwrap_or_default();
    index.entries.retain(|_, entry| {
        !entry.scope.trim().is_empty()
            && !entry.path.is_empty()
            && is_valid_blob_file_name(&entry.file_name, "bin")
    });
    index.previews.retain(|_, preview| {
        !preview.scope.trim().is_empty()
            && !preview.path.is_empty()
            && is_valid_blob_file_name(&preview.file_name, "preview")
    });
    index
}

fn lexical_normalize_path(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::Normal(seg) => out.push(seg),
            Component::ParentDir => return None,
        }
    }
    Some(out)
}

fn resolve_canonical_with_missing_tail(path: &Path) -> Option<PathBuf> {
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return None;
    }
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = path;
    loop {
        if cur.exists() {
            let mut resolved = cur.canonicalize().ok()?;
            for seg in missing_tail.iter().rev() {
                resolved.push(seg);
            }
            return Some(resolved);
        }
        let name = cur.file_name()?;
        missing_tail.push(name.to_os_string());
        cur = cur.parent()?;
    }
}

pub fn validate_cache_dir(dir: &Path) -> Result<(), String> {
    let raw = dir.to_string_lossy();
    if raw.trim().is_empty() || raw.contains('\0') {
        return Err("Cache directory path is invalid".to_string());
    }
    if !dir.is_absolute() {
        return Err("Cache directory must be an absolute path".to_string());
    }
    if dir
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err("Cache directory cannot contain '..' traversal segments".to_string());
    }
    let normalized = resolve_canonical_with_missing_tail(dir)
        .or_else(|| lexical_normalize_path(dir))
        .ok_or_else(|| "Cache directory path is invalid".to_string())?;

    if normalized.parent().is_none() {
        return Err("Cache directory cannot be the filesystem root".to_string());
    }

    let norm_str = normalized.to_string_lossy();
    let unix_check = norm_str.trim_end_matches('/');
    const FORBIDDEN_EXACT_UNIX: &[&str] = &[
        "", "/", "/home", "/Users", "/tmp", "/var", "/private", "/private/tmp",
        "/private/var", "/opt", "/mnt", "/media", "/Volumes",
    ];
    if FORBIDDEN_EXACT_UNIX.contains(&unix_check) {
        return Err("Cache directory cannot be a system or top-level root directory".to_string());
    }
    const FORBIDDEN_PREFIXES_UNIX: &[&str] = &[
        "/bin",
        "/boot",
        "/dev",
        "/etc",
        "/lib",
        "/lib64",
        "/proc",
        "/root",
        "/run",
        "/sbin",
        "/sys",
        "/usr",
        "/System",
        "/Library",
        "/Applications",
        "/private/etc",
    ];
    for prefix in FORBIDDEN_PREFIXES_UNIX {
        if unix_check == *prefix || unix_check.starts_with(&format!("{prefix}/")) {
            return Err("Cache directory cannot reside inside a system directory".to_string());
        }
    }

    // Windows drive-root & system-directory checks (case-insensitive).
    let win_lower = norm_str
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    let win_no_unc = win_lower.strip_prefix("\\\\?\\").unwrap_or(&win_lower);
    let win_rel = if win_no_unc.len() >= 2 && win_no_unc.as_bytes()[1] == b':' {
        &win_no_unc[2..]
    } else {
        win_no_unc
    };
    if win_rel.is_empty() || win_rel == "\\users" {
        return Err("Cache directory cannot be a drive root or Users root".to_string());
    }
    const FORBIDDEN_WIN_PREFIXES: &[&str] = &[
        "\\windows",
        "\\program files",
        "\\program files (x86)",
        "\\programdata",
        "\\system volume information",
        "\\$recycle.bin",
    ];
    for prefix in FORBIDDEN_WIN_PREFIXES {
        if win_rel == *prefix || win_rel.starts_with(&format!("{prefix}\\")) {
            return Err("Cache directory cannot reside inside a Windows system directory".to_string());
        }
    }

    Ok(())
}

fn has_no_symlinks_below(base: &Path, target: &Path) -> bool {
    let Ok(rel) = target.strip_prefix(base) else {
        return false;
    };
    let mut cur = base.to_path_buf();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => {
                cur.push(seg);
                match fs::symlink_metadata(&cur) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() {
                            return false;
                        }
                    }
                    Err(e) if e.kind() == ErrorKind::NotFound => {}
                    Err(_) => return false,
                }
            }
            Component::CurDir => {}
            _ => return false,
        }
    }
    true
}

fn is_within_dir(root: &Path, candidate: &Path) -> bool {
    let cand_str = candidate.to_string_lossy();
    if cand_str.is_empty() || cand_str.contains('\0') {
        return false;
    }
    if root.is_absolute() && !candidate.is_absolute() {
        return false;
    }
    let Some(root_lex) = lexical_normalize_path(root) else {
        return false;
    };
    let Some(cand_lex) = lexical_normalize_path(candidate) else {
        return false;
    };
    if cand_lex == root_lex {
        return false;
    }
    if let Ok(meta) = fs::symlink_metadata(&cand_lex) {
        if meta.file_type().is_symlink() {
            return false;
        }
    }
    let Ok(root_canon) = root.canonicalize() else {
        return false;
    };
    if cand_lex == root_canon {
        return false;
    }
    if let Ok(rel) = cand_lex.strip_prefix(&root_lex) {
        if rel.as_os_str().is_empty() || !has_no_symlinks_below(&root_lex, &cand_lex) {
            return false;
        }
    } else if let Ok(rel) = cand_lex.strip_prefix(&root_canon) {
        if rel.as_os_str().is_empty() || !has_no_symlinks_below(&root_canon, &cand_lex) {
            return false;
        }
    } else {
        let mut cur_opt = cand_lex.parent();
        let mut matched = false;
        while let Some(cur) = cur_opt {
            match fs::symlink_metadata(cur) {
                Ok(meta) => {
                    if meta.file_type().is_symlink() {
                        return false;
                    }
                    let Ok(anc_canon) = cur.canonicalize() else {
                        return false;
                    };
                    if !anc_canon.starts_with(&root_canon) {
                        return false;
                    }
                    if !has_no_symlinks_below(cur, &cand_lex) {
                        return false;
                    }
                    matched = true;
                    break;
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    cur_opt = cur.parent();
                }
                Err(_) => return false,
            }
        }
        if !matched {
            return false;
        }
    }
    if let Ok(cand_canon) = cand_lex.canonicalize() {
        return cand_canon != root_canon && cand_canon.starts_with(&root_canon);
    }
    candidate.file_name().is_some()
}

// ---------------------------------------------------------------------------
// Managed Tauri state & commands
// ---------------------------------------------------------------------------

pub struct CacheState {
    manager: Mutex<Option<Arc<CacheManager>>>,
    init_lock: Mutex<()>,
}

impl Default for CacheState {
    fn default() -> Self {
        Self {
            manager: Mutex::new(None),
            init_lock: Mutex::new(()),
        }
    }
}

impl CacheState {
    pub fn manager(&self, app: &AppHandle) -> Result<Arc<CacheManager>, String> {
        {
            let guard = self
                .manager
                .lock()
                .map_err(|_| "Cache state lock poisoned".to_string())?;
            if let Some(mgr) = guard.as_ref() {
                return Ok(Arc::clone(mgr));
            }
        }

        let _init_guard = self
            .init_lock
            .lock()
            .map_err(|_| "Cache init lock poisoned".to_string())?;
        {
            let guard = self
                .manager
                .lock()
                .map_err(|_| "Cache state lock poisoned".to_string())?;
            if let Some(mgr) = guard.as_ref() {
                return Ok(Arc::clone(mgr));
            }
        }

        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
        let default_cache_dir = data_dir.join("cache");
        let settings_path = data_dir.join(SETTINGS_FILE);
        // Perform cold settings/index disk reads outside `self.manager` lock.
        let mgr = Arc::new(CacheManager::new(default_cache_dir, settings_path));

        let mut guard = self
            .manager
            .lock()
            .map_err(|_| "Cache state lock poisoned".to_string())?;
        *guard = Some(Arc::clone(&mgr));
        Ok(mgr)
    }

    pub fn existing_manager(&self) -> Option<Arc<CacheManager>> {
        self.manager.lock().ok().and_then(|g| g.clone())
    }
}

pub fn initialize(app: &AppHandle) {
    let state = app.state::<CacheState>();
    let _ = state.manager(app);
}

pub fn flush_on_exit(app: &AppHandle) {
    if let Some(state) = app.try_state::<CacheState>() {
        if let Some(mgr) = state.existing_manager() {
            let _ = mgr.flush_if_dirty();
        }
    }
}

#[tauri::command]
pub async fn get_cache_settings(app: AppHandle) -> Result<CacheSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        state.manager(&app)?.settings()
    })
    .await
    .map_err(|e| format!("get_cache_settings task failed: {e}"))?
}

#[tauri::command]
pub async fn set_cache_settings(
    app: AppHandle,
    settings: CacheSettings,
) -> Result<CacheSettings, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        state.manager(&app)?.set_settings(settings)
    })
    .await
    .map_err(|e| format!("set_cache_settings task failed: {e}"))?
}

#[tauri::command]
pub async fn clear_cache(app: AppHandle) -> Result<CacheStats, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        let mgr = state.manager(&app)?;
        mgr.clear_cache()?;
        mgr.stats()
    })
    .await
    .map_err(|e| format!("clear_cache task failed: {e}"))?
}

#[tauri::command]
pub async fn get_cache_stats(app: AppHandle) -> Result<CacheStats, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        state.manager(&app)?.stats()
    })
    .await
    .map_err(|e| format!("get_cache_stats task failed: {e}"))?
}

#[tauri::command]
pub async fn cache_get_generation(app: AppHandle) -> Result<u64, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        state.manager(&app)?.generation()
    })
    .await
    .map_err(|e| format!("cache_get_generation task failed: {e}"))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn cache_lookup_range(
    app: AppHandle,
    scope: String,
    path: String,
    etag: String,
    file_size: u64,
    start: u64,
    end: u64,
    output_path: String,
) -> Result<Option<u64>, String> {
    let temp_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
        .join(WEBDAV_TEMP_DIR_NAME);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        let mgr = state.manager(&app)?;
        let out = PathBuf::from(&output_path);
        if !is_within_dir(&temp_dir, &out) {
            return Err("Cache output path must be inside webdav_tmp".to_string());
        }
        mgr.lookup_range(&scope, &path, &etag, file_size, start, end, &out)
    })
    .await
    .map_err(|e| format!("cache_lookup_range task failed: {e}"))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn cache_store_range(
    app: AppHandle,
    scope: String,
    path: String,
    etag: String,
    file_size: u64,
    start: u64,
    end: u64,
    source_path: String,
    expected_generation: Option<u64>,
) -> Result<(), String> {
    let temp_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
        .join(WEBDAV_TEMP_DIR_NAME);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        let mgr = state.manager(&app)?;
        let src = PathBuf::from(&source_path);
        if !is_within_dir(&temp_dir, &src) {
            return Err("Cache source path must be inside webdav_tmp".to_string());
        }
        mgr.store_from_range_with_generation(
            &scope,
            &path,
            &etag,
            file_size,
            start,
            end,
            &src,
            expected_generation,
        )
    })
    .await
    .map_err(|e| format!("cache_store_range task failed: {e}"))?
}

#[tauri::command]
pub async fn cache_invalidate_path(
    app: AppHandle,
    scope: String,
    path: String,
) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<CacheState>();
        state.manager(&app)?.invalidate_path(&scope, &path)
    })
    .await
    .map_err(|e| format!("cache_invalidate_path task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "teledrive-cache-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn disabled_cache_creates_no_local_files() {
        let root = temp_root("disabled");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);

        let src = root.join("source.bin");
        fs::write(&src, b"hello world").unwrap();
        mgr.store_from_range("acct1::-1001", "/a.txt", "etag-1", 11, 0, 10, &src)
            .unwrap();

        let out = root.join("out.bin");
        assert_eq!(
            mgr.lookup_range("acct1::-1001", "/a.txt", "etag-1", 11, 0, 10, &out)
                .unwrap(),
            None
        );
        assert!(!cache_dir.exists());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn caches_full_file_serves_range_and_respects_etag_and_invalidation() {
        let root = temp_root("hit-miss");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let payload = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let src = root.join("src.bin");
        fs::write(&src, payload).unwrap();
        mgr.store_from_range(
            "acct1::-1001",
            "/Docs/test.txt",
            "etag-v1",
            payload.len() as u64,
            0,
            payload.len() as u64 - 1,
            &src,
        )
        .unwrap();

        let out = root.join("range.bin");
        let hit = mgr
            .lookup_range(
                "acct1::-1001",
                "/Docs/test.txt",
                "etag-v1",
                payload.len() as u64,
                10,
                15,
                &out,
            )
            .unwrap();
        assert_eq!(hit, Some(6));
        assert_eq!(fs::read(&out).unwrap(), b"abcdef");

        let out2 = root.join("stale.bin");
        let miss = mgr
            .lookup_range(
                "acct1::-1001",
                "/Docs/test.txt",
                "etag-v2",
                payload.len() as u64,
                0,
                5,
                &out2,
            )
            .unwrap();
        assert_eq!(miss, None);

        mgr.store_from_range(
            "acct1::-1001",
            "/Docs/test.txt",
            "etag-v2",
            payload.len() as u64,
            0,
            payload.len() as u64 - 1,
            &src,
        )
        .unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 1);
        mgr.invalidate_path("acct1::-1001", "/Docs").unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 0);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn namespaces_keys_per_account_and_channel_and_skips_empty_scope() {
        let root = temp_root("scope");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let scope_a = build_scope("+15550001", "100");
        let scope_b = build_scope("+15550002", "100");
        let scope_c = build_scope("+15550001", "-100200");
        assert_eq!(scope_a, "+15550001::-100100");
        assert_eq!(build_scope("+15550001", "-100100"), scope_a);

        let src_a = root.join("a.bin");
        let src_b = root.join("b.bin");
        fs::write(&src_a, b"account-a-bytes").unwrap();
        fs::write(&src_b, b"account-b-bytes").unwrap();

        mgr.store_from_range(&scope_a, "/shared.txt", "e1", 15, 0, 14, &src_a)
            .unwrap();
        mgr.store_from_range(&scope_b, "/shared.txt", "e1", 15, 0, 14, &src_b)
            .unwrap();

        // Empty scope must be skipped cleanly
        mgr.store_from_range("", "/shared.txt", "e1", 15, 0, 14, &src_a)
            .unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 2);

        let out_a = root.join("out_a.bin");
        let out_b = root.join("out_b.bin");
        let out_c = root.join("out_c.bin");
        assert_eq!(
            mgr.lookup_range(&scope_a, "/shared.txt", "e1", 15, 0, 14, &out_a)
                .unwrap(),
            Some(15)
        );
        assert_eq!(
            mgr.lookup_range(&scope_b, "/shared.txt", "e1", 15, 0, 14, &out_b)
                .unwrap(),
            Some(15)
        );
        assert_eq!(
            mgr.lookup_range(&scope_c, "/shared.txt", "e1", 15, 0, 14, &out_c)
                .unwrap(),
            None
        );
        assert_eq!(fs::read(&out_a).unwrap(), b"account-a-bytes");
        assert_eq!(fs::read(&out_b).unwrap(), b"account-b-bytes");

        // Invalidating scope_a must not remove scope_b
        mgr.invalidate_path(&scope_a, "/").unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 1);
        assert_eq!(
            mgr.lookup_range(&scope_a, "/shared.txt", "e1", 15, 0, 14, &out_a)
                .unwrap(),
            None
        );
        assert_eq!(
            mgr.lookup_range(&scope_b, "/shared.txt", "e1", 15, 0, 14, &out_b)
                .unwrap(),
            Some(15)
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn evicts_oldest_accessed_entries_when_over_limit() {
        let root = temp_root("lru");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 1, // 1 MiB
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let chunk_600k = vec![0x41u8; 600 * 1024];
        let src_a = root.join("a.bin");
        let src_b = root.join("b.bin");
        let src_c = root.join("c.bin");
        fs::write(&src_a, &chunk_600k).unwrap();
        fs::write(&src_b, &chunk_600k).unwrap();
        fs::write(&src_c, &chunk_600k).unwrap();

        let len = chunk_600k.len() as u64;
        let scope = "acct::-1001";
        mgr.store_from_range(scope, "/a.bin", "e1", len, 0, len - 1, &src_a)
            .unwrap();
        mgr.store_from_range(scope, "/b.bin", "e2", len, 0, len - 1, &src_b)
            .unwrap();
        let probe = root.join("probe.bin");
        assert_eq!(
            mgr.lookup_range(scope, "/a.bin", "e1", len, 0, len - 1, &probe)
                .unwrap(),
            None
        );
        assert_eq!(
            mgr.lookup_range(scope, "/b.bin", "e2", len, 0, len - 1, &probe)
                .unwrap(),
            Some(len)
        );

        mgr.store_from_range(scope, "/c.bin", "e3", len, 0, len - 1, &src_c)
            .unwrap();
        assert_eq!(
            mgr.lookup_range(scope, "/b.bin", "e2", len, 0, len - 1, &probe)
                .unwrap(),
            None
        );
        assert_eq!(
            mgr.lookup_range(scope, "/c.bin", "e3", len, 0, len - 1, &probe)
                .unwrap(),
            Some(len)
        );

        mgr.clear_cache().unwrap();
        let stats = mgr.stats().unwrap();
        assert_eq!(stats.used_bytes, 0);
        assert_eq!(stats.file_count, 0);

        let user_file = cache_dir.join("user_backup.bin");
        fs::write(&user_file, b"important user file").unwrap();
        mgr.clear_cache().unwrap();
        assert!(
            user_file.exists(),
            "clear_cache must preserve non-cache user files"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn caches_head_and_tail_1mb_preview_slices_for_large_files() {
        let root = temp_root("preview");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let total_size = 5 * 1024 * 1024u64;
        let head = vec![0x11u8; 256 * 1024];
        let tail = vec![0x22u8; 256 * 1024];
        let src_head = root.join("head.bin");
        let src_tail = root.join("tail.bin");
        fs::write(&src_head, &head).unwrap();
        fs::write(&src_tail, &tail).unwrap();

        let scope = "acct::-1001";
        mgr.store_from_range(
            scope,
            "/video.mp4",
            "vid-1",
            total_size,
            0,
            head.len() as u64 - 1,
            &src_head,
        )
        .unwrap();
        mgr.store_from_range(
            scope,
            "/video.mp4",
            "vid-1",
            total_size,
            total_size - tail.len() as u64,
            total_size - 1,
            &src_tail,
        )
        .unwrap();

        let out_head = root.join("out_head.bin");
        assert_eq!(
            mgr.lookup_range(scope, "/video.mp4", "vid-1", total_size, 0, 1023, &out_head)
                .unwrap(),
            Some(1024)
        );
        assert_eq!(fs::read(&out_head).unwrap(), vec![0x11u8; 1024]);

        let out_tail = root.join("out_tail.bin");
        assert_eq!(
            mgr.lookup_range(
                scope,
                "/video.mp4",
                "vid-1",
                total_size,
                total_size - 512,
                total_size - 1,
                &out_tail
            )
            .unwrap(),
            Some(512)
        );
        assert_eq!(fs::read(&out_tail).unwrap(), vec![0x22u8; 512]);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn debounces_last_access_index_writes_and_flushes_explicitly() {
        let root = temp_root("debounce");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let src = root.join("src.bin");
        fs::write(&src, b"hello debounce").unwrap();
        let scope = "acct::-1001";
        mgr.store_from_range(scope, "/deb.txt", "e1", 14, 0, 13, &src)
            .unwrap();

        let persisted_before = load_index_from_dir(&cache_dir);
        let key = scoped_entry_key(scope, "/deb.txt");
        let initial_access = persisted_before.entries[&key].last_access;

        // First few hits update in-memory access without rewriting cache_index.json
        let out = root.join("out.bin");
        for _ in 0..3 {
            assert_eq!(
                mgr.lookup_range(scope, "/deb.txt", "e1", 14, 0, 4, &out)
                    .unwrap(),
                Some(5)
            );
        }
        {
            let data = mgr.lock_data().unwrap();
            assert!(data.index_dirty);
            assert_eq!(data.pending_access_updates, 3);
            assert!(data.index.entries[&key].last_access > initial_access);
        }
        let persisted_mid = load_index_from_dir(&cache_dir);
        assert_eq!(persisted_mid.entries[&key].last_access, initial_access);

        // Explicit flush persists updated last_access and clears dirty state
        mgr.flush_if_dirty().unwrap();
        {
            let data = mgr.lock_data().unwrap();
            assert!(!data.index_dirty);
            assert_eq!(data.pending_access_updates, 0);
        }
        let persisted_after = load_index_from_dir(&cache_dir);
        assert!(persisted_after.entries[&key].last_access > initial_access);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_parent_dir_traversal_in_is_within_dir_even_when_missing() {
        let root = temp_root("within");
        let webdav_tmp = root.join("webdav_tmp");
        fs::create_dir_all(&webdav_tmp).unwrap();

        assert!(is_within_dir(&webdav_tmp, &webdav_tmp.join("nonexistent.bin")));
        assert!(is_within_dir(
            &webdav_tmp,
            &webdav_tmp.join("nested").join("nonexistent.bin")
        ));
        assert!(!is_within_dir(&webdav_tmp, &webdav_tmp));
        assert!(!is_within_dir(
            &webdav_tmp,
            &webdav_tmp.join("..").join("escape.bin")
        ));
        assert!(!is_within_dir(
            &webdav_tmp,
            &webdav_tmp.join("sub").join("..").join("..").join("escape.bin")
        ));
        assert!(!is_within_dir(&webdav_tmp, Path::new("relative.bin")));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_system_and_root_cache_dirs_in_set_settings() {
        let root = temp_root("validate-dir");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);

        for bad in [
            "/",
            "/etc",
            "/etc/teledrive-cache",
            "/usr/local",
            "/bin",
            "/proc",
            "/System",
            "/Library/Caches",
            "/tmp",
            "/var",
            "/home",
            "/Users",
            "relative/cache",
            "/tmp/../etc",
            "C:\\",
            "C:\\Windows",
            "C:\\Windows\\System32",
            "C:\\Program Files\\TeleDrive",
        ] {
            let res = mgr.set_settings(CacheSettings {
                enabled: true,
                max_size_mb: 100,
                cache_dir: bad.to_string(),
            });
            assert!(res.is_err(), "expected {bad} to be rejected");
        }

        // Valid custom subdirectory inside temp_dir succeeds
        let good = root.join("custom_cache");
        let ok = mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 100,
            cache_dir: good.to_string_lossy().to_string(),
        });
        assert!(ok.is_ok());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn concurrent_stores_use_unique_temp_files_without_collision() {
        let root = temp_root("concurrent");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = Arc::new(CacheManager::new(cache_dir.clone(), settings_path));
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 20,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let payload = vec![0x5Au8; 128 * 1024];
        let src = root.join("src.bin");
        fs::write(&src, &payload).unwrap();

        let mut handles = Vec::new();
        for i in 0..8 {
            let mgr_c = Arc::clone(&mgr);
            let src_c = src.clone();
            let len = payload.len() as u64;
            handles.push(std::thread::spawn(move || {
                // Half write to the same virtual key concurrently, half to distinct keys
                let vpath = if i % 2 == 0 {
                    "/same.bin".to_string()
                } else {
                    format!("/distinct-{i}.bin")
                };
                mgr_c
                    .store_from_range("acct::-1001", &vpath, "etag-1", len, 0, len - 1, &src_c)
                    .unwrap();
            }));
        }
        for h in handles {
            h.join().unwrap();
        }

        // Ensure no leftover .tmp files exist in cache_dir
        let leftovers: Vec<_> = fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "leftover temp files: {leftovers:?}");

        let out = root.join("verify.bin");
        assert_eq!(
            mgr.lookup_range(
                "acct::-1001",
                "/same.bin",
                "etag-1",
                payload.len() as u64,
                0,
                payload.len() as u64 - 1,
                &out
            )
            .unwrap(),
            Some(payload.len() as u64)
        );
        assert_eq!(fs::read(&out).unwrap(), payload);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn malicious_file_name_in_index_is_ignored_and_never_deleted_by_clear_cache() {
        let root = temp_root("malicious-index");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        fs::create_dir_all(&cache_dir).unwrap();

        let outside_victim = root.join("victim.txt");
        fs::write(&outside_victim, b"do-not-delete").unwrap();

        let settings = CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        };
        fs::write(&settings_path, serde_json::to_vec(&settings).unwrap()).unwrap();

        let valid_hash = "0".repeat(64);
        let mut index = CacheIndex::default();
        index.entries.insert(
            "bad-traversal".to_string(),
            CacheEntry {
                scope: "acct::-1001".to_string(),
                path: "/bad.txt".to_string(),
                etag: "e1".to_string(),
                size: 13,
                last_access: 1,
                file_name: "../victim.txt".to_string(),
            },
        );
        index.entries.insert(
            "bad-slash".to_string(),
            CacheEntry {
                scope: "acct::-1001".to_string(),
                path: "/bad2.txt".to_string(),
                etag: "e2".to_string(),
                size: 13,
                last_access: 2,
                file_name: format!("sub/{valid_hash}.bin"),
            },
        );
        index.previews.insert(
            "bad-preview".to_string(),
            PreviewEntry {
                key: "bad-preview".to_string(),
                scope: "acct::-1001".to_string(),
                path: "/badp.txt".to_string(),
                etag: "e3".to_string(),
                file_size: 13,
                offset: 0,
                length: 13,
                last_access: 3,
                file_name: "../../victim.txt".to_string(),
            },
        );
        fs::write(
            cache_dir.join(INDEX_FILE),
            serde_json::to_vec(&index).unwrap(),
        )
        .unwrap();

        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        assert_eq!(mgr.stats().unwrap().file_count, 0);
        assert_eq!(mgr.stats().unwrap().preview_file_count, 0);

        let out = root.join("out.bin");
        assert_eq!(
            mgr.lookup_range("acct::-1001", "/bad.txt", "e1", 13, 0, 12, &out)
                .unwrap(),
            None
        );

        // Even if an attacker injects a bad entry in memory, clear_cache must ignore it.
        {
            let mut data = mgr.lock_data().unwrap();
            data.index.entries.insert(
                "injected".to_string(),
                CacheEntry {
                    scope: "acct::-1001".to_string(),
                    path: "/bad.txt".to_string(),
                    etag: "e1".to_string(),
                    size: 13,
                    last_access: 1,
                    file_name: "../victim.txt".to_string(),
                },
            );
        }
        mgr.clear_cache().unwrap();
        assert!(
            outside_victim.exists(),
            "outside file must never be deleted by clear_cache"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn dangling_and_dir_symlinks_inside_webdav_tmp_are_rejected_by_is_within_dir() {
        let root = temp_root("symlink-within");
        let webdav_tmp = root.join("webdav_tmp");
        let outside_dir = root.join("outside");
        fs::create_dir_all(&webdav_tmp).unwrap();
        fs::create_dir_all(&outside_dir).unwrap();

        let dangling = webdav_tmp.join("dangling.bin");
        std::os::unix::fs::symlink(root.join("nonexistent_target.bin"), &dangling).unwrap();
        assert!(
            !is_within_dir(&webdav_tmp, &dangling),
            "dangling symlink inside webdav_tmp must be rejected"
        );

        let dir_link = webdav_tmp.join("dir_link");
        std::os::unix::fs::symlink(&outside_dir, &dir_link).unwrap();
        assert!(
            !is_within_dir(&webdav_tmp, &dir_link.join("child.bin")),
            "path traversing symlink directory inside webdav_tmp must be rejected"
        );

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn uses_unique_revision_blobs_and_rejects_stale_write_without_deleting_newer_blob() {
        let root = temp_root("rev-blobs");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let scope = "acct::-1001";
        let v1 = root.join("v1.bin");
        let v2 = root.join("v2.bin");
        fs::write(&v1, b"version-one-bytes").unwrap();
        fs::write(&v2, b"version-two-bytes").unwrap();

        mgr.store_from_range(scope, "/doc.txt", "etag-v1", 17, 0, 16, &v1)
            .unwrap();
        let entry_key = scoped_entry_key(scope, "/doc.txt");
        let fname_v1 = {
            let data = mgr.lock_data().unwrap();
            data.index.entries[&entry_key].file_name.clone()
        };
        assert!(fname_v1.starts_with(&format!("{entry_key}-")));
        assert!(is_valid_blob_file_name(&fname_v1, "bin"));

        let gen_before_v2 = mgr.generation().unwrap();
        mgr.invalidate_path(scope, "/doc.txt").unwrap();
        mgr.store_from_range(scope, "/doc.txt", "etag-v2", 17, 0, 16, &v2)
            .unwrap();
        let fname_v2 = {
            let data = mgr.lock_data().unwrap();
            data.index.entries[&entry_key].file_name.clone()
        };
        assert_ne!(fname_v1, fname_v2);
        assert!(cache_dir.join(&fname_v2).exists());

        // A stale write carrying the pre-invalidation generation is ignored and
        // must NOT delete or overwrite the newer v2 blob.
        mgr.store_from_range_with_generation(
            scope,
            "/doc.txt",
            "etag-v1",
            17,
            0,
            16,
            &v1,
            Some(gen_before_v2),
        )
        .unwrap();

        assert!(cache_dir.join(&fname_v2).exists());
        let out = root.join("out.bin");
        assert_eq!(
            mgr.lookup_range(scope, "/doc.txt", "etag-v2", 17, 0, 16, &out)
                .unwrap(),
            Some(17)
        );
        assert_eq!(fs::read(&out).unwrap(), b"version-two-bytes");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pre_download_generation_prevents_post_clear_and_post_invalidate_repopulation() {
        let root = temp_root("gen-guard");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let src = root.join("src.bin");
        fs::write(&src, b"stale-payload").unwrap();

        let gen1 = mgr.generation().unwrap();
        mgr.clear_cache().unwrap();
        mgr.store_from_range_with_generation(
            "acct::-1001",
            "/file.txt",
            "e1",
            13,
            0,
            12,
            &src,
            Some(gen1),
        )
        .unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 0);

        let gen2 = mgr.generation().unwrap();
        // Invalidate even when the key isn't in the index yet.
        mgr.invalidate_path("acct::-1001", "/file.txt").unwrap();
        mgr.store_from_range_with_generation(
            "acct::-1001",
            "/file.txt",
            "e1",
            13,
            0,
            12,
            &src,
            Some(gen2),
        )
        .unwrap();
        assert_eq!(mgr.stats().unwrap().file_count, 0);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn failed_flush_keeps_dirty_flag_for_retry() {
        let root = temp_root("failed-flush");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let src = root.join("src.bin");
        fs::write(&src, b"flush-retry-data").unwrap();
        let scope = "acct::-1001";
        mgr.store_from_range(scope, "/retry.txt", "e1", 16, 0, 15, &src)
            .unwrap();

        let out = root.join("out.bin");
        assert_eq!(
            mgr.lookup_range(scope, "/retry.txt", "e1", 16, 0, 3, &out)
                .unwrap(),
            Some(4)
        );
        {
            let data = mgr.lock_data().unwrap();
            assert!(data.index_dirty);
            assert_eq!(data.pending_access_updates, 1);
        }

        // Replace cache_index.json with a non-empty directory so atomic_write_with_perms fails.
        let index_path = cache_dir.join(INDEX_FILE);
        fs::remove_file(&index_path).unwrap();
        fs::create_dir_all(index_path.join("blocker")).unwrap();

        assert!(mgr.flush_if_dirty().is_err());
        {
            let data = mgr.lock_data().unwrap();
            assert!(
                data.index_dirty,
                "index_dirty must remain true after a failed flush"
            );
            assert_eq!(data.pending_access_updates, 1);
        }

        // Remove the blocker and verify retry succeeds and clears dirty state.
        fs::remove_dir_all(&index_path).unwrap();
        mgr.flush_if_dirty().unwrap();
        {
            let data = mgr.lock_data().unwrap();
            assert!(!data.index_dirty);
            assert_eq!(data.pending_access_updates, 0);
        }
        assert!(index_path.is_file());

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn blob_name_validator_rejects_multibyte_utf8_without_panicking() {
        // Byte 64 lands inside the 2-byte 'é' (U+00E9) sequence.
        let name = format!("{}é.bin", "a".repeat(63));
        assert!(!is_valid_blob_file_name(&name, "bin"));
        assert!(!is_valid_blob_file_name(&format!("{}.preview", "0".repeat(63) + "é"), "preview"));
    }

    #[cfg(unix)]
    #[test]
    fn safe_blob_path_rejects_symlinked_previews_dir() {
        use std::os::unix::fs::symlink;
        let root = std::env::temp_dir().join(format!(
            "teledrive-cache-symlink-root-{}",
            next_blob_rev()
        ));
        let outside = root.join("outside");
        let cache_dir = root.join("cache");
        fs::create_dir_all(&outside).unwrap();
        fs::create_dir_all(&cache_dir).unwrap();
        let previews_link = cache_dir.join(PREVIEWS_DIR);
        symlink(&outside, &previews_link).unwrap();

        let valid_name = format!("{}.preview", "a".repeat(64));
        assert!(safe_blob_path(&previews_link, &valid_name, "preview").is_none());

        let _ = fs::remove_dir_all(root);
    }
}
