#![cfg_attr(windows, windows_subsystem = "windows")]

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
mod entry {
    use std::{
        ffi::OsString,
        path::{Component, Path, PathBuf, Prefix},
        process::ExitCode,
    };

    #[derive(Debug, Default)]
    struct Options {
        profile: Option<PathBuf>,
        live: bool,
        explicit_offline: bool,
        writable: bool,
        smoke: bool,
        autostart: bool,
        frame_report: Option<PathBuf>,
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
                Some("--telegram") if !options.live => options.live = true,
                Some("--offline") if !options.explicit_offline => options.explicit_offline = true,
                Some("--allow-remote-write") if !options.writable => options.writable = true,
                Some("--smoke-test") if !options.smoke => options.smoke = true,
                Some("--autostart") if !options.autostart => options.autostart = true,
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
        if options.live && options.explicit_offline
            || options.writable && (!options.live || options.autostart)
            || options.smoke && (options.live || options.autostart)
        {
            return Err("invalid offline/live mode combination".into());
        }
        Ok(options)
    }

    fn local_report_target(path: &Path) -> Result<PathBuf, String> {
        let invalid =
            || "Choose a new .json file in an existing folder on a local fixed disk.".to_owned();
        let parent = path
            .parent()
            .ok_or_else(invalid)?
            .canonicalize()
            .map_err(|_| invalid())?;
        // Resolve the parent before checking for a local drive; no UNC or
        // mapped network destination is used for this opt-in report.
        let drive = match parent.components().next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d,
                _ => return Err(invalid()),
            },
            _ => return Err(invalid()),
        };
        let root = [u16::from(drive), u16::from(b':'), u16::from(b'\\'), 0];
        // GetDriveTypeW documents value 3 as DRIVE_FIXED.
        if unsafe { windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(root.as_ptr()) } != 3 {
            return Err(invalid());
        }
        let target = parent.join(path.file_name().ok_or_else(invalid)?);
        match target.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(target),
            Ok(_) => Err("The frame report already exists. Choose a new file name.".into()),
            Err(_) => Err(invalid()),
        }
    }

    fn start(options: Options) -> Result<(), String> {
        // Dedicated packaged regression fixture, never used for live sessions
        // or anonymous profiles. Ordinary launch still takes the real path.
        let brand_report = std::env::var_os("RE_TELEDRIVE_BRAND_STARTUP_REPORT")
            .filter(|_| !options.live && !options.smoke && options.profile.is_some())
            .map(|path| local_report_target(Path::new(&path)))
            .transpose()?;
        let frame_report = options
            .frame_report
            .as_deref()
            .map(local_report_target)
            .transpose()?;
        let welcome_report = std::env::var_os("RE_TELEDRIVE_WELCOME_FIXTURE_REPORT")
            .filter(|_| {
                !options.live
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
        let mut disposable = None;
        let profile = match options.profile {
            Some(path) => path,
            None if options.smoke => {
                let work = tempfile::tempdir().map_err(|e| e.to_string())?;
                let profile = work.path().join("smoke");
                disposable = Some(work);
                profile
            }
            None => {
                let root = std::env::var_os("LOCALAPPDATA").ok_or("missing LOCALAPPDATA")?;
                PathBuf::from(root)
                    .join("RE-TeleDrive Native")
                    .join(if options.live { "Telegram" } else { "Offline" })
                    .join("default")
            }
        };
        let onboarding = crate::window::Onboarding {
            mode_navigation,
            show_landing: welcome_report.is_some()
                || (mode_navigation
                    && !options.autostart
                    && !options.live
                    && !options.explicit_offline
                    && frame_report.is_none()
                    && !profile.try_exists().unwrap_or(true)),
            test_report: welcome_report,
        };
        let parent = profile.parent().ok_or("missing profile parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let activation = if options.smoke {
            None
        } else {
            match crate::desktop_activation::claim(&profile, !options.autostart) {
                Ok(crate::desktop_activation::Claim::Primary(event)) => Some(event),
                Ok(crate::desktop_activation::Claim::Existing) => {
                    if frame_report.is_some() || brand_report.is_some() {
                        return Err("Close the existing RE-TeleDrive window before starting a new frame report.".into());
                    }
                    return Ok(());
                }
                Err(_) => None, // The existing profile lock still owns storage admission.
            }
        };
        let controller =
            crate::controller::Controller::start(profile, options.live, options.writable)?;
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
            && !args
                .iter()
                .any(|arg| arg == "--telegram" || arg == "--smoke-test");
        let welcome_probe = std::env::var_os("RE_TELEDRIVE_WELCOME_FIXTURE_REPORT").is_some()
            && std::env::var_os("RE_TELEDRIVE_WELCOME_SYNTHETIC").is_some_and(|v| v == "1")
            && args.iter().any(|arg| arg == "--profile")
            && !args
                .iter()
                .any(|arg| arg == "--telegram" || arg == "--smoke-test" || arg == "--autostart");
        let report_requested = args.iter().any(|arg| arg == "--frame-report");
        match parse(args).and_then(start) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                if smoke || brand_probe || welcome_probe {
                    eprintln!("RE-TeleDrive smoke failed: {error}");
                } else if report_requested
                    && (error.contains("frame report") || error.contains(".json file"))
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
