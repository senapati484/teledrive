// SPDX-License-Identifier: GPL-3.0-only
//! Metadata only. The actor decides whether the requested item is visible
//! and belongs to the already loaded, authorized catalog. The projection
//! below does not open files, fetch messages, or retain any wire records.
use re_teledrive_catalog::{self as cat, FileCategory, TeleFile};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfoReply {
    pub id: String,
    pub serial: u64,
    pub result: Result<FileInfo, FileInfoIssue>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileInfoIssue {
    Unavailable,
    Missing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub name: String,
    pub mime: String,
    pub parent: String,
    pub is_directory: bool,
    pub category: Option<FileCategory>,
    pub total_bytes: Option<u64>,
    pub modified_ms: Option<u64>,
    pub encrypted: bool,
    pub offline: bool,
    pub starred: bool,
    pub folder: Option<FolderTotals>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FolderTotals {
    pub files: u64,
    pub folders: u64,
    pub breakdown: Vec<Breakdown>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Breakdown {
    pub category: FileCategory,
    pub count: u64,
    /// Missing or overflowing metadata is not the same as a known zero.
    pub bytes: Option<u64>,
    /// Fraction in tenths of one percent, as in the original Info dialog.
    pub percent_tenths: Option<u16>,
}

fn display_text(value: &str, limit: usize) -> String {
    let mut out = String::new();
    let mut chars = value.chars().filter(|c| !c.is_control());
    out.extend(chars.by_ref().take(limit));
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

fn bytes(f: &TeleFile) -> Option<u64> {
    // Show the catalog's recorded size, the same field as the original
    // Info dialog. Do not infer it from chunks or encryption metadata.
    f.0.get("size").and_then(|v| v.as_u64())
}

fn modified(f: &TeleFile) -> Option<u64> {
    ["uploadedAt", "lastOpenedAt"]
        .into_iter()
        .filter_map(|key| f.0.get(key).and_then(|v| v.as_u64()))
        .filter(|&n| n > 0)
        .max()
}

fn same_lifecycle(root: &TeleFile, child: &TeleFile) -> bool {
    // A normal Drive folder cannot reveal archived/trash records which are
    // hidden from Drive. Likewise, Trash and Archive retain their own scope.
    if root.flag("trashed") {
        child.flag("trashed")
    } else if root.flag("archived") {
        child.flag("archived") && !child.flag("trashed")
    } else {
        child.active()
    }
}

fn sum(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    a?.checked_add(b?)
}

fn percent(n: u64, den: u64) -> u16 {
    if den == 0 {
        return 0;
    }
    ((u128::from(n) * 1000 + u128::from(den) / 2) / u128::from(den)).min(1000) as u16
}

fn directory_totals(
    item: &TeleFile,
    all: &[TeleFile],
) -> Option<(FolderTotals, Option<u64>, Option<u64>)> {
    let root = item.full_path();
    let is_backup = item.is_backup();
    // A malformed pseudo-root is not permission to summarize the catalog.
    if root == "/" || item.name().trim().is_empty() {
        return None;
    }
    let mut seen = HashSet::new();
    let mut known_modified = modified(item);
    let mut timestamps_complete = known_modified.is_some();
    let mut total = Some(0);
    let (mut files, mut folders) = (0u64, 0u64);
    let mut breakdown = Vec::<Breakdown>::with_capacity(6);
    for child in all {
        if std::ptr::eq(child, item) || !same_lifecycle(item, child) {
            continue;
        }
        let parent = cat::normalize_path(child.folder_path());
        if !cat::within(&parent, &root) || child.is_backup() != is_backup {
            continue;
        }
        // Missing/duplicate identity in this subtree makes even the counts
        // ambiguous. Do not report a seemingly complete partial answer.
        let id = child.id();
        if id.is_empty() || id == item.id() || !seen.insert(id) {
            return None;
        }
        let timestamp = modified(child);
        timestamps_complete &= timestamp.is_some();
        known_modified = known_modified.max(timestamp);
        if child.is_dir() {
            folders = folders.checked_add(1)?;
            continue;
        }
        files = files.checked_add(1)?;
        let child_size = bytes(child);
        total = sum(total, child_size);
        let category = cat::file_category(child);
        if let Some(part) = breakdown.iter_mut().find(|p| p.category == category) {
            part.count = part.count.checked_add(1)?;
            part.bytes = sum(part.bytes, child_size);
        } else {
            breakdown.push(Breakdown {
                category,
                count: 1,
                bytes: child_size,
                percent_tenths: None,
            });
        }
    }
    for part in &mut breakdown {
        part.percent_tenths = match (total, part.bytes) {
            (Some(0), Some(0)) => Some(percent(part.count, files)),
            (Some(total), Some(bytes)) => Some(percent(bytes, total)),
            _ => None,
        };
    }
    breakdown.sort_by(|a, b| {
        b.bytes
            .cmp(&a.bytes)
            .then_with(|| b.count.cmp(&a.count))
            .then_with(|| a.category.as_str().cmp(b.category.as_str()))
    });
    Some((
        FolderTotals {
            files,
            folders,
            breakdown,
        },
        total,
        known_modified.filter(|_| timestamps_complete),
    ))
}

/// `item` is the exact already-authorized record borrowed from `all`.
/// Unknown numeric fields remain `None`, unlike a real zero-byte file/folder.
pub(crate) fn project_file_info(item: &TeleFile, all: &[TeleFile]) -> FileInfo {
    let is_directory = item.is_dir();
    let (folder, total_bytes, modified_ms) = if is_directory {
        directory_totals(item, all).map_or((None, None, None), |(folder, bytes, timestamp)| {
            (Some(folder), bytes, timestamp)
        })
    } else {
        (None, bytes(item), modified(item))
    };
    FileInfo {
        name: display_text(item.name(), 512),
        mime: display_text(item.mime(), 256),
        parent: display_text(&cat::normalize_path(item.folder_path()), 4096),
        is_directory,
        category: (!is_directory).then(|| cat::file_category(item)),
        total_bytes,
        modified_ms,
        encrypted: item.is_encrypted(),
        offline: item.flag("offline"),
        starred: item.flag("starred"),
        folder,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn file(id: &str, name: &str, parent: &str, size: Option<u64>) -> TeleFile {
        TeleFile(
            json!({"id":id,"name":name,"folderPath":parent,"size":size,
            "mime":"application/octet-stream","uploadedAt":17})
            .as_object()
            .unwrap()
            .clone(),
        )
    }

    #[test]
    fn all_unfiltered_descendants_stay_in_the_exact_path_and_lifecycle() {
        let root = cat::folder_record("/", "Pics", "synthetic", 7);
        let nested = cat::folder_record("/Pics", "Sub", "synthetic", 19);
        let mut hidden = file("archived", "hidden.png", "/Pics", Some(998));
        hidden.set("archived", true);
        let mut trash = file("trash", "deleted.png", "/Pics", Some(999));
        trash.set("trashed", true);
        let all = vec![
            root,
            nested,
            file("txt", "text.txt", "/Pics", Some(25)),
            file("image", "image.png", "/Pics/Sub", Some(75)),
            hidden,
            trash,
            file("sibling", "sibling.png", "/PicsExtra/Sub", Some(777)),
        ];
        let info = project_file_info(&all[0], &all);
        assert_eq!(info.total_bytes, Some(100));
        assert_eq!(info.modified_ms, Some(19));
        let stats = info.folder.unwrap();
        assert_eq!((stats.files, stats.folders), (2, 1));
        assert_eq!(
            stats.breakdown[0],
            Breakdown {
                category: FileCategory::Images,
                count: 1,
                bytes: Some(75),
                percent_tenths: Some(750)
            }
        );
        assert_eq!(stats.breakdown[1].percent_tenths, Some(250));

        let mut trash_root = all[0].clone();
        trash_root.set("trashed", true);
        let mut trash_rows = all.clone();
        trash_rows[0] = trash_root;
        let info = project_file_info(&trash_rows[0], &trash_rows);
        assert_eq!(info.total_bytes, Some(999));
        assert_eq!(info.folder.unwrap().files, 1);
    }

    #[test]
    fn known_zero_missing_size_and_ambiguous_counts_are_distinct() {
        let root = cat::folder_record("/", "Pics", "synthetic", 7);
        let zero = file("zero", "blank.txt", "/Pics", Some(0));
        let missing = file("missing", "unknown.png", "/Pics", None);
        let empty = project_file_info(&root, std::slice::from_ref(&root));
        assert_eq!(empty.total_bytes, Some(0));
        assert!(empty.folder.unwrap().breakdown.is_empty());
        let all = vec![root, zero, missing];
        let info = project_file_info(&all[0], &all);
        assert_eq!(info.total_bytes, None);
        let stats = info.folder.unwrap();
        assert_eq!(stats.files, 2);
        assert_eq!(stats.breakdown[0].bytes, Some(0));
        assert_eq!(stats.breakdown[1].bytes, None);
        assert!(stats.breakdown.iter().all(|p| p.percent_tenths.is_none()));
        let mut duplicate = all.clone();
        duplicate.push(duplicate[1].clone());
        let untrusted = project_file_info(&duplicate[0], &duplicate);
        assert!(untrusted.folder.is_none());
        assert!(untrusted.total_bytes.is_none());
    }

    #[test]
    fn a_file_projection_keeps_only_size_type_time_and_status_not_wire_fields() {
        let mut f = file("synthetic-id", "sample.pdf", "/Docs", Some(0));
        f.set("mime", "application/pdf");
        f.set("lastOpenedAt", 200);
        f.set(
            "enc",
            json!({"v":1,"synthetic_private_marker":"MUST_NOT_APPEAR"}),
        );
        f.set("starred", true);
        let info = project_file_info(&f, std::slice::from_ref(&f));
        assert_eq!(
            (info.total_bytes, info.modified_ms, info.category),
            (Some(0), Some(200), Some(FileCategory::Documents))
        );
        assert!(info.encrypted && info.starred && !info.offline && info.folder.is_none());
        assert_eq!(info.parent, "/Docs");
        assert!(!format!("{info:?}").contains("MUST_NOT_APPEAR"));
        assert!(!format!("{info:?}").contains("synthetic-id"));
    }
}
