use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

/// Coalesces bursts of filesystem events (e.g. bulk folder drops) into a
/// single IPC batch for the UI/sync engine.
const BATCH_WINDOW: Duration = Duration::from_millis(500);
/// Caps batching latency during sustained writes so the UI stays responsive.
const MAX_BATCH_AGE: Duration = Duration::from_secs(5);
const EVENT_NAME: &str = "teledrive://sync-folder-change";

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncFolderStatus {
    pub watching: bool,
    pub path: Option<String>,
}

enum Signal {
    Paths(Vec<String>),
    Rescan,
}

static SYNC_WATCH: Mutex<Option<(String, RecommendedWatcher)>> = Mutex::new(None);

fn is_ignored_os_entry_in(path: &Path, root: Option<&Path>) -> bool {
    let rel = root
        .and_then(|r| path.strip_prefix(r).ok())
        .unwrap_or(path);
    for component in rel.components() {
        if let Some(seg) = component.as_os_str().to_str() {
            let lower = seg.to_ascii_lowercase();
            if lower == ".teledrive-trash" || lower == ".teledrive-cache" || lower == ".git" {
                return true;
            }
        }
    }
    let Some(name) = rel.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    if lower == ".ds_store" || lower == "thumbs.db" || lower == "desktop.ini" {
        return true;
    }
    if name.starts_with("._") {
        return true;
    }
    for suffix in [".tmp", ".part", ".crdownload", ".teledrive-tmp", ".teledrive-bak-tmp"] {
        if lower.ends_with(suffix) {
            return true;
        }
    }
    false
}

#[cfg(test)]
fn is_ignored_os_entry(path: &Path) -> bool {
    is_ignored_os_entry_in(path, None)
}

fn validate_sync_folder_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Sync folder path cannot be empty.".into());
    }
    let path = PathBuf::from(trimmed);
    if !path.is_absolute() {
        return Err("Sync folder path must be an absolute path.".into());
    }
    // Reject filesystem roots like `/` or `C:\` to prevent watching the entire disk.
    if path.parent().is_none() {
        return Err("Cannot use a filesystem root as the TeleDrive sync folder.".into());
    }
    Ok(path)
}

/// Returns the default `~/TeleDrive` path without creating it yet.
pub(super) fn default_folder(app: &AppHandle) -> Result<String, String> {
    let home = app
        .path()
        .home_dir()
        .map_err(|e| format!("Could not resolve home directory: {e}"))?;
    Ok(home.join("TeleDrive").to_string_lossy().into_owned())
}

/// Creates the sync folder (if missing) and returns its canonicalized display path
/// (stripping Windows `\\?\` verbatim prefixes so JS relative-path matching works).
pub(super) fn ensure_folder(path: String) -> Result<String, String> {
    let validated = validate_sync_folder_path(&path)?;
    std::fs::create_dir_all(&validated)
        .map_err(|e| format!("Could not create sync folder: {e}"))?;
    let canonical = std::fs::canonicalize(&validated).unwrap_or(validated);
    Ok(crate::display_path_string(&canonical))
}

/// Ensures the folder exists and opens it in Finder / File Explorer / Files.
pub(super) fn reveal_in_os(app: AppHandle, path: String) -> Result<String, String> {
    use tauri_plugin_opener::OpenerExt;
    let canonical = ensure_folder(path)?;
    app.opener()
        .open_path(&canonical, None::<&str>)
        .map_err(|e| format!("Failed to open sync folder: {e}"))?;
    Ok(canonical)
}

