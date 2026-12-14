//! Optional local disk cache for WebDAV/WinFsp file reads and 1 MB preview slices.
//!
//! - Disabled by default (`enabled: false`), creating no local cache files.
//! - Stores full cached files under `<cache_dir>/<sha256(path)>.bin` with LRU eviction
//!   bounded by `max_size_mb` (default 1024 MB).
//! - Separately caches first/last 1 MB slices (`PREVIEW_SLICE_BYTES`) under
//!   `<cache_dir>/previews/` up to `PREVIEW_MAX_BYTES` (100 MB) for fast media
//!   headers, thumbnails, and WinFsp probes.
//! - Every entry carries the file's ETag and size so stale data is never served;
//!   mutations (`PUT`, `DELETE`, `MOVE`) also invalidate affected paths/subtrees.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager, State};

const SETTINGS_FILE: &str = "cache_settings.json";
const INDEX_FILE: &str = "cache_index.json";
const PREVIEWS_DIR: &str = "previews";
const WEBDAV_TEMP_DIR_NAME: &str = "webdav_tmp";

pub const DEFAULT_MAX_SIZE_MB: u64 = 1024;
pub const PREVIEW_SLICE_BYTES: u64 = 1024 * 1024; // 1 MiB
pub const PREVIEW_MAX_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB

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

pub struct CacheManager {
    default_cache_dir: PathBuf,
    settings_path: PathBuf,
    settings: CacheSettings,
    index: CacheIndex,
}

impl CacheManager {
    pub fn new(default_cache_dir: PathBuf, settings_path: PathBuf) -> Self {
        let mut settings = load_settings_from_path(&settings_path);
        if settings.cache_dir.trim().is_empty() {
            settings.cache_dir = default_cache_dir.to_string_lossy().to_string();
        }
        settings.max_size_mb = settings.max_size_mb.max(1);
        let index = if settings.enabled {
            load_index_from_dir(Path::new(&settings.cache_dir))
        } else {
            CacheIndex::default()
        };
        Self {
            default_cache_dir,
            settings_path,
            settings,
            index,
        }
    }

    pub fn settings(&self) -> CacheSettings {
        self.settings.clone()
    }

