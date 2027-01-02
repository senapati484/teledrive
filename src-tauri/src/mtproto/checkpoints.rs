//! Atomic upload checkpoint persistence matching `src/lib/upload/uploadCheckpoints.ts`
//! (`teledrive_upload_checkpoints_v1` JSON schema, 24h TTL, max 100 entries, `0600` perms).

#[cfg(test)]
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

fn path_lock(path: &Path) -> Arc<Mutex<()>> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|e| e.into_inner());
    Arc::clone(
        map.entry(path.to_path_buf())
            .or_insert_with(|| Arc::new(Mutex::new(()))),
    )
}

pub const CHECKPOINT_TTL_MS: u64 = 24 * 60 * 60 * 1000;
pub const MAX_CHECKPOINTS: usize = 100;
pub const CHECKPOINTS_FILE_NAME: &str = "upload_checkpoints_v1.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TeleFileSegmentRecord {
    pub message_id: i32,
    pub size: u64,
    pub index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadCheckpoint {
    pub key: String,
    pub segment_index: u32,
    pub file_id_str: String,
    pub total_parts: i32,
    /// Strictly contiguous prefix `[0 .. completed_parts - 1]` acknowledged by Telegram.
    pub completed_parts: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_salt_b64: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_size: Option<u32>,
    pub completed_segments: Vec<TeleFileSegmentRecord>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_plain_segment_bytes: Option<u64>,
    pub encrypted: bool,
    pub updated_at: u64,
}

pub fn build_checkpoint_key(
    channel_id: &str,
    folder_path: &str,
    name: &str,
    size: u64,
    source_key: Option<&str>,
) -> String {
    let src = source_key.unwrap_or("");
    format!("{channel_id}|{folder_path}|{name}|{size}|{src}")
}

/// Returns the strictly contiguous prefix count `[0..n)` present in `acked_parts`.
#[cfg(test)]
pub fn contiguous_prefix_from_acked(acked_parts: &BTreeSet<i32>) -> i32 {
    let mut expected = 0i32;
    for &part in acked_parts {
        if part == expected {
            expected += 1;
        } else if part > expected {
            break;
        }
    }
    expected
}

pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Clone)]
pub struct CheckpointStore {
    path: PathBuf,
}

