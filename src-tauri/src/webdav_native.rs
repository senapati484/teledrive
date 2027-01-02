//! Direct Rust WebDAV control plane (`PROPFIND`, `HEAD`, `GET`, `Range`).
//!
//! When pure-Rust MTProto is active and the frontend pushes a catalog snapshot
//! via `webdav_sync_catalog`, read and listing requests execute completely
//! inside Rust (with zero WebView roundtrip), so mounted drives stay responsive
//! even if the WebView is backgrounded or suspended.
//!
//! Mutating requests (`PUT`, `DELETE`, `MKCOL`, `MOVE`, `COPY`, `PROPPATCH`,
//! `LOCK`, `UNLOCK`) — and reads before the first snapshot arrives or when
//! GramJS fallback mode is active — delegate cleanly to `EventBridge`.

use std::collections::HashMap;
#[cfg(feature = "native-mtproto")]
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "native-mtproto")]
use std::sync::Mutex;
use std::sync::{Arc, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer};

use crate::proxy::ProxySettings;
use crate::webdav::{BridgeRequest, BridgeResponse, WebdavBridge};

const MAX_PROPFIND_ENTRIES: usize = 10_000;
#[cfg(feature = "native-mtproto")]
const MAX_RETRY_AFTER_SECONDS: u64 = 10;
const BACKUP_ROOT: &str = "/TeleDrive Backups";
const BACKUP_ROOT_PREFIX: &str = "/TeleDrive Backups/";

const SUPPORTED_LOCK_XML: &str = "<D:supportedlock>\
<D:lockentry><D:lockscope><D:exclusive/></D:lockscope>\
<D:locktype><D:write/></D:locktype></D:lockentry>\
</D:supportedlock>";

fn de_i64_str_or_num<'de, D>(deserializer: D) -> Result<i64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum StrOrNum {
        Str(String),
        Num(i64),
    }
    match StrOrNum::deserialize(deserializer)? {
        StrOrNum::Num(n) => Ok(n),
        StrOrNum::Str(s) => s.trim().parse::<i64>().map_err(serde::de::Error::custom),
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCatalogSegment {
    pub message_id: i32,
    #[serde(default)]
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCatalogFile {
    pub id: String,
    pub name: String,
    pub folder_path: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub plain_size: u64,
    #[serde(default)]
    pub uploaded_at: u64,
    #[serde(default)]
    pub message_id: i32,
    #[serde(default)]
    pub hash: Option<String>,
    #[serde(default)]
    pub segments: Vec<NativeCatalogSegment>,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub enc_salt: Option<String>,
    #[serde(default)]
    pub trashed: bool,
    #[serde(default)]
    pub archived: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeCatalogSnapshot {
    #[serde(default)]
    pub account_id: Option<String>,
    pub api_id: i32,
    pub session_string: String,
    pub proxy_settings: ProxySettings,
    #[serde(deserialize_with = "de_i64_str_or_num")]
    pub channel_id: i64,
    #[serde(deserialize_with = "de_i64_str_or_num")]
    pub access_hash: i64,
    #[serde(default)]
    pub e2ee_key_b64: Option<String>,
    #[serde(default)]
    pub keys_by_salt: HashMap<String, String>,
    #[serde(default)]
    pub files: Vec<NativeCatalogFile>,
    #[serde(skip)]
    children_by_parent: HashMap<String, Vec<usize>>,
    #[serde(skip)]
    implicit_folders_by_parent: HashMap<String, Vec<String>>,
}

impl NativeCatalogSnapshot {
    /// Normalizes all file folder paths once at sync time and builds compact
    /// parent -> children directory buckets so `PROPFIND`, `HEAD`, and `GET`
    /// run in `O(dir_size)` instead of scanning the entire catalog.
    pub fn normalized(mut self) -> Self {
        self.children_by_parent.clear();
        self.implicit_folders_by_parent.clear();
        let mut implicit_sets: HashMap<String, std::collections::HashSet<String>> = HashMap::new();

        for (idx, file) in self.files.iter_mut().enumerate() {
            file.folder_path = normalize_folder_path(&file.folder_path);
            file.name = file.name.trim_matches('/').to_string();
            if !is_visible(file) {
                continue;
            }
            if let Some(bucket) = self.children_by_parent.get_mut(file.folder_path.as_str()) {
                bucket.push(idx);
            } else {
                self.children_by_parent
                    .insert(file.folder_path.clone(), vec![idx]);
            }

            // Register every ancestor segment so implicit folders appear in
            // O(1) parent lookups without scanning descendant files.
            if file.folder_path != "/" {
                let mut parent = String::from("/");
                for seg in file.folder_path.trim_start_matches('/').split('/') {
                    if seg.is_empty() {
                        continue;
                    }
                    if let Some(set) = implicit_sets.get_mut(parent.as_str()) {
                        if !set.contains(seg) {
                            set.insert(seg.to_string());
                        }
                    } else {
                        let mut set = std::collections::HashSet::new();
                        set.insert(seg.to_string());
                        implicit_sets.insert(parent.clone(), set);
                    }
                    if parent == "/" {
                        parent.push_str(seg);
                    } else {
                        parent.push('/');
                        parent.push_str(seg);
                    }
                }
            }
        }

        for (parent, names) in implicit_sets {
            self.implicit_folders_by_parent
                .insert(parent, names.into_iter().collect());
        }
        self
    }

    pub fn e2ee_key_for_file(&self, file: &NativeCatalogFile) -> Option<String> {
        if let Some(salt) = file.enc_salt.as_deref().filter(|s| !s.is_empty()) {
            // Never fall back to the active master key when a file records a
            // specific vault salt — returning the wrong key turns a 403 locked
            // response into a confusing decryption error.
            return self.keys_by_salt.get(salt).filter(|k| !k.is_empty()).cloned();
        }
        self.e2ee_key_b64.clone().filter(|k| !k.is_empty())
    }
}

#[derive(Default)]
pub struct NativeCatalogStore {
    snapshot: RwLock<Option<Arc<NativeCatalogSnapshot>>>,
    epoch: Arc<AtomicU64>,
    #[cfg(feature = "native-mtproto")]
    active_downloads: Mutex<HashSet<String>>,
    #[cfg(feature = "native-mtproto")]
    next_download_id: AtomicU64,
}

#[cfg(feature = "native-mtproto")]
struct ActiveWebdavDownloadGuard<'a> {
    store: &'a NativeCatalogStore,
    id: String,
}

#[cfg(feature = "native-mtproto")]
impl Drop for ActiveWebdavDownloadGuard<'_> {
    fn drop(&mut self) {
        let mut active = self
            .store
            .active_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        active.remove(&self.id);
    }
}

impl NativeCatalogStore {
    #[cfg(test)]
    pub fn set(&self, snapshot: NativeCatalogSnapshot) {
        let normalized = Arc::new(snapshot.normalized());
        match self.snapshot.write() {
            Ok(mut guard) => *guard = Some(normalized),
            Err(poisoned) => *poisoned.into_inner() = Some(normalized),
        }
    }

    pub fn set_and_collect_invalidations(
        &self,
        snapshot: NativeCatalogSnapshot,
    ) -> Option<(String, Vec<String>)> {
        let normalized = Arc::new(snapshot.normalized());
        let prev = match self.snapshot.write() {
            Ok(mut guard) => guard.replace(Arc::clone(&normalized)),
            Err(poisoned) => poisoned.into_inner().replace(Arc::clone(&normalized)),
        }?;

        let prev_scope = cache_scope(&prev);
        let next_scope = cache_scope(&normalized);
        if prev_scope.is_empty() {
            return None;
        }
        if prev_scope != next_scope {
            self.epoch.fetch_add(1, Ordering::SeqCst);
            return Some((prev_scope, vec!["/".to_string()]));
        }

        let mut next_files: HashMap<String, String> = HashMap::new();
        for file in &normalized.files {
            if is_visible(file) && !is_folder_entry(file) {
                next_files.insert(full_path_of(file), etag_for_file(file));
            }
        }

        let mut stale = Vec::new();
        for file in &prev.files {
            if !is_visible(file) || is_folder_entry(file) {
                continue;
            }
            let path = full_path_of(file);
            let prev_etag = etag_for_file(file);
            if next_files.get(&path) != Some(&prev_etag) {
                stale.push(path);
            }
        }
        if stale.is_empty() {
            None
        } else {
            Some((prev_scope, stale))
        }
    }

    pub fn clear(&self) {
        self.epoch.fetch_add(1, Ordering::SeqCst);
        match self.snapshot.write() {
            Ok(mut guard) => *guard = None,
            Err(poisoned) => *poisoned.into_inner() = None,
        }
        #[cfg(feature = "native-mtproto")]
        {
            let ids: Vec<String> = self
                .active_downloads
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .drain()
                .collect();
            for id in ids {
                crate::mtproto::download::cancel_download(&id);
            }
        }
    }

    #[cfg(feature = "native-mtproto")]
    fn epoch_handle(&self) -> (Arc<AtomicU64>, u64) {
        let ep = Arc::clone(&self.epoch);
        let cur = ep.load(Ordering::SeqCst);
        (ep, cur)
    }

    #[cfg(feature = "native-mtproto")]
    fn begin_download(&self) -> ActiveWebdavDownloadGuard<'_> {
        let seq = self.next_download_id.fetch_add(1, Ordering::Relaxed);
        let id = format!("webdav-native-{seq}");
        self.active_downloads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id.clone());
        ActiveWebdavDownloadGuard { store: self, id }
    }

    pub fn get(&self) -> Option<Arc<NativeCatalogSnapshot>> {
        match self.snapshot.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }
}

