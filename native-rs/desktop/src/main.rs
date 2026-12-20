//! Standalone optional Tauri 2 shell. The WebView has no IPC capabilities;
//! only the trusted local HTTP UI speaks to its own contiguous Rust host.
use clap::Parser;
use directories::ProjectDirs;
use std::{
    ffi::OsString,
    fs::{self, DirBuilder},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, ExitCode, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};
use url::Url;

type Error = Box<dyn std::error::Error + Send + Sync>;
type Result<T> = std::result::Result<T, Error>;
const START_TIMEOUT: Duration = Duration::from_secs(20);
const STOP_TIMEOUT: Duration = Duration::from_secs(5);
const BANNER_PRE: &str = "Open ";
const BANNER_POST: &str = " in a local browser. Press Ctrl-C to stop.";

#[derive(Parser, Debug)]
#[command(about = "RE-TeleDrive desktop shell (an explicit offline or Telegram profile)")]
#[command(group(clap::ArgGroup::new("mode").required(true).args(["offline","telegram"])))]
struct Args {
    /// Use a separate local-only profile. Never signs into Telegram.
    #[arg(long, conflicts_with = "telegram")]
    offline: bool,
    /// Run the normal Telegram login flow. Uses a distinct profile per name.
    #[arg(long)]
    telegram: bool,
    /// Explicitly enable supported catalog changes to an owned channel.
    /// The host additionally requires TELEDRIVE_CHANNEL_ID for live writes.
    #[arg(long, requires = "telegram", conflicts_with = "offline")]
    allow_remote_write: bool,
    /// Identity label for this app's private storage (e.g. personal, account-2).
    #[arg(long, default_value = "default", value_parser=parse_profile_name)]
    profile: String,
    /// Path to a trusted re-teledrive executable (defaults to sibling binary).
    #[arg(long)]
    host: Option<PathBuf>,
    /// The trusted compiled RE-TeleDrive WASM UI directory (must contain index.html).
    #[arg(long)]
    assets: PathBuf,
    /// Test startup and controlled child shutdown with no WebView, offline only.
    #[arg(long, requires = "offline", conflicts_with_all = ["telegram","allow_remote_write"])]
    check_launch: bool,
    /// Explicit temporary root for an offline smoke launch only.
    #[arg(long, requires = "check_launch")]
    smoke_data_dir: Option<PathBuf>,
}

fn parse_profile_name(s: &str) -> std::result::Result<String, &'static str> {
    // Restrict the path component to lower ASCII on every OS. Disallow reserved
    // Windows device names even if the parent directories are ordinary dirs.
    let valid = !s.is_empty()
        && s.len() <= 40
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && s.as_bytes()[s.len() - 1].is_ascii_alphanumeric()
        && s.bytes()
            .all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == b'-')
        && !matches!(s, "con" | "aux" | "prn" | "nul")
        && !(s.len() == 4
            && (s.starts_with("lpt") || s.starts_with("com"))
            && s.as_bytes()[3].is_ascii_digit());
    if valid {
        Ok(s.into())
    } else {
        Err("use 1–40 lowercase ASCII letters, digits or internal hyphens (no device names)")
    }
}

fn use_private_directory(p: &Path, create: bool) -> Result<()> {
    let mut builder = DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if create {
        match builder.create(p) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
    }
    let m = fs::symlink_metadata(p)?;
    if !m.is_dir() || m.file_type().is_symlink() {
        return Err("profile path is not an ordinary directory".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Reject directory junctions and other reparse points.
        if m.file_attributes() & 0x400 != 0 {
            return Err("profile directory is a Windows reparse point".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if m.permissions().mode() & 0o077 != 0 {
            return Err("profile directory must not be readable by other users (chmod 700)".into());
        }
    }
    Ok(())
}

fn app_paths(args: &Args) -> Result<(PathBuf, PathBuf)> {
    if let Some(root) = &args.smoke_data_dir {
        // This flag is accepted only with --offline --check-launch.
        let root = fs::canonicalize(root)?;
        return mode_paths(&root, false, &args.profile);
    }
    let dirs = ProjectDirs::from("io", "RETeleDrive", "RE-TeleDrive")
        .ok_or("could not find per-user operating system app data directory")?;
    let root = dirs.data_local_dir();
    if let Some(p) = root.parent() {
        fs::create_dir_all(p)?;
    }
    mode_paths(root, args.telegram, &args.profile)
}

fn mode_paths(root: &Path, live: bool, name: &str) -> Result<(PathBuf, PathBuf)> {
    use_private_directory(root, true)?;
    let mode = root.join(if live { "telegram" } else { "offline" });
    use_private_directory(&mode, true)?;
    Ok((root.to_owned(), mode.join(name)))
}

fn host_command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stderr(Stdio::inherit());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        c.creation_flags(CREATE_NO_WINDOW);
    }
    c
}

fn prepare_offline(exe: &Path, profile: &Path) -> Result<()> {
    match fs::symlink_metadata(profile) {
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let mut init = OwnedChild::new(
                host_command(exe)
                    .arg("init")
                    .arg(profile)
                    .stdout(Stdio::null())
                    .stdin(Stdio::null())
                    .spawn()?,
            );
            if !init.wait_for(START_TIMEOUT)?.is_some_and(|s| s.success())
                && !profile.join("catalog.json").is_file()
            {
                return Err("could not initialize the offline profile".into());
            }
        }
        Err(e) => return Err(e.into()),
    }
    use_private_directory(profile, false)?;
    let entry = fs::symlink_metadata(profile.join("catalog.json"))?;
    if !entry.is_file() || entry.file_type().is_symlink() {
        return Err("offline profile is not an ordinary initialized catalog".into());
    }
    Ok(())
}

