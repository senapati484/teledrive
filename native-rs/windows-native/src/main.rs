#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod app_lock;
#[cfg(any(windows, test))]
mod profile_label;

#[cfg(windows)]
use re_teledrive_native::{controller, state};
#[cfg(windows)]
mod app_icon;
#[cfg(windows)]
mod desktop_activation;
#[cfg(windows)]
mod desktop_platform;
#[cfg(windows)]
mod dialog_backdrop;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod motion;
#[cfg(windows)]
mod motion_surface;
#[cfg(windows)]
mod native_aa;
#[cfg(windows)]
mod native_typeface;
#[cfg(windows)]
mod paint;
#[cfg(windows)]
mod settings_model;
#[cfg(windows)]
mod settings_panel;
#[cfg(windows)]
mod theme;
#[cfg(windows)]
mod visual_evidence;
#[cfg(windows)]
mod widget_motion;
#[cfg(windows)]
mod window;
#[cfg(windows)]
mod window_search;
#[cfg(windows)]
mod window_lifecycle;

#[cfg(windows)]
mod entry {
    use std::{
        ffi::OsString,
        os::windows::fs::MetadataExt,
        path::{Component, Path, PathBuf, Prefix},
        process::ExitCode,
    };

    const LOGIN_FIXTURE: &str = "RE_TELEDRIVE_LOGIN_STARTUP_FIXTURE";
    const LOGIN_FIXTURE_REPORT: &str = "RE_TELEDRIVE_LOGIN_STARTUP_REPORT";

    #[derive(Debug, Default)]
    struct Options {
        profile: Option<PathBuf>,
        explicit_telegram: bool,
        explicit_offline: bool,
        writable: bool,
        smoke: bool,
        autostart: bool,
        frame_report: Option<PathBuf>,
        lifecycle_report: Option<PathBuf>,
    }

    impl Options {
        fn live(&self) -> bool {
            // Bare --autostart is the exact old, explicitly registered
            // offline Run command. Keep it working without editing Registry.
            let legacy_offline_autostart = self.autostart
                && !self.explicit_telegram
                && self.profile.is_none()
                && self.frame_report.is_none();
            !self.explicit_offline && !self.smoke && !legacy_offline_autostart
        }

        fn ordinary(&self) -> bool {
            !self.explicit_telegram
                && !self.explicit_offline
                && !self.writable
                && !self.smoke
                && !self.autostart
                && self.profile.is_none()
                && self.frame_report.is_none()
                && self.lifecycle_report.is_none()
        }
    }

    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Options, String> {
        let mut args = args.into_iter();
        let mut options = Options::default();
        while let Some(arg) = args.next() {
            match arg.to_str() {
                Some("--profile") if options.profile.is_none() => {
                    let path = PathBuf::from(args.next().ok_or("missing profile path")?);
                    if !path.is_absolute() {
                        return Err("the profile path must be absolute".into());
                    }
                    options.profile = Some(path);
                }
                Some("--telegram") if !options.explicit_telegram => {
                    options.explicit_telegram = true
                }
                Some("--offline") if !options.explicit_offline => options.explicit_offline = true,
                Some("--allow-remote-write") if !options.writable => options.writable = true,
                Some("--smoke-test") if !options.smoke => options.smoke = true,
                Some("--autostart") if !options.autostart => options.autostart = true,
                Some("--lifecycle-report") if options.lifecycle_report.is_none() => {
                    let path = PathBuf::from(args.next().ok_or("Missing local lifecycle report path.")?);
                    if !path.is_absolute()
                        || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    {
                        return Err("Choose a new absolute local .json file for the lifecycle report.".into());
                    }
                    options.lifecycle_report = Some(path);
                }
                Some("--frame-report") if options.frame_report.is_none() => {
                    let path =
                        PathBuf::from(args.next().ok_or("Missing local frame report path.")?);
                    if !path.is_absolute()
                        || path.file_name().is_none()
                        || !path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                    {
                        return Err(
                            "Choose a new absolute local .json path for the frame report.".into(),
                        );
                    }
                    options.frame_report = Some(path);
                }
                _ => return Err("unknown or repeated argument".into()),
            }
        }
        if options.explicit_telegram && options.explicit_offline
            || options.writable && (!options.explicit_telegram || options.autostart)
            || options.smoke && (options.explicit_telegram || options.autostart)
        {
            return Err("invalid offline/live mode combination".into());
        }
        Ok(options)
    }