/// Serves `PROPFIND`, `HEAD`, and `GET` directly from the synced Rust catalog
/// and native MTProto engine; delegates mutations and unsynced/fallback paths
/// to `fallback` (`EventBridge`).
pub struct HybridWebdavBridge {
    catalog: Arc<NativeCatalogStore>,
    cache: Option<Arc<crate::cache::CacheManager>>,
    fallback: Arc<dyn WebdavBridge>,
}

impl HybridWebdavBridge {
    #[cfg(test)]
    pub fn new(catalog: Arc<NativeCatalogStore>, fallback: Arc<dyn WebdavBridge>) -> Self {
        Self::with_cache(catalog, None, fallback)
    }

    pub fn with_cache(
        catalog: Arc<NativeCatalogStore>,
        cache: Option<Arc<crate::cache::CacheManager>>,
        fallback: Arc<dyn WebdavBridge>,
    ) -> Self {
        Self {
            catalog,
            cache,
            fallback,
        }
    }
}

impl WebdavBridge for HybridWebdavBridge {
    fn handle(&self, request: &BridgeRequest) -> BridgeResponse {
        match request.method.as_str() {
            "PROPFIND" => {
                let Some(snapshot) = self.catalog.get() else {
                    return self.fallback.handle(request);
                };
                handle_propfind(&snapshot, request)
            }
            "HEAD" => {
                let Some(snapshot) = self.catalog.get() else {
                    return self.fallback.handle(request);
                };
                handle_get_or_head(&snapshot, request, true, None, None, None)
            }
            "GET" => {
                // Capture generation before reading the catalog snapshot so a
                // clear/scope transition between snapshot and store cannot be
                // bypassed by capturing the post-clear generation later.
                let pre_download_gen = self.cache.as_deref().and_then(|c| c.generation().ok());
                let Some(snapshot) = self.catalog.get() else {
                    return self.fallback.handle(request);
                };
                #[cfg(feature = "native-mtproto")]
                {
                    handle_get_or_head(
                        &snapshot,
                        request,
                        false,
                        Some(&self.catalog),
                        self.cache.as_deref(),
                        pre_download_gen,
                    )
                }
                #[cfg(not(feature = "native-mtproto"))]
                {
                    let _ = pre_download_gen;
                    // Check metadata (404 / 405 / 416 / 0-byte) and disk cache
                    // natively, and only delegate actual Telegram byte transfers
                    // when built without native-mtproto.
                    if let Some(meta_resp) =
                        try_handle_get_without_body(&snapshot, request, self.cache.as_deref())
                    {
                        meta_resp
                    } else {
                        self.fallback.handle(request)
                    }
                }
            }
            _ => self.fallback.handle(request),
        }
    }
}

// ---------------------------------------------------------------------------
// Virtual tree helpers (mirrors src/lib/webdav/catalog.ts)
// ---------------------------------------------------------------------------

fn normalize_folder_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "/" {
        return "/".to_string();
    }
    let parts: Vec<&str> = trimmed
        .split('/')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        "/".to_string()
    } else {
        format!("/{}", parts.join("/"))
    }
}

fn normalize_virtual_path(input: &str) -> Result<String, BridgeResponse> {
    if input.contains('\0') {
        return Err(text_response(400, "Invalid WebDAV path", &[]));
    }
    if input.is_empty() {
        return Ok("/".to_string());
    }
    if input
        .chars()
        .any(|c| matches!(c, '\u{0001}'..='\u{001f}' | '\u{007f}'))
    {
        return Err(text_response(400, "Invalid WebDAV path", &[]));
    }
    let mut segments = Vec::new();
    for seg in input.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(text_response(400, "Path traversal is not allowed", &[]));
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        Ok("/".to_string())
    } else {
        Ok(format!("/{}", segments.join("/")))
    }
}

fn is_folder_entry(entry: &NativeCatalogFile) -> bool {
    entry.mime == "inode/directory" || entry.mime == "application/x-directory"
}

fn is_backup_item(entry: &NativeCatalogFile) -> bool {
    if entry.folder_path == "/" && entry.name == "TeleDrive Backups" {
        return true;
    }
    entry.folder_path == BACKUP_ROOT || entry.folder_path.starts_with(BACKUP_ROOT_PREFIX)
}

