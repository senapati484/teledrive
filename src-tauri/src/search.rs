//! Pure-Rust in-memory trigram & fuzzy file search index (zero new crates).
//!
//! Precomputes lowercase metadata, word tokens, and compact sorted `u64` packed
//! Unicode scalar trigrams once on catalog sync so queries run in sub-millisecond
//! native Rust with zero per-keystroke JS regex/Set allocations or GC churn.

use serde::Deserialize;
use std::sync::{Mutex, OnceLock, RwLock};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;
const ONE_MB: u64 = 1024 * 1024;
const HUNDRED_MB: u64 = 100 * ONE_MB;
const DEFAULT_LIMIT: usize = 50;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchEntry {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub folder_path: String,
    #[serde(default)]
    pub mime: String,
    #[serde(default)]
    pub size: u64,
    #[serde(default)]
    pub uploaded_at: u64,
    #[serde(default)]
    pub last_opened_at: u64,
    #[serde(default)]
    pub trashed: bool,
}

struct IndexedFile {
    id: Box<str>,
    name_orig: Box<str>,
    name_lower: Box<str>,
    folder_lower: Box<str>,
    mime_lower: Box<str>,
    size: u64,
    effective_ts: u64,
    is_dir: bool,
    trashed: bool,
    name_trigrams: Box<[u64]>,
    token_trigrams: Box<[Box<[u64]>]>,
}

#[derive(Clone, Copy)]
enum SizeFilter {
    Any,
    Small,
    Medium,
    Large,
}

struct SearchIndex {
    generation: u64,
    items: Vec<IndexedFile>,
}

fn index_state() -> &'static RwLock<SearchIndex> {
    static STATE: OnceLock<RwLock<SearchIndex>> = OnceLock::new();
    STATE.get_or_init(|| {
        RwLock::new(SearchIndex {
            generation: 0,
            items: Vec::new(),
        })
    })
}

fn sync_guard() -> &'static Mutex<()> {
    static GUARD: OnceLock<Mutex<()>> = OnceLock::new();
    GUARD.get_or_init(|| Mutex::new(()))
}

#[inline]
fn pack_trigram(c0: char, c1: char, c2: char) -> u64 {
    ((c0 as u64) << 42) | ((c1 as u64) << 21) | (c2 as u64)
}

/// Builds sorted, deduplicated packed Unicode scalar trigrams matching `  ${text} `
/// without allocating an intermediate `Vec<char>`.
fn build_trigrams(text: &str) -> Vec<u64> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut tris = Vec::with_capacity(text.len() + 1);
    let mut prev2 = ' ';
    let mut prev1 = ' ';
    for ch in text.chars() {
        tris.push(pack_trigram(prev2, prev1, ch));
        prev2 = prev1;
        prev1 = ch;
    }
    tris.push(pack_trigram(prev2, prev1, ' '));
    tris.sort_unstable();
    tris.dedup();
    tris
}

/// Two-pointer intersection count on two sorted trigram slices (zero allocations).
fn trigram_overlap(a: &[u64], b: &[u64]) -> usize {
    let (mut i, mut j, mut count) = (0usize, 0usize, 0usize);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            std::cmp::Ordering::Less => i += 1,
            std::cmp::Ordering::Greater => j += 1,
            std::cmp::Ordering::Equal => {
                count += 1;
                i += 1;
                j += 1;
            }
        }
    }
    count
}

fn dice_similarity(q_tris: &[u64], c_tris: &[u64]) -> f64 {
    if q_tris.is_empty() || c_tris.is_empty() {
        return 0.0;
    }
    let overlap = trigram_overlap(q_tris, c_tris);
    if overlap < 2 {
        return 0.0;
    }
    (2.0 * overlap as f64) / ((q_tris.len() + c_tris.len()) as f64)
}

fn best_trigram_score(q_len_chars: usize, q_tris: &[u64], file: &IndexedFile) -> i32 {
    if q_len_chars < 3 || q_tris.is_empty() {
        return 0;
    }
    let mut best = if !file.name_trigrams.is_empty() {
        dice_similarity(q_tris, &file.name_trigrams)
    } else {
        0.0
    };
    for tok_tris in &file.token_trigrams {
        let sim = dice_similarity(q_tris, tok_tris);
        if sim > best {
            best = sim;
        }
    }
    if best < 0.42 {
        return 0;
    }
    (15.0 + ((best - 0.42) / 0.58) * 30.0).round() as i32
}

