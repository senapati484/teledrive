#[cfg(any(not(mobile), test))]
use std::path::{Path, PathBuf};
#[cfg(any(not(mobile), test))]
use tauri::Manager;
use tauri::AppHandle;

/// Returns the canonical cache roots from which TeleDrive permits native drag-out.
/// Restricting drag sources to app-managed cache directories prevents arbitrary
/// local filesystem paths from ever being handed to the OS drag session.
#[cfg(any(not(mobile), test))]
fn allowed_drag_roots(app: &AppHandle) -> Result<Vec<PathBuf>, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Failed to resolve app_local_data_dir: {e}"))?;

    let mut roots = Vec::new();
    for subdir in ["preview_cache", "offline_files"] {
        let dir = base.join(subdir);
        if let Ok(canon) = std::fs::canonicalize(&dir) {
            roots.push(canon);
        } else {
            roots.push(dir);
        }
    }
    Ok(roots)
}

#[cfg(any(not(mobile), test))]
fn sanitize_segment(raw: &str, fallback: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(fallback);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_end_matches(['.', ' ']).trim();
    if trimmed.is_empty() {
        return fallback.to_string();
    }
    let stem = trimmed.split('.').next().unwrap_or(trimmed).to_ascii_uppercase();
    let is_windows_reserved = matches!(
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
    );
    if is_windows_reserved {
        format!("_{trimmed}")
    } else {
        trimmed.to_string()
    }
}

#[cfg(any(not(mobile), test))]
fn sanitize_id(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if cleaned.is_empty() {
        "item".to_string()
    } else {
        cleaned
    }
}

#[cfg(any(not(mobile), test))]
fn validate_allowed_file(path: &Path, roots: &[PathBuf]) -> Result<PathBuf, String> {
    let canon = std::fs::canonicalize(path)
        .map_err(|e| format!("Drag source does not exist or is unreadable: {e}"))?;
    let meta = std::fs::metadata(&canon)
        .map_err(|e| format!("Cannot inspect drag source: {e}"))?;
    if !meta.is_file() {
        return Err("Drag source must be a regular file.".to_string());
    }
    if !roots.iter().any(|root| canon.starts_with(root)) {
        return Err("Drag source is outside TeleDrive's local cache directories.".to_string());
    }
    Ok(canon)
}

/// Stages an already-cached preview or offline file under its clean original
/// filename inside `preview_cache/drag_out/<file_id>/<safe_name>` so external
/// apps (Finder, Explorer, GTK) receive the real name and extension.
/// Uses a hard link when possible (instant, zero extra disk space) and falls
/// back to copying if needed.
#[tauri::command]
pub async fn stage_file_for_drag(
    app: AppHandle,
    source_path: String,
    file_name: String,
    file_id: String,
) -> Result<String, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, source_path, file_name, file_id);
        Err("Native drag-out is only supported on desktop.".to_string())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
    let roots = allowed_drag_roots(&app)?;
    let validated_src = validate_allowed_file(Path::new(&source_path), &roots)?;

    let base = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Failed to resolve app_local_data_dir: {e}"))?;
    let stage_dir = base
        .join("preview_cache")
        .join("drag_out")
        .join(sanitize_id(&file_id));
    let safe_name = sanitize_segment(&file_name, "file.bin");
    let target = stage_dir.join(safe_name);

    tauri::async_runtime::spawn_blocking(move || {
        std::fs::create_dir_all(&stage_dir)
            .map_err(|e| format!("Failed to create drag staging dir: {e}"))?;

        if target.exists() {
            if let (Ok(sm), Ok(tm)) = (std::fs::metadata(&validated_src), std::fs::metadata(&target))
            {
                if sm.len() == tm.len() && sm.modified().ok() == tm.modified().ok() {
                    return std::fs::canonicalize(&target)
                        .map(|p| crate::display_path_string(&p))
                        .map_err(|e| format!("Failed to resolve staged file: {e}"));
                }
            }
            let _ = std::fs::remove_file(&target);
        }

        if std::fs::hard_link(&validated_src, &target).is_err() {
            std::fs::copy(&validated_src, &target)
                .map_err(|e| format!("Failed to copy file for drag-out: {e}"))?;
        }

        std::fs::canonicalize(&target)
            .map(|p| crate::display_path_string(&p))
            .map_err(|e| format!("Failed to resolve staged file: {e}"))
    })
    .await
    .map_err(|e| format!("Drag staging task failed: {e}"))?
    }
}

