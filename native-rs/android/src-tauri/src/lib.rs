//! RE-TeleDrive has no Tauri IPC command handlers. The only bridge is the authenticated loopback host.
// Tauri generates the native JNI entry point. This module itself has no unsafe code.
#![cfg_attr(not(mobile), forbid(unsafe_code))]
use re_teledrive::mobile::{MobileHost, start_offline};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use tauri::{
    Manager, Url, WebviewUrl, WebviewWindowBuilder,
    webview::{NewWindowResponse, PermissionResponse},
};

include!(concat!(env!("OUT_DIR"), "/ui-assets.rs"));

type AppResult<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

struct InProcess {
    // Drop the listener before removing its staged UI files.
    _server: MobileHost,
    _assets: tempfile::TempDir,
}

fn stage_ui(app_dir: &Path) -> AppResult<tempfile::TempDir> {
    fs::create_dir_all(app_dir)?;
    let dir = tempfile::Builder::new()
        .prefix("re-ui-")
        .tempdir_in(app_dir)?;
    for (name, bytes) in UI {
        let target = dir.path().join(name);
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut out = options.open(target)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        let mut permissions = out.metadata()?.permissions();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o400);
        }
        #[cfg(not(unix))]
        permissions.set_readonly(true);
        out.set_permissions(permissions)?;
    }
    Ok(dir)
}

fn owns(origin: &Url, target: &Url) -> bool {
    target.scheme() == "http"
        && target.host_str() == Some("127.0.0.1")
        && target.port().is_some()
        && target.origin() == origin.origin()
        && target.username().is_empty()
        && target.password().is_none()
}

fn start(app: &mut tauri::App) -> AppResult<()> {
    let home: PathBuf = app.path().app_data_dir()?;
    let assets = stage_ui(&app.path().app_cache_dir()?)?;
    let profile = home.join("offline-v1");
    let server = tauri::async_runtime::block_on(start_offline(profile, assets.path().to_owned()))?;
    let origin = Url::parse(server.origin())?;
    let launch = Url::parse(server.launch_url())?;
    if !owns(&origin, &launch) {
        return Err("Native host provided an invalid local launch origin".into());
    }
    let view = WebviewWindowBuilder::new(app, "main", WebviewUrl::External(launch))
        .title("RE-TeleDrive")
        .devtools(false)
        .disable_drag_drop_handler()
        .on_navigation(move |url| owns(&origin, url))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_permission_request(|_, _| PermissionResponse::Deny)
        .build()?;
    if !app.manage(InProcess {
        _server: server,
        _assets: assets,
    }) {
        let _ = view.close();
        return Err("The local host is already initialized".into());
    }
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let result = tauri::Builder::default()
        .setup(|app| {
            start(app).map_err(|_| "Could not start the private RE-TeleDrive offline UI".into())
        })
        .run(tauri::generate_context!());
    if result.is_err() {
        // Do not print a launch URL, credentials, personal paths or data to logcat.
        eprintln!("RE-TeleDrive was unable to start the offline shell.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn permit_exact_origin_only() {
        let origin = Url::parse("http://127.0.0.1:43210/").unwrap();
        assert!(owns(
            &origin,
            &Url::parse("http://127.0.0.1:43210/ui").unwrap()
        ));
        for bad in [
            "http://localhost:43210/",
            "http://127.0.0.1:43211/",
            "https://127.0.0.1:43210/",
            "file:///x",
            "http://user@127.0.0.1:43210/",
            "http://127.0.0.1:43210@different.example/",
            "https://example.org/",
            "http://[::1]:43210/",
        ] {
            assert!(!owns(&origin, &Url::parse(bad).unwrap()), "{bad}");
        }
    }

    #[test]
    fn staged_assets_are_real_and_are_not_writable_by_default() {
        let home = tempfile::tempdir().unwrap();
        let dir = stage_ui(home.path()).unwrap();
        let wasm = fs::read(dir.path().join("teledrive-ui_bg.wasm")).unwrap();
        assert!(wasm.starts_with(b"\0asm"));
        assert!(
            fs::metadata(dir.path().join("index.html"))
                .unwrap()
                .permissions()
                .readonly()
        );
    }
}