    pub fn cache_dir(&self) -> PathBuf {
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

    fn save_index(&self) -> Result<(), String> {
        if !self.settings.enabled && self.index.entries.is_empty() && self.index.previews.is_empty()
        {
            return Ok(());
        }
        let dir = self.cache_dir();
        if !dir.exists() && !self.settings.enabled {
            return Ok(());
        }
        let path = dir.join(INDEX_FILE);
        let payload = serde_json::to_vec_pretty(&self.index)
            .map_err(|e| format!("Failed to serialize cache index: {e}"))?;
        crate::atomic_write_with_perms(&path, &payload, true)
    }

    pub fn set_settings(&mut self, mut next: CacheSettings) -> Result<CacheSettings, String> {
        if next.cache_dir.trim().is_empty() {
            next.cache_dir = self.default_cache_dir.to_string_lossy().to_string();
        } else {
            next.cache_dir = next.cache_dir.trim().to_string();
        }
        next.max_size_mb = next.max_size_mb.max(1);

        let dir_changed = next.cache_dir != self.settings.cache_dir;
        if dir_changed {
            if self.settings.enabled {
                let _ = self.clear_cache();
            }
            self.index = if next.enabled {
                load_index_from_dir(Path::new(&next.cache_dir))
            } else {
                CacheIndex::default()
            };
        } else if next.enabled && !self.settings.enabled {
            self.index = load_index_from_dir(Path::new(&next.cache_dir));
        }

        self.settings = next.clone();
        let payload = serde_json::to_vec_pretty(&self.settings)
            .map_err(|e| format!("Failed to serialize cache settings: {e}"))?;
        crate::atomic_write_with_perms(&self.settings_path, &payload, true)?;

        if self.settings.enabled {
            self.evict_lru_if_needed()?;
            self.evict_preview_lru_if_needed()?;
            self.save_index()?;
        }

        Ok(self.settings.clone())
    }

    pub fn stats(&self) -> CacheStats {
        let dir = self.cache_dir();
        let mut used_bytes = 0u64;
        let mut file_count = 0usize;
        for entry in self.index.entries.values() {
            let file_path = dir.join(&entry.file_name);
            if file_path.is_file() {
                used_bytes = used_bytes.saturating_add(entry.size);
                file_count += 1;
            }
        }
        let previews_dir = dir.join(PREVIEWS_DIR);
        let mut preview_used_bytes = 0u64;
        let mut preview_file_count = 0usize;
        for entry in self.index.previews.values() {
            let file_path = previews_dir.join(&entry.file_name);
            if file_path.is_file() {
                preview_used_bytes = preview_used_bytes.saturating_add(entry.length);
                preview_file_count += 1;
            }
        }
        CacheStats {
            used_bytes,
            file_count,
            preview_used_bytes,
            preview_file_count,
            cache_dir: dir.to_string_lossy().to_string(),
        }
    }

    pub fn lookup_range(
        &mut self,
        path: &str,
        etag: &str,
        file_size: u64,
        start: u64,
        end: u64,
        output_path: &Path,
    ) -> Result<Option<u64>, String> {
        if !self.settings.enabled || file_size == 0 || end < start || end >= file_size {
            return Ok(None);
        }
        let norm_path = normalize_virtual_path(path);
        let needed = end - start + 1;
        let cache_dir = self.cache_dir();

        if let Some(entry) = self.index.entries.get(&norm_path).cloned() {
            let cached_file = cache_dir.join(&entry.file_name);
            let disk_len = fs::metadata(&cached_file).map(|m| m.len()).ok();
            if entry.etag == etag && entry.size == file_size && disk_len == Some(file_size) {
                copy_file_slice(&cached_file, start, needed, output_path)?;
                let seq = self.next_access();
                if let Some(mut_entry) = self.index.entries.get_mut(&norm_path) {
                    mut_entry.last_access = seq;
                }
                let _ = self.save_index();
                return Ok(Some(needed));
            } else {
                let _ = fs::remove_file(&cached_file);
                self.index.entries.remove(&norm_path);
                let _ = self.save_index();
            }
        }

        let previews_dir = cache_dir.join(PREVIEWS_DIR);
        for suffix in ["head", "tail"] {
            let pkey = preview_key(&norm_path, suffix);
            if let Some(preview) = self.index.previews.get(&pkey).cloned() {
                let preview_file = previews_dir.join(&preview.file_name);
                let disk_len = fs::metadata(&preview_file).map(|m| m.len()).ok();
                let covers_range = preview.etag == etag
                    && preview.file_size == file_size
                    && disk_len == Some(preview.length)
                    && start >= preview.offset
                    && end < preview.offset.saturating_add(preview.length);
                if covers_range {
                    let local_offset = start - preview.offset;
                    copy_file_slice(&preview_file, local_offset, needed, output_path)?;
                    let seq = self.next_access();
                    if let Some(mut_preview) = self.index.previews.get_mut(&pkey) {
                        mut_preview.last_access = seq;
                    }
                    let _ = self.save_index();
                    return Ok(Some(needed));
                } else if preview.etag != etag || preview.file_size != file_size {
                    let _ = fs::remove_file(&preview_file);
                    self.index.previews.remove(&pkey);
                    let _ = self.save_index();
                }
            }
        }

        Ok(None)
    }

    pub fn store_from_range(
        &mut self,
        path: &str,
        etag: &str,
        file_size: u64,
        start: u64,
        end: u64,
        source_path: &Path,
    ) -> Result<(), String> {
        if !self.settings.enabled || file_size == 0 || end < start || end >= file_size {
            return Ok(());
        }
        let expected_len = end - start + 1;
        let Ok(meta) = fs::metadata(source_path) else {
            return Ok(());
        };
        if !meta.is_file() || meta.len() != expected_len {
            return Ok(());
        }

        let norm_path = normalize_virtual_path(path);
        let cache_dir = self.cache_dir();
        fs::create_dir_all(&cache_dir)
            .map_err(|e| format!("Failed to create cache dir: {e}"))?;

        if start == 0 && end + 1 == file_size {
            let max_bytes = self.settings.max_size_mb.saturating_mul(1024 * 1024);
            if file_size <= max_bytes {
                let file_name = format!("{}.bin", sha256_hex(norm_path.as_bytes()));
                let dest = cache_dir.join(&file_name);
                atomic_copy_slice(source_path, 0, file_size, &dest)?;
                let seq = self.next_access();
                self.index.entries.insert(
                    norm_path.clone(),
                    CacheEntry {
                        path: norm_path.clone(),
                        etag: etag.to_string(),
                        size: file_size,
                        last_access: seq,
                        file_name,
                    },
                );
                self.evict_lru_if_needed()?;
            }

            // Also capture head & tail 1 MB slices for large files (>1 MB) so
            // metadata/thumbnail probes stay fast even if the full file is evicted.
            if file_size > PREVIEW_SLICE_BYTES {
                self.store_preview_slice_from_source(
                    &norm_path,
                    "head",
                    etag,
                    file_size,
                    0,
                    PREVIEW_SLICE_BYTES,
                    source_path,
                    0,
                )?;
                let tail_offset = file_size - PREVIEW_SLICE_BYTES;
                self.store_preview_slice_from_source(
                    &norm_path,
                    "tail",
                    etag,
                    file_size,
                    tail_offset,
                    PREVIEW_SLICE_BYTES,
                    source_path,
                    tail_offset,
                )?;
            }
            self.save_index()?;
            return Ok(());
        }

        // Partial range read: capture head/tail 1 MB preview slices if contiguous from start or to EOF.
        if start == 0 && expected_len <= PREVIEW_SLICE_BYTES {
            self.store_preview_slice_from_source(
                &norm_path,
                "head",
                etag,
                file_size,
                0,
                expected_len,
                source_path,
                0,
            )?;
            self.save_index()?;
        } else if end + 1 == file_size && expected_len <= PREVIEW_SLICE_BYTES {
            self.store_preview_slice_from_source(
                &norm_path,
                "tail",
                etag,
                file_size,
                start,
                expected_len,
                source_path,
                0,
            )?;
            self.save_index()?;
        }

        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn store_preview_slice_from_source(
        &mut self,
        norm_path: &str,
        kind: &str,
        etag: &str,
        file_size: u64,
        offset: u64,
        length: u64,
        source_path: &Path,
        source_offset: u64,
    ) -> Result<(), String> {
        if length == 0 || length > PREVIEW_MAX_BYTES {
            return Ok(());
        }
        let previews_dir = self.cache_dir().join(PREVIEWS_DIR);
        let key = preview_key(norm_path, kind);
        if let Some(existing) = self.index.previews.get(&key) {
            if existing.etag == etag
                && existing.file_size == file_size
                && existing.offset == offset
                && existing.length > length
                && previews_dir.join(&existing.file_name).is_file()
            {
                return Ok(());
            }
        }
        fs::create_dir_all(&previews_dir)
            .map_err(|e| format!("Failed to create preview cache dir: {e}"))?;
        let file_name = format!("{}.preview", sha256_hex(key.as_bytes()));
        let dest = previews_dir.join(&file_name);
        atomic_copy_slice(source_path, source_offset, length, &dest)?;
        let seq = self.next_access();
        self.index.previews.insert(
            key.clone(),
            PreviewEntry {
                key,
                path: norm_path.to_string(),
                etag: etag.to_string(),
                file_size,
                offset,
                length,
                last_access: seq,
                file_name,
            },
        );
        self.evict_preview_lru_if_needed()?;
        Ok(())
    }

    fn evict_lru_if_needed(&mut self) -> Result<(), String> {
        let max_bytes = self.settings.max_size_mb.saturating_mul(1024 * 1024);
        let dir = self.cache_dir();
        let mut total: u64 = self.index.entries.values().map(|e| e.size).sum();
        if total <= max_bytes {
            return Ok(());
        }
        let mut ordered: Vec<(String, u64, u64, String)> = self
            .index
            .entries
            .values()
            .map(|e| (e.path.clone(), e.last_access, e.size, e.file_name.clone()))
            .collect();
        ordered.sort_by_key(|(_, last_access, _, _)| *last_access);

        for (path, _, size, file_name) in ordered {
            if total <= max_bytes {
                break;
            }
            let _ = fs::remove_file(dir.join(&file_name));
            self.index.entries.remove(&path);
            total = total.saturating_sub(size);
        }
        Ok(())
    }

    fn evict_preview_lru_if_needed(&mut self) -> Result<(), String> {
        let previews_dir = self.cache_dir().join(PREVIEWS_DIR);
        let mut total: u64 = self.index.previews.values().map(|e| e.length).sum();
        if total <= PREVIEW_MAX_BYTES {
            return Ok(());
        }
        let mut ordered: Vec<(String, u64, u64, String)> = self
            .index
            .previews
            .values()
            .map(|e| (e.key.clone(), e.last_access, e.length, e.file_name.clone()))
            .collect();
        ordered.sort_by_key(|(_, last_access, _, _)| *last_access);

        for (key, _, length, file_name) in ordered {
            if total <= PREVIEW_MAX_BYTES {
                break;
            }
            let _ = fs::remove_file(previews_dir.join(&file_name));
            self.index.previews.remove(&key);
            total = total.saturating_sub(length);
        }
        Ok(())
    }

    pub fn invalidate_path(&mut self, path: &str) -> Result<(), String> {
        let norm = normalize_virtual_path(path);
        let dir = self.cache_dir();
        let previews_dir = dir.join(PREVIEWS_DIR);
        let prefix = if norm == "/" {
            "/".to_string()
        } else {
            format!("{norm}/")
        };

        let mut removed_any = false;
        let to_remove: Vec<String> = self
            .index
            .entries
            .keys()
            .filter(|p| norm == "/" || *p == &norm || p.starts_with(&prefix))
            .cloned()
            .collect();
        for key in to_remove {
            if let Some(entry) = self.index.entries.remove(&key) {
                let _ = fs::remove_file(dir.join(&entry.file_name));
                removed_any = true;
            }
        }

        let previews_to_remove: Vec<String> = self
            .index
            .previews
            .iter()
            .filter(|(_, p)| norm == "/" || p.path == norm || p.path.starts_with(&prefix))
            .map(|(k, _)| k.clone())
            .collect();
        for key in previews_to_remove {
            if let Some(entry) = self.index.previews.remove(&key) {
                let _ = fs::remove_file(previews_dir.join(&entry.file_name));
                removed_any = true;
            }
        }

        if removed_any {
            self.save_index()?;
        }
        Ok(())
    }

    pub fn clear_cache(&mut self) -> Result<(), String> {
        let dir = self.cache_dir();
        let previews_dir = dir.join(PREVIEWS_DIR);
        for entry in self.index.entries.values() {
            let _ = fs::remove_file(dir.join(&entry.file_name));
        }
        for entry in self.index.previews.values() {
            let _ = fs::remove_file(previews_dir.join(&entry.file_name));
        }
        if let Ok(read_dir) = fs::read_dir(&dir) {
            for item in read_dir.flatten() {
                let p = item.path();
                if p.is_file() && is_hashed_cache_blob(&p, "bin") {
                    let _ = fs::remove_file(p);
                }
            }
        }
        if let Ok(read_dir) = fs::read_dir(&previews_dir) {
            for item in read_dir.flatten() {
                let p = item.path();
                if p.is_file() && is_hashed_cache_blob(&p, "preview") {
                    let _ = fs::remove_file(p);
                }
            }
        }
        self.index.entries.clear();
        self.index.previews.clear();
        let index_path = dir.join(INDEX_FILE);
        if index_path.exists() {
            let _ = fs::remove_file(index_path);
        }
        Ok(())
    }
}

fn is_hashed_cache_blob(path: &Path, expected_ext: &str) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    if ext != expected_ext {
        return false;
    }
    let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    stem.len() == 64 && stem.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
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

fn preview_key(norm_path: &str, kind: &str) -> String {
    format!("{norm_path}::{kind}")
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

fn copy_file_slice(
    src_path: &Path,
    offset: u64,
    len: u64,
    output_path: &Path,
) -> Result<(), String> {
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create output parent dir: {e}"))?;
    }
    let mut src = File::open(src_path).map_err(|e| format!("Failed to open cached file: {e}"))?;
    src.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("Failed to seek cached file: {e}"))?;
    let mut out = File::create(output_path)
        .map_err(|e| format!("Failed to create output temp file: {e}"))?;
    let mut remaining = len;
    let mut buf = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buf.len() as u64) as usize;
        let n = src
            .read(&mut buf[..want])
            .map_err(|e| format!("Failed to read cached file: {e}"))?;
        if n == 0 {
            return Err("Cached file truncated".to_string());
        }
        out.write_all(&buf[..n])
            .map_err(|e| format!("Failed to write output file: {e}"))?;
        remaining -= n as u64;
    }
    out.flush()
        .map_err(|e| format!("Failed to flush output file: {e}"))?;
    Ok(())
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
    let tmp_name = format!(
        "{}.{}.tmp",
        dest_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("cache"),
        std::process::id()
    );
    let tmp_path = parent.join(tmp_name);
    if let Err(err) = copy_file_slice(src_path, offset, len, &tmp_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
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
    let Ok(contents) = fs::read_to_string(index_path) else {
        return CacheIndex::default();
    };
    serde_json::from_str::<CacheIndex>(&contents).unwrap_or_default()
}

