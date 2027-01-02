use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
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

/// Events are coalesced for this long before one batch is sent to the UI, so
/// copying thousands of files produces a handful of IPC messages, not one per
/// file.
const BATCH_WINDOW: Duration = Duration::from_millis(500);
/// A continuous stream of events (a long copy) still flushes this often.
const MAX_BATCH_AGE: Duration = Duration::from_secs(5);
const MAX_BATCH_PATHS: usize = 4096;

fn is_ignored_watch_path_in(path: &Path, roots: &[PathBuf]) -> bool {
    let rel = roots
        .iter()
        .find_map(|root| path.strip_prefix(root).ok())
        .unwrap_or(path);
    for comp in rel.components() {
        if let Some(name) = comp.as_os_str().to_str() {
            if matches!(name, ".git" | "node_modules") {
                return true;
            }
        }
    }
    if let Some(name) = rel.file_name().and_then(|n| n.to_str()) {
        let lower = name.to_ascii_lowercase();
        if lower == ".ds_store" || lower == "thumbs.db" || lower == "desktop.ini" || name.starts_with("._") {
            return true;
        }
        if lower.ends_with(".tmp") || lower.ends_with(".part") || lower.ends_with(".crdownload") || lower.ends_with(".teledrive-tmp") {
            return true;
        }
    }
    false
}

enum Signal {
    Paths(Vec<String>),
    Rescan,
}

static WATCH: Mutex<Option<(String, RecommendedWatcher)>> = Mutex::new(None);

/// Starts monitoring `paths`. Returns the paths that could not be monitored;
/// fails only when none of them could.
pub(super) fn start(app: AppHandle, id: String, paths: Vec<String>) -> Result<Vec<String>, String> {
    if paths.len() > 64 {
        return Err("Too many backup folders to watch (max 64)".into());
    }
    let paths: Vec<String> = paths
        .into_iter()
        .filter(|p| {
            let trimmed = p.trim();
            !trimmed.is_empty() && Path::new(trimmed).parent().is_some()
        })
        .collect();
    if paths.is_empty() {
        return Err("No valid backup folder could be monitored".into());
    }
    let mut active = WATCH.lock().map_err(|err| err.to_string())?;
    let event_name = format!("teledrive://backup-change/{id}");
    let app_data_norm = app.path().app_data_dir().ok().map(|dir| {
        let s = crate::display_path_string(&dir).replace('\\', "/");
        if cfg!(windows) { s.to_ascii_lowercase() } else { s }
    });
    let watch_roots: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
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
        let paths: Vec<_> = event
            .paths
            .into_iter()
            .filter(|path| {
                let is_app_data = app_data_norm.as_deref().is_some_and(|dir| {
                    let p = crate::display_path_string(path).replace('\\', "/");
                    let cmp = if cfg!(windows) { p.to_ascii_lowercase() } else { p };
                    cmp == dir || cmp.starts_with(&format!("{}/", dir.trim_end_matches('/')))
                });
                !is_app_data && !is_ignored_watch_path_in(path, &watch_roots)
            })
            .map(|path| crate::display_path_string(&path))
            .collect();
        if !paths.is_empty() {
            if let Err(mpsc::TrySendError::Full(_)) = tx.try_send(Signal::Paths(paths)) {
                overflow_cb.store(true, Ordering::Release);
            }
        }
    })
    .map_err(|err| err.to_string())?;

    let mut failed = Vec::new();
    let mut watched = 0;
    for path in paths {
        if watcher
            .watch(Path::new(&path), RecursiveMode::Recursive)
            .is_ok()
        {
            watched += 1;
        } else {
            failed.push(path);
        }
    }
    if watched == 0 {
        return Err("No backup folder could be monitored".into());
    }

    // The batching thread ends on its own once the watcher (which owns the
    // sender) is dropped by `stop` or replaced by a newer `start`.
    std::thread::spawn(move || {
        while let Ok(first) = rx.recv() {
            let mut batch = BTreeSet::new();
            let mut rescan = overflow_rescan.swap(false, Ordering::AcqRel);
            let mut disconnected = false;
            let mut push = |signal: Signal| match signal {
                Signal::Paths(paths) => {
                    if !rescan {
                        if batch.len() + paths.len() > MAX_BATCH_PATHS {
                            batch.clear();
                            rescan = true;
                        } else {
                            batch.extend(paths);
                        }
                    }
                }
                Signal::Rescan => {
                    batch.clear();
                    rescan = true;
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
            let _ = app.emit(&event_name, payload);
        }
    });

    *active = Some((id, watcher));
    Ok(failed)
}

pub(super) fn stop(id: &str) {
    if let Ok(mut active) = WATCH.lock() {
        if active
            .as_ref()
            .is_some_and(|(active_id, _)| active_id == id)
        {
            active.take();
        }
    }
}

pub(super) fn stop_all() {
    if let Ok(mut active) = WATCH.lock() {
        active.take();
    }
}
