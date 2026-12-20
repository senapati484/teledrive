#[path = "window_chrome.rs"]
mod chrome;
pub(super) use chrome::{apply_window_border, apply_window_chrome};

use super::*;
use crate::{
    desktop_platform::{
        self, InitialVisibility, NotificationKind, TrayAction, TrayEvent, TrayIcon,
    },
    state::TransferNotice,
};

/// Provenance comes from the explicit launcher/CLI contract, not from the
/// mere existence of a Run registry entry or from the user's current prefs.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum StartupIntent {
    #[default]
    Manual,
    Autostart,
}

#[derive(Default)]
pub(super) struct DesktopState {
    pub tray: Option<TrayIcon>,
    startup_intent: StartupIntent,
    startup_decided: bool,
    pub taskbar_created: Option<u32>,
    last_notice: u64,
    icons: Option<crate::app_icon::WindowIcons>,
    icon_dpi: u32,
}

impl DesktopState {
    /// Set once on the ordinary entry point, before creating the main HWND.
    pub(super) fn set_startup_intent(&mut self, intent: StartupIntent) {
        self.startup_intent = intent;
    }

    pub(super) fn startup_decided(&self) -> bool {
        self.startup_decided
    }

    pub(super) unsafe fn set_app_icon(&mut self, h: HWND, dpi: u32) {
        if self.icon_dpi == dpi {
            return;
        }
        self.icon_dpi = dpi;
        if let Some(icons) = crate::app_icon::WindowIcons::load(dpi) {
            icons.apply(h);
            self.icons = Some(icons);
        }
    }
    pub(super) unsafe fn verifies_app_icon(&self, h: HWND, dpi: u32) -> bool {
        self.icons
            .as_ref()
            .is_some_and(|icons| icons.verify_window(h, dpi))
    }
}

impl State {
    pub(super) fn transfer_notice(&mut self, h: HWND) {
        let snap = self.ctl.snapshot();
        let Some((seq, notice)) = snap.transfer_notice else {
            return;
        };
        if seq <= self.desktop.last_notice {
            return;
        }
        self.desktop.last_notice = seq;
        if self.smoke
            || !desktop_platform::should_notify(
                snap.desktop.notifications_enabled,
                snap.desktop.notifications_background_only,
                unsafe { GetForegroundWindow() } != h,
                false,
            )
        {
            return;
        }
        if let Some(tray) = &self.desktop.tray {
            let text = match notice {
                TransferNotice::Uploaded => {
                    snap.language.text("Upload complete", "Загрузка завершена")
                }
                TransferNotice::Downloaded => snap
                    .language
                    .text("Download complete", "Скачивание завершено"),
            };
            let _ = tray.notify("RE-TeleDrive", text, NotificationKind::Success);
        }
    }
}

/// None means only an explicit background-capable launch is still waiting
/// briefly for the profile to confirm whether hiding is safe.
pub(super) fn choose_startup_visibility(
    intent: StartupIntent,
    tray_ready: bool,
    auth: Auth,
    profile_ready: bool,
    start_minimized: bool,
    elapsed: Duration,
) -> Option<InitialVisibility> {
    if intent == StartupIntent::Manual || !tray_ready {
        return Some(InitialVisibility::Window);
    }
    if auth == Auth::Starting && elapsed < Duration::from_millis(900) {
        return None;
    }
    // A tray icon must not hide a missing account, unavailable profile or
    // unfinished startup. On any such failure show the native recovery UI.
    Some(desktop_platform::startup_visibility(
        start_minimized,
        tray_ready,
        auth != Auth::Ready || !profile_ready,
    ))
}

pub(super) unsafe fn show_startup_window(h: HWND) {
    unsafe {
        ShowWindow(h, SW_SHOWNORMAL);
        // Shell/STARTUPINFO may override the first ShowWindow in a process.
        // Correct only that initial decision; never fight a later user
        // minimize or the ordinary tray menu.
        if IsWindow(h) != 0 && (IsIconic(h) != 0 || IsWindowVisible(h) == 0) {
            ShowWindow(h, SW_RESTORE);
        }
        if IsWindow(h) != 0 && IsWindowVisible(h) != 0 && IsIconic(h) == 0 {
            UpdateWindow(h);
        }
    }
}

pub(super) unsafe fn initial_visibility(h: HWND, data: &WindowData) {
    let mode = {
        let Ok(mut state) = data.state.try_borrow_mut() else {
            return;
        };
        let dpi = state.depth;
        state.desktop.set_app_icon(h, dpi);
        if state.smoke || state.desktop.startup_decided() || state.closing {
            return;
        }
        let s = state.ctl.snapshot();
        let tray_ready = state
            .desktop
            .tray
            .as_ref()
            .is_some_and(TrayIcon::is_installed);
        let Some(visibility) = choose_startup_visibility(
            state.desktop.startup_intent,
            tray_ready,
            s.auth,
            s.ready && s.catalog_loaded,
            s.desktop.start_minimized,
            state.start.elapsed(),
        ) else {
            return;
        };
        // Drop the State borrow before ShowWindow can synchronously
        // reenter WM_SHOWWINDOW/WM_SIZE. Decide only once per process.
        state.desktop.startup_decided = true;
        visibility
    };
    if mode == InitialVisibility::Window {
        unsafe { show_startup_window(h) };
    }
}

pub(super) unsafe fn handle_tray(h: HWND, data: &WindowData, w: WPARAM, l: LPARAM) {
    let found = data.state.try_borrow().ok().and_then(|state| {
        state
            .desktop
            .tray
            .as_ref()
            .and_then(|tray| tray.event(w, l))
            .map(|event| (event, state.ctl.snapshot().language))
    });
    match found {
        Some((TrayEvent::Show, _)) => {
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
        Some((TrayEvent::ContextMenu { x, y }, lang)) => {
            // TrackPopupMenu runs a nested message loop. Do not hold State
            // while native window/paint messages are dispatched.
            let tray = data
                .state
                .try_borrow_mut()
                .ok()
                .and_then(|mut s| s.desktop.tray.take());
            if let Some(tray) = tray {
                let result = tray.popup_menu(
                    x,
                    y,
                    lang.text("Show", "Показать"),
                    lang.text("Exit", "Выход"),
                );
                if IsWindow(h) != 0 {
                    if let Ok(mut s) = data.state.try_borrow_mut() {
                        s.desktop.tray = Some(tray);
                    }
                    match result {
                        Ok(Some(TrayAction::Show)) => {
                            ShowWindow(h, SW_RESTORE);
                            SetForegroundWindow(h);
                        }
                        Ok(Some(TrayAction::Exit)) => {
                            crate::window_lifecycle::record(crate::window_lifecycle::Event::TrayExit);
                            PostMessageW(h, WM_CLOSE, 0, 0);
                        }
                        _ => {}
                    }
                }
            }
        }
        _ => {}
    }
}