fn is_visible(entry: &NativeCatalogFile) -> bool {
    !entry.trashed && !entry.archived && !is_backup_item(entry)
}

fn full_path_of(entry: &NativeCatalogFile) -> String {
    let parent = if entry.folder_path.is_empty() {
        "/"
    } else {
        entry.folder_path.as_str()
    };
    let name = entry.name.trim_matches('/');
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{parent}/{name}")
    }
}

fn basename(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or("")
}

fn prefer_entry(candidate: &NativeCatalogFile, existing: &NativeCatalogFile) -> bool {
    let cand_folder = is_folder_entry(candidate);
    let exist_folder = is_folder_entry(existing);
    if cand_folder != exist_folder {
        return cand_folder;
    }
    if candidate.uploaded_at != existing.uploaded_at {
        return candidate.uploaded_at > existing.uploaded_at;
    }
    candidate.message_id > existing.message_id
}

#[derive(Clone)]
struct TreeNode<'a> {
    path: String,
    name: String,
    is_folder: bool,
    file: Option<&'a NativeCatalogFile>,
}

fn split_parent_and_name(normalized: &str) -> (&str, &str) {
    match normalized.rsplit_once('/') {
        Some(("", name)) => ("/", name),
        Some((parent, name)) => (parent, name),
        None => ("/", normalized),
    }
}

fn find_entry_by_path<'a>(
    snapshot: &'a NativeCatalogSnapshot,
    normalized: &str,
) -> Option<&'a NativeCatalogFile> {
    if normalized == "/" {
        return None;
    }
    let (parent, name) = split_parent_and_name(normalized);
    let bucket = snapshot.children_by_parent.get(parent)?;
    let mut best: Option<&'a NativeCatalogFile> = None;
    for &idx in bucket {
        let entry = &snapshot.files[idx];
        if entry.name != name {
            continue;
        }
        if best.is_none_or(|existing| prefer_entry(entry, existing)) {
            best = Some(entry);
        }
    }
    best
}

fn node_for_path<'a>(
    snapshot: &'a NativeCatalogSnapshot,
    normalized: &str,
) -> Option<TreeNode<'a>> {
    if normalized == "/" {
        return Some(TreeNode {
            path: "/".to_string(),
            name: "TeleDrive".to_string(),
            is_folder: true,
            file: None,
        });
    }
    if let Some(entry) = find_entry_by_path(snapshot, normalized) {
        return Some(TreeNode {
            path: normalized.to_string(),
            name: entry.name.clone(),
            is_folder: is_folder_entry(entry),
            file: Some(entry),
        });
    }
    if snapshot.children_by_parent.contains_key(normalized)
        || snapshot.implicit_folders_by_parent.contains_key(normalized)
    {
        return Some(TreeNode {
            path: normalized.to_string(),
            name: basename(normalized).to_string(),
            is_folder: true,
            file: None,
        });
    }
    None
}

fn child_nodes_of<'a>(
    snapshot: &'a NativeCatalogSnapshot,
    normalized: &str,
) -> Vec<TreeNode<'a>> {
    let mut by_name: HashMap<&'a str, &'a NativeCatalogFile> = HashMap::new();
    if let Some(bucket) = snapshot.children_by_parent.get(normalized) {
        for &idx in bucket {
            let entry = &snapshot.files[idx];
            let replace = by_name
                .get(entry.name.as_str())
                .is_none_or(|existing| prefer_entry(entry, existing));
            if replace {
                by_name.insert(entry.name.as_str(), entry);
            }
        }
    }

    let mut nodes: Vec<TreeNode<'a>> = by_name
        .values()
        .map(|&entry| TreeNode {
            path: full_path_of(entry),
            name: entry.name.clone(),
            is_folder: is_folder_entry(entry),
            file: Some(entry),
        })
        .collect();

    if let Some(implicit_names) = snapshot.implicit_folders_by_parent.get(normalized) {
        for name in implicit_names {
            if by_name.contains_key(name.as_str()) {
                continue;
            }
            let child_path = if normalized == "/" {
                format!("/{name}")
            } else {
                format!("{normalized}/{name}")
            };
            nodes.push(TreeNode {
                path: child_path,
                name: name.clone(),
                is_folder: true,
                file: None,
            });
        }
    }

    nodes.sort_unstable_by(|a, b| {
        a.name
            .chars()
            .flat_map(char::to_lowercase)
            .cmp(b.name.chars().flat_map(char::to_lowercase))
            .then_with(|| a.name.cmp(&b.name))
    });
    nodes
}

// ---------------------------------------------------------------------------
// Protocol helpers (mirrors src/lib/webdav/protocol.ts + propfind.ts)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Depth {
    Zero,
    One,
    Infinity,
}