fn is_within_dir(root: &Path, candidate: &Path) -> bool {
    let Ok(root_canon) = root.canonicalize() else {
        return false;
    };
    if let Ok(cand_canon) = candidate.canonicalize() {
        return cand_canon.starts_with(&root_canon);
    }
    let Some(parent) = candidate.parent() else {
        return false;
    };
    let Ok(parent_canon) = parent.canonicalize() else {
        return false;
    };
    parent_canon.starts_with(&root_canon)
}

// ---------------------------------------------------------------------------
// Managed Tauri state & commands
// ---------------------------------------------------------------------------

pub struct CacheState {
    manager: Mutex<Option<CacheManager>>,
}

impl Default for CacheState {
    fn default() -> Self {
        Self {
            manager: Mutex::new(None),
        }
    }
}

fn ensure_manager(app: &AppHandle, state: &CacheState) -> Result<(), String> {
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    if guard.is_none() {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to resolve app data dir: {e}"))?;
        let default_cache_dir = data_dir.join("cache");
        let settings_path = data_dir.join(SETTINGS_FILE);
        *guard = Some(CacheManager::new(default_cache_dir, settings_path));
    }
    Ok(())
}

pub fn initialize(app: &AppHandle) {
    let state = app.state::<CacheState>();
    let _ = ensure_manager(app, &state);
}