fn host_path(input: Option<&Path>) -> Result<PathBuf> {
    let mut default = std::env::current_exe()?;
    let mut bin_name = OsString::from("re-teledrive");
    bin_name.push(std::env::consts::EXE_SUFFIX);
    default.set_file_name(bin_name);
    let p = fs::canonicalize(input.unwrap_or(&default))?;
    if !p.is_file() || p == fs::canonicalize(std::env::current_exe()?)? {
        return Err(
            "host must be the actual re-teledrive executable, not the desktop wrapper".into(),
        );
    }
    Ok(p)
}

fn asset_path(p: &Path) -> Result<PathBuf> {
    let assets = fs::canonicalize(p)?;
    let m = fs::symlink_metadata(assets.join("index.html"))?;
    if !assets.is_dir() || !m.is_file() || m.file_type().is_symlink() {
        return Err(
            "assets must be the locally built RE-TeleDrive UI (index.html is missing or linked)"
                .into(),
        );
    }
    Ok(assets)
}

fn parse_banner(line: &[u8]) -> Result<Url> {
    let s = std::str::from_utf8(line)?.trim_end_matches(['\r', '\n']);
    let url = s
        .strip_prefix(BANNER_PRE)
        .and_then(|s| s.strip_suffix(BANNER_POST))
        .ok_or("host did not produce the expected startup line")?;
    let port_s = url
        .strip_prefix("http://127.0.0.1:")
        .and_then(|s| s.strip_suffix('/'))
        .ok_or("host did not return a numeric loopback origin")?;
    if port_s.is_empty() || !port_s.bytes().all(|b| b.is_ascii_digit()) {
        return Err("host returned an invalid port".into());
    }
    let port: u16 = port_s.parse()?;
    if port == 0 || port_s != port.to_string() {
        return Err("host returned a noncanonical or unbound port".into());
    }
    Ok(Url::parse(url)?)
}

#[cfg(any(test, feature = "desktop"))]
fn same_ui_origin(url: &Url, origin: &Url) -> bool {
    url.scheme() == "http"
        && url.host_str() == Some("127.0.0.1")
        && url.port_or_known_default() == origin.port_or_known_default()
        && url.username().is_empty()
        && url.password().is_none()
}

struct OwnedChild {
    child: Child,
    input: Option<ChildStdin>,
    reaped: bool,
}