fn parse_depth(raw: Option<&str>) -> Result<Depth, BridgeResponse> {
    let Some(value) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(Depth::One);
    };
    match value.to_ascii_lowercase().as_str() {
        "0" => Ok(Depth::Zero),
        "1" => Ok(Depth::One),
        "infinity" => Ok(Depth::Infinity),
        _ => Err(text_response(400, "Invalid Depth header", &[])),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum ParsedRange {
    None,
    Unsatisfiable,
    ByteRange { start: u64, end: u64 },
}

fn parse_range_header(header: Option<&str>, size: u64) -> ParsedRange {
    let Some(raw) = header.map(str::trim).filter(|s| !s.is_empty()) else {
        return ParsedRange::None;
    };
    if raw.len() < 6 || !raw[..5].eq_ignore_ascii_case("bytes") {
        return ParsedRange::None;
    }
    let after_bytes = raw[5..].trim_start();
    let Some(spec_raw) = after_bytes.strip_prefix('=') else {
        return ParsedRange::None;
    };
    let spec = spec_raw.trim();
    if spec.is_empty() || spec.contains(',') {
        return ParsedRange::None;
    }
    let Some((start_raw, end_raw)) = spec.split_once('-') else {
        return ParsedRange::None;
    };
    let start_text = start_raw.trim();
    let end_text = end_raw.trim();

    if start_text.is_empty() {
        if end_text.is_empty() || !end_text.bytes().all(|b| b.is_ascii_digit()) {
            return ParsedRange::None;
        }
        if size == 0 {
            return ParsedRange::Unsatisfiable;
        }
        let Ok(suffix) = end_text.parse::<u64>() else {
            return ParsedRange::None;
        };
        if suffix == 0 {
            return ParsedRange::Unsatisfiable;
        }
        return ParsedRange::ByteRange {
            start: size.saturating_sub(suffix),
            end: size - 1,
        };
    }

    if !start_text.bytes().all(|b| b.is_ascii_digit()) {
        return ParsedRange::None;
    }
    let Ok(start) = start_text.parse::<u64>() else {
        return ParsedRange::None;
    };
    if size == 0 || start >= size {
        return ParsedRange::Unsatisfiable;
    }
    if end_text.is_empty() {
        return ParsedRange::ByteRange {
            start,
            end: size - 1,
        };
    }
    if !end_text.bytes().all(|b| b.is_ascii_digit()) {
        return ParsedRange::None;
    }
    let Ok(end_val) = end_text.parse::<u64>() else {
        return ParsedRange::None;
    };
    if end_val < start {
        return ParsedRange::None;
    }
    ParsedRange::ByteRange {
        start,
        end: end_val.min(size - 1),
    }
}

fn encode_href(path: &str, is_collection: bool) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    for (idx, segment) in path.split('/').enumerate() {
        if idx > 0 {
            out.push('/');
        }
        for &b in segment.as_bytes() {
            let unreserved = b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')');
            if unreserved {
                out.push(b as char);
            } else {
                const HEX: &[u8; 16] = b"0123456789ABCDEF";
                out.push('%');
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
        }
    }
    if out.is_empty() {
        out.push('/');
    }
    if is_collection && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn escape_xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        let code = ch as u32;
        if matches!(code, 0x00..=0x08 | 0x0b | 0x0c | 0x0e..=0x1f | 0x7f | 0xfffe | 0xffff) {
            continue;
        }
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn etag_for_file(file: &NativeCatalogFile) -> String {
    if let Some(hash) = file.hash.as_deref().filter(|s| !s.is_empty()) {
        format!("\"{hash}-{}\"", file.size)
    } else {
        format!("\"m{}-{}\"", file.message_id, file.size)
    }
}

fn etag_for_folder(file: &NativeCatalogFile) -> String {
    format!("\"d{}-{}\"", file.id, file.uploaded_at)
}

fn implicit_folder_etag(href: &str) -> String {
    let mut hash: i32 = 0;
    for ch in href.chars() {
        hash = hash.wrapping_mul(31).wrapping_add(ch as i32);
    }
    format!("\"d{hash}-{}\"", href.chars().count())
}

/// RFC 7231 IMF-fixdate (`Day, DD Mon YYYY HH:MM:SS GMT`) without external crates.
fn format_http_date(ms: u64) -> String {
    const DAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let effective_ms = if ms > 0 {
        ms
    } else {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    };
    let secs = (effective_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = secs_of_day / 3600;
    let minute = (secs_of_day % 3600) / 60;
    let second = secs_of_day % 60;

    // 1970-01-01 was a Thursday (index 0 in DAYS).
    let dow = DAYS[days.rem_euclid(7) as usize];

    // Howard Hinnant's civil_from_days algorithm.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { y + 1 } else { y };
    let mon = MONTHS[(month - 1) as usize];

    format!("{dow}, {day:02} {mon} {year:04} {hour:02}:{minute:02}:{second:02} GMT")
}

fn build_propfind_xml(nodes: &[TreeNode<'_>]) -> String {
    let mut xml = String::with_capacity(nodes.len().saturating_mul(320) + 96);
    let mut default_modified: Option<String> = None;
    xml.push_str(r#"<?xml version="1.0" encoding="utf-8"?><D:multistatus xmlns:D="DAV:">"#);
    for node in nodes {
        let href = encode_href(&node.path, node.is_folder);
        xml.push_str("<D:response><D:href>");
        xml.push_str(&href);
        xml.push_str("</D:href><D:propstat><D:prop><D:displayname>");
        xml.push_str(&escape_xml(&node.name));
        xml.push_str("</D:displayname>");
        if node.is_folder {
            xml.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
        } else {
            xml.push_str("<D:resourcetype/>");
        }
        if let Some(file) = node.file {
            let modified = format_http_date(file.uploaded_at);
            xml.push_str("<D:getlastmodified>");
            xml.push_str(&modified);
            xml.push_str("</D:getlastmodified><D:getetag>");
            let etag = if node.is_folder {
                etag_for_folder(file)
            } else {
                etag_for_file(file)
            };
            xml.push_str(&escape_xml(&etag));
            xml.push_str("</D:getetag>");
            if !node.is_folder {
                let mime = if file.mime.is_empty() {
                    "application/octet-stream"
                } else {
                    file.mime.as_str()
                };
                let effective_size = if file.plain_size > 0 {
                    file.plain_size
                } else {
                    file.size
                };
                xml.push_str("<D:getcontentlength>");
                xml.push_str(&effective_size.to_string());
                xml.push_str("</D:getcontentlength><D:getcontenttype>");
                xml.push_str(&escape_xml(mime));
                xml.push_str("</D:getcontenttype>");
            }
        } else {
            let modified = default_modified.get_or_insert_with(|| format_http_date(0));
            let etag = implicit_folder_etag(&href);
            xml.push_str("<D:getlastmodified>");
            xml.push_str(modified);
            xml.push_str("</D:getlastmodified><D:getetag>");
            xml.push_str(&escape_xml(&etag));
            xml.push_str("</D:getetag>");
        }
        xml.push_str(SUPPORTED_LOCK_XML);
        xml.push_str("</D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
    }
    xml.push_str("</D:multistatus>");
    xml
}

fn text_response(status: u16, message: &str, extra: &[(&str, String)]) -> BridgeResponse {
    let mut headers = HashMap::with_capacity(extra.len() + 1);
    headers.insert(
        "Content-Type".to_string(),
        "text/plain; charset=utf-8".to_string(),
    );
    for (k, v) in extra {
        headers.insert((*k).to_string(), v.clone());
    }
    BridgeResponse {
        status,
        headers,
        body: Some(message.to_string()),
        body_path: None,
    }
}

fn xml_response(xml: String, status: u16) -> BridgeResponse {
    let mut headers = HashMap::with_capacity(1);
    headers.insert(
        "Content-Type".to_string(),
        "application/xml; charset=utf-8".to_string(),
    );
    BridgeResponse {
        status,
        headers,
        body: Some(xml),
        body_path: None,
    }
}

// ---------------------------------------------------------------------------
// Direct request handlers
// ---------------------------------------------------------------------------

fn handle_propfind(snapshot: &NativeCatalogSnapshot, request: &BridgeRequest) -> BridgeResponse {
    let path = match normalize_virtual_path(&request.path) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let Some(node) = node_for_path(snapshot, &path) else {
        return text_response(404, "Not found", &[]);
    };
    let depth = match parse_depth(request.depth.as_deref()) {
        Ok(d) => d,
        Err(resp) => return resp,
    };

    let mut nodes: Vec<TreeNode<'_>> = vec![node.clone()];
    if node.is_folder && depth != Depth::Zero {
        nodes.extend(child_nodes_of(snapshot, &node.path));
        if nodes.len() > MAX_PROPFIND_ENTRIES {
            return text_response(507, "PROPFIND result is too large", &[]);
        }
        if depth == Depth::Infinity {
            let mut cursor = 1usize;
            while cursor < nodes.len() {
                let current_path = if nodes[cursor].is_folder {
                    Some(nodes[cursor].path.clone())
                } else {
                    None
                };
                cursor += 1;
                if let Some(folder_path) = current_path {
                    for child in child_nodes_of(snapshot, &folder_path) {
                        if nodes.len() >= MAX_PROPFIND_ENTRIES {
                            return text_response(
                                507,
                                "PROPFIND result is too large; request a smaller depth",
                                &[],
                            );
                        }
                        nodes.push(child);
                    }
                }
            }
        }
    }

    if nodes.len() > MAX_PROPFIND_ENTRIES {
        return text_response(507, "PROPFIND result is too large", &[]);
    }
    xml_response(build_propfind_xml(&nodes), 207)
}

fn cache_scope(snapshot: &NativeCatalogSnapshot) -> String {
    if snapshot.channel_id == 0 {
        return String::new();
    }
    let chan = snapshot.channel_id.to_string();
    if let Some(acct) = snapshot
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return crate::cache::build_scope(acct, &chan);
    }
    String::new()
}

#[allow(clippy::too_many_arguments)]
fn try_cache_lookup_for_file(
    cache: Option<&crate::cache::CacheManager>,
    snapshot: &NativeCatalogSnapshot,
    file: &NativeCatalogFile,
    path: &str,
    etag: &str,
    size: u64,
    start: u64,
    end: u64,
    output_path: &str,
) -> Option<u64> {
    // Never serve or store unencrypted disk cache entries for E2EE files.
    if file.encrypted {
        return None;
    }
    let cache = cache?;
    let scope = cache_scope(snapshot);
    if scope.is_empty() {
        return None;
    }
    cache
        .lookup_range(
            &scope,
            path,
            etag,
            size,
            start,
            end,
            std::path::Path::new(output_path),
        )
        .ok()
        .flatten()
}

#[cfg(feature = "native-mtproto")]
#[allow(clippy::too_many_arguments)]
fn try_cache_store_for_file(
    cache: Option<&crate::cache::CacheManager>,
    snapshot: &NativeCatalogSnapshot,
    file: &NativeCatalogFile,
    path: &str,
    etag: &str,
    size: u64,
    start: u64,
    end: u64,
    source_path: &str,
    expected_generation: Option<u64>,
) {
    if file.encrypted {
        return;
    }
    let Some(cache) = cache else {
        return;
    };
    let scope = cache_scope(snapshot);
    if scope.is_empty() {
        return;
    }
    let _ = cache.store_from_range_with_generation(
        &scope,
        path,
        etag,
        size,
        start,
        end,
        std::path::Path::new(source_path),
        expected_generation,
    );
}

#[cfg(not(feature = "native-mtproto"))]
fn try_handle_get_without_body(
    snapshot: &NativeCatalogSnapshot,
    request: &BridgeRequest,
    cache: Option<&crate::cache::CacheManager>,
) -> Option<BridgeResponse> {
    let path = match normalize_virtual_path(&request.path) {
        Ok(p) => p,
        Err(resp) => return Some(resp),
    };
    let Some(node) = node_for_path(snapshot, &path) else {
        return Some(text_response(404, "Not found", &[]));
    };
    let Some(file) = node.file.filter(|_| !node.is_folder) else {
        return Some(handle_get_or_head(snapshot, request, true, None, None, None));
    };
    let size = if file.plain_size > 0 {
        file.plain_size
    } else {
        file.size
    };
    if size == 0
        || parse_range_header(request.range.as_deref(), size) == ParsedRange::Unsatisfiable
    {
        return Some(handle_get_or_head(snapshot, request, true, None, None, None));
    }
    if !file.encrypted {
        if let Some(output_path) = request.output_path.as_deref().filter(|s| !s.is_empty()) {
            let parsed = parse_range_header(request.range.as_deref(), size);
            let (status, start, end) = match parsed {
                ParsedRange::ByteRange { start, end } => (206, start, end),
                ParsedRange::None => (200, 0, size.saturating_sub(1)),
                ParsedRange::Unsatisfiable => return None,
            };
            let length = end.saturating_sub(start).saturating_add(1);
            let etag = etag_for_file(file);
            if try_cache_lookup_for_file(
                cache,
                snapshot,
                file,
                &path,
                &etag,
                size,
                start,
                end,
                output_path,
            ) == Some(length)
            {
                let mut headers = HashMap::with_capacity(6);
                headers.insert(
                    "Content-Type".to_string(),
                    if file.mime.is_empty() {
                        "application/octet-stream".to_string()
                    } else {
                        file.mime.clone()
                    },
                );
                headers.insert("ETag".to_string(), etag);
                headers.insert("Last-Modified".to_string(), format_http_date(file.uploaded_at));
                headers.insert("Accept-Ranges".to_string(), "bytes".to_string());
                if status == 206 {
                    headers.insert(
                        "Content-Range".to_string(),
                        format!("bytes {start}-{end}/{size}"),
                    );
                }
                return Some(BridgeResponse {
                    status,
                    headers,
                    body: None,
                    body_path: Some(output_path.to_string()),
                });
            }
        }
    }
    None
}

fn handle_get_or_head(
    snapshot: &NativeCatalogSnapshot,
    request: &BridgeRequest,
    is_head: bool,
    #[cfg(feature = "native-mtproto")] store: Option<&NativeCatalogStore>,
    #[cfg(not(feature = "native-mtproto"))] _store: Option<&NativeCatalogStore>,
    cache: Option<&crate::cache::CacheManager>,
    #[cfg(feature = "native-mtproto")] pre_download_gen: Option<u64>,
    #[cfg(not(feature = "native-mtproto"))] _pre_download_gen: Option<u64>,
) -> BridgeResponse {
    let path = match normalize_virtual_path(&request.path) {
        Ok(p) => p,
        Err(resp) => return resp,
    };
    let Some(node) = node_for_path(snapshot, &path) else {
        return text_response(404, "Not found", &[]);
    };
    let Some(file) = node.file.filter(|_| !node.is_folder) else {
        let mut headers = HashMap::with_capacity(1);
        headers.insert(
            "Allow".to_string(),
            "PROPFIND, DELETE, MOVE, COPY, LOCK, UNLOCK".to_string(),
        );
        return BridgeResponse {
            status: 405,
            headers,
            body: None,
            body_path: None,
        };
    };

    let size = if file.plain_size > 0 {
        file.plain_size
    } else {
        file.size
    };
    let mut headers = HashMap::with_capacity(6);
    headers.insert(
        "Content-Type".to_string(),
        if file.mime.is_empty() {
            "application/octet-stream".to_string()
        } else {
            file.mime.clone()
        },
    );
    headers.insert("ETag".to_string(), etag_for_file(file));
    headers.insert("Last-Modified".to_string(), format_http_date(file.uploaded_at));
    headers.insert("Accept-Ranges".to_string(), "bytes".to_string());

    let parsed = parse_range_header(request.range.as_deref(), size);
    let (status, start, end) = match parsed {
        ParsedRange::Unsatisfiable => {
            headers.insert("Content-Range".to_string(), format!("bytes */{size}"));
            return BridgeResponse {
                status: 416,
                headers,
                body: None,
                body_path: None,
            };
        }
        ParsedRange::ByteRange { start, end } => {
            headers.insert(
                "Content-Range".to_string(),
                format!("bytes {start}-{end}/{size}"),
            );
            (206, start, end)
        }
        ParsedRange::None => (200, 0, size.saturating_sub(1)),
    };
    let length = if size == 0 {
        0
    } else {
        end.saturating_sub(start).saturating_add(1)
    };

    if is_head || size == 0 {
        headers.insert("Content-Length".to_string(), length.to_string());
        return BridgeResponse {
            status,
            headers,
            body: None,
            body_path: None,
        };
    }

    let Some(output_path) = request.output_path.as_deref().filter(|s| !s.is_empty()) else {
        return text_response(500, "Bridge did not provide an output path", &[]);
    };
    let file_key = if file.encrypted {
        snapshot.e2ee_key_for_file(file)
    } else {
        None
    };
    if file.encrypted && file_key.is_none() {
        return text_response(403, "Encryption is enabled and the vault is locked", &[]);
    }

    let etag = etag_for_file(file);
    let started = Instant::now();
    if let Some(cached_len) =
        try_cache_lookup_for_file(cache, snapshot, file, &path, &etag, size, start, end, output_path)
    {
        if cached_len == length {
            if request.debug_timing {
                headers.insert(
                    "Server-Timing".to_string(),
                    format!("cache;dur={}", started.elapsed().as_millis()),
                );
            }
            return BridgeResponse {
                status,
                headers,
                body: None,
                body_path: Some(output_path.to_string()),
            };
        }
    }

    #[cfg(feature = "native-mtproto")]
    {
        let message_ids: Vec<i32> = if !file.segments.is_empty() {
            if file.segments.iter().any(|s| s.message_id <= 0) {
                return text_response(502, "Catalog entry contains invalid segment message id", &[]);
            }
            file.segments.iter().map(|s| s.message_id).collect()
        } else if file.message_id > 0 {
            vec![file.message_id]
        } else {
            Vec::new()
        };
        if message_ids.is_empty() {
            return text_response(502, "Catalog entry is missing Telegram message id", &[]);
        }

        let spec = crate::mtproto::download::NativeFileSpec {
            channel: crate::mtproto::download::ChannelRef {
                channel_id: snapshot.channel_id,
                access_hash: snapshot.access_hash,
            },
            message_ids,
            plain_size: size,
            e2ee_key_b64: file_key,
        };

        let api_id = snapshot.api_id;
        let session_string = snapshot.session_string.clone();
        let proxy_settings = snapshot.proxy_settings.clone();
        let out_owned = output_path.to_string();
        static NATIVE_GET_SEM: std::sync::OnceLock<tokio::sync::Semaphore> =
            std::sync::OnceLock::new();
        let get_sem = NATIVE_GET_SEM.get_or_init(|| tokio::sync::Semaphore::new(6));
        let Ok(_get_permit) = get_sem.try_acquire() else {
            return text_response(
                503,
                "Too many concurrent WebDAV downloads; retry shortly",
                &[("Retry-After", "1".to_string())],
            );
        };
        let dl_guard = store.map(NativeCatalogStore::begin_download);
        let transfer_id = dl_guard.as_ref().map(|g| g.id.clone());
        let epoch_check = store.map(NativeCatalogStore::epoch_handle);
        let epoch_check_bg = epoch_check.as_ref().map(|(a, v)| (Arc::clone(a), *v));

        // Always runs on a dedicated WebDAV worker OS thread (never a Tokio worker).
        let fetch_result = tauri::async_runtime::block_on(async move {
            if let Some((ref ep, expected)) = epoch_check_bg {
                if ep.load(Ordering::SeqCst) != expected {
                    return Err("__CATALOG_CLEARED__".to_string());
                }
            }
            let rt =
                crate::mtproto::runtime::get_or_connect(api_id, &session_string, proxy_settings)
                    .await?;
            if let Some((ref ep, expected)) = epoch_check_bg {
                if ep.load(Ordering::SeqCst) != expected {
                    return Err("__CATALOG_CLEARED__".to_string());
                }
            }
            crate::mtproto::download::download_range_to_path_tracked(
                &rt,
                &spec,
                start,
                end,
                &out_owned,
                None,
                transfer_id.as_deref(),
            )
            .await
        });
        drop(dl_guard);

        let catalog_changed = epoch_check
            .as_ref()
            .is_some_and(|(ep, expected)| ep.load(Ordering::SeqCst) != *expected);
        if catalog_changed {
            return text_response(503, "Session changed or locked during WebDAV download", &[]);
        }

        match fetch_result {
            Ok(written) if written == length => {
                try_cache_store_for_file(
                    cache,
                    snapshot,
                    file,
                    &path,
                    &etag,
                    size,
                    start,
                    end,
                    output_path,
                    pre_download_gen,
                );
                if request.debug_timing {
                    headers.insert(
                        "Server-Timing".to_string(),
                        format!("native;dur={}", started.elapsed().as_millis()),
                    );
                }
                BridgeResponse {
                    status,
                    headers,
                    body: None,
                    body_path: Some(output_path.to_string()),
                }
            }
            Ok(written) => text_response(
                502,
                &format!("Incomplete Telegram download: expected {length} bytes, got {written}"),
                &[],
            ),
            Err(err) => map_mtproto_error(&err),
        }
    }
    #[cfg(not(feature = "native-mtproto"))]
    {
        let _ = (output_path, started);
        text_response(503, "Native MTProto is disabled in this build", &[])
    }
}

#[cfg(feature = "native-mtproto")]
fn map_mtproto_error(err: &str) -> BridgeResponse {
    let upper = err.to_ascii_uppercase();
    if upper.contains("FLOOD_WAIT") {
        let secs = parse_flood_wait_seconds(&upper)
            .unwrap_or(5)
            .clamp(1, MAX_RETRY_AFTER_SECONDS);
        return text_response(
            503,
            "Telegram rate limit; retry later",
            &[("Retry-After", secs.to_string())],
        );
    }
    if upper.contains("DECRYPT") || upper.contains("KEY MISMATCH") || upper.contains("TDE1") {
        return text_response(403, "Encryption key mismatch", &[]);
    }
    eprintln!("[teledrive-webdav] native GET failed: {err}");
    text_response(502, "Failed to fetch file from Telegram", &[])
}

#[cfg(feature = "native-mtproto")]
fn parse_flood_wait_seconds(upper: &str) -> Option<u64> {
    if let Some(pos) = upper.find("FLOOD_WAIT") {
        let rest = &upper[pos + "FLOOD_WAIT".len()..];
        let digits: String = rest
            .chars()
            .skip_while(|c| !c.is_ascii_digit())
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if let Ok(n) = digits.parse::<u64>() {
            return Some(n);
        }
    }
    if let Some(pos) = upper.find("A WAIT OF ") {
        let rest = &upper[pos + "A WAIT OF ".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(n) = digits.parse::<u64>() {
            return Some(n);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn sample_snapshot() -> NativeCatalogSnapshot {
        NativeCatalogSnapshot {
            account_id: Some("+15550001".to_string()),
            api_id: 12345,
            session_string: "dummy".to_string(),
            proxy_settings: ProxySettings::default(),
            channel_id: 1001,
            access_hash: 2002,
            e2ee_key_b64: None,
            keys_by_salt: HashMap::new(),
            children_by_parent: HashMap::new(),
            implicit_folders_by_parent: HashMap::new(),
            files: vec![
                NativeCatalogFile {
                    id: "f1".to_string(),
                    name: "hello & <world>.txt".to_string(),
                    folder_path: "/".to_string(),
                    mime: "text/plain".to_string(),
                    size: 10,
                    plain_size: 10,
                    uploaded_at: 1_700_000_000_000,
                    message_id: 42,
                    hash: Some("abc123".to_string()),
                    segments: vec![],
                    encrypted: false,
                    enc_salt: None,
                    trashed: false,
                    archived: false,
                },
                NativeCatalogFile {
                    id: "nested".to_string(),
                    name: "photo.jpg".to_string(),
                    folder_path: "Photos/2026/".to_string(),
                    mime: "image/jpeg".to_string(),
                    size: 512,
                    plain_size: 512,
                    uploaded_at: 1_700_000_100_000,
                    message_id: 43,
                    hash: None,
                    segments: vec![],
                    encrypted: false,
                    enc_salt: None,
                    trashed: false,
                    archived: false,
                },
                NativeCatalogFile {
                    id: "hidden-trash".to_string(),
                    name: "gone.txt".to_string(),
                    folder_path: "/".to_string(),
                    mime: "text/plain".to_string(),
                    size: 1,
                    plain_size: 1,
                    uploaded_at: 1,
                    message_id: 10,
                    hash: None,
                    segments: vec![],
                    encrypted: false,
                    enc_salt: None,
                    trashed: true,
                    archived: false,
                },
                NativeCatalogFile {
                    id: "hidden-backup".to_string(),
                    name: "backup.bin".to_string(),
                    folder_path: "/TeleDrive Backups/MacBook".to_string(),
                    mime: "application/octet-stream".to_string(),
                    size: 50,
                    plain_size: 50,
                    uploaded_at: 2,
                    message_id: 11,
                    hash: None,
                    segments: vec![],
                    encrypted: false,
                    enc_salt: None,
                    trashed: false,
                    archived: false,
                },
            ],
        }
        .normalized()
    }

    fn req(method: &str, path: &str) -> BridgeRequest {
        BridgeRequest {
            method: method.to_string(),
            path: path.to_string(),
            depth: None,
            destination: None,
            overwrite: None,
            lock_token: None,
            if_header: None,
            timeout: None,
            range: None,
            content_type: None,
            content_length: None,
            body_path: None,
            output_path: None,
            debug_timing: false,
        }
    }

    #[test]
    fn propfind_depth_1_lists_implicit_folders_and_escapes_xml() {
        let store = Arc::new(NativeCatalogStore::default());
        store.set(sample_snapshot());
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let fc = fallback_calls.clone();
        let bridge = HybridWebdavBridge::new(
            store,
            Arc::new(move |_: &BridgeRequest| {
                fc.fetch_add(1, Ordering::SeqCst);
                BridgeResponse {
                    status: 599,
                    ..BridgeResponse::default()
                }
            }),
        );

        let mut r = req("PROPFIND", "/");
        r.depth = Some("1".to_string());
        let resp = bridge.handle(&r);
        assert_eq!(resp.status, 207);
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);
        let xml = resp.body.expect("propfind body");
        assert!(xml.contains("hello &amp; &lt;world&gt;.txt"));
        assert!(xml.contains("hello%20%26%20%3Cworld%3E.txt"));
        assert!(xml.contains("<D:href>/Photos/</D:href>"));
        assert!(!xml.contains("gone.txt"));
        assert!(!xml.contains("TeleDrive Backups"));
    }

    #[test]
    fn head_and_range_headers_match_protocol_spec() {
        let snap = sample_snapshot();
        let mut r = req("HEAD", "/hello & <world>.txt");
        let resp = handle_get_or_head(&snap, &r, true, None, None, None);
        assert_eq!(resp.status, 200);
        assert_eq!(resp.headers.get("Content-Length").map(String::as_str), Some("10"));
        assert_eq!(resp.headers.get("ETag").map(String::as_str), Some("\"abc123-10\""));
        assert_eq!(
            resp.headers.get("Last-Modified").map(String::as_str),
            Some("Tue, 14 Nov 2023 22:13:20 GMT")
        );

        r.range = Some("bytes=2-5".to_string());
        let partial = handle_get_or_head(&snap, &r, true, None, None, None);
        assert_eq!(partial.status, 206);
        assert_eq!(
            partial.headers.get("Content-Range").map(String::as_str),
            Some("bytes 2-5/10")
        );
        assert_eq!(partial.headers.get("Content-Length").map(String::as_str), Some("4"));

        r.range = Some("bytes=99-120".to_string());
        let bad = handle_get_or_head(&snap, &r, true, None, None, None);
        assert_eq!(bad.status, 416);
        assert_eq!(
            bad.headers.get("Content-Range").map(String::as_str),
            Some("bytes */10")
        );
    }

    #[test]
    fn hybrid_bridge_delegates_mutations_and_unsynced_reads() {
        let store = Arc::new(NativeCatalogStore::default());
        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let fc = fallback_calls.clone();
        let bridge = HybridWebdavBridge::new(
            store.clone(),
            Arc::new(move |_: &BridgeRequest| {
                fc.fetch_add(1, Ordering::SeqCst);
                BridgeResponse {
                    status: 201,
                    ..BridgeResponse::default()
                }
            }),
        );

        assert_eq!(bridge.handle(&req("PROPFIND", "/")).status, 201);
        store.set(sample_snapshot());
        assert_eq!(bridge.handle(&req("PUT", "/new.txt")).status, 201);
        assert_eq!(bridge.handle(&req("PROPFIND", "/")).status, 207);
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn range_parser_handles_suffix_open_and_invalid_ranges() {
        assert_eq!(
            parse_range_header(Some("bytes=-4"), 10),
            ParsedRange::ByteRange { start: 6, end: 9 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=7-"), 10),
            ParsedRange::ByteRange { start: 7, end: 9 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-1, 3-4"), 10),
            ParsedRange::None
        );
        assert_eq!(
            parse_range_header(Some("bytes=-0"), 10),
            ParsedRange::Unsatisfiable
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-0"), 0),
            ParsedRange::Unsatisfiable
        );
    }

    #[test]
    fn resolves_per_file_salt_key_and_prefers_plain_size() {
        let mut snap = sample_snapshot();
        snap.e2ee_key_b64 = Some("master-key".to_string());
        snap.keys_by_salt
            .insert("legacy-salt".to_string(), "legacy-key".to_string());
        snap.files.push(NativeCatalogFile {
            id: "enc1".to_string(),
            name: "secret.bin".to_string(),
            folder_path: "/".to_string(),
            mime: "application/octet-stream".to_string(),
            size: 1024,
            plain_size: 900,
            uploaded_at: 1_700_000_200_000,
            message_id: 99,
            hash: None,
            segments: vec![],
            encrypted: true,
            enc_salt: Some("legacy-salt".to_string()),
            trashed: false,
            archived: false,
        });
        let snap = snap.normalized();
        let node = node_for_path(&snap, "/secret.bin").expect("secret node");
        let file = node.file.expect("secret file");
        assert_eq!(
            snap.e2ee_key_for_file(file).as_deref(),
            Some("legacy-key")
        );

        let head = handle_get_or_head(&snap, &req("HEAD", "/secret.bin"), true, None, None, None);
        assert_eq!(head.status, 200);
        assert_eq!(head.headers.get("Content-Length").map(String::as_str), Some("900"));

        let mut mismatched = sample_snapshot();
        mismatched.e2ee_key_b64 = Some("master-key".to_string());
        mismatched.files.push(NativeCatalogFile {
            enc_salt: Some("missing-salt".to_string()),
            ..file.clone()
        });
        let mismatched = mismatched.normalized();
        let mismatched_file = node_for_path(&mismatched, "/secret.bin")
            .unwrap()
            .file
            .unwrap();
        assert_eq!(mismatched.e2ee_key_for_file(mismatched_file), None);

        let mut locked = sample_snapshot();
        locked.files.push(NativeCatalogFile {
            enc_salt: Some("missing-salt".to_string()),
            ..file.clone()
        });
        let locked = locked.normalized();
        let mut get_req = req("GET", "/secret.bin");
        get_req.output_path = Some("/tmp/unused-webdav-out.bin".to_string());
        let resp = handle_get_or_head(&locked, &get_req, false, None, None, None);
        assert_eq!(resp.status, 403);
    }

    #[test]
    fn hybrid_bridge_serves_non_e2ee_cache_hits_and_bypasses_e2ee_files() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "teledrive-webdav-native-cache-{}-{nanos}",
            std::process::id()
        ));
        let cache_dir = root.join("cache");
        let settings_path = root.join("cache_settings.json");
        std::fs::create_dir_all(&root).unwrap();

        let cache = Arc::new(crate::cache::CacheManager::new(
            cache_dir.clone(),
            settings_path,
        ));
        cache
            .set_settings(crate::cache::CacheSettings {
                enabled: true,
                max_size_mb: 10,
                cache_dir: cache_dir.to_string_lossy().to_string(),
            })
            .unwrap();

        let mut snap = sample_snapshot();
        snap.e2ee_key_b64 = Some("unlocked-master-key".to_string());
        snap.files.push(NativeCatalogFile {
            id: "enc-cached".to_string(),
            name: "secret.txt".to_string(),
            folder_path: "/".to_string(),
            mime: "text/plain".to_string(),
            size: 10,
            plain_size: 10,
            uploaded_at: 1_700_000_200_000,
            message_id: 99,
            hash: Some("enc123".to_string()),
            segments: vec![],
            encrypted: true,
            enc_salt: None,
            trashed: false,
            archived: false,
        });
        let snap = snap.normalized();

        let scope = cache_scope(&snap);
        let plain_src = root.join("plain_src.bin");
        std::fs::write(&plain_src, b"0123456789").unwrap();
        cache
            .store_from_range(
                &scope,
                "/hello & <world>.txt",
                "\"abc123-10\"",
                10,
                0,
                9,
                &plain_src,
            )
            .unwrap();
        cache
            .store_from_range(&scope, "/secret.txt", "\"enc123-10\"", 10, 0, 9, &plain_src)
            .unwrap();

        let store = Arc::new(NativeCatalogStore::default());
        store.set(snap);

        let fallback_calls = Arc::new(AtomicUsize::new(0));
        let fc = fallback_calls.clone();
        let bridge = HybridWebdavBridge::with_cache(
            store,
            Some(cache),
            Arc::new(move |_: &BridgeRequest| {
                fc.fetch_add(1, Ordering::SeqCst);
                BridgeResponse {
                    status: 599,
                    ..BridgeResponse::default()
                }
            }),
        );

        let out_plain = root.join("out_plain.bin");
        let mut get_plain = req("GET", "/hello & <world>.txt");
        get_plain.range = Some("bytes=2-5".to_string());
        get_plain.output_path = Some(out_plain.to_string_lossy().to_string());
        let resp_plain = bridge.handle(&get_plain);
        assert_eq!(resp_plain.status, 206);
        assert_eq!(std::fs::read(&out_plain).unwrap(), b"2345");
        assert_eq!(fallback_calls.load(Ordering::SeqCst), 0);

        let catalog_snap = bridge.catalog.get().unwrap();
        let node = node_for_path(&catalog_snap, "/secret.txt").unwrap();
        let enc_file = node.file.unwrap();
        let out_enc = root.join("out_enc.bin");
        assert_eq!(
            try_cache_lookup_for_file(
                bridge.cache.as_deref(),
                &catalog_snap,
                enc_file,
                "/secret.txt",
                "\"enc123-10\"",
                10,
                0,
                9,
                &out_enc.to_string_lossy(),
            ),
            None
        );

        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn catalog_update_collects_changed_and_removed_paths_for_invalidation() {
        let store = NativeCatalogStore::default();
        assert!(store.set_and_collect_invalidations(sample_snapshot()).is_none());

        let mut next = sample_snapshot();
        next.files[0].hash = Some("updated-hash".to_string());
        next.files.remove(1);
        let inv = store
            .set_and_collect_invalidations(next)
            .expect("expected invalidations");
        assert_eq!(inv.0, "+15550001::-1001001");
        assert!(inv.1.contains(&"/hello & <world>.txt".to_string()));
        assert!(inv.1.contains(&"/Photos/2026/photo.jpg".to_string()));
    }

    #[test]
    fn scope_change_invalidates_outgoing_scope_and_missing_account_id_fails_closed() {
        let mut missing_acct = sample_snapshot();
        missing_acct.account_id = None;
        assert_eq!(cache_scope(&missing_acct), "");

        let mut blank_acct = sample_snapshot();
        blank_acct.account_id = Some("   ".to_string());
        assert_eq!(cache_scope(&blank_acct), "");

        let store = NativeCatalogStore::default();
        assert!(store.set_and_collect_invalidations(sample_snapshot()).is_none());

        let mut switched_acct = sample_snapshot();
        switched_acct.account_id = Some("+15550002".to_string());
        let inv = store
            .set_and_collect_invalidations(switched_acct)
            .expect("expected outgoing scope invalidation");
        assert_eq!(inv.0, "+15550001::-1001001");
        assert_eq!(inv.1, vec!["/".to_string()]);
    }
}