fn is_dir_mime(mime: &str) -> bool {
    mime == "inode/directory" || mime == "application/x-directory"
}

fn compile_entry(entry: SearchEntry) -> IndexedFile {
    let name_lower = entry.name.to_lowercase();
    let folder_lower = entry.folder_path.to_lowercase();
    let mime_lower = entry.mime.to_ascii_lowercase();
    let is_dir = is_dir_mime(&mime_lower);
    let effective_ts = entry.last_opened_at.max(entry.uploaded_at);
    let name_trigrams = if name_lower.chars().nth(2).is_some() {
        build_trigrams(&name_lower).into_boxed_slice()
    } else {
        Box::new([])
    };
    let mut seen_tokens: Vec<&str> = Vec::new();
    let mut tok_tris: Vec<Box<[u64]>> = Vec::new();
    for tok in name_lower.split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-' | '/')) {
        if tok.chars().nth(2).is_none() || seen_tokens.contains(&tok) {
            continue;
        }
        seen_tokens.push(tok);
        tok_tris.push(build_trigrams(tok).into_boxed_slice());
        if tok_tris.len() >= 16 {
            break;
        }
    }

    IndexedFile {
        id: entry.id.into_boxed_str(),
        name_orig: entry.name.into_boxed_str(),
        name_lower: name_lower.into_boxed_str(),
        folder_lower: folder_lower.into_boxed_str(),
        mime_lower: mime_lower.into_boxed_str(),
        size: entry.size,
        effective_ts,
        is_dir,
        trashed: entry.trashed,
        name_trigrams,
        token_trigrams: tok_tris.into_boxed_slice(),
    }
}

fn score_token(file: &IndexedFile, token: &str, token_chars: usize, token_tris: &[u64]) -> i32 {
    let mut score = 0i32;
    if file.name_lower.as_ref() == token {
        score += 100;
    } else if file.name_lower.starts_with(token) {
        score += 80;
    } else if file.name_lower.contains(token) {
        score += 50;
    } else {
        score += best_trigram_score(token_chars, token_tris, file);
    }

    if file.folder_lower.contains(token) {
        score += 20;
    }
    if file.mime_lower.contains(token) {
        score += 10;
    }
    score
}

fn matches_filters(
    file: &IndexedFile,
    min_ts: u64,
    size_filter: SizeFilter,
    include_trashed: bool,
) -> bool {
    if !include_trashed && file.trashed {
        return false;
    }
    if min_ts > 0 && file.effective_ts < min_ts {
        return false;
    }
    match size_filter {
        SizeFilter::Any => true,
        SizeFilter::Small => !file.is_dir && file.size < ONE_MB,
        SizeFilter::Medium => !file.is_dir && file.size >= ONE_MB && file.size <= HUNDRED_MB,
        SizeFilter::Large => !file.is_dir && file.size > HUNDRED_MB,
    }
}