/// Starts monitoring a single dedicated TeleDrive sync folder.
/// Uses its own static slot so it never interferes with Device Backup watching.
pub(super) fn start_watch(app: AppHandle, path: String) -> Result<SyncFolderStatus, String> {
    let canonical = ensure_folder(path)?;
    let mut active = SYNC_WATCH.lock().map_err(|err| err.to_string())?;
    let app_data_norm = app.path().app_data_dir().ok().map(|dir| {
        let s = crate::display_path_string(&dir).replace('\\', "/");
        if cfg!(windows) { s.to_ascii_lowercase() } else { s }
    });
    const MAX_BATCH_PATHS: usize = 2000;
    let watch_root = PathBuf::from(&canonical);
    let (tx, rx) = mpsc::sync_channel::<Signal>(MAX_BATCH_PATHS);
    let overflow_rescan = Arc::new(AtomicBool::new(false));
    let overflow_cb = overflow_rescan.clone();

    let mut watcher = notify::recommended_watcher(move |result: notify::Result<Event>| {
        let event = match result {
            Ok(event) if !event.need_rescan() && event.kind.is_access() => return,
            Ok(event) if !event.need_rescan() => event,
            _ => {
                if let Err(mpsc::TrySendError::Full(_)) = tx.try_send(Signal::Rescan) {
                    overflow_cb.store(true, Ordering::Release);
                }
                return;
            }
        };
        let paths: Vec<String> = event
            .paths
            .into_iter()
            .filter(|p| {
                let is_app_data = app_data_norm.as_deref().is_some_and(|dir| {
                    let s = crate::display_path_string(p).replace('\\', "/");
                    let cmp = if cfg!(windows) { s.to_ascii_lowercase() } else { s };
                    cmp == dir || cmp.starts_with(&format!("{}/", dir.trim_end_matches('/')))
                });
                !is_app_data
            })
            .filter(|p| !is_ignored_os_entry_in(p, Some(&watch_root)))
            .map(|p| crate::display_path_string(&p))
            .collect();
        if !paths.is_empty() {
            if let Err(mpsc::TrySendError::Full(_)) = tx.try_send(Signal::Paths(paths)) {
                overflow_cb.store(true, Ordering::Release);
            }
        }
    })
    .map_err(|err| err.to_string())?;

    watcher
        .watch(Path::new(&canonical), RecursiveMode::Recursive)
        .map_err(|err| format!("Could not monitor sync folder: {err}"))?;

    // Worker thread exits cleanly when `watcher` is dropped on stop/restart.
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = BTreeSet::new();
            let mut rescan = overflow_rescan.swap(false, Ordering::AcqRel);
            let mut disconnected = false;
            let mut push = |signal: Signal| match signal {
                Signal::Paths(paths) => {
                    if rescan {
                        return;
                    }
                    for p in paths {
                        if batch.len() >= MAX_BATCH_PATHS {
                            rescan = true;
                            batch.clear();
                            return;
                        }
                        batch.insert(p);
                    }
                }
                Signal::Rescan => {
                    rescan = true;
                    batch.clear();
                }
            };
            push(first);
            let opened = Instant::now();
            while opened.elapsed() < MAX_BATCH_AGE {
                match rx.recv_timeout(BATCH_WINDOW) {
                    Ok(next) => push(next),
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if disconnected {
                break;
            }
            if overflow_rescan.swap(false, Ordering::AcqRel) {
                rescan = true;
            }
            let payload: Vec<String> = if rescan {
                Vec::new()
            } else {
                batch.into_iter().collect()
            };
            let _ = app.emit(EVENT_NAME, payload);
        }
    });

    *active = Some((canonical.clone(), watcher));
    Ok(SyncFolderStatus {
        watching: true,
        path: Some(canonical),
    })
}

pub(super) fn stop_watch() -> SyncFolderStatus {
    if let Ok(mut active) = SYNC_WATCH.lock() {
        active.take();
    }
    SyncFolderStatus {
        watching: false,
        path: None,
    }
}