#[tauri::command]
pub async fn get_cache_settings(
    app: AppHandle,
    state: State<'_, CacheState>,
) -> Result<CacheSettings, String> {
    ensure_manager(&app, &state)?;
    let guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    Ok(guard.as_ref().expect("manager initialized").settings())
}

#[tauri::command]
pub async fn set_cache_settings(
    app: AppHandle,
    state: State<'_, CacheState>,
    settings: CacheSettings,
) -> Result<CacheSettings, String> {
    ensure_manager(&app, &state)?;
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    guard
        .as_mut()
        .expect("manager initialized")
        .set_settings(settings)
}

#[tauri::command]
pub async fn clear_cache(
    app: AppHandle,
    state: State<'_, CacheState>,
) -> Result<CacheStats, String> {
    ensure_manager(&app, &state)?;
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    let mgr = guard.as_mut().expect("manager initialized");
    mgr.clear_cache()?;
    Ok(mgr.stats())
}

#[tauri::command]
pub async fn get_cache_stats(
    app: AppHandle,
    state: State<'_, CacheState>,
) -> Result<CacheStats, String> {
    ensure_manager(&app, &state)?;
    let guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    Ok(guard.as_ref().expect("manager initialized").stats())
}

#[tauri::command]
pub async fn cache_lookup_range(
    app: AppHandle,
    state: State<'_, CacheState>,
    path: String,
    etag: String,
    file_size: u64,
    start: u64,
    end: u64,
    output_path: String,
) -> Result<Option<u64>, String> {
    ensure_manager(&app, &state)?;
    let temp_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
        .join(WEBDAV_TEMP_DIR_NAME);
    let out = PathBuf::from(&output_path);
    if !is_within_dir(&temp_dir, &out) {
        return Err("Cache output path must be inside webdav_tmp".to_string());
    }
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    guard
        .as_mut()
        .expect("manager initialized")
        .lookup_range(&path, &etag, file_size, start, end, &out)
}