impl CheckpointStore {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    #[cfg(test)]
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read_all(&self) -> HashMap<String, UploadCheckpoint> {
        const MAX_CHECKPOINTS_FILE_BYTES: u64 = 16 * 1024 * 1024;
        const MAX_CORRUPT_QUARANTINES: usize = 5;
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() > MAX_CHECKPOINTS_FILE_BYTES) {
            return HashMap::new();
        }
        let Ok(bytes) = std::fs::read(&self.path) else {
            return HashMap::new();
        };
        match serde_json::from_slice(&bytes) {
            Ok(map) => map,
            Err(_) => {
                // Quarantine corrupt checkpoint files instead of silently wiping them,
                // keeping only the newest few backups so disk usage stays bounded.
                let stem = self
                    .path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("upload_checkpoints_v1");
                let backup = self
                    .path
                    .with_file_name(format!("{stem}.corrupt.{}.json", now_unix_ms()));
                let _ = std::fs::rename(&self.path, &backup);
                if let Some(parent) = self.path.parent() {
                    let prefix = format!("{stem}.corrupt.");
                    if let Ok(rd) = std::fs::read_dir(parent) {
                        let mut quarantines: Vec<PathBuf> = rd
                            .flatten()
                            .filter_map(|e| {
                                let name = e.file_name();
                                let s = name.to_str()?;
                                (s.starts_with(&prefix) && s.ends_with(".json"))
                                    .then(|| e.path())
                            })
                            .collect();
                        quarantines.sort();
                        if quarantines.len() > MAX_CORRUPT_QUARANTINES {
                            let drop_count = quarantines.len() - MAX_CORRUPT_QUARANTINES;
                            for old in quarantines.into_iter().take(drop_count) {
                                let _ = std::fs::remove_file(old);
                            }
                        }
                    }
                }
                HashMap::new()
            }
        }
    }

    fn write_all(&self, map: HashMap<String, UploadCheckpoint>, now_ms: u64) -> Result<(), String> {
        let mut fresh: Vec<(String, UploadCheckpoint)> = map
            .into_iter()
            .filter(|(_, v)| now_ms.saturating_sub(v.updated_at) < CHECKPOINT_TTL_MS)
            .collect();
        fresh.sort_by_key(|b| std::cmp::Reverse(b.1.updated_at));
        fresh.truncate(MAX_CHECKPOINTS);
        let trimmed: HashMap<String, UploadCheckpoint> = fresh.into_iter().collect();
        let bytes = serde_json::to_vec(&trimmed)
            .map_err(|e| format!("Failed to serialize upload checkpoints: {e}"))?;
        crate::atomic_write_with_perms(&self.path, &bytes, true)
    }

    pub fn load(&self, key: &str, now_ms: u64) -> Option<UploadCheckpoint> {
        let lock = path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_all();
        let cp = map.get(key)?.clone();
        if now_ms.saturating_sub(cp.updated_at) >= CHECKPOINT_TTL_MS {
            map.remove(key);
            let _ = self.write_all(map, now_ms);
            return None;
        }
        Some(cp)
    }

    pub fn save(&self, mut cp: UploadCheckpoint, now_ms: u64) -> Result<(), String> {
        let lock = path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_all();
        cp.updated_at = now_ms;
        map.insert(cp.key.clone(), cp);
        self.write_all(map, now_ms)
    }

    pub fn clear(&self, key: &str) -> Result<(), String> {
        let lock = path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut map = self.read_all();
        if map.remove(key).is_none() {
            return Ok(());
        }
        self.write_all(map, now_unix_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(tag: &str) -> CheckpointStore {
        let path = std::env::temp_dir().join(format!(
            "teledrive-cp-{tag}-{}-{}.json",
            std::process::id(),
            now_unix_ms()
        ));
        CheckpointStore::new(path)
    }

    #[test]
    fn roundtrips_camel_case_schema_and_prunes_ttl_and_cap() {
        let store = temp_store("roundtrip");
        let now = 1_700_000_000_000u64;
        let key = build_checkpoint_key("-100123", "/docs", "a.bin", 1024, Some("src1"));
        assert_eq!(key, "-100123|/docs|a.bin|1024|src1");

        let cp = UploadCheckpoint {
            key: key.clone(),
            segment_index: 1,
            file_id_str: "99887766".to_string(),
            total_parts: 10,
            completed_parts: 4,
            file_salt_b64: Some("AAAA".to_string()),
            block_size: Some(512 * 1024),
            completed_segments: vec![TeleFileSegmentRecord {
                message_id: 55,
                size: 512,
                index: 0,
            }],
            max_plain_segment_bytes: Some(1_900 * 1024 * 1024),
            encrypted: true,
            updated_at: now,
        };
        store.save(cp.clone(), now).unwrap();

        let raw = std::fs::read_to_string(store.path()).unwrap();
        assert!(raw.contains("\"completedParts\":4"));
        assert!(raw.contains("\"fileIdStr\":\"99887766\""));
        assert!(raw.contains("\"segmentIndex\":1"));

        assert_eq!(store.load(&key, now + 1000).unwrap(), cp);
        assert!(store.load(&key, now + CHECKPOINT_TTL_MS + 1).is_none());

        // Cap enforcement at MAX_CHECKPOINTS = 100
        for i in 0..110u64 {
            let k = format!("k{i}");
            store
                .save(
                    UploadCheckpoint {
                        key: k,
                        segment_index: 0,
                        file_id_str: i.to_string(),
                        total_parts: 1,
                        completed_parts: 0,
                        file_salt_b64: None,
                        block_size: None,
                        completed_segments: Vec::new(),
                        max_plain_segment_bytes: None,
                        encrypted: false,
                        updated_at: now + i,
                    },
                    now + i,
                )
                .unwrap();
        }
        let all = store.read_all();
        assert_eq!(all.len(), MAX_CHECKPOINTS);
        assert!(all.contains_key("k109"));
        assert!(!all.contains_key("k0"));

        let _ = std::fs::remove_file(store.path());
    }

    #[test]
    fn computes_strict_contiguous_prefix_from_out_of_order_acks() {
        let mut set = BTreeSet::new();
        assert_eq!(contiguous_prefix_from_acked(&set), 0);
        set.extend([0, 1, 3, 4]);
        assert_eq!(contiguous_prefix_from_acked(&set), 2);
        set.insert(2);
        assert_eq!(contiguous_prefix_from_acked(&set), 5);
    }

    #[test]
    fn concurrent_saves_preserve_all_checkpoints() {
        let store = Arc::new(temp_store("concurrent"));
        let now = 1_700_000_000_000u64;
        let handles: Vec<_> = (0..16u64)
            .map(|i| {
                let s = Arc::clone(&store);
                std::thread::spawn(move || {
                    for j in 0..4u64 {
                        let k = format!("t{i}-k{j}");
                        s.save(
                            UploadCheckpoint {
                                key: k,
                                segment_index: 0,
                                file_id_str: format!("{i}{j}"),
                                total_parts: 2,
                                completed_parts: 1,
                                file_salt_b64: None,
                                block_size: None,
                                completed_segments: Vec::new(),
                                max_plain_segment_bytes: None,
                                encrypted: false,
                                updated_at: now + i * 10 + j,
                            },
                            now + i * 10 + j,
                        )
                        .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert_eq!(store.read_all().len(), 64);
        let _ = std::fs::remove_file(store.path());
    }

    #[test]
    fn quarantines_corrupt_checkpoint_file_instead_of_silently_wiping() {
        let store = temp_store("corrupt");
        let dir = store.path().parent().unwrap().to_path_buf();
        let stem = store.path().file_stem().unwrap().to_string_lossy().to_string();
        std::fs::write(store.path(), b"{ not valid json").unwrap();
        assert!(store.read_all().is_empty());
        assert!(!store.path().exists());
        let quarantined: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(&format!("{stem}.corrupt.")))
            })
            .collect();
        assert_eq!(quarantined.len(), 1);
        for p in quarantined {
            let _ = std::fs::remove_file(p);
        }
    }
}
