#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
use re_teledrive_native::{controller, state};
#[cfg(windows)]
mod app_icon;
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
    use std::{ffi::OsString, path::PathBuf, process::ExitCode};

    #[derive(Debug, Default)]
    struct Options {
        profile: Option<PathBuf>,
        live: bool,
        writable: bool,
        smoke: bool,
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
                Some("--allow-remote-write") if !options.writable => options.writable = true,
                Some("--smoke-test") if !options.smoke => options.smoke = true,
                _ => return Err("unknown or repeated argument".into()),
            }
        }
        if options.writable && !options.live || options.smoke && options.live {
            return Err("invalid offline/live mode combination".into());
        }
        Ok(options)
    }

    fn start(options: Options) -> Result<(), String> {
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
        let parent = profile.parent().ok_or("missing profile parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let controller =
            crate::controller::Controller::start(profile, options.live, options.writable)?;
        let result = crate::window::run(controller, options.smoke);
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
        match parse(args).and_then(start) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                if smoke {
                    eprintln!("RE-TeleDrive smoke failed: {error}");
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