#[tauri::command]
pub async fn cache_store_range(
    app: AppHandle,
    state: State<'_, CacheState>,
    path: String,
    etag: String,
    file_size: u64,
    start: u64,
    end: u64,
    source_path: String,
) -> Result<(), String> {
    ensure_manager(&app, &state)?;
    let temp_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
        .join(WEBDAV_TEMP_DIR_NAME);
    let src = PathBuf::from(&source_path);
    if !is_within_dir(&temp_dir, &src) {
        return Err("Cache source path must be inside webdav_tmp".to_string());
    }
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    guard
        .as_mut()
        .expect("manager initialized")
        .store_from_range(&path, &etag, file_size, start, end, &src)
}

#[tauri::command]
pub async fn cache_invalidate_path(
    app: AppHandle,
    state: State<'_, CacheState>,
    path: String,
) -> Result<(), String> {
    ensure_manager(&app, &state)?;
    let mut guard = state
        .manager
        .lock()
        .map_err(|_| "Cache state lock poisoned".to_string())?;
    guard
        .as_mut()
        .expect("manager initialized")
        .invalidate_path(&path)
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
        let mut mgr = CacheManager::new(cache_dir.clone(), settings_path);

        let src = root.join("source.bin");
        fs::write(&src, b"hello world").unwrap();
        mgr.store_from_range("/a.txt", "etag-1", 11, 0, 10, &src)
            .unwrap();

        let out = root.join("out.bin");
        assert_eq!(
            mgr.lookup_range("/a.txt", "etag-1", 11, 0, 10, &out)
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
        let mut mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let payload = b"0123456789abcdefghijklmnopqrstuvwxyz";
        let src = root.join("src.bin");
        fs::write(&src, payload).unwrap();
        mgr.store_from_range("/Docs/test.txt", "etag-v1", payload.len() as u64, 0, payload.len() as u64 - 1, &src)
            .unwrap();

        // Range read hits cache
        let out = root.join("range.bin");
        let hit = mgr
            .lookup_range("/Docs/test.txt", "etag-v1", payload.len() as u64, 10, 15, &out)
            .unwrap();
        assert_eq!(hit, Some(6));
        assert_eq!(fs::read(&out).unwrap(), b"abcdef");

        // Mismatched ETag misses and purges stale entry
        let out2 = root.join("stale.bin");
        let miss = mgr
            .lookup_range("/Docs/test.txt", "etag-v2", payload.len() as u64, 0, 5, &out2)
            .unwrap();
        assert_eq!(miss, None);

        // Re-populate and test folder prefix invalidation
        mgr.store_from_range("/Docs/test.txt", "etag-v2", payload.len() as u64, 0, payload.len() as u64 - 1, &src)
            .unwrap();
        assert_eq!(mgr.stats().file_count, 1);
        mgr.invalidate_path("/Docs").unwrap();
        assert_eq!(mgr.stats().file_count, 0);

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn evicts_oldest_accessed_entries_when_over_limit() {
        let root = temp_root("lru");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mut mgr = CacheManager::new(cache_dir.clone(), settings_path);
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
        mgr.store_from_range("/a.bin", "e1", len, 0, len - 1, &src_a)
            .unwrap();
        mgr.store_from_range("/b.bin", "e2", len, 0, len - 1, &src_b)
            .unwrap();
        // Cache is 1 MiB, so storing b (600K) evicted a (600K) -> only /b.bin remains
        let probe = root.join("probe.bin");
        assert_eq!(mgr.lookup_range("/a.bin", "e1", len, 0, len - 1, &probe).unwrap(), None);
        assert_eq!(mgr.lookup_range("/b.bin", "e2", len, 0, len - 1, &probe).unwrap(), Some(len));

        // Storing c evicts b
        mgr.store_from_range("/c.bin", "e3", len, 0, len - 1, &src_c)
            .unwrap();
        assert_eq!(mgr.lookup_range("/b.bin", "e2", len, 0, len - 1, &probe).unwrap(), None);
        assert_eq!(mgr.lookup_range("/c.bin", "e3", len, 0, len - 1, &probe).unwrap(), Some(len));

        mgr.clear_cache().unwrap();
        assert_eq!(mgr.stats().used_bytes, 0);
        assert_eq!(mgr.stats().file_count, 0);

        // Unrelated user files in cache_dir must NEVER be deleted by clear_cache
        let user_file = cache_dir.join("user_backup.bin");
        fs::write(&user_file, b"important user file").unwrap();
        mgr.clear_cache().unwrap();
        assert!(user_file.exists(), "clear_cache must preserve non-cache user files");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn caches_head_and_tail_1mb_preview_slices_for_large_files() {
        let root = temp_root("preview");
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        let mut mgr = CacheManager::new(cache_dir.clone(), settings_path);
        mgr.set_settings(CacheSettings {
            enabled: true,
            max_size_mb: 10,
            cache_dir: cache_dir.to_string_lossy().to_string(),
        })
        .unwrap();

        let total_size = 5 * 1024 * 1024u64; // 5 MiB virtual file
        let head = vec![0x11u8; 256 * 1024];
        let tail = vec![0x22u8; 256 * 1024];
        let src_head = root.join("head.bin");
        let src_tail = root.join("tail.bin");
        fs::write(&src_head, &head).unwrap();
        fs::write(&src_tail, &tail).unwrap();

        mgr.store_from_range("/video.mp4", "vid-1", total_size, 0, head.len() as u64 - 1, &src_head)
            .unwrap();
        mgr.store_from_range(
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
            mgr.lookup_range("/video.mp4", "vid-1", total_size, 0, 1023, &out_head)
                .unwrap(),
            Some(1024)
        );
        assert_eq!(fs::read(&out_head).unwrap(), vec![0x11u8; 1024]);

        let out_tail = root.join("out_tail.bin");
        assert_eq!(
            mgr.lookup_range("/video.mp4", "vid-1", total_size, total_size - 512, total_size - 1, &out_tail)
                .unwrap(),
            Some(512)
        );
        assert_eq!(fs::read(&out_tail).unwrap(), vec![0x22u8; 512]);

        let _ = fs::remove_dir_all(root);
    }
}