fn query_index(
    items: &[IndexedFile],
    raw_query: &str,
    date_range: Option<&str>,
    size_range: Option<&str>,
    include_trashed: bool,
    now_ms: u64,
    limit: usize,
) -> Vec<String> {
    let trimmed = raw_query.trim();
    if trimmed.is_empty() || limit == 0 {
        return Vec::new();
    }

    let min_ts = match date_range {
        Some("7d") => now_ms.saturating_sub(7 * DAY_MS),
        Some("30d") => now_ms.saturating_sub(30 * DAY_MS),
        Some("1y") => now_ms.saturating_sub(365 * DAY_MS),
        _ => 0,
    };

    let q_lower = trimmed.to_lowercase();
    let q_chars = q_lower.chars().count();
    let q_tris = if q_chars >= 3 {
        build_trigrams(&q_lower)
    } else {
        Vec::new()
    };

    let raw_tokens: Vec<&str> = q_lower.split_whitespace().collect();
    let prepared_tokens: Vec<(&str, usize, Vec<u64>)> = if raw_tokens.len() > 1 {
        raw_tokens
            .into_iter()
            .map(|tok| {
                let len = tok.chars().count();
                let tris = if len >= 3 {
                    build_trigrams(tok)
                } else {
                    Vec::new()
                };
                (tok, len, tris)
            })
            .collect()
    } else {
        Vec::new()
    };

    let size_filter = match size_range {
        Some("small") => SizeFilter::Small,
        Some("medium") => SizeFilter::Medium,
        Some("large") => SizeFilter::Large,
        _ => SizeFilter::Any,
    };

    let mut scored: Vec<(i32, usize)> = Vec::new();
    for (idx, file) in items.iter().enumerate() {
        if !matches_filters(file, min_ts, size_filter, include_trashed) {
            continue;
        }

        let score = if !prepared_tokens.is_empty() {
            // Check multi-word AND tokens first so non-matching files skip full-query scoring.
            let mut all_match = true;
            let mut sum = 0i32;
            for (tok, tok_len, tok_tris) in &prepared_tokens {
                let s = score_token(file, tok, *tok_len, tok_tris);
                if s == 0 {
                    all_match = false;
                    break;
                }
                sum += s;
            }
            if !all_match {
                0
            } else {
                let avg_boost =
                    ((sum as f64) / (prepared_tokens.len() as f64)).round() as i32 + 10;
                score_token(file, &q_lower, q_chars, &q_tris).max(avg_boost)
            }
        } else {
            score_token(file, &q_lower, q_chars, &q_tris)
        };

        if score > 0 {
            scored.push((score, idx));
        }
    }

    let cmp = |a: &(i32, usize), b: &(i32, usize)| {
        b.0.cmp(&a.0)
            .then_with(|| items[a.1].name_orig.cmp(&items[b.1].name_orig))
    };
    if scored.len() > limit {
        scored.select_nth_unstable_by(limit, cmp);
        scored.truncate(limit);
    }
    scored.sort_unstable_by(cmp);
    scored
        .into_iter()
        .map(|(_, idx)| items[idx].id.to_string())
        .collect()
}

pub fn clear() {
    let _serialize = sync_guard().lock().unwrap_or_else(|e| e.into_inner());
    if let Ok(mut guard) = index_state().write() {
        guard.items.clear();
        guard.items.shrink_to_fit();
        guard.generation = guard.generation.wrapping_add(1);
    }
}

const MAX_INDEX_ENTRIES: usize = 250_000;
const MAX_QUERY_BYTES: usize = 2048;

#[tauri::command]
pub async fn search_index_sync(entries: Vec<SearchEntry>) -> Result<u64, String> {
    if entries.len() > MAX_INDEX_ENTRIES {
        return Err(format!(
            "Search index exceeds maximum supported size ({MAX_INDEX_ENTRIES} entries)."
        ));
    }
    if entries.is_empty() {
        return tauri::async_runtime::spawn_blocking(|| {
            let _serialize = sync_guard()
                .lock()
                .map_err(|_| "Search sync lock poisoned".to_string())?;
            let mut guard = index_state()
                .write()
                .map_err(|_| "Search index lock poisoned".to_string())?;
            guard.items.clear();
            guard.items.shrink_to_fit();
            guard.generation = guard.generation.wrapping_add(1);
            Ok(guard.generation)
        })
        .await
        .map_err(|e| format!("search_index_sync join failed: {e}"))?;
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _serialize = sync_guard()
            .lock()
            .map_err(|_| "Search sync lock poisoned".to_string())?;
        let compiled: Vec<IndexedFile> = entries.into_iter().map(compile_entry).collect();
        let old = {
            let mut guard = index_state()
                .write()
                .map_err(|_| "Search index lock poisoned".to_string())?;
            guard.generation = guard.generation.wrapping_add(1);
            std::mem::replace(&mut guard.items, compiled)
        };
        drop(old);
        Ok(index_state().read().map(|g| g.generation).unwrap_or(0))
    })
    .await
    .map_err(|e| format!("search_index_sync join failed: {e}"))?
}