fn validate_relative_path(raw: &str) -> Result<PathBuf, String> {
    let trimmed = raw.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("Relative sync path cannot be empty.".into());
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err("Relative sync path must not contain control characters.".into());
    }
    if trimmed.starts_with('/') {
        return Err("Relative sync path must not be absolute.".into());
    }
    #[cfg(windows)]
    if trimmed.contains(':') {
        return Err("Relative sync path must not contain a drive prefix.".into());
    }
    #[cfg(not(windows))]
    if trimmed.len() >= 2
        && trimmed.as_bytes()[0].is_ascii_alphabetic()
        && trimmed.as_bytes()[1] == b':'
        && (trimmed.len() == 2 || trimmed.as_bytes()[2] == b'/')
    {
        return Err("Relative sync path must not contain a drive prefix.".into());
    }
    let mut out = PathBuf::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() {
            continue;
        }
        if segment == "." || segment == ".." {
            return Err("Relative sync path must not contain traversal segments.".into());
        }
        if segment.ends_with(['.', ' ']) || segment.contains(':') {
            return Err("Relative sync path segment contains invalid characters.".into());
        }
        let stem = segment.split('.').next().unwrap_or(segment).to_ascii_uppercase();
        if matches!(
            stem.as_str(),
            "CON"
                | "PRN"
                | "AUX"
                | "NUL"
                | "COM1"
                | "COM2"
                | "COM3"
                | "COM4"
                | "COM5"
                | "COM6"
                | "COM7"
                | "COM8"
                | "COM9"
                | "LPT1"
                | "LPT2"
                | "LPT3"
                | "LPT4"
                | "LPT5"
                | "LPT6"
                | "LPT7"
                | "LPT8"
                | "LPT9"
        ) {
            return Err("Relative sync path must not use Windows reserved device names.".into());
        }
        out.push(segment);
    }
    if out.as_os_str().is_empty() {
        return Err("Relative sync path cannot be empty.".into());
    }
    Ok(out)
}

fn resolve_inside_root(root: &str, rel: &str) -> Result<PathBuf, String> {
    let root_path = validate_sync_folder_path(root)?;
    let canon_root = std::fs::canonicalize(&root_path)
        .map_err(|e| format!("Sync root is inaccessible: {e}"))?;
    let rel_path = validate_relative_path(rel)?;
    let candidate = canon_root.join(&rel_path);

    // Reject symlinks anywhere along the resolved path inside the sync root.
    let mut probe = canon_root.clone();
    for component in rel_path.components() {
        probe.push(component);
        if let Ok(meta) = std::fs::symlink_metadata(&probe) {
            if meta.file_type().is_symlink() {
                return Err("Symlink paths are not allowed inside the sync folder.".into());
            }
            if meta.is_dir() {
                let canon_probe = std::fs::canonicalize(&probe)
                    .map_err(|e| format!("Could not resolve sync path: {e}"))?;
                if !canon_probe.starts_with(&canon_root) {
                    return Err("Sync path escapes the configured sync folder.".into());
                }
            }
        }
    }
    if !candidate.starts_with(&canon_root) {
        return Err("Sync path escapes the configured sync folder.".into());
    }
    Ok(candidate)
}

/// Ensures a subdirectory exists strictly inside the configured sync root.
pub(super) fn ensure_subdir(root: String, rel_dir: String) -> Result<String, String> {
    let trimmed = rel_dir.trim().replace('\\', "/");
    let target = if trimmed.is_empty() || trimmed == "/" {
        validate_sync_folder_path(&root)?
    } else {
        resolve_inside_root(&root, &trimmed)?
    };
    std::fs::create_dir_all(&target)
        .map_err(|e| format!("Could not create sync subfolder: {e}"))?;
    Ok(target.to_string_lossy().into_owned())
}