    fn fixed_disk(path: &Path) -> bool {
        let drive = match path.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
                _ => return false,
            },
            _ => return false,
        };
        let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
        // GetDriveTypeW documents value 3 as DRIVE_FIXED.
        unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) == 3 }
    }

    fn local_report_target(path: &Path) -> Result<PathBuf, String> {
        let invalid =
            || "Choose a new .json file in an existing folder on a local fixed disk.".to_owned();
        if !path.is_absolute()
            || !fixed_disk(path)
            || !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
        {
            return Err(invalid());
        }
        let parent = path
            .parent()
            .ok_or_else(invalid)?
            .canonicalize()
            .map_err(|_| invalid())?;
        // Also check the resolved destination rather than trusting an alias.
        if !fixed_disk(&parent) {
            return Err(invalid());
        }
        let target = parent.join(path.file_name().ok_or_else(invalid)?);
        match target.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
            Ok(_) => Err("The frame report already exists. Choose a new file name.".into()),
            Err(_) => Err(invalid()),
        }
    }

    fn default_profile(root: PathBuf, live: bool) -> PathBuf {
        root.join("RE-TeleDrive Native")
            .join(if live { "Telegram" } else { "Offline" })
            .join("default")
    }

    fn check_fixture_profiles(root: &Path) -> std::io::Result<()> {
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        fn ordinary_directory(dir: &Path) -> std::io::Result<bool> {
            match std::fs::symlink_metadata(dir) {
                Ok(meta)
                    if meta.is_dir()
                        && meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0 =>
                {
                    Ok(true)
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(e) => Err(e),
                _ => Err(std::io::ErrorKind::InvalidInput.into()),
            }
        }
        let app = root.join("RE-TeleDrive Native");
        if ordinary_directory(&app)? {
            let telegram = app.join("Telegram");
            let profile = telegram.join("default");
            if ordinary_directory(&telegram)? && ordinary_directory(&profile)? {
                // A fixture can seed genuine saved UI preferences, but must
                // not point at any profile that has already had a session.
                for entry in std::fs::read_dir(profile)? {
                    let entry = entry?;
                    let meta = std::fs::symlink_metadata(entry.path())?;
                    if entry.file_name() != "settings.json"
                        || !meta.is_file()
                        || meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
                    {
                        return Err(std::io::ErrorKind::InvalidInput.into());
                    }
                }
            }
            let offline = app.join("Offline");
            if ordinary_directory(&offline)? {
                ordinary_directory(&offline.join("default"))?;
            }
        }
        Ok(())
    }

    fn login_startup_fixture(
        options: &Options,
    ) -> Result<Option<(crate::window::LoginStartupCase, PathBuf)>, String> {
        let (fixture, report) = (
            std::env::var_os(LOGIN_FIXTURE),
            std::env::var_os(LOGIN_FIXTURE_REPORT),
        );
        if fixture.is_none() && report.is_none() {
            return Ok(None);
        }
        let invalid = || "Login startup proof requires an isolated ordinary launch.".to_owned();
        if !options.ordinary() {
            return Err(invalid());
        }
        use crate::window::LoginStartupCase;
        let case = LoginStartupCase::from_fixture_value(fixture.as_deref().ok_or_else(invalid)?)
            .ok_or_else(invalid)?;
        let id = std::env::var_os("TELEGRAM_API_ID");
        let expected_id = match case {
            LoginStartupCase::InvalidConfigExistingLocal => {
                Some(std::ffi::OsStr::new("fixture-not-an-api-id"))
            }
            _ => None,
        };
        if id.as_deref() != expected_id
            || [
                "TELEGRAM_API_HASH",
                "TELEDRIVE_SOCKS5",
                "TELEDRIVE_CHANNEL_ID",
            ]
            .iter()
            .any(|key| std::env::var_os(key).is_some())
        {
            return Err(invalid());
        }
        let root = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or_else(invalid)?);
        let report = PathBuf::from(report.ok_or_else(invalid)?);
        if !root.is_absolute() || report.parent() != Some(root.as_path()) {
            return Err(invalid());
        }
        let report = local_report_target(&report)?;
        // local_report_target resolved the parent and excluded mapped drives,
        // UNC and existing files. Each run has a new root/credential scope
        // and can use only the missing/invalid environment input checked above.
        let resolved_root = report.parent().ok_or_else(invalid)?;
        if !resolved_root
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .and_then(|name| name.strip_prefix("retd-login-fixture-"))
            .is_some_and(|suffix| {
                suffix.len() == 32
                    && suffix
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            })
        {
            return Err(invalid());
        }
        check_fixture_profiles(resolved_root).map_err(|_| invalid())?;
        Ok(Some((case, report)))
    }

    fn start(options: Options) -> Result<(), String> {
        let live = options.live();
        if let Some(path) = options.lifecycle_report.as_deref() {
            let target = local_report_target(path).map_err(|_| {
                "Choose a new .json file in an existing folder on a local fixed disk for the lifecycle report.".to_owned()
            })?;
            crate::window_lifecycle::enable(&target).map_err(|_| {
                "Could not open the new local lifecycle report.".to_owned()
            })?;
        }
        let login_fixture = login_startup_fixture(&options)?;
        // Offline packaged regression fixtures opt in explicitly and always
        // use their own designated profile. No report env selects a mode.
        let brand_report = std::env::var_os("RE_TELEDRIVE_BRAND_STARTUP_REPORT")
            .filter(|_| options.explicit_offline && !options.smoke && options.profile.is_some())
            .map(|path| local_report_target(Path::new(&path)))
            .transpose()?;
        let frame_report = options
            .frame_report
            .as_deref()
            .map(local_report_target)
            .transpose()?;
        let welcome_report = std::env::var_os("RE_TELEDRIVE_WELCOME_FIXTURE_REPORT")
            .filter(|_| {
                options.explicit_offline
                    && !options.autostart
                    && !options.smoke
                    && options.profile.is_some()
                    && brand_report.is_none()
                    && frame_report.is_none()
                    && std::env::var_os("RE_TELEDRIVE_WELCOME_SYNTHETIC").is_some_and(|v| v == "1")
            })
            .map(|path| local_report_target(Path::new(&path)))
            .transpose()?;
        let mode_navigation =
            (options.profile.is_none() || welcome_report.is_some()) && !options.smoke;
        let fixture_profile = login_fixture
            .as_ref()
            .and_then(|(_, report)| report.parent())
            .map(|root| default_profile(root.to_path_buf(), live));
        let mut disposable = None;
        let profile = match options.profile.or(fixture_profile) {
            Some(path) => path,
            None if options.smoke => {
                let work = tempfile::tempdir().map_err(|e| e.to_string())?;
                let profile = work.path().join("smoke");
                disposable = Some(work);
                profile
            }
            None => {
                let root = std::env::var_os("LOCALAPPDATA").ok_or("missing LOCALAPPDATA")?;
                default_profile(PathBuf::from(root), live)
            }
        };
        let onboarding = crate::window::Onboarding {
            profile: profile.clone(),
            mode_navigation,
            show_landing: welcome_report.is_some(),
            test_report: welcome_report,
            login_fixture,
        };
        let parent = profile.parent().ok_or("missing profile parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let activation = if options.smoke {
            None
        } else {
            match crate::desktop_activation::claim(&profile, !options.autostart) {
                Ok(crate::desktop_activation::Claim::Primary(event)) => Some(event),
                Ok(crate::desktop_activation::Claim::Existing) => {
                    if frame_report.is_some()
                        || brand_report.is_some()
                        || onboarding.test_report.is_some()
                        || onboarding.login_fixture.is_some()
                    {
                        return Err("Close the existing RE-TeleDrive window before starting a new frame report.".into());
                    }
                    return Ok(());
                }
                Err(_) => None, // The existing profile lock still owns storage admission.
            }
        };
        use crate::window::LoginStartupCase;
        let controller = match onboarding.login_fixture.as_ref().map(|(case, _)| *case) {
            Some(
                case @ (LoginStartupCase::TransportFailureRetry
                | LoginStartupCase::PhoneReady
                | LoginStartupCase::PhoneReadyDark),
            ) => crate::controller::Controller::start_login_fixture(profile, case)?,
            _ => crate::controller::Controller::start(profile, live, options.writable)?,
        };
        let result = crate::window::run(
            controller,
            options.smoke,
            options.autostart,
            frame_report,
            brand_report,
            activation,
            onboarding,
        );
        drop(disposable);
        result
    }

    fn display_error(message: &str) {
        use std::ptr::null_mut;
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW};
        let message = message.encode_utf16().chain(Some(0)).collect::<Vec<_>>();
        let caption = "RE-TeleDrive"
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        // Both values are owned and NUL-terminated for the synchronous Win32 call.
        unsafe { MessageBoxW(null_mut(), message.as_ptr(), caption.as_ptr(), MB_ICONERROR) };
    }

    pub fn run() -> ExitCode {
        let args = std::env::args_os().skip(1).collect::<Vec<_>>();
        let smoke = args.iter().any(|arg| arg == "--smoke-test");
        let brand_probe = std::env::var_os("RE_TELEDRIVE_BRAND_STARTUP_REPORT").is_some()
            && args.iter().any(|arg| arg == "--profile")
            && args.iter().any(|arg| arg == "--offline")
            && !args
                .iter()
                .any(|arg| arg == "--telegram" || arg == "--smoke-test");
        let welcome_probe = std::env::var_os("RE_TELEDRIVE_WELCOME_FIXTURE_REPORT").is_some()
            && std::env::var_os("RE_TELEDRIVE_WELCOME_SYNTHETIC").is_some_and(|v| v == "1")
            && args.iter().any(|arg| arg == "--profile")
            && args.iter().any(|arg| arg == "--offline")
            && !args
                .iter()
                .any(|arg| arg == "--telegram" || arg == "--smoke-test" || arg == "--autostart");
        let login_probe = std::env::var_os(LOGIN_FIXTURE).is_some()
            || std::env::var_os(LOGIN_FIXTURE_REPORT).is_some();
        let report_requested = args.iter().any(|arg| arg == "--frame-report");
        let lifecycle_requested = args.iter().any(|arg| arg == "--lifecycle-report");
        match parse(args).and_then(start) {
            Ok(()) => {
                crate::window_lifecycle::record(crate::window_lifecycle::Event::Finished);
                ExitCode::SUCCESS
            }
            Err(error) => {
                crate::window_lifecycle::record(crate::window_lifecycle::Event::Failed);
                if smoke || brand_probe || welcome_probe || login_probe {
                    eprintln!("RE-TeleDrive smoke failed: {error}");
                } else if lifecycle_requested && error.contains("lifecycle report")
                    || report_requested && (error.contains("frame report") || error.contains(".json file"))
                    || error == "The Windows message loop failed."
                {
                    display_error(&error);
                } else {
                    // Don't reveal private profile paths or Telegram error payloads.
                    display_error(
                        "Unable to open the RE-TeleDrive profile. Check the selected mode, and close any other window using that profile.",
                    );
                }
                ExitCode::FAILURE
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        fn from(args: &[&str]) -> Result<Options, String> {
            parse(args.iter().map(OsString::from))
        }
        #[test]
        fn standard_startup_uses_the_same_read_only_telegram_profile() {
            let root = tempfile::tempdir().unwrap();
            let local = root
                .path()
                .join("RE-TeleDrive Native")
                .join("Offline")
                .join("default");
            std::fs::create_dir_all(&local).unwrap();
            let saved = local.join("catalog.json");
            std::fs::write(&saved, b"[]").unwrap();
            for args in [
                &[][..],
                &["--telegram"],
                &["--telegram", "--autostart"],
                &["--profile", r"C:\retd-test\autostart", "--autostart"],
                &["--profile", r"C:\retd-test\telegram"],
            ] {
                let opts = from(args).unwrap();
                assert!(opts.live() && !opts.writable);
                assert_eq!(
                    default_profile(root.path().to_path_buf(), opts.live()),
                    root.path()
                        .join("RE-TeleDrive Native")
                        .join("Telegram")
                        .join("default")
                );
            }
            let offline = from(&["--offline"]).unwrap();
            assert_eq!(
                default_profile(root.path().to_path_buf(), offline.live()),
                local
            );
            assert_eq!(std::fs::read(saved).unwrap(), b"[]");
            assert!(!from(&["--smoke-test"]).unwrap().live());
        }

        #[test]
        fn new_and_legacy_autostart_keep_explicit_offline_and_live_separate() {
            assert!(from(&[]).unwrap().ordinary());
            for args in [
                &["--offline"][..],
                &["--autostart"],
                &["--offline", "--autostart"],
            ] {
                let opts = from(args).unwrap();
                assert!(!opts.live() && !opts.ordinary());
            }
            assert!(!from(&["--telegram"]).unwrap().ordinary());
            assert!(from(&["--telegram", "--autostart"]).unwrap().live());
        }

        #[test]
        fn login_fixture_accepts_only_ordinary_profile_directories() {
            let root = tempfile::tempdir().unwrap();
            assert!(check_fixture_profiles(root.path()).is_ok());
            let offline = default_profile(root.path().to_path_buf(), false);
            std::fs::create_dir_all(&offline).unwrap();
            assert!(check_fixture_profiles(root.path()).is_ok());
            let telegram = default_profile(root.path().to_path_buf(), true);
            assert!(!telegram.exists());
            std::fs::create_dir_all(&telegram).unwrap();
            std::fs::write(telegram.join("settings.json"), b"{}").unwrap();
            assert!(check_fixture_profiles(root.path()).is_ok());
            std::fs::create_dir(telegram.join("account")).unwrap();
            assert!(check_fixture_profiles(root.path()).is_err());
            std::fs::remove_dir_all(&telegram).unwrap();
            std::fs::write(&telegram, b"not a directory").unwrap();
            assert!(check_fixture_profiles(root.path()).is_err());
        }

        #[test]
        fn smoke_is_offline_and_profiles_explicitly_absolute() {
            assert!(from(&["--smoke-test", "--telegram"]).is_err());
            assert!(from(&["--allow-remote-write"]).is_err());
            assert!(!from(&[]).unwrap().autostart);
            assert!(from(&["--autostart"]).unwrap().autostart);
            assert!(from(&["--smoke-test", "--autostart"]).is_err());
            assert!(from(&["--autostart", "--telegram", "--allow-remote-write"]).is_err());
            assert!(from(&["--autostart", "--telegram"]).unwrap().autostart);
            assert!(from(&["--offline"]).unwrap().explicit_offline);
            assert!(from(&["--offline", "--telegram"]).is_err());
            assert!(from(&["--profile", "relative"]).is_err());
            assert!(from(&["--smoke-test", "--profile", r"C:\retd-smoke\profile"]).is_ok());
            assert!(
                from(&["--telegram", "--allow-remote-write"])
                    .unwrap()
                    .writable
            );
        }
    }
}

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    entry::run()
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!(
        "This GUI target requires Windows. Only independent source checks are supported here."
    );
    std::process::ExitCode::FAILURE
}