#[tauri::command]
pub async fn search_index_query(
    query: String,
    date_range: Option<String>,
    size_range: Option<String>,
    include_trashed: Option<bool>,
    now_ms: Option<u64>,
    limit: Option<usize>,
) -> Result<Vec<String>, String> {
    let now = now_ms.unwrap_or_else(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    });
    let cap = limit.unwrap_or(DEFAULT_LIMIT).min(500);
    let include_trashed = include_trashed.unwrap_or(false);
    let query = if query.len() > MAX_QUERY_BYTES {
        let mut end = MAX_QUERY_BYTES;
        while !query.is_char_boundary(end) {
            end -= 1;
        }
        query[..end].to_string()
    } else {
        query
    };

    tauri::async_runtime::spawn_blocking(move || {
        let guard = index_state()
            .read()
            .map_err(|_| "Search index lock poisoned".to_string())?;
        Ok(query_index(
            &guard.items,
            &query,
            date_range.as_deref(),
            size_range.as_deref(),
            include_trashed,
            now,
            cap,
        ))
    })
    .await
    .map_err(|e| format!("search_index_query join failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, name: &str, folder: &str, mime: &str, size: u64, ts: u64) -> IndexedFile {
        compile_entry(SearchEntry {
            id: id.into(),
            name: name.into(),
            folder_path: folder.into(),
            mime: mime.into(),
            size,
            uploaded_at: ts,
            last_opened_at: 0,
            trashed: false,
        })
    }

    #[test]
    fn ranks_exact_prefix_substring_and_excludes_trashed() {
        let mut trashed = entry("4", "report", "/", "text/plain", 10, 100);
        trashed.trashed = true;
        let items = vec![
            entry("1", "notes_report.txt", "/", "text/plain", 10, 100),
            entry("2", "report", "/", "text/plain", 10, 100),
            entry("3", "report_final.docx", "/", "text/plain", 10, 100),
            trashed,
        ];
        let ids = query_index(&items, "report", None, None, false, 1000, 50);
        assert_eq!(ids, vec!["2", "3", "1"]);
    }

    #[test]
    fn supports_trigram_typo_and_multiword_and() {
        let items = vec![
            entry("1", "document_2026.pdf", "/Work", "application/pdf", 100, 100),
            entry("2", "vacation_video.mp4", "/", "video/mp4", 100, 100),
            entry("3", "invoice_q4.pdf", "/Work/Finance", "application/pdf", 100, 100),
            entry("4", "invoice_q4.png", "/Work/Finance", "image/png", 100, 100),
        ];
        assert_eq!(
            query_index(&items, "documnt", None, None, false, 1000, 50),
            vec!["1"]
        );
        assert_eq!(
            query_index(&items, "finance pdf", None, None, false, 1000, 50),
            vec!["3"]
        );
    }

    #[test]
    fn applies_date_and_size_filters_and_excludes_dirs_on_size() {
        let now = 1_800_000_000_000;
        let items = vec![
            entry("small", "a.txt", "/", "text/plain", 500 * 1024, now - 2 * DAY_MS),
            entry("med", "b.mp4", "/", "video/mp4", 25 * ONE_MB, now - 15 * DAY_MS),
            entry("large", "c.iso", "/", "application/octet-stream", 250 * ONE_MB, now - 400 * DAY_MS),
            entry("dir", "docs", "/", "inode/directory", 0, now - DAY_MS),
        ];
        assert_eq!(
            query_index(&items, "a", Some("7d"), Some("small"), false, now, 50),
            vec!["small"]
        );
        assert!(query_index(&items, "docs", None, Some("small"), false, now, 50).is_empty());
        assert_eq!(
            query_index(&items, "iso", Some("30d"), None, false, now, 50),
            Vec::<String>::new()
        );
    }

    #[test]
    fn respects_result_limit() {
        let items: Vec<IndexedFile> = (0..100)
            .map(|i| entry(&format!("id-{i}"), &format!("item_{i}.txt"), "/", "text/plain", 10, 10))
            .collect();
        assert_eq!(
            query_index(&items, "item", None, None, false, 1000, 50).len(),
            50
        );
    }

    #[test]
    fn clear_serializes_with_sync_guard() {
        let held = sync_guard().lock().unwrap();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_flag = std::sync::Arc::clone(&done);
        let handle = std::thread::spawn(move || {
            clear();
            done_flag.store(true, std::sync::atomic::Ordering::SeqCst);
        });
        std::thread::sleep(std::time::Duration::from_millis(25));
        assert!(
            !done.load(std::sync::atomic::Ordering::SeqCst),
            "clear() must wait for sync_guard() so in-flight compiles cannot resurrect cleared items"
        );
        drop(held);
        handle.join().unwrap();
        assert!(done.load(std::sync::atomic::Ordering::SeqCst));
        let guard = index_state().read().unwrap();
        assert!(guard.items.is_empty());
    }
}