/// Atomically moves a completed `*.teledrive-tmp` file into its final target
/// path strictly inside `root`.
pub(super) fn commit_temp_file(
    root: String,
    temp_rel: String,
    target_rel: String,
) -> Result<String, String> {
    if !temp_rel.to_ascii_lowercase().ends_with(".teledrive-tmp") {
        return Err("Temporary sync file must end with .teledrive-tmp.".into());
    }
    let temp_path = resolve_inside_root(&root, &temp_rel)?;
    if !temp_path.is_file() {
        return Err("Temporary sync file does not exist or is not a regular file.".into());
    }
    let target_path = resolve_inside_root(&root, &target_rel)?;
    if let Some(parent) = target_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create target parent directory: {e}"))?;
    }
    #[cfg(windows)]
    {
        if target_path.exists() {
            let file_name = target_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("file");
            let backup_path = target_path.with_file_name(format!(
                "{file_name}.{}.teledrive-bak-tmp",
                std::process::id()
            ));
            if backup_path.exists() {
                let _ = std::fs::remove_file(&backup_path);
            }
            std::fs::rename(&target_path, &backup_path)
                .map_err(|e| format!("Could not stage existing sync file for replacement: {e}"))?;
            if let Err(err) = std::fs::rename(&temp_path, &target_path) {
                let _ = std::fs::rename(&backup_path, &target_path);
                return Err(format!("Could not finalize synced file: {err}"));
            }
            let _ = std::fs::remove_file(&backup_path);
            return Ok(crate::display_path_string(&target_path));
        }
    }
    std::fs::rename(&temp_path, &target_path)
        .map_err(|e| format!("Could not finalize synced file: {e}"))?;
    Ok(crate::display_path_string(&target_path))
}

/// Removes a partial `*.teledrive-tmp` staging file strictly inside `root`.
/// Refuses to remove arbitrary user files.
pub(super) fn remove_temp_file(root: String, temp_rel: String) -> Result<(), String> {
    if !temp_rel.to_ascii_lowercase().ends_with(".teledrive-tmp") {
        return Err("Only .teledrive-tmp staging files may be removed.".into());
    }
    let temp_path = resolve_inside_root(&root, &temp_rel)?;
    match std::fs::remove_file(&temp_path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(format!("Could not remove temp sync file: {e}")),
    }
}

/// Moves a file strictly inside `root` into `<root>/.teledrive-trash/<bucket>/<rel_path>`
/// so opt-in remote-delete propagation is always recoverable and never destroys
/// local bytes permanently.
pub(super) fn trash_file(root: String, rel_path: String, bucket: String) -> Result<String, String> {
    let src = resolve_inside_root(&root, &rel_path)?;
    if !src.exists() {
        return Ok(String::new());
    }
    let safe_bucket: String = bucket
        .chars()
        .take(32)
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let bucket_name = if safe_bucket.is_empty() {
        "removed"
    } else {
        &safe_bucket
    };
    let rel = validate_relative_path(&rel_path)?;
    let trash_rel = format!(".teledrive-trash/{bucket_name}/{}", rel.to_string_lossy().replace('\\', "/"));
    let mut dest = resolve_inside_root(&root, &trash_rel)?;
    let root_path = validate_sync_folder_path(&root)?;
    let canon_root = std::fs::canonicalize(&root_path).unwrap_or(root_path);
    if !dest.starts_with(&canon_root) {
        return Err("Refusing to move file outside sync root.".into());
    }

    if dest.exists() {
        let stem = dest
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("file")
            .to_string();
        let ext = dest
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{e}"))
            .unwrap_or_default();
        let parent = dest.parent().map(Path::to_path_buf).unwrap_or_else(|| canon_root.clone());
        let mut counter = 2usize;
        while dest.exists() && counter < 10_000 {
            dest = parent.join(format!("{stem} ({counter}){ext}"));
            counter += 1;
        }
    }

    if let Some(parent) = dest.parent() {
        // Guard against symlinked .teledrive-trash components pointing outside root.
        let mut probe = canon_root.clone();
        if let Ok(rel_parent) = parent.strip_prefix(&canon_root) {
            for comp in rel_parent.components() {
                probe.push(comp);
                if let Ok(meta) = std::fs::symlink_metadata(&probe) {
                    if meta.file_type().is_symlink() {
                        return Err("Refusing to follow symlink inside .teledrive-trash.".into());
                    }
                }
            }
        }
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Could not create local trash folder: {e}"))?;
        let canon_parent = std::fs::canonicalize(parent)
            .map_err(|e| format!("Could not resolve local trash folder: {e}"))?;
        if !canon_parent.starts_with(&canon_root) {
            return Err("Resolved local trash folder escapes sync root.".into());
        }
    }
    std::fs::rename(&src, &dest)
        .map_err(|e| format!("Could not move file to local trash: {e}"))?;
    Ok(crate::display_path_string(&dest))
}

