use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

/// Literal unknown record fields (including segment metadata) are retained.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TeleFile(pub Map<String, Value>);
impl std::fmt::Debug for TeleFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TeleFile")
            .field("field_count", &self.0.len())
            .finish_non_exhaustive()
    }
}
impl TeleFile {
    pub fn text(&self, k: &str) -> &str {
        self.0.get(k).and_then(Value::as_str).unwrap_or("")
    }
    pub fn number(&self, k: &str) -> u64 {
        self.0.get(k).and_then(Value::as_u64).unwrap_or(0)
    }
    pub fn flag(&self, k: &str) -> bool {
        self.0.get(k).and_then(Value::as_bool) == Some(true)
    }
    pub fn id(&self) -> &str {
        self.text("id")
    }
    pub fn name(&self) -> &str {
        self.text("name")
    }
    pub fn mime(&self) -> &str {
        self.text("mime")
    }
    pub fn folder_path(&self) -> &str {
        self.0
            .get("folderPath")
            .and_then(Value::as_str)
            .unwrap_or("/")
    }
    pub fn is_dir(&self) -> bool {
        matches!(self.mime(), "inode/directory" | "application/x-directory")
    }
    pub fn active(&self) -> bool {
        !self.flag("trashed") && !self.flag("archived")
    }
    pub fn full_path(&self) -> String {
        join_path(self.folder_path(), self.name())
    }
    pub fn is_backup(&self) -> bool {
        let path = self.folder_path();
        let canonical;
        let path = if path.starts_with('/')
            && path.trim() == path
            && !path.contains("//")
            && path.split('/').all(|s| s.trim() == s)
            && (path == "/" || !path.ends_with('/'))
        {
            path
        } else {
            canonical = normalize_path(path);
            &canonical
        };
        path == "/" && self.name().trim() == "TeleDrive Backups" || under_backup(path)
    }
    pub fn set(&mut self, k: &str, v: impl Into<Value>) {
        self.0.insert(k.into(), v.into());
    }
}
pub const BACKUP_ROOT: &str = "/TeleDrive Backups";
pub fn normalized_name(s: &str) -> String {
    s.trim().nfc().collect()
}
pub fn normalize_path(p: &str) -> String {
    let mut o = String::new();
    for s in p.split('/').map(str::trim).filter(|s| !s.is_empty()) {
        o.push('/');
        o.extend(s.nfc());
    }
    if o.is_empty() {
        o.push('/');
    }
    o
}
pub fn join_path(p: &str, n: &str) -> String {
    normalize_path(&format!("{}/{}", p, n))
}
pub fn within(p: &str, root: &str) -> bool {
    root == "/"
        || p == root
        || p.strip_prefix(root)
            .is_some_and(|tail| tail.starts_with('/'))
}
pub fn under_backup(p: &str) -> bool {
    within(p, BACKUP_ROOT)
}
pub fn folder_id(p: &str) -> String {
    let digest = Sha256::digest(normalize_path(p).as_bytes());
    let mut out = String::from("folder_");
    use std::fmt::Write;
    for b in &digest[..16] {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}
pub fn folder_record(parent: &str, name: &str, channel: &str, now: u64) -> TeleFile {
    let mut f = TeleFile(Map::new());
    f.set("id", folder_id(&join_path(parent, name)));
    f.set("name", normalized_name(name));
    f.set("size", 0);
    f.set("mime", "inode/directory");
    f.set("folderPath", normalize_path(parent));
    f.set("messageId", 0);
    f.set("channelId", channel);
    f.set("uploadedAt", now);
    for k in ["starred", "archived", "trashed"] {
        f.set(k, false);
    }
    f
}
impl TeleFile {
    /// Segment order is the logical plaintext order, not sorted message ID order.
    pub fn segments(&self) -> Vec<(u64, u64)> {
        if let Some(rows) = self
            .0
            .get("segments")
            .and_then(Value::as_array)
            .filter(|r| !r.is_empty())
        {
            return rows
                .iter()
                .filter_map(|s| {
                    Some((
                        s.get("messageId")?.as_u64().filter(|n| *n > 0)?,
                        s.get("size").and_then(Value::as_u64).unwrap_or(0),
                    ))
                })
                .collect();
        }
        let id = self.number("messageId");
        if id > 0 {
            vec![(id, self.number("size"))]
        } else {
            vec![]
        }
    }
    pub fn message_ids(&self) -> Vec<u64> {
        let mut ids = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for id in std::iter::once(self.number("messageId"))
            .chain(self.segments().into_iter().map(|s| s.0))
        {
            if id > 0 && seen.insert(id) {
                ids.push(id);
            }
        }
        ids
    }
    pub fn is_encrypted(&self) -> bool {
        self.0
            .get("enc")
            .and_then(|v| v.get("v"))
            .and_then(Value::as_u64)
            == Some(1)
    }
    pub fn is_junk(&self) -> bool {
        let n = self.name().trim();
        let git = self.folder_path().split(['/', '\\']).any(|s| s == ".git");
        if self.is_dir() {
            return n == ".git" || git;
        }
        git || matches!(
            n,
            ".DS_Store" | "Thumbs.db" | "desktop.ini" | "ehthumbs.db" | ".directory"
        ) || ["._", ".Trash-", "~$"].iter().any(|s| n.starts_with(s))
            || ["~", ".crdownload", ".tmp"].iter().any(|s| n.ends_with(s))
    }
}
