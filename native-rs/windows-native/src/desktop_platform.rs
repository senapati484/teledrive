//! Actual Windows app settings. No registry mutation happens on startup,
//! status queries, shell registration, or tests. Platform calls are local.
use std::{error::Error as StdError, fmt};

pub const STARTUP_VALUE_NAME: &str = "RE-TeleDrive.Folio.Native";
const MAX_RUN_UNITS: usize = 260;
const REG_SZ_TYPE: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LaunchMode {
    Offline,
    TelegramReadOnly,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutostartState {
    Disabled,
    /// An exact entry for the current executable. User/system startup policy may still block it.
    Registered(LaunchMode),
    /// Another path, unsupported command, or non-string value. Left untouched.
    ForeignEntry,
}
impl AutostartState {
    pub const fn is_registered(self) -> bool {
        matches!(self, Self::Registered(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InitialVisibility {
    Window,
    Tray,
}
/// A new window must never disappear without a working way to reopen it.
/// Smoke tests or explicit foreground requests set `force_show`.
pub const fn startup_visibility(
    start_hidden: bool,
    tray_ready: bool,
    force_show: bool,
) -> InitialVisibility {
    if start_hidden && tray_ready && !force_show {
        InitialVisibility::Tray
    } else {
        InitialVisibility::Window
    }
}

/// The test button overrides application preferences only. Windows notification
/// state and its per-user policies are still honored by `TrayIcon::notify`.
pub const fn should_notify(
    enabled: bool,
    background_only: bool,
    in_background: bool,
    explicit_test: bool,
) -> bool {
    explicit_test || (enabled && (!background_only || in_background))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationKind {
    Information,
    Success,
    Warning,
    Error,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationAvailability {
    Available,
    Suppressed,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotificationOutcome {
    /// Shell_NotifyIcon accepted the request; Windows can still suppress display.
    Submitted,
    Suppressed,
    Unavailable,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayEvent {
    Show,
    ContextMenu { x: i32, y: i32 },
    NotificationShown,
    NotificationClosed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Exit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    ExecutableUnavailable,
    ExecutableNotLocal,
    StartupCommandTooLong,
    StartupConflict,
    Registry { operation: &'static str, code: u32 },
    TrayUnavailable,
    TrayMenuUnavailable,
    InvalidNotification,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ExecutableUnavailable=>f.write_str("The current RE-TeleDrive executable is unavailable."),
            Self::ExecutableNotLocal=>f.write_str("Launch at login requires a regular local Windows executable."),
            Self::StartupCommandTooLong=>f.write_str("The executable path does not fit the Windows Startup command limit."),
            Self::StartupConflict=>f.write_str("A different command already uses the RE-TeleDrive Native Startup entry. It was left unchanged."),
            Self::Registry{operation,code}=>write!(f,"Could not {operation} the per-user Startup entry (Windows code {code})."),
            Self::TrayUnavailable=>f.write_str("The Windows notification area is unavailable."),
            Self::TrayMenuUnavailable=>f.write_str("The RE-TeleDrive tray menu could not be opened."),
            Self::InvalidNotification=>f.write_str("The notification has no displayable title or message."),
        }
    }
}
impl StdError for Error {}

/// Shell startup uses an exact quoted .exe and fixed arguments, never
/// invokes cmd.exe and never accepts arbitrary command text.
fn run_command(path: &[u16], mode: LaunchMode) -> Result<Vec<u16>, Error> {
    startup_command(path, mode, true)
}
fn startup_command(path: &[u16], mode: LaunchMode, current: bool) -> Result<Vec<u16>, Error> {
    const PREFIX: [u16; 4] = [92, 92, 63, 92];
    let path = path.strip_prefix(&PREFIX).unwrap_or(path);
    let letter = path.first().copied().unwrap_or_default();
    let ascii_alpha = (65..=90).contains(&letter) || (97..=122).contains(&letter);
    if path.len() < 8
        || !ascii_alpha
        || path[1..3] != [58, 92]
        || path[3..]
            .iter()
            .any(|&u| u < 32 || matches!(u, 34 | 37 | 42 | 47 | 58 | 60 | 62 | 63 | 124))
        || !path[path.len() - 4..]
            .iter()
            .copied()
            .zip([46, 101, 120, 101])
            .all(|(u, b)| {
                let folded = if (65..=90).contains(&u) { u + 32 } else { u };
                folded == b
            })
        || path[3..]
            .split(|&u| u == 92)
            .any(|s| s.is_empty() || s == [46] || s == [46, 46])
    {
        return Err(Error::ExecutableNotLocal);
    }
    let mut command = Vec::with_capacity(path.len() + 28);
    command.push(34);
    command.extend(path);
    command.push(34);
    // The new manual default is read-only Telegram, so newly written local
    // Startup entries must state both the profile and their launch intent.
    // Previous exact `--autostart` commands are still recognized as local;
    // a bare executable does not identify an existing offline Run command.
    let flags = match (mode, current) {
        (LaunchMode::Offline, true) => " --offline --autostart",
        (LaunchMode::TelegramReadOnly, true) => " --telegram --autostart",
        (LaunchMode::Offline, false) => " --autostart",
        (LaunchMode::TelegramReadOnly, false) => " --telegram",
    };
    command.extend(flags.encode_utf16());
    command.push(0);
    if command.len() > MAX_RUN_UNITS {
        return Err(Error::StartupCommandTooLong);
    }
    Ok(command)
}
/// A strict byte-for-byte match is deliberate: we never adopt an unquoted,
/// expanded, differently located, custom-argument, or corrupted value.
fn identify_value(
    value_type: u32,
    value: &[u16],
    offline: [Option<&[u16]>; 2],
    live: [Option<&[u16]>; 2],
) -> AutostartState {
    if value_type != REG_SZ_TYPE
        || value.last() != Some(&0)
        || value[..value.len() - 1].contains(&0)
    {
        return AutostartState::ForeignEntry;
    }
    if offline.contains(&Some(value)) {
        AutostartState::Registered(LaunchMode::Offline)
    } else if live.contains(&Some(value)) {
        AutostartState::Registered(LaunchMode::TelegramReadOnly)
    } else {
        AutostartState::ForeignEntry
    }
}
/// Shell buffers are fixed UTF-16 arrays. Never cut a surrogate pair or put an
/// embedded NUL in one; transform control characters to spaces.
fn shell_text<const N: usize>(s: &str) -> [u16; N] {
    let mut out = [0; N];
    let mut i = 0;
    for ch in s.trim().chars() {
        let ch = if ch.is_control() { ' ' } else { ch };
        let mut buf = [0; 2];
        let add = ch.encode_utf16(&mut buf);
        if i + add.len() >= N {
            break;
        }
        out[i..i + add.len()].copy_from_slice(add);
        i += add.len();
    }
    out
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        cell::Cell,
        marker::PhantomData,
        mem::{size_of, size_of_val},
        os::windows::ffi::OsStrExt,
        ptr::{null, null_mut},
        rc::Rc,
        sync::Mutex,
    };
    use windows_sys::Win32::{
        Foundation::{
            ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS, HWND,
            LPARAM, POINT, RECT, WPARAM,
        },
        System::Registry::*,
        UI::{Shell::*, WindowsAndMessaging::*},
    };

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const ICON_ID: u16 = 0x2d1;
    pub const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 0x31;
    const KEYBOARD_SELECT: u32 = NIN_SELECT | NINF_KEY;
    const MENU_SHOW: usize = 0x41;
    const MENU_EXIT: usize = 0x42;
    static STARTUP_CHANGE: Mutex<()> = Mutex::new(());

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }
    fn missing(code: u32) -> bool {
        matches!(code, ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND)
    }
    fn registry_error(operation: &'static str, code: u32) -> Error {
        Error::Registry { operation, code }
    }
    struct Key(HKEY);
    impl Key {
        fn open(access: REG_SAM_FLAGS) -> Result<Option<Self>, Error> {
            let mut h = null_mut();
            // SAFETY: fixed NUL-terminated subkey, writable HKEY out parameter.
            let code = unsafe {
                RegOpenKeyExW(HKEY_CURRENT_USER, wide(RUN_KEY).as_ptr(), 0, access, &mut h)
            };
            if code == ERROR_SUCCESS {
                Ok(Some(Self(h)))
            } else if missing(code) {
                Ok(None)
            } else {
                Err(registry_error("open", code))
            }
        }
        fn status(&self, command: &Commands) -> Result<AutostartState, Error> {
            let mut class = REG_NONE;
            let mut bytes = [0u16; MAX_RUN_UNITS];
            let mut length = size_of_val(&bytes) as u32;
            let value = wide(STARTUP_VALUE_NAME);
            // SAFETY: ordinary scoped handle, typed/sized out parameters, fixed MAX_RUN_UNITS buffer.
            let code = unsafe {
                RegQueryValueExW(
                    self.0,
                    value.as_ptr(),
                    null(),
                    &mut class,
                    bytes.as_mut_ptr().cast(),
                    &mut length,
                )
            };
            if missing(code) {
                return Ok(AutostartState::Disabled);
            }
            if code == ERROR_MORE_DATA {
                return Ok(AutostartState::ForeignEntry);
            }
            if code != ERROR_SUCCESS {
                return Err(registry_error("read", code));
            }
            let n = length as usize;
            if n % 2 != 0 || n > size_of_val(&bytes) {
                return Ok(AutostartState::ForeignEntry);
            }
            Ok(identify_value(
                class,
                &bytes[..n / 2],
                [command.offline.as_deref(), Some(&command.legacy_offline)],
                [command.live.as_deref(), command.legacy_live.as_deref()],
            ))
        }
    }
    impl Drop for Key {
        fn drop(&mut self) {
            // SAFETY: solely owns the open handle, never the predefined HKCU handle.
            unsafe { RegCloseKey(self.0) };
        }
    }
    struct Commands {
        offline: Option<Vec<u16>>,
        live: Option<Vec<u16>>,
        legacy_offline: Vec<u16>,
        legacy_live: Option<Vec<u16>>,
    }
    impl Commands {
        fn current() -> Result<Self, Error> {
            let path = std::env::current_exe()
                .and_then(|p| p.canonicalize())
                .map_err(|_| Error::ExecutableUnavailable)?;
            if !path
                .metadata()
                .map_err(|_| Error::ExecutableUnavailable)?
                .is_file()
            {
                return Err(Error::ExecutableNotLocal);
            }
            let path: Vec<u16> = path.as_os_str().encode_wide().collect();
            Ok(Self {
                offline: run_command(&path, LaunchMode::Offline).ok(),
                live: run_command(&path, LaunchMode::TelegramReadOnly).ok(),
                legacy_offline: startup_command(&path, LaunchMode::Offline, false)?,
                legacy_live: startup_command(&path, LaunchMode::TelegramReadOnly, false).ok(),
            })
        }
        fn for_mode(&self, mode: LaunchMode) -> Result<&[u16], Error> {
            match mode {
                LaunchMode::Offline => self.offline.as_deref(),
                LaunchMode::TelegramReadOnly => self.live.as_deref(),
            }
            .ok_or(Error::StartupCommandTooLong)
        }
    }

    /// Query one per-user Run value. A registered command is not proof Task
    /// Manager, group policy, or an administrator allows it to be executed.
    pub fn autostart_status() -> Result<AutostartState, Error> {
        let command = Commands::current()?;
        match Key::open(KEY_QUERY_VALUE)? {
            Some(key) => key.status(&command),
            None => Ok(AutostartState::Disabled),
        }
    }
    /// Enable/disable the default offline launch. Call only on explicit user action.
    pub fn set_autostart(enabled: bool) -> Result<AutostartState, Error> {
        set_autostart_for(enabled, LaunchMode::Offline)
    }
    /// Never installs a writable live profile, a user path, or credentials at sign-in.
    /// Only the explicit UI toggle may invoke this; no initialization/migration call.
    pub fn set_autostart_for(enabled: bool, mode: LaunchMode) -> Result<AutostartState, Error> {
        let _guard = STARTUP_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let command = Commands::current()?;
        let Some(read) = Key::open(KEY_QUERY_VALUE)? else {
            return if enabled {
                Err(registry_error("open", ERROR_FILE_NOT_FOUND))
            } else {
                Ok(AutostartState::Disabled)
            };
        };
        let existing = read.status(&command)?;
        if existing == AutostartState::ForeignEntry {
            return Err(Error::StartupConflict);
        }
        let expected = if enabled {
            AutostartState::Registered(mode)
        } else {
            AutostartState::Disabled
        };
        if existing == expected {
            return Ok(existing);
        }
        let key = Key::open(KEY_QUERY_VALUE | KEY_SET_VALUE)?
            .ok_or_else(|| registry_error("open", ERROR_FILE_NOT_FOUND))?;
        let actual = key.status(&command)?;
        // Re-read under the write-capable handle in case Task Manager or this
        // app's other process changed it after the read-only check.
        if actual == AutostartState::ForeignEntry {
            return Err(Error::StartupConflict);
        }
        if actual == expected {
            return Ok(actual);
        }
        let label = wide(STARTUP_VALUE_NAME);
        let code = if enabled {
            let data = command.for_mode(mode)?;
            // SAFETY: data includes its UTF-16 terminator and bounded byte length.
            unsafe {
                RegSetValueExW(
                    key.0,
                    label.as_ptr(),
                    0,
                    REG_SZ,
                    data.as_ptr().cast(),
                    size_of_val(data) as u32,
                )
            }
        } else {
            // SAFETY: removes only the previously verified exact value, not its key.
            unsafe { RegDeleteValueW(key.0, label.as_ptr()) }
        };
        if code != ERROR_SUCCESS && !(!enabled && missing(code)) {
            return Err(registry_error("update", code));
        }
        let confirmed = key.status(&command)?;
        if confirmed == expected {
            Ok(confirmed)
        } else if confirmed == AutostartState::ForeignEntry {
            Err(Error::StartupConflict)
        } else {
            Err(registry_error("verify", ERROR_FILE_NOT_FOUND))
        }
    }

    /// Register the system message by name instead of hardcoding a dynamic ID.
    pub fn taskbar_created_message() -> Option<u32> {
        // SAFETY: live NUL-terminated name, synchronous API.
        let m = unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) };
        (m != 0).then_some(m)
    }

    /// Windows may postpone or suppress notifications. Do not represent
    /// Available as "OS permission granted"; it is the current shell state.
    pub fn notification_status() -> NotificationAvailability {
        let mut state = 0;
        // SAFETY: state is a correctly sized enum out parameter.
        if unsafe { SHQueryUserNotificationState(&mut state) } < 0 {
            return NotificationAvailability::Unavailable;
        }
        match state {
            QUNS_ACCEPTS_NOTIFICATIONS => NotificationAvailability::Available,
            QUNS_BUSY
            | QUNS_NOT_PRESENT
            | QUNS_PRESENTATION_MODE
            | QUNS_QUIET_TIME
            | QUNS_RUNNING_D3D_FULL_SCREEN => NotificationAvailability::Suppressed,
            _ => NotificationAvailability::Unavailable,
        }
    }

    /// Window owns this shell registration; drop before destroying the HWND.
    /// !Send/!Sync keeps menu message handling on the HWND's owning UI thread.
    pub struct TrayIcon {
        window: HWND,
        icon: HICON,
        owned_icon: bool,
        installed: Cell<bool>,
        _thread: PhantomData<Rc<()>>,
    }
    impl TrayIcon {
        /// # Safety
        /// HWND must be live and owned by this UI thread until the tray object is dropped.
        pub unsafe fn install(window: HWND) -> Result<Self, Error> {
            let dpi = unsafe { windows_sys::Win32::UI::HiDpi::GetDpiForWindow(window) }.max(96);
            if let Some(source) = crate::app_icon::Icon::load(dpi, true) {
                return unsafe { Self::install_with_icon(window, source.handle()) };
            }
            // SAFETY: null module + stock icon pointer is a documented shared resource.
            let icon = unsafe { LoadIconW(null_mut(), IDI_APPLICATION) };
            Self::install_owned(window, icon, false)
        }
        /// # Safety
        /// Same HWND contract as install; source_icon must be a valid HICON during this call.
        pub unsafe fn install_with_icon(window: HWND, source_icon: HICON) -> Result<Self, Error> {
            if source_icon.is_null() {
                return unsafe { Self::install(window) };
            }
            // SAFETY: valid borrowed icon; the copy is released with DestroyIcon.
            let icon = unsafe { CopyIcon(source_icon) };
            Self::install_owned(window, icon, true)
        }
        fn install_owned(window: HWND, icon: HICON, owned_icon: bool) -> Result<Self, Error> {
            let tray = Self {
                window,
                icon,
                owned_icon,
                installed: Cell::new(false),
                _thread: PhantomData,
            };
            if icon.is_null() || window.is_null() || unsafe { IsWindow(window) } == 0 {
                return Err(Error::TrayUnavailable);
            }
            tray.reattach()?;
            Ok(tray)
        }
        fn data(&self) -> NOTIFYICONDATAW {
            NOTIFYICONDATAW {
                cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.window,
                uID: u32::from(ICON_ID),
                ..Default::default()
            }
        }
        pub fn is_installed(&self) -> bool {
            self.installed.get()
        }
        /// Re-register after Explorer restarts. If this fails while hidden,
        /// the window owner must show the normal window as a fallback.
        pub fn reattach(&self) -> Result<(), Error> {
            let mut d = self.data();
            d.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP;
            d.uCallbackMessage = TRAY_CALLBACK_MESSAGE;
            d.hIcon = self.icon;
            d.szTip = shell_text("RE-TeleDrive");
            // SAFETY: immutable pointer to a live correctly sized Win32 data structure.
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } == 0
                && unsafe { Shell_NotifyIconW(NIM_ADD, &d) } == 0
            {
                self.installed.set(false);
                return Err(Error::TrayUnavailable);
            }
            d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            if unsafe { Shell_NotifyIconW(NIM_SETVERSION, &d) } == 0 {
                unsafe { Shell_NotifyIconW(NIM_DELETE, &d) };
                self.installed.set(false);
                return Err(Error::TrayUnavailable);
            }
            self.installed.set(true);
            Ok(())
        }
        /// Decode only WM_APP callback traffic intended for this version-4 icon.
        pub fn event(&self, wparam: WPARAM, lparam: LPARAM) -> Option<TrayEvent> {
            if !self.is_installed() {
                return None;
            }
            callback_event(wparam, lparam, ICON_ID)
        }
        /// Restore the normal window after a deliberate tray click.
        pub fn show_window(&self) {
            // SAFETY: HWND lifetime belongs to the window owner.
            unsafe {
                ShowWindow(self.window, SW_RESTORE);
                SetForegroundWindow(self.window);
            }
        }
        /// TrackPopupMenuEx runs a nested message loop: don't keep a mutable
        /// window-state borrow across this call. Owner handles the final Exit.
        pub fn popup_menu(
            &self,
            x: i32,
            y: i32,
            show_label: &str,
            exit_label: &str,
        ) -> Result<Option<TrayAction>, Error> {
            let (x, y) = if x == -1 && y == -1 {
                self.menu_location()?
            } else {
                (x, y)
            };
            let show = shell_text::<96>(show_label);
            let exit = shell_text::<96>(exit_label);
            if show[0] == 0 || exit[0] == 0 || !self.is_installed() {
                return Err(Error::TrayMenuUnavailable);
            }
            // SAFETY: use our owned HMENU; labels are NUL-terminated during the calls.
            let menu = TrayMenu(unsafe { CreatePopupMenu() });
            if menu.0.is_null()
                || unsafe { AppendMenuW(menu.0, MF_STRING, MENU_SHOW, show.as_ptr()) } == 0
                || unsafe { AppendMenuW(menu.0, MF_STRING, MENU_EXIT, exit.as_ptr()) } == 0
            {
                return Err(Error::TrayMenuUnavailable);
            }
            unsafe {
                SetForegroundWindow(self.window);
                let picked = TrackPopupMenuEx(
                    menu.0,
                    TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                    x,
                    y,
                    self.window,
                    null(),
                );
                // The documented WM_NULL post lets the tray menu dismiss cleanly.
                PostMessageW(self.window, WM_NULL, 0, 0);
                Ok(match picked as usize {
                    MENU_SHOW => Some(TrayAction::Show),
                    MENU_EXIT => Some(TrayAction::Exit),
                    _ => None,
                })
            }
        }
        fn menu_location(&self) -> Result<(i32, i32), Error> {
            let mut r: RECT = unsafe { std::mem::zeroed() };
            let id = NOTIFYICONIDENTIFIER {
                cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: self.window,
                uID: u32::from(ICON_ID),
                ..unsafe { std::mem::zeroed() }
            };
            // SAFETY: immutable identifier and initialized rect out parameter.
            if unsafe { Shell_NotifyIconGetRect(&id, &mut r) } >= 0 {
                return Ok((r.left, r.top));
            }
            let mut p: POINT = unsafe { std::mem::zeroed() };
            if unsafe { GetCursorPos(&mut p) } == 0 {
                Err(Error::TrayMenuUnavailable)
            } else {
                Ok((p.x, p.y))
            }
        }
        /// Submit a short native shell notification. Sensitive text (file name,
        /// credentials, private paths) belongs in the app, not a lock screen.
        pub fn notify(
            &self,
            title: &str,
            body: &str,
            kind: NotificationKind,
        ) -> Result<NotificationOutcome, Error> {
            if !self.is_installed() {
                return Ok(NotificationOutcome::Unavailable);
            }
            match notification_status() {
                NotificationAvailability::Available => {}
                NotificationAvailability::Suppressed => return Ok(NotificationOutcome::Suppressed),
                NotificationAvailability::Unavailable => {
                    return Ok(NotificationOutcome::Unavailable);
                }
            }
            let mut d = self.data();
            d.uFlags = NIF_INFO | NIF_REALTIME;
            d.szInfoTitle = shell_text(title);
            d.szInfo = shell_text(body);
            if d.szInfoTitle[0] == 0 || d.szInfo[0] == 0 {
                return Err(Error::InvalidNotification);
            }
            d.dwInfoFlags = NIIF_NOSOUND
                | NIIF_RESPECT_QUIET_TIME
                | match kind {
                    NotificationKind::Information | NotificationKind::Success => NIIF_INFO,
                    NotificationKind::Warning => NIIF_WARNING,
                    NotificationKind::Error => NIIF_ERROR,
                };
            // Do not set delivery timeout, drop queues, or try to bypass OS quiet mode.
            if unsafe { Shell_NotifyIconW(NIM_MODIFY, &d) } == 0 {
                Ok(NotificationOutcome::Unavailable)
            } else {
                Ok(NotificationOutcome::Submitted)
            }
        }
    }
    impl Drop for TrayIcon {
        fn drop(&mut self) {
            if self.installed.replace(false) {
                unsafe { Shell_NotifyIconW(NIM_DELETE, &self.data()) };
            }
            if self.owned_icon && !self.icon.is_null() {
                unsafe { DestroyIcon(self.icon) };
            }
        }
    }
    struct TrayMenu(HMENU);
    impl Drop for TrayMenu {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { DestroyMenu(self.0) };
            }
        }
    }

    fn callback_event(wparam: WPARAM, lparam: LPARAM, expected_id: u16) -> Option<TrayEvent> {
        if ((lparam as u32) >> 16) as u16 != expected_id {
            return None;
        }
        let event = lparam as u32 & 0xffff;
        match event {
            NIN_SELECT | KEYBOARD_SELECT | WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => {
                Some(TrayEvent::Show)
            }
            WM_CONTEXTMENU => Some(TrayEvent::ContextMenu {
                x: wparam as u16 as i16 as i32,
                y: (wparam >> 16) as u16 as i16 as i32,
            }),
            NIN_BALLOONSHOW => Some(TrayEvent::NotificationShown),
            NIN_BALLOONHIDE | NIN_BALLOONTIMEOUT => Some(TrayEvent::NotificationClosed),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn callback_checks_identity_and_signed_screen_position() {
            let event = |id: u16, code: u32| ((u32::from(id) << 16) | code) as LPARAM;
            let pt = (u32::from((-12i16) as u16) | (233u32 << 16)) as WPARAM;
            assert_eq!(
                callback_event(pt, event(ICON_ID, WM_CONTEXTMENU), ICON_ID),
                Some(TrayEvent::ContextMenu { x: -12, y: 233 })
            );
            assert_eq!(
                callback_event(0, event(ICON_ID, KEYBOARD_SELECT), ICON_ID),
                Some(TrayEvent::Show)
            );
            assert_eq!(
                callback_event(0, event(ICON_ID + 1, NIN_SELECT), ICON_ID),
                None
            );
        }
    }
}
#[cfg(windows)]
pub use windows::*;

#[cfg(test)]
mod tests {
    use super::*;
    fn utf(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }
    #[test]
    fn commands_quote_exactly_one_safe_executable_and_fixed_flags() {
        let path = utf(r"\\?\C:\Apps\Мой диск\RE-TeleDrive.EXE");
        let a = run_command(&path, LaunchMode::Offline).unwrap();
        let b = run_command(&path, LaunchMode::TelegramReadOnly).unwrap();
        assert_eq!(
            String::from_utf16(&a).unwrap(),
            "\"C:\\Apps\\Мой диск\\RE-TeleDrive.EXE\" --offline --autostart\0"
        );
        assert_eq!(
            String::from_utf16(&b).unwrap(),
            "\"C:\\Apps\\Мой диск\\RE-TeleDrive.EXE\" --telegram --autostart\0"
        );
        for bad in [
            r"tool.exe",
            r"\\server\share\tool.exe",
            r"C:\x\tool.exe:stream",
            r"C:\new\..\tool.exe",
            r"C:\%APPDATA%\tool.exe",
            r#"C:\test" --bad.exe"#,
        ] {
            assert_eq!(
                run_command(&utf(bad), LaunchMode::Offline),
                Err(Error::ExecutableNotLocal)
            );
        }
        let long = format!(r"C:\{}\test.exe", "a".repeat(MAX_RUN_UNITS));
        assert_eq!(
            run_command(&utf(&long), LaunchMode::Offline),
            Err(Error::StartupCommandTooLong)
        );
    }
    #[test]
    fn foreign_entry_is_never_classified_as_our_value() {
        let exe = utf(r"C:\Apps\RE-TeleDrive.exe");
        let a = run_command(&exe, LaunchMode::Offline).unwrap();
        let b = run_command(&exe, LaunchMode::TelegramReadOnly).unwrap();
        let prior_a = startup_command(&exe, LaunchMode::Offline, false).unwrap();
        let prior_b = startup_command(&exe, LaunchMode::TelegramReadOnly, false).unwrap();
        let status = |k, x: &[u16]| {
            identify_value(k, x, [Some(&a), Some(&prior_a)], [Some(&b), Some(&prior_b)])
        };
        assert_eq!(
            status(REG_SZ_TYPE, &prior_a),
            AutostartState::Registered(LaunchMode::Offline)
        );
        assert_eq!(
            String::from_utf16(&prior_a).unwrap(),
            "\"C:\\Apps\\RE-TeleDrive.exe\" --autostart\0"
        );
        assert_eq!(
            status(REG_SZ_TYPE, &prior_b),
            AutostartState::Registered(LaunchMode::TelegramReadOnly)
        );
        assert_eq!(
            status(REG_SZ_TYPE, &a),
            AutostartState::Registered(LaunchMode::Offline)
        );
        assert_eq!(
            status(REG_SZ_TYPE, &b),
            AutostartState::Registered(LaunchMode::TelegramReadOnly)
        );
        assert_eq!(status(2, &a), AutostartState::ForeignEntry);
        assert_eq!(
            status(REG_SZ_TYPE, &a[..a.len() - 1]),
            AutostartState::ForeignEntry
        );
        assert_eq!(
            status(
                REG_SZ_TYPE,
                &utf("\"C:\\Apps\\RE-TeleDrive.exe\" --telegram --allow-remote-write\0")
            ),
            AutostartState::ForeignEntry
        );
        assert_eq!(
            status(REG_SZ_TYPE, &utf("\"D:\\Apps\\RE-TeleDrive.exe\"\0")),
            AutostartState::ForeignEntry
        );
        assert_eq!(
            status(REG_SZ_TYPE, &utf("\"C:\\Apps\\RE-TeleDrive.exe\"\0")),
            AutostartState::ForeignEntry,
            "with no explicit marker, don't silently adopt the new manual default"
        );
    }
    #[test]
    fn shell_buffers_are_nul_terminated_and_do_not_split_surrogates() {
        assert_eq!(
            String::from_utf16(&shell_text::<5>("abc💾")).unwrap(),
            "abc\0\0"
        );
        assert_eq!(
            String::from_utf16(&shell_text::<5>("a💾z")).unwrap(),
            "a💾z\0"
        );
        assert_eq!(
            String::from_utf16(&shell_text::<5>("a\0b")).unwrap(),
            "a b\0\0"
        );
    }
    #[test]
    fn startup_and_notification_policy_do_not_hide_or_override_os_flags() {
        assert_eq!(
            startup_visibility(true, false, false),
            InitialVisibility::Window
        );
        assert_eq!(
            startup_visibility(true, true, true),
            InitialVisibility::Window
        );
        assert_eq!(
            startup_visibility(true, true, false),
            InitialVisibility::Tray
        );
        assert_eq!(
            startup_visibility(false, true, false),
            InitialVisibility::Window
        );
        assert!(!should_notify(false, false, true, false));
        assert!(!should_notify(true, true, false, false));
        assert!(should_notify(true, true, true, false));
        assert!(should_notify(false, true, false, true));
    }
}