/// Starts a native OS file drag-out session for one or more cached files inside
/// TeleDrive's local cache directories. Runs on the main UI thread as required
/// by macOS AppKit, Windows OLE, and Linux GTK.
#[tauri::command]
pub async fn start_native_file_drag(
    app: AppHandle,
    window: tauri::WebviewWindow,
    paths: Vec<String>,
) -> Result<String, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (app, window, paths);
        Err("Native drag-out is only supported on desktop.".to_string())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        if paths.is_empty() {
            return Err("No files provided for native drag-out.".to_string());
        }

        let roots = allowed_drag_roots(&app)?;
        let mut validated: Vec<PathBuf> = Vec::with_capacity(paths.len());
        for raw in paths {
            validated.push(validate_allowed_file(Path::new(&raw), &roots)?);
        }

        let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
        let app_for_main = app.clone();
        app.run_on_main_thread(move || {
            let icon = drag::Image::Raw(include_bytes!("../icons/64x64.png").to_vec());
            let item = drag::DragItem::Files(validated);
            let options = drag::Options {
                skip_animatation_on_cancel_or_failure: false,
                mode: drag::DragMode::Copy,
            };

            let result = {
                #[cfg(target_os = "linux")]
                {
                    match window.gtk_window() {
                        Ok(gtk_window) => drag::start_drag(
                            &gtk_window,
                            item,
                            icon,
                            |_res, _pos| {},
                            options,
                        )
                        .map_err(|e| format!("Failed to start native drag: {e}")),
                        Err(e) => Err(format!("Failed to access GTK window handle: {e}")),
                    }
                }
                #[cfg(not(target_os = "linux"))]
                {
                    drag::start_drag(&window, item, icon, |_res, _pos| {}, options)
                        .map_err(|e| format!("Failed to start native drag: {e}"))
                }
            };

            let _ = app_for_main;
            let _ = tx.send(result.map(|()| "started".to_string()));
        })
        .map_err(|e| format!("Failed to dispatch native drag to main thread: {e}"))?;

        rx.await
            .map_err(|_| "Native drag task ended unexpectedly.".to_string())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn make_temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "teledrive-drag-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn sanitize_segment_strips_traversal_and_invalid_chars() {
        assert_eq!(sanitize_segment("../../evil:file?.pdf", "fallback"), "evil_file_.pdf");
        assert_eq!(sanitize_segment("...", "fallback.bin"), "fallback.bin");
        assert_eq!(sanitize_segment("CON.txt", "fallback.bin"), "_CON.txt");
        assert_eq!(sanitize_segment("nul", "fallback.bin"), "_nul");
        assert_eq!(sanitize_segment("report final.docx", "fallback.bin"), "report final.docx");
    }

    #[test]
    fn sanitize_id_keeps_safe_characters_only() {
        assert_eq!(sanitize_id("abc-123_XYZ"), "abc-123_XYZ");
        assert_eq!(sanitize_id("../etc/passwd"), "etcpasswd");
        assert_eq!(sanitize_id("///"), "item");
    }

    #[test]
    fn validate_allowed_file_rejects_paths_outside_cache_roots() {
        let allowed = make_temp_dir("allowed");
        let outside = make_temp_dir("outside");

        let ok_file = allowed.join("note.txt");
        let bad_file = outside.join("secret.txt");
        std::fs::write(&ok_file, b"ok").unwrap();
        std::fs::write(&bad_file, b"nope").unwrap();

        let canon_allowed = std::fs::canonicalize(&allowed).unwrap();
        assert!(validate_allowed_file(&ok_file, std::slice::from_ref(&canon_allowed)).is_ok());
        assert!(validate_allowed_file(&bad_file, &[canon_allowed]).is_err());

        std::fs::remove_dir_all(&allowed).unwrap();
        std::fs::remove_dir_all(&outside).unwrap();
    }
}