impl OwnedChild {
    fn new(mut child: Child) -> Self {
        let input = child.stdin.take();
        Self {
            child,
            input,
            reaped: false,
        }
    }
    fn poll(&mut self) -> io::Result<Option<ExitStatus>> {
        let status = self.child.try_wait()?;
        if status.is_some() {
            self.reaped = true;
        }
        Ok(status)
    }
    fn wait_for(&mut self, duration: Duration) -> io::Result<Option<ExitStatus>> {
        let end = Instant::now() + duration;
        loop {
            if let Some(s) = self.poll()? {
                return Ok(Some(s));
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            thread::sleep(Duration::from_millis(30));
        }
    }
    fn shutdown_gracefully(&mut self) -> Result<()> {
        let was_guarded = self.input.take().is_some();
        if !was_guarded {
            return Err("guard pipe was already closed".into());
        }
        if self.wait_for(STOP_TIMEOUT)?.is_some_and(|s| s.success()) {
            return Ok(());
        }
        self.shutdown()?;
        Err("child failed to stop cleanly after closing its guard pipe".into())
    }
    fn shutdown(&mut self) -> Result<()> {
        let has_guard = self.input.take().is_some(); // EOF triggers host's graceful close.
        if self.reaped {
            return Ok(());
        }
        if has_guard && self.wait_for(STOP_TIMEOUT)?.is_some() {
            return Ok(());
        }
        if self.poll()?.is_none() {
            if let Err(e) = self.child.kill() {
                if self.poll()?.is_none() {
                    return Err(e.into());
                }
            }
        }
        self.child.wait()?;
        self.reaped = true;
        Ok(())
    }
}
impl Drop for OwnedChild {
    fn drop(&mut self) {
        let _ = self.shutdown();
    }
}

fn start_host(args: &Args, exe: &Path, profile: &Path, assets: &Path) -> Result<(OwnedChild, Url)> {
    let mut c = host_command(exe);
    c.arg("serve")
        .arg("--profile")
        .arg(profile)
        .arg("--assets")
        .arg(assets)
        .args(["--port", "0", "--stop-on-stdin-eof"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if args.telegram {
        c.arg("--telegram");
    }
    if args.allow_remote_write {
        c.arg("--allow-remote-write");
    }
    let mut host = OwnedChild::new(c.spawn()?);
    let stdout = host.child.stdout.take().ok_or("missing child stdout")?;
    let (tx, rx) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut r = BufReader::new(stdout);
        let mut line = Vec::with_capacity(100);
        let result = r
            .by_ref()
            .take(256)
            .read_until(b'\n', &mut line)
            .map_err(Error::from)
            .and_then(|_| {
                if line.last() == Some(&b'\n') {
                    parse_banner(&line)
                } else {
                    Err("truncated or oversized host startup line".into())
                }
            });
        if tx.send(result).is_ok() {
            let _ = io::copy(&mut r, &mut io::sink());
        }
    });
    let origin = rx
        .recv_timeout(START_TIMEOUT)
        .map_err(|_| "host did not become ready before startup timeout")??;
    if host.poll()?.is_some() {
        return Err("host exited during bootstrap".into());
    }
    Ok((host, origin))
}

fn launch(args: Args) -> Result<()> {
    if args.offline == args.telegram
        || args.allow_remote_write && !args.telegram
        || args.check_launch && !args.offline
    {
        return Err("choose exactly one mode; launch checks are offline, remote write opt-in is Telegram-only".into());
    }
    #[cfg(not(feature = "desktop"))]
    if !args.check_launch {
        return Err(
            "this build has no desktop feature; compile with default features for its WebView"
                .into(),
        );
    }
    let exe = host_path(args.host.as_deref())?;
    let assets = asset_path(&args.assets)?;
    let (root, profile) = app_paths(&args)?;
    if args.offline {
        prepare_offline(&exe, &profile)?;
    } else {
        match fs::symlink_metadata(&profile) {
            Ok(_) => use_private_directory(&profile, false)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e.into()),
        }
    }
    let (mut host, origin) = start_host(&args, &exe, &profile, &assets)?;
    if args.check_launch {
        host.shutdown_gracefully()?;
        println!("Offline RE-TeleDrive host started and closed without a WebView.");
        return Ok(());
    }
    #[cfg(feature = "desktop")]
    return view(host, origin, &root);
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (root, origin);
        unreachable!()
    }
}