pub(super) fn status() -> SyncFolderStatus {
    if let Ok(active) = SYNC_WATCH.lock() {
        if let Some((path, _)) = active.as_ref() {
            return SyncFolderStatus {
                watching: true,
                path: Some(path.clone()),
            };
        }
    }
    SyncFolderStatus {
        watching: false,
        path: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_empty_relative_and_root_paths() {
        assert!(validate_sync_folder_path("").is_err());
        assert!(validate_sync_folder_path("   ").is_err());
        assert!(validate_sync_folder_path("TeleDrive").is_err());
        assert!(validate_sync_folder_path("./TeleDrive").is_err());
        #[cfg(unix)]
        assert!(validate_sync_folder_path("/").is_err());
        #[cfg(windows)]
        assert!(validate_sync_folder_path("C:\\").is_err());
    }

    #[test]
    fn ignores_os_junk_and_partial_downloads() {
        assert!(is_ignored_os_entry(Path::new("/tmp/TeleDrive/.DS_Store")));
        assert!(is_ignored_os_entry(Path::new("/tmp/TeleDrive/._photo.jpg")));
        assert!(is_ignored_os_entry(Path::new("/tmp/TeleDrive/Thumbs.db")));
        assert!(is_ignored_os_entry(Path::new("/tmp/TeleDrive/video.mp4.part")));
        assert!(is_ignored_os_entry(Path::new("/tmp/TeleDrive/doc.teledrive-tmp")));
        assert!(is_ignored_os_entry(Path::new(
            "/tmp/TeleDrive/.teledrive-trash/2026-12-30/report.pdf"
        )));
        assert!(!is_ignored_os_entry(Path::new("/tmp/TeleDrive/report.pdf")));
    }

    #[test]
    fn validates_relative_paths_and_blocks_traversal() {
        assert!(validate_relative_path("docs/report.pdf").is_ok());
        assert!(validate_relative_path("Photos\\img.jpg").is_ok());
        assert!(validate_relative_path("").is_err());
        assert!(validate_relative_path("/etc/passwd").is_err());
        assert!(validate_relative_path("C:\\Windows\\system32").is_err());
        assert!(validate_relative_path("../outside.txt").is_err());
        assert!(validate_relative_path("docs/../../outside.txt").is_err());
    }

    #[test]
    fn commit_and_remove_refuse_non_temp_files() {
        assert!(commit_temp_file(
            "/tmp/TeleDrive".into(),
            "report.pdf".into(),
            "report2.pdf".into()
        )
        .is_err());
        assert!(remove_temp_file("/tmp/TeleDrive".into(), "report.pdf".into()).is_err());
    }

    #[test]
    fn trash_file_moves_to_recoverable_trash_and_deduplicates() {
        let base = std::env::temp_dir().join(format!(
            "teledrive_sync_trash_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("docs")).unwrap();
        let src = base.join("docs/notes.txt");
        std::fs::write(&src, b"v1").unwrap();

        let root_str = base.to_string_lossy().into_owned();
        let dest1 = trash_file(root_str.clone(), "docs/notes.txt".into(), "2026-12-30".into()).unwrap();
        assert!(!src.exists());
        assert!(Path::new(&dest1).exists());
        assert!(dest1.contains(".teledrive-trash"));

        std::fs::write(&src, b"v2").unwrap();
        let dest2 = trash_file(root_str, "docs/notes.txt".into(), "2026-12-30".into()).unwrap();
        assert_ne!(dest1, dest2);
        assert!(Path::new(&dest2).exists());
        assert_eq!(std::fs::read(&dest1).unwrap(), b"v1");
        assert_eq!(std::fs::read(&dest2).unwrap(), b"v2");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn trash_file_rejects_traversal() {
        assert!(trash_file("/tmp/TeleDrive".into(), "../secret.txt".into(), "2026-12-30".into()).is_err());
    }
}