#[cfg(feature = "desktop")]
fn view(host: OwnedChild, origin: Url, root: &Path) -> Result<()> {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };
    use tauri::{RunEvent, WebviewUrl, WebviewWindowBuilder, webview::NewWindowResponse};

    let webview_data = tempfile::Builder::new()
        .prefix("webview-")
        .tempdir_in(root)?;
    let dir = webview_data.path().to_owned();
    let owned = Arc::new(Mutex::new(host));
    let closing = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));

    let setup_shared = Arc::clone(&owned);
    let setup_closing = Arc::clone(&closing);
    let setup_failed = Arc::clone(&failed);
    let app = tauri::Builder::default()
        .setup(move |app| {
            let allow = origin.clone();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::External(origin.clone()))
                .title("RE-TeleDrive")
                .inner_size(1210.0, 800.0)
                .min_inner_size(375.0, 540.0)
                .data_directory(dir.clone())
                .incognito(true)
                .devtools(false)
                .on_navigation(move |url| same_ui_origin(url, &allow))
                .on_new_window(|_, _| NewWindowResponse::Deny)
                .build()?;
            let running = Arc::clone(&setup_shared);
            let quit = Arc::clone(&setup_closing);
            let crashed = Arc::clone(&setup_failed);
            let handle = app.handle().clone();
            thread::spawn(move || {
                while !quit.load(Ordering::Acquire) {
                    let gone = running
                        .lock()
                        .map_or(true, |mut child| !matches!(child.poll(), Ok(None)));
                    if gone {
                        if !quit.load(Ordering::Acquire) {
                            crashed.store(true, Ordering::Release);
                            handle.exit(1);
                        }
                        break;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())?;
    let event_closing = Arc::clone(&closing);
    let cleanup = Arc::clone(&owned);
    let event_failed = Arc::clone(&failed);
    let code = app.run_return(move |handle, event| {
        // Do not rely on platform defaults about whether a windowless app's
        // event loop stays alive (notably macOS).
        if matches!(&event, RunEvent::WindowEvent { label, event: tauri::WindowEvent::Destroyed, .. } if label=="main")
            && !event_closing.swap(true,Ordering::AcqRel) {
            handle.exit(if event_failed.load(Ordering::Acquire){1}else{0});
        }
        if matches!(event, RunEvent::ExitRequested { .. } | RunEvent::Exit) {
            event_closing.store(true, Ordering::Release);
            if let Ok(mut child) = cleanup.lock() {
                let _ = child.shutdown();
            }
        }
    });
    closing.store(true, Ordering::Release);
    owned
        .lock()
        .map_err(|_| "host supervisor lock poisoned")?
        .shutdown()?;
    drop(webview_data);
    if code != 0 || failed.load(Ordering::Acquire) {
        return Err("the native host exited unexpectedly".into());
    }
    Ok(())
}

fn main() -> ExitCode {
    match launch(Args::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("RE-TeleDrive Desktop: {e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod unit {
    use super::*;
    fn banner(url: &str) -> Vec<u8> {
        format!("{BANNER_PRE}{url}{BANNER_POST}\r\n").into_bytes()
    }
    #[test]
    fn startup_accepts_only_exact_ipv4_loopback() {
        assert_eq!(
            parse_banner(&banner("http://127.0.0.1:4567/"))
                .unwrap()
                .port(),
            Some(4567)
        );
        for u in [
            "https://127.0.0.1:4567/",
            "http://127.0.0.1:0/",
            "http://127.0.0.1:65536/",
            "http://127.0.0.1:004567/",
            "http://localhost:4567/",
            "http://127.0.0.1:4567/@example.com",
            "http://127.0.0.1:4567/?q=1",
            "http://127.0.0.1.example.com:4567/",
            "http://user@127.0.0.1:4567/",
            "http://2130706433:4567/",
        ] {
            assert!(parse_banner(&banner(u)).is_err(), "{u}");
        }
    }
    #[test]
    fn navigation_only_accepts_own_origin() {
        let origin = Url::parse("http://127.0.0.1:4567/").unwrap();
        assert!(same_ui_origin(
            &Url::parse("http://127.0.0.1:4567/#/drive/my-drive").unwrap(),
            &origin
        ));
        for u in [
            "https://127.0.0.1:4567/",
            "http://127.0.0.1:4568/",
            "http://localhost:4567/",
            "http://user@127.0.0.1:4567/",
            "file:///tmp/a",
            "data:text/html,hi",
            "javascript:void(0)",
            "https://example.com/",
        ] {
            assert!(!same_ui_origin(&Url::parse(u).unwrap(), &origin), "{u}");
        }
    }
    #[test]
    fn profile_name_is_one_safe_component() {
        for x in ["default", "account-1", "x", "59"] {
            assert!(parse_profile_name(x).is_ok(), "{x}")
        }
        for x in [
            "", "-x", "x-", "../x", "x/y", "C:thing", "x\\y", "a.b", "nul", "aux", "lpt9", "com0",
            "Upper", "mañana",
        ] {
            assert!(parse_profile_name(x).is_err(), "{x}")
        }
    }
    #[test]
    fn flags_prevent_ambient_modes_and_live_health_check() {
        for args in [
            vec!["d", "--assets", "."],
            vec!["d", "--offline", "--telegram", "--assets", "."],
            vec!["d", "--offline", "--allow-remote-write", "--assets", "."],
            vec!["d", "--telegram", "--check-launch", "--assets", "."],
        ] {
            assert!(Args::try_parse_from(args.iter()).is_err(), "{args:?}");
        }
        for args in [
            vec!["d", "--offline", "--check-launch", "--assets", "."],
            vec!["d", "--telegram", "--assets", "."],
        ] {
            assert!(Args::try_parse_from(args).is_ok());
        }
    }
}
