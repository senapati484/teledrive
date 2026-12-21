//! Win32 message pump, native controls/dialogs, and capability-gated user commands.
#![allow(unsafe_op_in_unsafe_fn)] // Win32 FFI is confined to this module; callback data is UI-thread owned.
#[path = "window_brand_startup_smoke.rs"]
mod brand_startup_smoke;
#[cfg(test)]
#[path = "window_create_consent_smoke.rs"]
mod create_consent_smoke;
#[path = "window_create_smoke.rs"]
mod create_smoke;
#[path = "window_desktop.rs"]
mod desktop_host;
#[path = "window_drive_popup.rs"]
mod drive_popup;
#[path = "window_drive_scroll_smoke.rs"]
mod drive_scroll_smoke;
#[path = "window_edit_keys.rs"]
pub(crate) mod edit_keys;
#[path = "window_file_actions.rs"]
mod file_actions;
#[path = "window_frame_clock.rs"]
mod frame_clock;
#[path = "window_frame_diagnostics.rs"]
mod frame_diagnostics;
#[path = "window_inactive_backdrop.rs"]
mod inactive_backdrop;
#[path = "window_lock.rs"]
mod lock_host;
#[path = "window_multiselect_smoke.rs"]
mod multiselect_smoke;
#[path = "window_new_folder_dialog.rs"]
mod new_folder_form;
#[path = "window_preview_dialog.rs"]
mod preview_dialog;
#[path = "window_proxy_dialog.rs"]
mod proxy_dialog;
#[path = "window_motion.rs"]
mod scroll_host;
#[path = "window_search_host.rs"]
mod search_host;
#[path = "window_search_suggestions.rs"]
mod search_popup;
#[path = "window_search_smoke.rs"]
mod search_smoke;
#[path = "window_selection_logic.rs"]
mod selection_logic;
#[path = "window_settings.rs"]
mod settings_host;
#[path = "window_settings_scroll_perf_smoke.rs"]
mod settings_scroll_perf_smoke;
#[path = "window_settings_smoke.rs"]
mod settings_smoke;
#[path = "window_tab_latency_smoke.rs"]
mod tab_latency_smoke;
#[path = "window_welcome_host.rs"]
mod welcome_host;
#[path = "window_welcome_language_menu.rs"]
mod welcome_language_menu;
#[path = "window_welcome_smoke.rs"]
mod welcome_smoke;
#[path = "window_file_info_dialog.rs"]
mod window_file_info_dialog;
#[path = "window_logout_dialog.rs"]
mod window_logout_dialog;
#[path = "window_modal_dialog_shell.rs"]
mod window_modal_dialog_shell;
#[path = "window_welcome.rs"]
mod window_welcome;
#[path = "window_write_consent.rs"]
mod window_write_consent;

use crate::{
    controller::Controller,
    icons::Icon,
    paint::{self, Hit, Layout, Rect},
    state::{Action, Auth, DateRange, Language, Scope, SizeRange, Snapshot, Theme},
    theme::{Palette, wide},
    window_search::{SEARCH_EDIT_CHANGED, SearchEditColors, SuggestionState},
};
use drive_popup::{PopupKind, PopupRow};
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    io::Write,
    os::windows::ffi::OsStringExt,
    path::PathBuf,
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HMODULE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::Dialogs::*,
        Controls::{EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETSEL, WM_MOUSELEAVE},
        HiDpi::{
            DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
            SetProcessDpiAwarenessContext,
        },
        Input::KeyboardAndMouse::{
            EnableWindow, GetCapture, GetFocus, GetKeyState, IsWindowEnabled, ReleaseCapture,
            SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_BACK, VK_CONTROL,
            VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F2, VK_F5, VK_F10, VK_HOME, VK_LEFT, VK_NEXT,
            VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};
const PULSE: usize = 1;
const MOTION_TIMER: usize = 2;
const GEOMETRY: u32 = WM_APP + 1;
const PREVIEW: u32 = WM_APP + 2;
const SHOW_DRIVE_MODAL: u32 = WM_APP + 0x70;
const PRIVACY_SHIELD_SYNC: u32 = WM_APP + 0x71;
const PRIVACY_SHIELD_TIMER: usize = 0x5254_5348;

enum DriveModal {
    NewFolder(crate::controller::FolderCreateTarget),
    Info(re_teledrive_native::file_info_model::FileInfo),
    Logout,
    WriteNotice(crate::state::NativeWriteNotice),
}
const SEARCH_SYNC: u32 = WM_APP + 0x6b;
const FRAME_TICK: u32 = WM_APP + 0x6c;

/// Geometry notifications can arrive synchronously inside native sizing, a
/// popup or an owned control update. Record them without borrowing app state.
struct WindowData {
    state: RefCell<State>,
    search: Rc<SearchEditColors>,
    welcome_edit: Rc<welcome_host::WelcomeEditColors>,
    clock: Rc<frame_clock::FrameClock>,
    actor_wake: Option<frame_clock::ActorWake>,
    settings_back_buffer: RefCell<crate::motion_surface::MotionBackBuffer>,
    settings_retirement_pending: Cell<bool>,
    settings_warm_deferred: Cell<bool>,
    geometry_pending: Cell<bool>,
    geometry_posted: Cell<bool>,
    paint_deferred: Cell<bool>,
    dpi_rect: Cell<Option<RECT>>,
    search_pending: Cell<bool>,
    search_posted: Cell<bool>,
    search_pill_dirty: Cell<bool>,
    saw_activation: Cell<bool>,
    external_deactivation: Cell<bool>,
}
impl WindowData {
    fn new(mut state: State) -> Self {
        // Explicitly keep the previous 75ms polling behavior only as the
        // baseline in the isolated dual-mode HWND trial.
        let polling_baseline = state.smoke
            && std::env::var_os("RE_TELEDRIVE_TAB_LATENCY_SYNTHETIC")
                .is_some_and(|v| v == "polling");
        let actor_wake = (!polling_baseline)
            .then(frame_clock::ActorWake::new)
            .flatten();
        state.mailbox_event_active = actor_wake.is_some();
        state
            .ctl
            .set_mailbox_wake(actor_wake.as_ref().map(frame_clock::ActorWake::callback));
        Self {
            search: Rc::clone(&state.search_edit),
            welcome_edit: state.welcome.edit_colors(),
            clock: Rc::clone(&state.frame_clock),
            actor_wake,
            settings_back_buffer: RefCell::default(),
            settings_retirement_pending: Cell::new(false),
            settings_warm_deferred: Cell::new(false),
            state: RefCell::new(state),
            geometry_pending: Cell::new(false),
            geometry_posted: Cell::new(false),
            paint_deferred: Cell::new(false),
            dpi_rect: Cell::new(None),
            search_pending: Cell::new(false),
            search_posted: Cell::new(false),
            search_pill_dirty: Cell::new(false),
            saw_activation: Cell::new(false),
            external_deactivation: Cell::new(false),
        }
    }
    fn queue_geometry(&self, h: HWND) {
        self.geometry_pending.set(true);
        self.flush(h);
    }
    fn queue_search(&self, h: HWND) {
        self.search_pending.set(true);
        self.flush(h);
    }
    fn queue_settings_retirement(&self, h: HWND) {
        self.settings_retirement_pending.set(true);
        paint::retire_table_row_surfaces();
        self.flush(h);
    }
    fn flush(&self, h: HWND) {
        // A nested menu can dispatch a posted notification while a caller
        // legitimately owns State. Retry when that caller actually releases
        // the borrow, not immediately in the nested message pump.
        if self.state.try_borrow().is_err() {
            return;
        }
        if self.settings_retirement_pending.get()
            && let Ok(mut state) = self.state.try_borrow_mut()
            && let Ok(mut buffer) = self.settings_back_buffer.try_borrow_mut()
        {
            self.settings_retirement_pending.set(false);
            buffer.clear();
            unsafe { state.settings_warm_disarm(h) };
            state.retire_settings_rasters();
        }
        if self.settings_warm_deferred.get()
            && let Ok(mut state) = self.state.try_borrow_mut()
        {
            self.settings_warm_deferred.set(false);
            unsafe {
                state.settings_warm_disarm(h);
                state.settings_warm_after_paint(h);
            }
        }
        unsafe {
            if self.geometry_pending.get()
                && !self.geometry_posted.get()
                && PostMessageW(h, GEOMETRY, 0, 0) != 0
            {
                self.geometry_posted.set(true);
            }
            if self.paint_deferred.replace(false) {
                InvalidateRect(h, null(), 0);
            }
            if self.search_pending.get()
                && !self.search_posted.get()
                && PostMessageW(h, SEARCH_SYNC, 0, 0) != 0
            {
                self.search_posted.set(true);
            }
        }
    }
}

struct FlushAfterState<'a>(&'a WindowData, HWND);
impl Drop for FlushAfterState<'_> {
    fn drop(&mut self) {
        self.0.flush(self.1);
    }
}

unsafe fn child_rect(owner: HWND, child: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    if child.is_null() || GetWindowRect(child, &mut r) == 0 {
        return None;
    }
    let mut first = POINT {
        x: r.left,
        y: r.top,
    };
    let mut last = POINT {
        x: r.right,
        y: r.bottom,
    };
    if ScreenToClient(owner, &mut first) == 0 || ScreenToClient(owner, &mut last) == 0 {
        return None;
    }
    Some(Rect::new(
        first.x,
        first.y,
        last.x - first.x,
        last.y - first.y,
    ))
}

fn client_motion_policy() -> crate::motion::Policy {
    let mut enabled = 1i32;
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut enabled as *mut i32).cast(),
            0,
        )
    };
    crate::motion::Policy::from_client_animations(ok != 0 && enabled != 0)
}

fn effective_dpi(h: HWND, fallback: u32) -> u32 {
    let dpi = unsafe { GetDpiForWindow(h) };
    if dpi == 0 { fallback } else { dpi }
}

unsafe fn apply_geometry(h: HWND, data: &WindowData) {
    data.geometry_posted.set(false);
    if !data.geometry_pending.get() || data.state.try_borrow().is_err() {
        return;
    }
    let _after = FlushAfterState(data, h);
    data.geometry_pending.set(false);
    if let Some(r) = data.dpi_rect.take() {
        // SetWindowPos may deliver WM_WINDOWPOSCHANGED/WM_SIZE in this call;
        // the new rectangle is already copied out of WM_DPICHANGED's lParam.
        SetWindowPos(
            h,
            null_mut(),
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    let Ok(mut s) = data.state.try_borrow_mut() else {
        data.geometry_pending.set(true);
        return;
    };
    let dpi = effective_dpi(h, s.depth);
    let font_changed = dpi != s.font_dpi;
    s.depth = dpi;
    s.hover = Hit::Nothing;
    s.ignore_release = false;
    s.search_suggestions.cancel_press();
    s.suggestion_hover = None;
    let l = s.layout(h);
    if l.client.w > 0 && l.client.h > 0 && IsIconic(h) == 0 {
        s.edit_layout(h, font_changed);
        s.update_content_motion(h);
        s.geometry_seq = s.geometry_seq.saturating_add(1);
        s.invalidate(h);
    }
}

struct State {
    ctl: Controller,
    welcome: welcome_host::WelcomeUi,
    welcome_landing: bool,
    mode_navigation: bool,
    settings: settings_host::SettingsUi,
    desktop: desktop_host::DesktopState,
    edit: HWND,
    depth: u32,
    font: HFONT,
    font_dpi: u32,
    search_edit: Rc<SearchEditColors>,
    frame_clock: Rc<frame_clock::FrameClock>,
    search_suggestions: SuggestionState,
    suggestion_freshness: Option<search_host::Freshness>,
    suggestion_wait: Option<(u64, Instant)>,
    suggestion_timer: bool,
    suggestion_animating: bool,
    suggestion_hover: Option<usize>,
    suggestion_capture: bool,
    suggestion_last_click: Option<(Instant, POINT)>,
    colors: Palette,
    theme: Theme,
    scroll: i32,
    content_motion: scroll_host::ContentMotion,
    hover: Hit,
    mounted_drive: bool,
    motion: Option<crate::motion::Transition>,
    paint_seq: u64,
    geometry_seq: u64,
    last_full_paint: Option<PaintEvidence>,
    smoke_pending: Option<SmokePending>,
    smoke_results: Vec<SmokeStep>,
    smoke_error: Option<String>,
    smoke_offline_ready: bool,
    smoke_settings: settings_smoke::SettingsSmoke,
    smoke_search: search_smoke::SearchSmoke,
    smoke_create: create_smoke::CreateSmoke,
    smoke_multiselect: multiselect_smoke::MultiselectSmoke,
    smoke_multiselect_only: bool,
    smoke_drive_scroll: drive_scroll_smoke::DriveScrollSmoke,
    smoke_scroll_vblank_start: Option<u64>,
    smoke_visual_done: bool,
    brand_startup_pending: bool,
    brand_startup_presented: bool,
    welcome_probe_pending: bool,
    login_probe_pending: bool,
    login_probe_motion: Option<crate::motion::Policy>,
    login_probe_paint: Option<welcome_smoke::LoginPaint>,
    welcome_probe_landing_presented: bool,
    welcome_probe_last_paint: Option<(Rect, Rect, bool, bool)>,
    welcome_probe_drive_presented: bool,
    smoke_tab_latency: tab_latency_smoke::TabLatencySmoke,
    smoke_tabs_only: bool,
    smoke_settings_scroll_only: bool,
    smoke_settings_cold: bool,
    smoke_settings_scroll_perf: settings_scroll_perf_smoke::SettingsScrollPerfSmoke,
    mailbox_event_active: bool,
    scroll_caches_enabled: bool,
    frame_diagnostics: Option<frame_diagnostics::FrameDiagnostics>,
    smoke_drive_only: bool,
    smoke_create_enabled: bool,
    ignore_release: bool,
    filter_grab: Option<Hit>,
    bulk_press: Option<(Hit, Vec<String>)>,
    smoke: bool,
    start: Instant,
    confirmed_smoke: bool,
    closing: bool,
    error: String,
    shown_preview: bool,
    drive_modal: Option<DriveModal>,
    info_serial: u64,
    awaiting_info: Option<(String, u64)>,
    shown_write_notice: Option<u64>,
    worker_stop_reported: bool,
    inactive_backdrop: Option<inactive_backdrop::InactiveBackdrop>,
    privacy_since: Option<Instant>,
    profile: PathBuf,
    policy: crate::app_lock::Policy,
    locked: bool,
    unlock_failed: bool,
    last_input: Instant,
    covered_focus: HWND,
    ready_at: Option<Instant>,
}
impl State {
    fn new(ctl: Controller, smoke: bool) -> Self {
        let theme = ctl.snapshot().theme;
        let colors = Palette::for_theme(theme);
        let search_edit = Rc::new(SearchEditColors::new());
        search_edit.set_palette(colors);
        Self {
            ctl,
            welcome: welcome_host::WelcomeUi::default(),
            welcome_landing: false,
            mode_navigation: false,
            settings: settings_host::SettingsUi::default(),
            desktop: desktop_host::DesktopState::default(),
            edit: null_mut(),
            depth: 96,
            font: null_mut(),
            font_dpi: 0,
            search_edit,
            frame_clock: Rc::new(frame_clock::FrameClock::new()),
            search_suggestions: SuggestionState::default(),
            suggestion_freshness: None,
            suggestion_wait: None,
            suggestion_timer: false,
            suggestion_animating: false,
            suggestion_hover: None,
            suggestion_capture: false,
            suggestion_last_click: None,
            colors,
            theme,
            scroll: 0,
            content_motion: scroll_host::ContentMotion::default(),
            hover: Hit::Nothing,
            mounted_drive: false,
            motion: None,
            paint_seq: 0,
            geometry_seq: 0,
            last_full_paint: None,
            smoke_pending: None,
            smoke_results: Vec::new(),
            smoke_error: None,
            smoke_offline_ready: false,
            smoke_settings: settings_smoke::SettingsSmoke::default(),
            smoke_search: search_smoke::SearchSmoke::default(),
            smoke_create: create_smoke::CreateSmoke::default(),
            smoke_multiselect: multiselect_smoke::MultiselectSmoke::default(),
            smoke_multiselect_only: smoke && multiselect_smoke::enabled(),
            smoke_drive_scroll: drive_scroll_smoke::DriveScrollSmoke::default(),
            smoke_scroll_vblank_start: None,
            smoke_visual_done: false,
            brand_startup_pending: false,
            brand_startup_presented: false,
            welcome_probe_pending: false,
            login_probe_pending: false,
            login_probe_motion: None,
            login_probe_paint: None,
            welcome_probe_landing_presented: false,
            welcome_probe_last_paint: None,
            welcome_probe_drive_presented: false,
            smoke_tab_latency: tab_latency_smoke::TabLatencySmoke::default(),
            smoke_tabs_only: smoke && tab_latency_smoke::fixture_enabled(),
            smoke_settings_scroll_only: smoke && settings_scroll_perf_smoke::fixture_enabled(),
            smoke_settings_cold: smoke
                && settings_scroll_perf_smoke::fixture_enabled()
                && std::env::var_os("RE_TELEDRIVE_SETTINGS_COLD_SYNTHETIC")
                    .is_some_and(|v| v == "1"),
            smoke_settings_scroll_perf:
                settings_scroll_perf_smoke::SettingsScrollPerfSmoke::default(),
            mailbox_event_active: false,
            scroll_caches_enabled: !(smoke
                && std::env::var_os("RE_TELEDRIVE_SCROLL_CACHE_REFERENCE")
                    .is_some_and(|v| v == "1")),
            frame_diagnostics: None,
            smoke_drive_only: smoke
                && std::env::var_os("RE_TELEDRIVE_DRIVE_SCROLL_SYNTHETIC")
                    .is_some_and(|v| v == "1"),
            smoke_create_enabled: smoke
                && std::env::var_os("RE_TELEDRIVE_CREATE_SYNTHETIC").is_some_and(|v| v == "1"),
            ignore_release: false,
            filter_grab: None,
            bulk_press: None,
            smoke,
            start: Instant::now(),
            confirmed_smoke: false,
            closing: false,
            error: String::new(),
            shown_preview: false,
            drive_modal: None,
            info_serial: 0,
            awaiting_info: None,
            shown_write_notice: None,
            worker_stop_reported: false,
            inactive_backdrop: None,
            privacy_since: None,
            profile: PathBuf::new(),
            policy: crate::app_lock::Policy::default(),
            locked: false,
            unlock_failed: false,
            last_input: Instant::now(),
            covered_focus: null_mut(),
            ready_at: None,
        }
    }
    unsafe fn layout(&self, hwnd: HWND) -> Layout {
        let mut rc = RECT::default();
        GetClientRect(hwnd, &mut rc);
        let layout = Layout::new(
            Rect::from_win(rc),
            effective_dpi(hwnd, self.depth),
            self.ctl.snapshot(),
            self.scroll,
        );
        let visual = self.search_edit.visual();
        layout.with_search_visual(
            if visual == crate::window_search::SearchVisual::Focused {
                100
            } else {
                0
            },
            visual == crate::window_search::SearchVisual::Hovered,
            !self.edit.is_null() && GetWindowTextLengthW(self.edit) > 0,
        )
    }
    unsafe fn invalidate(&self, hwnd: HWND) {
        InvalidateRect(hwnd, null(), 0);
    }
    unsafe fn invalidate_search_pill(&self, hwnd: HWND) {
        let frame = self.ctl.snapshot();
        if frame.ready && frame.scope != Scope::Settings {
            let l = self.layout(hwnd);
            // The focus outline and all antialiasing are within this damage
            // band. User32 excludes the child EDIT from the parent's DC.
            let margin = paint::px(l.dpi, 4);
            let dirty = l.search.inset(-margin, -margin).win();
            InvalidateRect(hwnd, &dirty, 0);
        }
    }
    unsafe fn launch_profile_mode(&mut self, h: HWND, telegram: bool) -> bool {
        if !self.mode_navigation
            || self.closing
            || self.ctl.snapshot().busy
            || self.ctl.snapshot().backup.running
            || (self.welcome_probe_pending && telegram)
        {
            return false;
        }
        let live = self.ctl.snapshot().mode.is_telegram();
        if live == telegram {
            if !telegram && self.welcome_landing {
                self.welcome_landing = false;
                self.edit_layout(h, false);
                self.invalidate(h);
                return true;
            }
            return false;
        }
        // A manual UI click starts an ordinary second mode with its own
        // profile lock and environment-provided configuration. Never pass
        // a password, phone, session, writable flag or arbitrary argument.
        let started = std::env::current_exe().ok().is_some_and(|exe| {
            std::process::Command::new(exe)
                .arg(if telegram { "--telegram" } else { "--offline" })
                .env_remove("RE_TELEDRIVE_LOGIN_STARTUP_FIXTURE")
                .env_remove("RE_TELEDRIVE_LOGIN_STARTUP_REPORT")
                .spawn()
                .is_ok()
        });
        if started {
            crate::window_lifecycle::record(crate::window_lifecycle::Event::ModeRelaunched);
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        started
    }

    unsafe fn refresh_colors(&mut self, hwnd: HWND) {
        self.settings_scroll_warm_dirty();
        self.theme = self.ctl.snapshot().theme;
        self.colors = Palette::for_theme(self.theme);
        self.search_edit.set_palette(self.colors);
        self.welcome_sync(hwnd, false);
        desktop_host::apply_window_chrome(hwnd, self.colors);
        self.invalidate(hwnd);
    }
    unsafe fn edit_layout(&mut self, hwnd: HWND, apply_font: bool) {
        if self.locked || self.privacy_since.is_some() {
            self.hide_shielded_edits(hwnd);
            return;
        }
        self.welcome_sync(hwnd, apply_font);
        if self.edit.is_null() {
            return;
        }
        if apply_font {
            let n = paint::font(self.depth, 15, 400);
            SendMessageW(self.edit, WM_SETFONT, n as usize, 1);
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
            self.font = n;
            if !n.is_null() {
                self.font_dpi = self.depth;
            }
        }
        if self.ctl.snapshot().scope == Scope::Settings || self.welcome_visible() {
            self.search_edit.set_hovered(false);
            if IsWindowVisible(self.edit) != 0 {
                ShowWindow(self.edit, SW_HIDE);
            }
            return;
        }
        if IsWindowVisible(self.edit) == 0 {
            ShowWindow(self.edit, SW_SHOWNOACTIVATE);
        }
        let dim = self.layout(hwnd).edit();
        if child_rect(hwnd, self.edit) != Some(dim) {
            SetWindowPos(
                self.edit,
                null_mut(),
                dim.x,
                dim.y,
                dim.w,
                dim.h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
        let frame = self.ctl.snapshot();
        let cue = wide(frame.language.text("Search in Drive", "Поиск на диске"));
        SendMessageW(self.edit, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        ShowWindow(
            self.edit,
            if frame.ready {
                SW_SHOWNOACTIVATE
            } else {
                SW_HIDE
            },
        );
    }
    unsafe fn dispatch(&mut self, hwnd: HWND, a: Action) {
        if self.closing {
            return;
        }
        let clear_query = matches!(a, Action::Navigate(_) | Action::Breadcrumb(_));
        if clear_query || matches!(a, Action::Logout) {
            self.awaiting_info = None;
        }
        let open_folder = matches!(a, Action::Open(ref id) if self.ctl.snapshot().row(id).is_some_and(|row| row.is_dir));
        let diagnostic_tab = self.frame_diagnostics.as_ref().and_then(|_| match &a {
            Action::Navigate(Scope::Settings) => Some((
                self.diagnostic_route(),
                frame_diagnostics::Route::Settings(self.settings.active),
                Instant::now(),
            )),
            Action::Navigate(scope) => Some((
                self.diagnostic_route(),
                frame_diagnostics::Route::View(*scope),
                Instant::now(),
            )),
            _ => None,
        });
        self.error = self.ctl.dispatch(a).err().unwrap_or_default();
        if self.error.is_empty()
            && let Some((source, target, at)) = diagnostic_tab
            && let Some(diagnostics) = self.frame_diagnostics.as_mut()
        {
            diagnostics.accepted_tab(source, target, diagnostic_window_kind(hwnd), at);
        }
        if open_folder {
            self.dismiss_suggestions(hwnd);
        }
        if clear_query && !self.edit.is_null() {
            self.dismiss_suggestions(hwnd);
            SetWindowTextW(self.edit, wide("").as_ptr());
        }
        SetTimer(hwnd, PULSE, 75, None);
        self.invalidate(hwnd);
    }
    unsafe fn pulse(&mut self, h: HWND) -> bool {
        let changed = self.ctl.poll();
        if self.locked {
            if changed {
                self.hide_shielded_edits(h);
                self.invalidate(h);
            }
            return self.closing && self.ctl.shutdown_ready();
        }
        if !self.worker_stop_reported && self.ctl.worker_failed() {
            self.worker_stop_reported = true;
            crate::window_lifecycle::record(crate::window_lifecycle::Event::StorageWorkerStopped);
        }
        if changed {
            if self.ctl.snapshot().theme != self.theme {
                self.refresh_colors(h);
            }
            self.edit_layout(h, false);
            self.update_mount_motion(h);
            self.reveal_new_backup_feedback();
            self.update_content_motion(h);
            self.transfer_notice(h);
            self.invalidate(h);
            let inspected = self
                .ctl
                .snapshot()
                .file_info
                .as_ref()
                .filter(|reply| {
                    self.awaiting_info
                        .as_ref()
                        .is_some_and(|(id, serial)| reply.id == *id && reply.serial == *serial)
                })
                .cloned();
            if let Some(reply) = inspected {
                self.awaiting_info = None;
                if !self.closing {
                    match reply.result {
                        Ok(info) => self.queue_drive_modal(h, DriveModal::Info(info)),
                        Err(_) => {
                            self.error = self
                                .ctl
                                .snapshot()
                                .language
                                .text(
                                    "The current file information is unavailable.",
                                    "Сведения об этом файле сейчас недоступны.",
                                )
                                .into();
                            self.invalidate(h);
                        }
                    }
                }
            }
            let notice = self.ctl.snapshot().native_write_notice;
            let serial = notice.map(|notice| notice.serial);
            if !self.closing && self.shown_write_notice != serial {
                self.shown_write_notice = serial;
                if let Some(notice) = notice {
                    self.queue_drive_modal(h, DriveModal::WriteNotice(notice));
                }
            }
            if self.ctl.snapshot().preview.is_some() && !self.shown_preview && !self.closing {
                self.shown_preview = true;
                PostMessageW(h, PREVIEW, 0, 0);
            } else if self.ctl.snapshot().preview.is_none() {
                self.shown_preview = false;
            }
        }
        let smoke_limit = if self.smoke_tabs_only
            || self.smoke_settings_scroll_only
            || self.smoke_multiselect_only
        {
            42
        } else if self.smoke_drive_only {
            24
        } else if search_host::synthetic_suggestions_enabled() {
            33
        } else {
            12
        };
        if self.smoke && self.start.elapsed() > Duration::from_secs(smoke_limit) && !self.closing {
            let diagnosis = format!(
                "Timed out after {} completed resize steps; scope {:?}, settings phase {}, Drive scroll phase {}, click phase {}, pending actor={}, pending Search={}",
                self.smoke_results.len(),
                self.ctl.snapshot().scope,
                self.smoke_settings.phase(),
                self.smoke_drive_scroll.phase(),
                self.smoke_tab_latency.phase(),
                self.ctl.has_pending(),
                self.suggestion_wait.is_some()
            );
            eprintln!("Native smoke watchdog: {diagnosis}.");
            self.smoke_error = Some(diagnosis);
            self.closing = true;
            self.ctl.request_shutdown();
        }
        if self.closing && self.ctl.shutdown_ready() {
            return true;
        }
        let backup_panel = self.ctl.snapshot().scope == Scope::Settings
            && self.settings.active == crate::settings_model::Section::Backup;
        if !self.closing
            && !self.smoke
            && !self.brand_startup_pending
            && !self.welcome_probe_pending
            && !self.login_probe_pending
            && !self.ctl.has_pending()
            && !backup_panel
        {
            KillTimer(h, PULSE);
        }
        false
    }
    unsafe fn update_mount_motion(&mut self, _h: HWND) {
        let snap = self.ctl.snapshot();
        let visible = snap.ready && snap.scope != Scope::Settings;
        if (!self.smoke || self.smoke_settings.has_started_animation() || self.smoke_tabs_only)
            && visible
            && !self.mounted_drive
        {
            let now = Instant::now();
            let transition = crate::motion::Transition::enter(crate::motion::Effect::Content, now);
            if transition.is_active(now, self.motion_policy()) {
                self.motion = Some(transition);
            }
        }
        if !visible {
            self.motion = None;
        }
        self.mounted_drive = visible;
    }

    fn motion_policy(&self) -> crate::motion::Policy {
        // Only this disposable, preseeded trial opts into Full Motion.
        if self.smoke_drive_only || self.smoke_tabs_only || self.smoke_settings_scroll_only {
            return crate::motion::Policy::Full;
        }
        if self.smoke
            && let Some(policy) = settings_smoke::forced_policy()
        {
            return policy;
        }
        client_motion_policy()
    }

    fn motion_frame(&self) -> Option<crate::motion::Frame> {
        let transition = self.motion.as_ref()?;
        Some(transition.sample(Instant::now(), self.motion_policy()))
    }

    unsafe fn content_hit(&self, h: HWND, x: i32, y: i32) -> Hit {
        let l = self.layout(h);
        let bounds = l.motion_body();
        let (x, y) = if bounds.contains(x, y) {
            if let Some(frame) = self.motion_frame() {
                let (dx, dy) = crate::motion_surface::shift(frame, l.dpi);
                let mapped = (x - dx, y - dy);
                if !bounds.contains(mapped.0, mapped.1) {
                    return Hit::Nothing;
                }
                mapped
            } else {
                (x, y)
            }
        } else {
            (x, y)
        };
        l.hit(x, y, self.ctl.snapshot())
    }

    unsafe fn move_scroll(&mut self, h: HWND, delta: i32) {
        if let Some(diagnostics) = self.frame_diagnostics.as_mut() {
            diagnostics.cancel_wheel();
        }
        self.scroll_delta(h, delta);
    }
    fn diagnostic_route(&self) -> frame_diagnostics::Route {
        let scope = self.ctl.snapshot().scope;
        if scope == Scope::Settings {
            frame_diagnostics::Route::Settings(self.settings.active)
        } else {
            frame_diagnostics::Route::View(scope)
        }
    }
    fn diagnostic_offset(&self) -> i32 {
        if self.ctl.snapshot().scope == Scope::Settings {
            self.settings.scroll
        } else {
            self.scroll
        }
    }
    unsafe fn observe_wheel_clock(&mut self, h: HWND, at: Instant) {
        if self.frame_diagnostics.is_none() {
            return;
        }
        let route = self.diagnostic_route();
        let offset = self.diagnostic_offset();
        let moving = self.focused_scroll_moving();
        if let Some(diagnostics) = self.frame_diagnostics.as_mut() {
            diagnostics.wheel_clock(
                route,
                diagnostic_window_kind(h),
                self.geometry_seq,
                offset,
                moving,
                at,
            );
        }
    }
    unsafe fn search(&mut self, h: HWND) {
        let q = read_edit(self.edit, 256);
        if q.trim().is_empty() {
            return;
        }
        self.dismiss_suggestions(h);
        SetFocus(h);
        self.dispatch(h, Action::Search(q.trim().to_owned()));
    }
    unsafe fn focus_search(&self, select_for_shortcut: bool) {
        if !self.edit.is_null() && self.ctl.snapshot().ready {
            SetFocus(self.edit);
            if select_for_shortcut {
                // Upstream selects the query only for its explicit Ctrl+F / /
                // shortcut, not for a click or normal Tab navigation.
                SendMessageW(self.edit, EM_SETSEL, 0, -1);
            } else {
                let end = GetWindowTextLengthW(self.edit).max(0);
                SendMessageW(self.edit, EM_SETSEL, end as usize, end as isize);
            }
        }
    }
    unsafe fn act_at(&mut self, h: HWND, hit: Hit, clicks: bool, pos: POINT) {
        self.act_pointer(h, hit, clicks, pos, 0);
    }
    unsafe fn act_pointer(&mut self, h: HWND, hit: Hit, clicks: bool, pos: POINT, buttons: WPARAM) {
        if !matches!(hit, Hit::Search | Hit::SearchClear) {
            SetFocus(h);
        }
        let frame = self.ctl.snapshot();
        let ready = frame.ready;
        match hit {
            Hit::Nothing => {
                if ready && !frame.selected.is_empty() {
                    self.dispatch(h, Action::ClearSelection);
                }
            }
            Hit::SelectionBar => {}
            Hit::Bulk(action) => {
                use file_actions::Command;
                use paint::Bulk;
                if !action.enabled(frame) || frame.selected.is_empty() {
                    return;
                }
                let command = match action {
                    Bulk::Download => return self.download_selection(h),
                    Bulk::Move => Command::Move,
                    Bulk::Trash => Command::Trash,
                    Bulk::Restore => Command::Restore,
                    Bulk::Delete => Command::Delete,
                    Bulk::Clear => Command::ClearSelection,
                };
                if file_actions::selection(frame).contains(command) {
                    self.file_action(h, frame.selected.clone(), command);
                }
            }
            Hit::Nav(i) => {
                let scope = paint::NAV[i];
                if scope == Scope::Settings {
                    self.open_settings(h);
                } else {
                    self.dispatch(h, Action::Navigate(scope));
                }
            }
            Hit::Brand => self.dispatch(h, Action::Navigate(Scope::Drive)),
            Hit::Settings | Hit::AccountAvatar => self.open_settings(h),
            Hit::Search => self.focus_search(false),
            Hit::SearchClear => {
                if !self.edit.is_null() {
                    SetWindowTextW(self.edit, wide("").as_ptr());
                    self.focus_search(false);
                    self.invalidate(h);
                }
            }
            Hit::New => self.new_menu(h, pos),
            Hit::DateFilter => self.single_filter_menu(h, pos, true),
            Hit::SizeFilter => self.single_filter_menu(h, pos, false),
            Hit::Refresh => self.dispatch(h, Action::Refresh),
            Hit::ScrollThumb | Hit::ScrollTrack => {}
            Hit::CheckAll => {
                let deselect = !frame.rows.is_empty() && frame.selected.len() == frame.rows.len();
                self.dispatch(
                    h,
                    if deselect {
                        Action::ClearSelection
                    } else {
                        Action::SelectAll
                    },
                );
            }
            Hit::EmptyUpload => {
                if frame.permits("upload") {
                    let paths = file_dialog(h, false, None);
                    if !paths.is_empty() {
                        self.dispatch(h, Action::Upload(paths));
                    }
                }
            }
            Hit::EmptyCreate | Hit::NewFolderDialog => self.new_folder(h),
            Hit::ToggleView => self.dispatch(h, Action::SetGrid(!frame.grid)),
            Hit::Theme => {
                if frame.permits("settings") {
                    self.dispatch(
                        h,
                        Action::SetTheme(if self.colors.dark {
                            Theme::Light
                        } else {
                            Theme::Dark
                        }),
                    );
                }
            }
            Hit::SetTheme(v) => {
                if frame.permits("settings") {
                    self.dispatch(h, Action::SetTheme(v));
                }
            }
            Hit::SetLanguage(v) => {
                if frame.permits("settings") {
                    self.dispatch(h, Action::SetLanguage(v));
                }
            }
            Hit::Sort => self.sort_menu(h, pos),
            Hit::Filters => self.filters_menu(h, pos),
            Hit::Logout => {
                if frame.permits("logout") && !frame.busy {
                    self.queue_drive_modal(h, DriveModal::Logout);
                }
            }
            Hit::Category(i) => self.dispatch(h, Action::SetCategory(paint::CATEGORIES[i])),
            Hit::Bread(i) => self.dispatch(h, Action::Breadcrumb(i)),
            Hit::Cell(i) | Hit::Check(i) => {
                use selection_logic::PointerIntent;
                if let Some(row) = frame.rows.get(i) {
                    let id = row.id.clone();
                    match selection_logic::pointer_intent(
                        matches!(hit, Hit::Check(_)),
                        clicks,
                        buttons,
                    ) {
                        PointerIntent::Open if row.is_dir => self.dispatch(h, Action::Open(id)),
                        PointerIntent::Open if frame.permits("preview") => {
                            self.dispatch(h, Action::Preview(id))
                        }
                        PointerIntent::Open => self.request_file_info(h, id),
                        PointerIntent::Select { toggle, extend } => {
                            self.dispatch(h, Action::Select { id, toggle, extend });
                        }
                        PointerIntent::Ignore => {}
                    }
                }
            }
            Hit::RowMenu(i) => self.row_menu(h, i, pos, true),
            Hit::Auth => self.auth(h),
            Hit::AuthQr => {
                if frame.permits("login_qr") && !frame.busy {
                    self.dispatch(h, Action::LoginQr);
                }
            }
        }
    }
    unsafe fn auth(&mut self, h: HWND) {
        let frame = self.ctl.snapshot();
        let lang = frame.language;
        if frame.busy {
            return;
        }
        let (title, label, secure) = match frame.auth {
            Auth::Phone => (
                lang.text("Sign in", "Вход"),
                lang.text(
                    "Phone number with country code",
                    "Номер телефона с кодом страны",
                ),
                false,
            ),
            Auth::Code => (
                lang.text("Verify your number", "Подтвердите номер"),
                lang.text("Enter the code sent by Telegram", "Введите код из Telegram"),
                false,
            ),
            Auth::Password => (
                lang.text("Two-Step Verification", "Двухэтапная проверка"),
                lang.text(
                    "Enter your Telegram cloud password",
                    "Введите облачный пароль Telegram",
                ),
                true,
            ),
            _ => return,
        };
        let auth = frame.auth;
        if let Some(output) = input_dialog(h, self.depth, title, label, "", secure) {
            let action = match auth {
                Auth::Phone => Action::LoginPhone(output),
                Auth::Code => Action::VerifyPhoneCode {
                    code: output,
                    challenge: self.ctl.snapshot().login_challenge,
                },
                Auth::Password => Action::LoginPassword(output),
                _ => return,
            };
            self.dispatch(h, action);
        }
    }
    unsafe fn sort_menu(&mut self, h: HWND, pos: POINT) {
        let f = self.ctl.snapshot();
        let lang = f.language;
        let rows: Vec<_> = paint::SORTS
            .into_iter()
            .enumerate()
            .filter(|(_, s)| *s != crate::state::ViewSort::Relevance || f.scope == Scope::Search)
            .map(|(id, sort)| PopupRow {
                id,
                label: paint::sort_label(lang, sort),
                icon: None,
                divider_before: false,
                danger: false,
                selected: f.sort == sort,
                enabled: true,
            })
            .collect();
        if let Some(i) = drive_popup::pick(
            h,
            self.popup_anchor(h, Hit::Sort, pos),
            self.depth,
            self.colors,
            PopupKind::Sort,
            &rows,
        ) {
            self.dispatch(h, Action::SetSort(paint::SORTS[i]));
        }
    }
    unsafe fn filters_menu(&mut self, h: HWND, pos: POINT) {
        let frame = self.ctl.snapshot();
        let l = frame.language;
        let mut f = frame.filters;
        let options = [
            (0, l.text("Any date", "Любая дата")),
            (1, l.text("Last 7 days", "За 7 дней")),
            (2, l.text("Last 30 days", "За 30 дней")),
            (3, l.text("Last year", "За год")),
            (4, l.text("Any size", "Любой размер")),
            (5, l.text("Smaller than 1 MB", "Меньше 1 МБ")),
            (6, l.text("1–100 MB", "1–100 МБ")),
            (7, l.text("Larger than 100 MB", "Больше 100 МБ")),
            (8, l.text("Reset filters", "Сбросить фильтры")),
        ];
        if let Some(id) = menu_pick(h, pos, &options) {
            match id {
                0 => f.date = DateRange::All,
                1 => f.date = DateRange::Week,
                2 => f.date = DateRange::Month,
                3 => f.date = DateRange::Year,
                4 => f.size = SizeRange::All,
                5 => f.size = SizeRange::Small,
                6 => f.size = SizeRange::Medium,
                7 => f.size = SizeRange::Large,
                _ => f = Default::default(),
            }
            self.dispatch(h, Action::SetFilters(f));
        }
    }
    unsafe fn popup_anchor(&self, h: HWND, hit: Hit, fallback: POINT) -> RECT {
        let Some(rect) = self.layout(h).hover_rect(hit) else {
            return screen_point_rect(fallback);
        };
        let mut tl = POINT {
            x: rect.x,
            y: rect.y,
        };
        let mut br = POINT {
            x: rect.right(),
            y: rect.bottom(),
        };
        if ClientToScreen(h, &mut tl) == 0 || ClientToScreen(h, &mut br) == 0 {
            return screen_point_rect(fallback);
        }
        RECT {
            left: tl.x,
            top: tl.y,
            right: br.x,
            bottom: br.y,
        }
    }
    unsafe fn single_filter_menu(&mut self, h: HWND, pos: POINT, time: bool) {
        const DATES: [DateRange; 4] = [
            DateRange::All,
            DateRange::Week,
            DateRange::Month,
            DateRange::Year,
        ];
        const SIZES: [SizeRange; 4] = [
            SizeRange::All,
            SizeRange::Small,
            SizeRange::Medium,
            SizeRange::Large,
        ];
        let s = self.ctl.snapshot();
        let mut filters = s.filters;
        let options: [PopupRow<'_>; 4] = std::array::from_fn(|i| PopupRow {
            id: i,
            label: if time {
                paint::date_filter_label(s.language, DATES[i])
            } else {
                paint::size_filter_label(s.language, SIZES[i])
            },
            icon: None,
            divider_before: false,
            danger: false,
            selected: if time {
                std::mem::discriminant(&filters.date) == std::mem::discriminant(&DATES[i])
            } else {
                std::mem::discriminant(&filters.size) == std::mem::discriminant(&SIZES[i])
            },
            enabled: true,
        });
        let hit = if time {
            Hit::DateFilter
        } else {
            Hit::SizeFilter
        };
        let anchor = self.popup_anchor(h, hit, pos);
        if let Some(i) = drive_popup::pick(
            h,
            anchor,
            self.depth,
            self.colors,
            PopupKind::Filter,
            &options,
        ) && i < options.len()
            && !options[i].selected
        {
            if time {
                filters.date = DATES[i];
            } else {
                filters.size = SIZES[i];
            }
            self.dispatch(h, Action::SetFilters(filters));
        }
    }
    unsafe fn restore_filter_before_popup(&mut self, h: HWND, hit: Hit) {
        // Our owned Win32 menu has its own modal pump. Present the released
        // chip behind it before deferring owner paints to avoid leaving a
        // thumbprint-size chip underneath an open menu.
        self.cancel_filter_press(h);
        let layout = self.layout(h);
        let Some(chip) = layout.filter_press_rect(hit) else {
            return;
        };
        let dc = GetDC(h);
        if !dc.is_null() {
            let frame = self.ctl.snapshot();
            paint::render(
                dc,
                layout,
                chip,
                frame,
                self.hover,
                self.colors,
                &self.error,
                auth_label(frame),
                frame.permits("login_qr"),
                false,
            );
            ReleaseDC(h, dc);
        }
    }
    unsafe fn new_menu(&mut self, h: HWND, pos: POINT) {
        let f = self.ctl.snapshot();
        let lang = f.language;
        let options = match new_menu_entries(f) {
            NewMenu::Hidden => return,
            NewMenu::Consent(options) => {
                let anchor = self.popup_anchor(h, Hit::New, pos);
                if drive_popup::pick(h, anchor, self.depth, self.colors, PopupKind::New, &options)
                    == Some(0)
                {
                    self.dispatch(h, Action::PrepareRemoteWrites);
                }
                return;
            }
            NewMenu::Operations(options) => options,
        };
        let anchor = self.popup_anchor(h, Hit::New, pos);
        match drive_popup::pick(h, anchor, self.depth, self.colors, PopupKind::New, &options) {
            Some(0) => self.new_folder(h),
            Some(1) if self.ctl.snapshot().permits("upload") => {
                let paths = file_dialog(h, false, None);
                if !paths.is_empty() {
                    self.dispatch(h, Action::Upload(paths));
                }
            }
            Some(2) if self.ctl.snapshot().can_upload_folder() => {
                if let Some(path) = settings_host::choose_local_upload_folder(
                    h,
                    lang.text("Choose a folder to upload", "Выберите папку для загрузки"),
                ) {
                    self.dispatch(h, Action::UploadFolder(path));
                }
            }
            _ => {}
        }
    }
    unsafe fn new_folder(&mut self, h: HWND) {
        match self.ctl.capture_folder_create_target() {
            Ok(target) => self.queue_drive_modal(h, DriveModal::NewFolder(target)),
            Err(error) => {
                self.error = error;
                self.invalidate(h);
            }
        }
    }

    unsafe fn request_file_info(&mut self, h: HWND, id: String) {
        if self.closing || self.ctl.snapshot().row(&id).is_none() {
            return;
        }
        let Some(serial) = self.info_serial.checked_add(1) else {
            return;
        };
        self.info_serial = serial;
        self.awaiting_info = Some((id.clone(), serial));
        self.dispatch(h, Action::InspectFileInfo { id, serial });
        if !self.error.is_empty() {
            self.awaiting_info = None;
        }
    }

    unsafe fn queue_drive_modal(&mut self, h: HWND, modal: DriveModal) {
        if self.closing || self.drive_modal.is_some() {
            return;
        }
        self.drive_modal = Some(modal);
        if PostMessageW(h, SHOW_DRIVE_MODAL, 0, 0) == 0 {
            self.drive_modal = None;
        }
    }

    unsafe fn hide_shielded_edits(&self, owner: HWND) {
        let mut child = GetWindow(owner, GW_CHILD);
        let mut checked = 0;
        while !child.is_null() && checked < 32 {
            let next = GetWindow(child, GW_HWNDNEXT);
            if (child == self.edit || self.welcome.is_edit(child)) && IsWindowVisible(child) != 0 {
                ShowWindow(child, SW_HIDE);
            }
            child = next;
            checked += 1;
        }
    }

    unsafe fn adopt_privacy_shield(&mut self, h: HWND, shield: bool) {
        if self.privacy_since.is_some() == shield {
            return;
        }
        self.inactive_backdrop = None;
        self.privacy_since = shield.then(Instant::now);
        KillTimer(h, PRIVACY_SHIELD_TIMER);
        if shield {
            self.covered_focus = GetFocus();
            self.dismiss_suggestions(h);
            self.hide_shielded_edits(h);
            self.hover = Hit::Nothing;
            if !self.welcome_visible()
                && self.motion_policy() == crate::motion::Policy::Full
                && !self.colors.high_contrast
            {
                SetTimer(h, PRIVACY_SHIELD_TIMER, 15, None);
            }
        } else {
            let prior = std::mem::replace(&mut self.covered_focus, null_mut());
            self.edit_layout(h, true);
            if !prior.is_null()
                && (prior == self.edit || self.welcome.is_edit(prior))
                && IsWindowVisible(prior) != 0
                && IsWindowEnabled(prior) != 0
                && GetForegroundWindow() == h
            {
                SetFocus(prior);
            }
        }
        self.invalidate(h);
    }

    unsafe fn app_backdrop(&self, h: HWND) -> Option<crate::dialog_backdrop::Backdrop> {
        let l = self.layout(h);
        crate::dialog_backdrop::Backdrop::capture(
            l.client.w,
            l.client.h,
            l.dpi,
            self.colors,
            |dc| self.paint_backdrop_scene(h, dc, l),
        )
    }

    unsafe fn paint_backdrop_scene(&self, h: HWND, dc: HDC, l: Layout) -> bool {
        if self.welcome_visible() {
            return self.paint_welcome(h, dc);
        }
        let frame = self.ctl.snapshot();
        if frame.scope == Scope::Settings {
            // Full, stable owner content, not a captured desktop or delayed
            // transition framebuffer. Dismissed child panels never leak here.
            self.paint_settings_frame(h, dc, None);
            return true;
        }
        paint::render(
            dc,
            l,
            l.client,
            frame,
            Hit::Nothing,
            self.colors,
            &self.error,
            auth_label(frame),
            frame.permits("login_qr"),
            false,
        )
        .drawn
    }

    unsafe fn row_menu(&mut self, h: HWND, i: usize, pos: POINT, align_button: bool) {
        let frame = self.ctl.snapshot();
        let Some(item) = frame.rows.get(i) else {
            return;
        };
        let menu = file_actions::single(frame, item);
        let id = item.id.clone();
        if menu.rows().is_empty() {
            return;
        }
        let anchor = if align_button {
            self.popup_anchor(h, Hit::RowMenu(i), pos)
        } else {
            screen_point_rect(pos)
        };
        let Some(command) = drive_popup::pick(
            h,
            anchor,
            self.depth,
            self.colors,
            PopupKind::File,
            menu.rows(),
        )
        .and_then(|id| menu.command(id)) else {
            return;
        };
        let frame = self.ctl.snapshot();
        if frame
            .row(&id)
            .is_some_and(|row| file_actions::single(frame, row).contains(command))
        {
            self.file_action(h, vec![id], command);
        }
    }

    unsafe fn selection_menu(&mut self, h: HWND, pos: POINT) {
        let frame = self.ctl.snapshot();
        let ids = frame.selected.clone();
        let menu = file_actions::selection(frame);
        if menu.rows().is_empty() {
            return;
        }
        let anchor = screen_point_rect(pos);
        let Some(command) = drive_popup::pick(
            h,
            anchor,
            self.depth,
            self.colors,
            PopupKind::File,
            menu.rows(),
        )
        .and_then(|id| menu.command(id)) else {
            return;
        };
        let frame = self.ctl.snapshot();
        if frame.selected == ids && file_actions::selection(frame).contains(command) {
            self.file_action(h, ids, command);
        }
    }

    unsafe fn file_action(&mut self, h: HWND, ids: Vec<String>, command: file_actions::Command) {
        use file_actions::Command::*;
        let item = if let [id] = ids.as_slice() {
            self.ctl.snapshot().row(id).cloned()
        } else {
            None
        };
        match command {
            Open => {
                if let Some(row) = item {
                    self.dispatch(h, Action::Open(row.id));
                }
            }
            Preview => {
                if let Some(row) = item {
                    self.dispatch(h, Action::Preview(row.id));
                }
            }
            Download => {
                if let Some(row) = item {
                    self.download(h, &row.id, &row.name);
                }
            }
            Rename => {
                if let Some(row) = item {
                    self.rename(h, &row.id, &row.name);
                }
            }
            Move => self.move_to(h, ids),
            Star(starred) => {
                if let Some(row) = item {
                    self.dispatch(
                        h,
                        Action::Star {
                            id: row.id,
                            starred,
                        },
                    );
                }
            }
            Info => {
                if let Some(row) = item {
                    self.request_file_info(h, row.id);
                }
            }
            Archive(archived) => self.dispatch(h, Action::Archive { ids, archived }),
            Trash => self.delete(h, ids, false),
            Restore => self.dispatch(h, Action::Restore(ids)),
            Delete => self.delete(h, ids, true),
            ClearSelection => self.dispatch(h, Action::ClearSelection),
        }
    }
    unsafe fn rename(&mut self, h: HWND, id: &str, name: &str) {
        let l = self.ctl.snapshot().language;
        if let Some(name) = input_dialog(
            h,
            self.depth,
            l.text("Rename", "Переименовать"),
            l.text("New name", "Новое имя"),
            name,
            false,
        ) {
            self.dispatch(
                h,
                Action::Rename {
                    id: id.to_owned(),
                    name,
                },
            );
        }
    }
    unsafe fn move_to(&mut self, h: HWND, ids: Vec<String>) {
        let a = self.ctl.snapshot();
        let l = a.language;
        if ids.is_empty() {
            return;
        }
        let allowed: Vec<String> = a
            .folders
            .iter()
            .filter(|f| !ids.contains(&f.id))
            .map(|f| f.path.clone())
            .collect();
        let mut options = vec![l.text("My Drive (root)", "Мой диск (корень)").to_owned()];
        options.extend(allowed.iter().take(220).cloned());
        options.push(l.text("Type a folder path…", "Ввести путь папки…").into());
        let pos = cursor();
        if let Some(i) = popup(h, pos, options.iter().map(String::as_str)) {
            let path = if i == 0 {
                Some("/".into())
            } else if i == options.len() - 1 {
                input_dialog(
                    h,
                    self.depth,
                    l.text("Move to", "Переместить"),
                    l.text("Folder path", "Путь папки"),
                    "/",
                    false,
                )
            } else {
                allowed.get(i - 1).cloned()
            };
            if let Some(target) = path {
                if target != "/" && !allowed.contains(&target) {
                    self.error = l
                        .text("Choose an existing folder.", "Выберите существующую папку.")
                        .into();
                    self.invalidate(h);
                    return;
                }
                self.dispatch(h, Action::Move { ids, target });
            }
        }
    }
    unsafe fn delete(&mut self, h: HWND, ids: Vec<String>, forever: bool) {
        if ids.is_empty() {
            return;
        }
        let l = self.ctl.snapshot().language;
        let cap = if forever { "delete" } else { "trash" };
        if !self.ctl.snapshot().permits(cap) {
            return;
        }
        let title = if forever {
            l.text("Delete permanently?", "Удалить навсегда?")
        } else {
            l.text("Move to Trash?", "Переместить в корзину?")
        };
        let text = if forever {
            format!(
                "{} {}\r\n{}",
                ids.len(),
                l.text("selected item(s).", "выбранных элементов."),
                l.text("This cannot be undone.", "Это действие нельзя отменить.")
            )
        } else {
            format!(
                "{} {}",
                ids.len(),
                l.text("selected item(s).", "выбранных элементов.")
            )
        };
        if ask(h, title, &text) {
            self.dispatch(
                h,
                if forever {
                    Action::Delete(ids)
                } else {
                    Action::Trash(ids)
                },
            );
        }
    }
    unsafe fn download_selection(&mut self, h: HWND) {
        let frame = self.ctl.snapshot();
        if frame.selected.is_empty() || !paint::Bulk::Download.enabled(frame) {
            return;
        }
        let ids = frame.selected.clone();
        let single = match ids.as_slice() {
            [id] => frame.row(id).filter(|row| !row.is_dir),
            _ => None,
        };
        let name = single.map_or_else(
            || frame.language.text("Selection.zip", "Выбранное.zip"),
            |row| row.name.as_str(),
        );
        if let Some(path) = file_dialog(h, true, Some(name)).into_iter().next() {
            self.dispatch(h, Action::DownloadSelection { ids, path });
        }
    }
    unsafe fn download(&mut self, h: HWND, id: &str, name: &str) {
        if let Some(path) = file_dialog(h, true, Some(name)).into_iter().next() {
            self.dispatch(
                h,
                Action::Download {
                    id: id.to_owned(),
                    path,
                },
            );
        }
    }
    unsafe fn key(&mut self, h: HWND, k: u16) -> bool {
        let cmd = down(VK_CONTROL);
        let shift = down(VK_SHIFT);
        let a = self.ctl.snapshot();
        // Equivalent to selecting the ZIP chip, while Drive owns keyboard
        // focus. Native EDITs keep their own Undo/Redo shortcut behavior.
        if cmd && shift && k == u16::from(b'Z') && a.ready && a.scope != Scope::Settings {
            let zip = re_teledrive_catalog::FileCategory::Zip;
            self.dispatch(
                h,
                Action::SetCategory((a.category != Some(zip)).then_some(zip)),
            );
            return true;
        }
        if cmd && shift && k == u16::from(b'N') && a.scope == Scope::Drive && a.ready {
            if a.can_request_native_write() {
                self.dispatch(h, Action::PrepareRemoteWrites);
            } else {
                self.new_folder(h);
            }
            return true;
        }
        if cmd && k == 0xbc && (a.ready || a.can_open_login_network_settings()) {
            self.open_settings(h);
            return true;
        }
        if !a.ready {
            return false;
        }
        let one = if a.selected.len() == 1 {
            a.row(&a.selected[0]).cloned()
        } else {
            None
        };
        match k {
            0x46 | 0xbf if cmd || k == 0xbf => self.focus_search(true),
            0x41 if cmd => self.dispatch(h, Action::SelectAll),
            VK_ESCAPE => self.dispatch(h, Action::ClearSelection),
            VK_F5 => self.dispatch(h, Action::Refresh),
            VK_F2 if a.permits("rename") => {
                if let Some(r) = one {
                    self.rename(h, &r.id, &r.name)
                }
            }
            0x44 if cmd && a.permits("download") => self.download_selection(h),
            VK_DELETE | VK_BACK if a.scope == Scope::Trash || a.permits("trash") => {
                self.delete(h, a.selected.clone(), a.scope == Scope::Trash)
            }
            VK_RETURN => {
                if let Some(r) = one {
                    if r.is_dir {
                        self.dispatch(h, Action::Open(r.id));
                    } else if a.permits("preview") {
                        self.dispatch(h, Action::Preview(r.id));
                    }
                }
            }
            VK_F10 if shift => {
                if let Some((i, _)) = a
                    .rows
                    .iter()
                    .enumerate()
                    .find(|(_, r)| a.selected.contains(&r.id))
                {
                    self.row_menu(h, i, cursor(), false);
                } else {
                    self.selection_menu(h, cursor());
                }
            }
            VK_PRIOR | VK_NEXT => {
                let m = self.layout(h).list.h;
                self.move_scroll(h, if k == VK_NEXT { m } else { -m });
            }
            VK_HOME | VK_END => self.move_scroll(h, if k == VK_END { i32::MAX } else { i32::MIN }),
            VK_UP | VK_DOWN | VK_LEFT | VK_RIGHT => {
                let dims = self.layout(h);
                let step = if matches!(k, VK_UP | VK_DOWN) {
                    dims.cols
                } else {
                    1
                };
                let len = a.rows.len();
                if len == 0 {
                    return true;
                }
                let pos = a.rows.iter().rposition(|r| a.selected.contains(&r.id));
                let i = pos.map_or(0, |i| {
                    if matches!(k, VK_UP | VK_LEFT) {
                        i.saturating_sub(step)
                    } else {
                        i.saturating_add(step).min(len - 1)
                    }
                });
                let id = a.rows[i].id.clone();
                let r = dims.cell(i);
                if r.y < dims.list.y {
                    self.move_scroll(h, r.y - dims.list.y);
                } else if r.y + r.h > dims.list.y + dims.list.h {
                    self.move_scroll(h, r.y + r.h - dims.list.y - dims.list.h);
                }
                self.dispatch(
                    h,
                    Action::Select {
                        id,
                        toggle: false,
                        extend: shift,
                    },
                );
            }
            _ => return false,
        }
        true
    }
}
impl Drop for State {
    fn drop(&mut self) {
        unsafe {
            if !self.font.is_null() {
                DeleteObject(self.font);
            }
        }
    }
}

fn auth_label(s: &Snapshot) -> &str {
    let t = s.language;
    match s.auth {
        Auth::Starting => "",
        Auth::Phone => t.text(
            "Use your Telegram account to continue",
            "Войдите в свой аккаунт Telegram",
        ),
        Auth::Code => t.text("Verify your number", "Подтвердите номер"),
        Auth::Password => t.text("Two-Step Verification", "Двухэтапная проверка"),
        _ => "",
    }
}
fn coords(v: LPARAM) -> (i32, i32) {
    ((v as u16 as i16) as i32, ((v >> 16) as u16 as i16) as i32)
}
unsafe fn down(k: u16) -> bool {
    GetKeyState(k as i32) < 0
}
unsafe fn cursor() -> POINT {
    let mut p = POINT::default();
    GetCursorPos(&mut p);
    p
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let record = &*(l as *const CREATESTRUCTW);
        SetWindowLongPtrW(h, GWLP_USERDATA, record.lpCreateParams as isize);
        // Let USER32 apply the supplied caption and other non-client defaults.
        return DefWindowProcW(h, msg, w, l);
    }
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        return DefWindowProcW(h, msg, w, l);
    }
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const WindowData;
    if p.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    let data = &*p;
    if msg == crate::desktop_platform::TRAY_CALLBACK_MESSAGE {
        desktop_host::handle_tray(h, data, w, l);
        return 0;
    }
    let reset_tray = data
        .state
        .try_borrow()
        .ok()
        .and_then(|s| s.desktop.taskbar_created)
        .is_some_and(|id| id == msg);
    if reset_tray {
        let show = data.state.try_borrow_mut().ok().is_some_and(|mut s| {
            let failure = s
                .desktop
                .tray
                .as_ref()
                .is_some_and(|tray| tray.reattach().is_err());
            if failure {
                s.desktop.tray.take();
            }
            failure
        });
        if show {
            ShowWindow(h, SW_RESTORE);
        }
        return 0;
    }
    match msg {
        WM_WINDOWPOSCHANGED | WM_MOVE => {
            // Compare the monitor attached to this HWND; movement within
            // one output doesn't cause a new worker job or restart its phase.
            data.clock.output_changed(h, false);
        }
        WM_DISPLAYCHANGE | WM_SHOWWINDOW => {
            data.clock.output_changed(h, msg == WM_DISPLAYCHANGE);
            // Settings scratch bitmaps are compatible with one output/mode
            // only and are not needed while that window is hidden.
            data.queue_settings_retirement(h);
        }
        WM_ACTIVATE | WM_ACTIVATEAPP => {
            let active = if msg == WM_ACTIVATE {
                (w & 0xffff) != WA_INACTIVE as usize
            } else {
                w != 0
            };
            if active {
                data.saw_activation.set(true);
                data.external_deactivation.set(false);
            } else if data.saw_activation.get()
                && (msg == WM_ACTIVATEAPP || inactive_backdrop::externally_inactive(h, l as HWND))
            {
                data.external_deactivation.set(true);
            }
            PostMessageW(h, PRIVACY_SHIELD_SYNC, 0, 0);
            return DefWindowProcW(h, msg, w, l);
        }
        PRIVACY_SHIELD_SYNC => {
            let _after = FlushAfterState(data, h);
            if let Ok(mut state) = data.state.try_borrow_mut() {
                let shield = state.policy.shield && data.external_deactivation.get();
                if !state.locked {
                    state.adopt_privacy_shield(h, shield);
                }
            }
            return 0;
        }
        WM_SIZE | WM_EXITSIZEMOVE => {
            data.clock.output_changed(h, false);
            if msg == WM_SIZE && w as u32 == SIZE_MINIMIZED {
                if let Ok(mut s) = data.state.try_borrow_mut()
                    && s.policy.is_due(Duration::ZERO, true)
                {
                    s.lock_profile(h);
                }
                data.queue_settings_retirement(h);
            }
            data.queue_geometry(h);
            if w as u32 != SIZE_MINIMIZED && IsIconic(h) == 0 {
                InvalidateRect(h, null(), 0);
            }
            return 0;
        }
        WM_DPICHANGED => {
            data.clock.output_changed(h, false);
            data.queue_settings_retirement(h);
            if l != 0 {
                data.dpi_rect.set(Some(*(l as *const RECT)));
            }
            data.queue_geometry(h);
            return 0;
        }
        GEOMETRY => {
            apply_geometry(h, data);
            return 0;
        }
        WM_TIMER if w == settings_host::SETTINGS_SCROLL_WARM_TIMER => {
            // Treat as a one-shot even inside a nested native modal pump.
            KillTimer(h, settings_host::SETTINGS_SCROLL_WARM_TIMER);
            let _after = FlushAfterState(data, h);
            if let Ok(mut state) = data.state.try_borrow_mut() {
                state.settings_warm_idle(h);
            } else {
                data.settings_warm_deferred.set(true);
            }
            return 0;
        }
        WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
            // Dedicated auth EDIT and file Search never share a value or
            // HBRUSH. Both replies may run during a nested State borrow.
            if let Some(result) = data.welcome_edit.reply(w, l) {
                return result;
            }
            if msg == WM_CTLCOLOREDIT
                && let Some(result) = data.search.reply(w, l)
            {
                return result;
            }
        }
        SEARCH_EDIT_CHANGED if data.search.owns(l as HWND) => {
            if data.search.refresh_visual() {
                data.search_pill_dirty.set(true);
            }
            data.queue_search(h);
            return 0;
        }
        WM_COMMAND if data.search.owns(l as HWND) && ((w >> 16) & 0xffff) == EN_CHANGE as usize => {
            // Draw/hit uses the live native EDIT value, not the last
            // asynchronously committed catalog search.
            data.search_pill_dirty.set(true);
            data.queue_search(h);
            return 0;
        }
        SHOW_DRIVE_MODAL => {
            let next = data.state.try_borrow_mut().ok().and_then(|mut state| {
                let task = state.drive_modal.take()?;
                if state.closing || state.locked {
                    return None;
                }
                let frame = state.ctl.snapshot();
                let backdrop = state.app_backdrop(h);
                Some((
                    task,
                    state.depth,
                    state.colors,
                    frame.language,
                    state.motion_policy(),
                    backdrop,
                ))
            });
            if let Some((task, dpi, colors, language, policy, backdrop)) = next {
                // Modal creation, Enter/focus and repaint can re-enter the HWND.
                // Never keep the UI state borrowed until the dialog returns.
                let mut action = None;
                let mut folder = None;
                match task {
                    DriveModal::NewFolder(target) => {
                        if let Some(name) =
                            new_folder_form::prompt(h, dpi, colors, language, policy, backdrop)
                        {
                            folder = Some((target, name));
                        }
                    }
                    DriveModal::Info(info) => {
                        window_file_info_dialog::show(
                            h, dpi, colors, language, policy, backdrop, &info,
                        );
                    }
                    DriveModal::Logout => {
                        if window_logout_dialog::prompt(h, dpi, colors, language, policy, backdrop)
                        {
                            action = Some(Action::Logout);
                        }
                    }
                    DriveModal::WriteNotice(notice) => {
                        window_write_consent::show(
                            h,
                            dpi,
                            colors,
                            language,
                            window_write_consent::ConsentContent::Notice {
                                title: language.text(
                                    "Storage editing is unavailable",
                                    "Запись в хранилище недоступна",
                                ),
                                body: notice.body,
                                next: notice.next,
                            },
                            backdrop,
                            policy == crate::motion::Policy::Full,
                        );
                    }
                }
                if IsWindow(h) != 0 {
                    let _after = FlushAfterState(data, h);
                    if let Ok(mut state) = data.state.try_borrow_mut()
                        && !state.closing
                    {
                        if let Some((target, name)) = folder {
                            state.error = state
                                .ctl
                                .dispatch_folder_create_at(target, name)
                                .err()
                                .unwrap_or_default();
                            SetTimer(h, PULSE, 75, None);
                        }
                        if let Some(action) = action {
                            state.dispatch(h, action);
                        }
                        state.invalidate(h);
                    }
                }
            }
            return 0;
        }
        welcome_host::SHOW_LANGUAGE => {
            let next = data.state.try_borrow_mut().ok().and_then(|mut state| {
                let observe = state.login_probe_pending;
                state.take_welcome_language(h).map(|args| (args, observe))
            });
            if let Some(((anchor, dpi, palette, language, policy, page), observe)) = next {
                // Only copy appearance and HWND bounds. Nested popup GDI and
                // redraw may re-enter this owner; no State borrow is retained.
                let selected =
                    welcome_language_menu::pick(h, anchor, dpi, palette, language, policy, observe);
                if IsWindow(h) != 0 {
                    let _after = FlushAfterState(data, h);
                    if let Ok(mut state) = data.state.try_borrow_mut() {
                        state.finish_welcome_language(h, page, selected);
                    }
                }
            }
            return 0;
        }
        SEARCH_SYNC => {
            data.search_posted.set(false);
            let _after = FlushAfterState(data, h);
            if let Ok(mut state) = data.state.try_borrow_mut()
                && data.search_pending.replace(false)
            {
                if data.search_pill_dirty.replace(false) {
                    state.invalidate_search_pill(h);
                }
                state.sync_search_input(h);
            }
            return 0;
        }
        // The dirty region is always cleared and drawn by WM_PAINT (no
        // separate class background erase, avoiding flashes on every drag).
        WM_ERASEBKGND => return 1,
        _ => {}
    }
    let _after = FlushAfterState(data, h);
    let Ok(mut a) = data.state.try_borrow_mut() else {
        if msg == WM_PAINT {
            // Do not leave an undeliverable low-priority WM_PAINT spinning in
            // a native modal loop, and don't silently lose the invalidation.
            data.paint_deferred.set(true);
            ValidateRect(h, null());
            return 0;
        }
        return DefWindowProcW(h, msg, w, l);
    };
    if msg == WM_TIMER && w == PULSE && a.policy.is_due(a.last_input.elapsed(), IsIconic(h) != 0) {
        a.lock_profile(h);
    }
    if a.locked {
        match msg {
            WM_PAINT => {
                a.paint_lock(h);
                return 0;
            }
            WM_LBUTTONUP | WM_KEYDOWN if msg == WM_LBUTTONUP || w == usize::from(VK_RETURN) => {
                a.unlock_profile(h);
                return 0;
            }
            WM_MOUSEFIRST..=WM_MOUSELAST
            | WM_KEYDOWN
            | WM_KEYUP
            | WM_CHAR
            | WM_COMMAND
            | WM_CONTEXTMENU
            | PREVIEW
            | FRAME_TICK
            | WM_VSCROLL => return 0,
            WM_TIMER if w != PULSE => return 0,
            _ => {}
        }
    }
    if matches!(msg, WM_CAPTURECHANGED | WM_CANCELMODE | WM_MOUSELEAVE) {
        a.welcome_cancel_press();
    }
    let wheel_dispatched =
        (msg == WM_MOUSEWHEEL && a.smoke_settings_scroll_only).then(Instant::now);
    if matches!(msg, WM_MOUSEFIRST..=WM_MOUSELAST | WM_KEYFIRST..=WM_KEYLAST | WM_VSCROLL | WM_CAPTURECHANGED)
    {
        a.settings_warm_input();
    }
    match msg {
        WM_CREATE => {
            a.depth = effective_dpi(h, 96);
            let instance = GetModuleHandleW(null());
            a.edit = CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_TABSTOP | WS_CLIPSIBLINGS | ES_AUTOHSCROLL as u32,
                0,
                0,
                8,
                8,
                h,
                null_mut(),
                instance,
                null(),
            );
            if a.edit.is_null() {
                return -1;
            }
            data.search.set_edit(a.edit);
            SendMessageW(a.edit, EM_SETLIMITTEXT, 256, 0);
            a.edit_layout(h, true);
            a.refresh_colors(h);
            SetTimer(h, PULSE, 75, None);
            return 0;
        }
        WM_GETMINMAXINFO if l != 0 => {
            let m = &mut *(l as *mut MINMAXINFO);
            m.ptMinTrackSize.x = paint::px(a.depth, 756);
            m.ptMinTrackSize.y = paint::px(a.depth, 525);
            return 0;
        }
        WM_THEMECHANGED | WM_SYSCOLORCHANGE | WM_SETTINGCHANGE => {
            a.inactive_backdrop = None;
            a.refresh_colors(h);
            a.update_content_motion(h);
            a.advance_suggestions(h, Instant::now());
            return 0;
        }
        WM_NCACTIVATE => {
            desktop_host::apply_window_border(h, a.colors, w != 0);
            // Normal caption drawing, sizing and hit testing remain Win32-owned.
        }
        WM_TIMER if w == PRIVACY_SHIELD_TIMER => {
            let continuing = a.privacy_since.is_some_and(|since| {
                a.inactive_backdrop
                    .as_ref()
                    .map_or(since.elapsed() < inactive_backdrop::OPEN_TIME, |frame| {
                        frame.is_opening(since.elapsed(), true)
                    })
            });
            if !continuing {
                KillTimer(h, PRIVACY_SHIELD_TIMER);
            }
            a.invalidate(h);
            return 0;
        }
        WM_PAINT if a.privacy_since.is_some() => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            if !dc.is_null() {
                let mut rc = RECT::default();
                if GetClientRect(h, &mut rc) != 0 {
                    let l = a.layout(h);
                    let elapsed = a
                        .privacy_since
                        .map_or(Duration::ZERO, |since| since.elapsed());
                    let animate = a.motion_policy() == crate::motion::Policy::Full;
                    let mut painted = a
                        .inactive_backdrop
                        .as_ref()
                        .is_some_and(|frame| frame.paint_opening(dc, rc, elapsed, animate));
                    if !painted && !a.welcome_visible() {
                        // If the owner DPI/client changed, rebuild from its
                        // normal renderer, never stretch a previous bitmap.
                        a.inactive_backdrop = inactive_backdrop::InactiveBackdrop::capture(
                            l.client.w,
                            l.client.h,
                            l.dpi,
                            a.colors,
                            |target| a.paint_backdrop_scene(h, target, l),
                        );
                        painted = a
                            .inactive_backdrop
                            .as_ref()
                            .is_some_and(|frame| frame.paint_opening(dc, rc, elapsed, animate));
                    }
                    if !painted {
                        inactive_backdrop::paint_solid(dc, rc, a.colors.background);
                    }
                }
            }
            EndPaint(h, &ps);
            return 0;
        }
        WM_PAINT => {
            let paint_started = (a.smoke || a.frame_diagnostics.is_some()).then(Instant::now);
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            let mut suggestions_drawn = None;
            let mut drive_drawn = false;
            let mut empty_drawn = None;
            let mut tab_drive = None;
            let mut shown_drive_scroll = None;
            let mut diagnostic_drive = None;
            let mut brand_painted = false;
            if !dc.is_null() && a.welcome_visible() {
                let mut client = RECT::default();
                GetClientRect(h, &mut client);
                let rect = Rect::from_win(client);
                let drawn = crate::motion_surface::buffered_frame(dc, rect, |target| {
                    a.paint_welcome(h, target)
                }) || a.paint_welcome(h, dc);
                let dirty = Rect::from_win(ps.rcPaint);
                let controls = a.welcome_probe_pending
                    && a.welcome_layout(h).is_some_and(|layout| {
                        [
                            window_welcome::Hit::OpenOffline,
                            window_welcome::Hit::OpenTelegram,
                        ]
                        .into_iter()
                        .all(|hit| {
                            layout.targets().iter().any(|target| {
                                target.hit == hit && covers_damage(dirty, target.rect)
                            })
                        })
                    });
                let login_page = (a.login_probe_pending && drawn)
                    .then(|| a.welcome_model().map(|model| model.page))
                    .flatten()
                    .filter(|_| {
                        a.welcome_layout(h).is_some_and(|layout| {
                            let witness = layout.startup_witness();
                            [witness.brand_icon, witness.brand_title, witness.title]
                                .into_iter()
                                .all(|r| covers_damage(dirty, r))
                                && layout
                                    .targets()
                                    .iter()
                                    .filter(|t| {
                                        matches!(
                                            t.hit,
                                            window_welcome::Hit::Submit
                                                | window_welcome::Hit::OpenOffline
                                                | window_welcome::Hit::RetryConnection
                                        )
                                    })
                                    .all(|t| covers_damage(dirty, t.rect))
                                && witness
                                    .feedback
                                    .is_none_or(|rect| covers_damage(dirty, rect))
                        })
                    });
                EndPaint(h, &ps);
                if let Some(page) = login_page {
                    let serial = a
                        .login_probe_paint
                        .map_or(1, |shown| shown.serial.saturating_add(1));
                    a.login_probe_paint = Some(welcome_smoke::LoginPaint { page, serial });
                }
                if a.welcome_probe_pending {
                    a.welcome_probe_last_paint = Some((rect, dirty, drawn, controls));
                    // Every control the witness reads must be painted. A
                    // desktop may clip client gutters or the title bar,
                    // which are not a proxy for visible onboarding content.
                    a.welcome_probe_landing_presented |= drawn && controls;
                }
                return 0;
            }
            if !dc.is_null() && a.ctl.snapshot().scope == Scope::Settings {
                paint::retire_table_row_surfaces();
                let sample = a.settings_body_frame();
                let mut settings_paint = (false, false, None);
                // Stationary sheet AA uses a complete private backdrop even
                // for a small damage rect. BeginPaint still clips the final
                // publish to damage; only the moving content is cropped in
                // the inner compositor. A sliced/uninitialized canvas at an
                // outer edge must not produce a different native fallback.
                let mut bounds = RECT::default();
                GetClientRect(h, &mut bounds);
                let client = Rect::from_win(bounds);
                let output = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) as usize;
                if !data.settings_back_buffer.borrow_mut().paint(
                    dc,
                    client,
                    output,
                    sample.is_some() || a.settings_scroll_pending(),
                    |buffer| {
                        settings_paint = a.paint_settings_frame(h, buffer, sample);
                        settings_paint.0
                    },
                ) {
                    // Resource exhaustion must not expose an intermediate
                    // clear/alpha overlay on a visible window.
                    settings_paint = a.paint_settings_frame(h, dc, None);
                }
                let (drawn, composited, shown_scroll) = settings_paint;
                EndPaint(h, &ps);
                let ended = paint_started.map(|_| Instant::now());
                if drawn && sample.is_none() {
                    a.settings_warm_after_paint(h);
                }
                if drawn
                    && (!composited || sample.is_some_and(visible_motion))
                    && let Some(scroll) = shown_scroll
                {
                    a.confirm_scroll_presented(scroll, Rect::from_win(ps.rcPaint));
                }
                if let Some(started) = paint_started
                    && a.frame_diagnostics.is_some()
                {
                    let route = a.diagnostic_route();
                    let geometry = a.geometry_seq;
                    let offset = shown_scroll.map_or(
                        a.settings.scroll,
                        scroll_host::ScrollPresentation::offset_px,
                    );
                    let full_destination = shown_scroll
                        .is_some_and(|p| covers_damage(Rect::from_win(ps.rcPaint), p.viewport()));
                    if let Some(diagnostics) = a.frame_diagnostics.as_mut() {
                        diagnostics.paint(frame_diagnostics::Paint {
                            route,
                            window: diagnostic_window_kind(h),
                            geometry,
                            offset,
                            started,
                            ended: ended.unwrap_or(started),
                            drawn,
                            visible: drawn && (!composited || sample.is_some_and(visible_motion)),
                            full_destination,
                        });
                    }
                }
                if a.smoke_settings_scroll_only {
                    if let Some(started) = paint_started
                        && sample.is_none()
                        && let Some(scroll) = shown_scroll
                    {
                        let proof = settings_scroll_perf_smoke::Paint {
                            offset: scroll.offset_px(),
                            viewport: scroll.viewport(),
                            dirty: Rect::from_win(ps.rcPaint),
                            drawn: drawn && (!composited || sample.is_some_and(visible_motion)),
                            started,
                            ended: ended.unwrap_or(started),
                        };
                        if let Err(error) = settings_scroll_perf_smoke::record_paint(&mut a, proof)
                        {
                            a.smoke_error = Some(error);
                            PostMessageW(h, WM_CLOSE, 0, 0);
                        }
                    }
                    return 0;
                }
                if let Some(started) = paint_started
                    && a.smoke_tabs_only
                {
                    let ended = ended.unwrap_or(started);
                    // Geometry is read after marking EndPaint complete; it
                    // doesn't inflate either latency or paint duration.
                    let layout = a.settings_layout(h);
                    let v = State::settings_body_rect(&layout);
                    let dirty = Rect::from_win(ps.rcPaint);
                    let proof = tab_latency_smoke::Paint {
                        route: tab_latency_smoke::Route::Settings(a.settings.active),
                        generation: a.settings_entrance_generation(),
                        full_destination: covers_damage(dirty, Rect::new(v.x, v.y, v.w, v.h)),
                        drawn,
                        visible: drawn && (!composited || sample.is_some_and(visible_motion)),
                        active: sample.is_some(),
                        composited,
                        started,
                        ended,
                    };
                    if let Err(error) = tab_latency_smoke::record_paint(&mut a, proof) {
                        a.smoke_error = Some(error);
                        PostMessageW(h, WM_CLOSE, 0, 0);
                    }
                    return 0;
                }
                if let Some(started) = paint_started
                    && let Err(error) = settings_smoke::record_tab(
                        h,
                        &mut a,
                        sample,
                        composited,
                        started,
                        ended.unwrap_or(started),
                    )
                {
                    a.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                }
                if a.smoke
                    && let Err(error) = settings_smoke::record_presented(h, &mut a, None)
                {
                    a.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                }
                return 0;
            }
            data.settings_back_buffer.borrow_mut().clear();
            let measuring_drive = a.smoke_drive_scroll.measuring();
            if !dc.is_null() {
                let layout = a.layout(h);
                let layout = if let Some(blend) = a.category_blend() {
                    layout.with_category_blend(blend)
                } else {
                    layout
                };
                let layout = if let Some((hit, scale)) = a.filter_press_frame() {
                    layout.with_filter_press(hit, scale)
                } else {
                    layout
                };
                let wanted = layout
                    .thumbnail_candidates(a.ctl.snapshot())
                    .map(|row| row.id.clone())
                    .collect();
                if a.ctl.set_visible_thumbnails(wanted) {
                    SetTimer(h, PULSE, 75, None);
                }
                let frame = a.ctl.snapshot();
                let dirty = Rect::from_win(ps.rcPaint);
                let motion_sample = a.motion_frame();
                let mut render_base = |target, damage| {
                    empty_drawn = None;
                    let render = |surface, region, smoke_check| {
                        paint::render(
                            surface,
                            layout,
                            region,
                            frame,
                            a.hover,
                            a.colors,
                            &a.error,
                            auth_label(frame),
                            frame.permits("login_qr"),
                            smoke_check,
                        )
                    };
                    if motion_sample.is_some_and(|sample| {
                        crate::motion_surface::composite_enter(
                            target,
                            layout.client,
                            layout.motion_body(),
                            layout.dpi,
                            sample,
                            a.colors.background,
                            |surface| render(surface, layout.client, false).drawn,
                        )
                    }) {
                        return (
                            paint::PaintResult {
                                drawn: true,
                                explicitly_cleared: false,
                            },
                            true,
                        );
                    }
                    if a.has_empty_transition() {
                        let mut observed = paint::PaintResult::default();
                        let mut sampled = None;
                        if crate::motion_surface::buffered_frame(target, layout.client, |surface| {
                            observed = render(surface, layout.client, false);
                            sampled = a.animate_empty(surface, layout);
                            observed.drawn
                        }) {
                            empty_drawn = sampled;
                            return (observed, false);
                        }
                    }
                    (
                        render(
                            target,
                            damage,
                            a.smoke
                                && !a.smoke_tab_latency.measuring()
                                && !measuring_drive
                                && frame.ready
                                && frame.catalog_loaded,
                        ),
                        false,
                    )
                };
                let now = Instant::now();
                let (observed, animated) = if a.suggestion_geometry(h, now).is_some() {
                    let mut base = (paint::PaintResult::default(), false);
                    // Transparent entrance and the base content reach the
                    // client together, as a single completed GDI blit.
                    if crate::motion_surface::buffered_frame(dc, layout.client, |surface| {
                        base = render_base(surface, layout.client);
                        if base.0.drawn {
                            suggestions_drawn = a.render_suggestions(h, surface, now);
                        }
                        base.0.drawn
                    }) {
                        base
                    } else {
                        let base = render_base(dc, dirty);
                        if base.0.drawn {
                            suggestions_drawn = a.render_suggestions(h, dc, now);
                        }
                        base
                    }
                } else {
                    render_base(dc, dirty)
                };
                let ready = frame.ready && frame.catalog_loaded;
                let painted_scope = frame.scope;
                // The Drive entrance affects only the content beneath this
                // stationary header; its visibility is proved independently.
                if (a.brand_startup_pending || a.welcome_probe_pending)
                    && ready
                    && painted_scope == Scope::Drive
                    && observed.drawn
                {
                    let (icon, title) = layout.header_brand_rects();
                    brand_painted = covers_damage(dirty, icon) && covers_damage(dirty, title);
                }
                drive_drawn = observed.drawn
                    && painted_scope == Scope::Drive
                    && ready
                    && dirty.x <= layout.list.x
                    && dirty.y <= layout.list.y
                    && dirty.right() >= layout.list.right()
                    && dirty.bottom() >= layout.list.bottom();
                let visible_sample = empty_drawn.or(if animated { motion_sample } else { None });
                if observed.drawn && ready && visible_sample.is_none_or(visible_motion) {
                    shown_drive_scroll = a.drive_scroll_presentation(layout);
                }
                if let Some(started) = paint_started
                    && a.frame_diagnostics.is_some()
                {
                    diagnostic_drive = Some(frame_diagnostics::Paint {
                        route: frame_diagnostics::Route::View(painted_scope),
                        window: diagnostic_window_kind(h),
                        geometry: a.geometry_seq,
                        offset: layout.scroll,
                        started,
                        ended: started,
                        drawn: observed.drawn && ready,
                        visible: observed.drawn && visible_sample.is_none_or(visible_motion),
                        full_destination: covers_damage(dirty, layout.list),
                    });
                }
                if let Some(started) = paint_started
                    && a.smoke_tabs_only
                {
                    let sample = visible_sample;
                    tab_drive = Some(tab_latency_smoke::Paint {
                        route: tab_latency_smoke::Route::Drive(painted_scope),
                        generation: a.drive_empty_entrance_generation(),
                        full_destination: covers_damage(dirty, layout.motion_body()),
                        drawn: observed.drawn && ready,
                        visible: observed.drawn && sample.is_none_or(visible_motion),
                        active: sample.is_some(),
                        composited: sample.is_some(),
                        started,
                        ended: started, // stamped immediately after EndPaint
                    });
                }
                if a.smoke && animated && !measuring_drive && !a.smoke_tabs_only {
                    if let Some(sample) = motion_sample {
                        if let Err(error) = settings_smoke::record(h, &mut a, layout, sample) {
                            a.smoke_error = Some(error);
                            PostMessageW(h, WM_CLOSE, 0, 0);
                        }
                    }
                }
                if a.smoke && ready && !animated && dirty == layout.client && observed.drawn {
                    a.paint_seq = a.paint_seq.saturating_add(1);
                    a.last_full_paint = Some(PaintEvidence {
                        serial: a.paint_seq,
                        scope: painted_scope,
                        geometry: a.geometry_seq,
                        client: layout.client,
                        dpi: layout.dpi,
                        cleared: observed.explicitly_cleared,
                    });
                }
            }
            EndPaint(h, &ps);
            let ended = paint_started.map(|_| Instant::now());
            if brand_painted {
                a.brand_startup_presented |= a.brand_startup_pending;
                a.welcome_probe_drive_presented |= a.welcome_probe_pending;
            }
            if let Some(scroll) = shown_drive_scroll {
                a.confirm_scroll_presented(scroll, Rect::from_win(ps.rcPaint));
            }
            if let Some(mut paint) = diagnostic_drive
                && let Some(diagnostics) = a.frame_diagnostics.as_mut()
            {
                paint.ended = ended.unwrap_or(paint.started);
                diagnostics.paint(paint);
            }
            if a.smoke_tabs_only {
                if let Some(mut proof) = tab_drive {
                    proof.ended = ended.unwrap_or(proof.started);
                    if let Err(error) = tab_latency_smoke::record_paint(&mut a, proof) {
                        a.smoke_error = Some(error);
                        PostMessageW(h, WM_CLOSE, 0, 0);
                    }
                }
                return 0;
            }
            if let Some(started) = paint_started
                && measuring_drive
            {
                if let Err(error) = drive_scroll_smoke::record_paint(
                    &mut a,
                    drive_drawn,
                    started,
                    ended.unwrap_or(started),
                ) {
                    a.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                }
                return 0;
            }
            if a.smoke
                && let Err(error) = search_smoke::record_edit_hover_presented(h, &mut a)
            {
                a.smoke_error = Some(error);
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            if a.smoke
                && search_host::synthetic_suggestions_enabled()
                && let Some(opacity) = suggestions_drawn
                && let Err(error) = search_smoke::record_suggestions_presented(h, &mut a, opacity)
            {
                a.smoke_error = Some(error);
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            if a.smoke
                && let Err(error) = settings_smoke::record_presented(h, &mut a, empty_drawn)
            {
                a.smoke_error = Some(error);
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
            return 0;
        }
        FRAME_TICK | WM_TIMER if msg == FRAME_TICK || w == MOTION_TIMER => {
            if msg == WM_TIMER {
                if !a.frame_clock.uses_window_timer() {
                    return 0;
                }
                a.frame_clock.record_window_timer();
            }
            let active = a.frame_clock.roles();
            if active & frame_clock::MOTION != 0 {
                a.animation_pulse(h);
            }
            if active & frame_clock::SEARCH != 0 {
                a.advance_suggestions(h, Instant::now());
            }
            if active & welcome_host::WELCOME_MOTION != 0 {
                a.welcome_motion_pulse(h, Instant::now());
            }
            if a.frame_diagnostics.is_some() {
                a.observe_wheel_clock(h, Instant::now());
            }
            return 0;
        }
        WM_TIMER if w == welcome_host::WELCOME_TIMER => {
            a.welcome_timer(h);
            return 0;
        }
        WM_TIMER if w == PULSE => {
            if !a.suggestion_timer {
                a.advance_suggestions(h, Instant::now());
            }
            if a.pulse(h) {
                drop(a);
                DestroyWindow(h);
            }
            return 0;
        }
        WM_MOUSEWHEEL if a.welcome_visible() => return 0,
        WM_MOUSEWHEEL => {
            // Mouse wheel lParam is screen-relative. An exposed quick result
            // should not scroll the file table underneath its own rectangle.
            let (x, y) = coords(l);
            let mut p = POINT { x, y };
            if ScreenToClient(h, &mut p) == 0
                || a.suggestion_pointer(h, p.x, p.y, Instant::now()).0
                || !a.wheel_owns_point(h, p.x, p.y)
            {
                return 0;
            }
            if let Some(dispatched) = wheel_dispatched
                && let Err(error) =
                    settings_scroll_perf_smoke::record_wheel(&mut a, w, l, dispatched)
            {
                a.smoke_error = Some(error);
                PostMessageW(h, WM_CLOSE, 0, 0);
                return 0;
            }
            let delta = (w >> 16) as u16 as i16 as i32;
            if delta != 0 && a.frame_diagnostics.is_some() {
                let route = a.diagnostic_route();
                let offset = a.diagnostic_offset();
                let geometry = a.geometry_seq;
                let window = diagnostic_window_kind(h);
                if let Some(diagnostics) = a.frame_diagnostics.as_mut() {
                    diagnostics.wheel_input(route, window, geometry, offset, Instant::now());
                }
            }
            a.wheel_input(h, delta);
            if a.frame_diagnostics.is_some() {
                a.observe_wheel_clock(h, Instant::now());
            }
            return 0;
        }
        WM_LBUTTONDOWN if a.welcome_visible() => {
            let (x, y) = coords(l);
            a.welcome_press(h, x, y);
            return 0;
        }
        WM_LBUTTONUP if a.welcome_visible() => {
            let (x, y) = coords(l);
            a.welcome_release(h, x, y);
            return 0;
        }
        WM_LBUTTONDBLCLK | WM_CONTEXTMENU if a.welcome_visible() => return 0,
        WM_LBUTTONDOWN => {
            let (x, y) = coords(l);
            if a.smoke_tabs_only
                && let Err(error) = tab_latency_smoke::observe_down(&mut a, x, y, Instant::now())
            {
                a.smoke_error = Some(error);
                PostMessageW(h, WM_CLOSE, 0, 0);
                return 0;
            }
            if a.suggestion_capture {
                a.suggestion_capture = false;
                a.search_suggestions.cancel_press();
            }
            if data.search_pending.get() {
                a.sync_search_input(h);
            }
            let now = Instant::now();
            let (over, choice) = a.suggestion_pointer(h, x, y, now);
            if over {
                // Keep real EDIT focus during the pointer pair, like upstream
                // mousedown preventDefault. An inert row also consumes input.
                if let Some(index) = choice {
                    a.search_suggestions.press(index, now);
                }
                a.suggestion_capture = true;
                if GetCapture().is_null() {
                    SetCapture(h);
                }
                return 0;
            }
            a.bulk_press = None;
            if a.ctl.snapshot().scope != Scope::Settings && !a.ctl.snapshot().selected.is_empty() {
                let hit = a.content_hit(h, x, y);
                if matches!(hit, Hit::Bulk(_) | Hit::SelectionBar) {
                    a.bulk_press = Some((hit, a.ctl.snapshot().selected.clone()));
                    if GetCapture().is_null() {
                        SetCapture(h);
                    }
                    return 0;
                }
            }
            if a.scrollbar_down(h, x, y) {
                if let Some(diagnostics) = a.frame_diagnostics.as_mut() {
                    diagnostics.cancel_wheel();
                }
                return 0;
            }
            if a.ctl.snapshot().scope != Scope::Settings {
                let hit = a.content_hit(h, x, y);
                if a.begin_filter_press(h, hit) {
                    a.filter_grab = Some(hit);
                    if GetCapture().is_null() {
                        SetCapture(h);
                    }
                    return 0;
                }
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE => {
            if a.bulk_press.take().is_some() {
                if msg == WM_CANCELMODE && GetCapture() == h {
                    ReleaseCapture();
                }
                return 0;
            }
            if a.suggestion_capture {
                // Retain the consumed-up marker but disarm the pick. Never
                // click underlying content if capture/DPI changed mid-press.
                a.search_suggestions.cancel_press();
                if msg == WM_CANCELMODE && GetCapture() == h {
                    ReleaseCapture();
                }
                return 0;
            }
            if a.filter_grab.take().is_some() {
                a.end_filter_press(h);
                if msg == WM_CANCELMODE && GetCapture() == h {
                    ReleaseCapture();
                }
                return 0;
            }
            if a.scrollbar_cancel() {
                return 0;
            }
        }
        WM_SETCURSOR if (l as u32 & 0xffff) == HTCLIENT => {
            let mut p = cursor();
            if ScreenToClient(h, &mut p) != 0
                && a.suggestion_pointer(h, p.x, p.y, Instant::now())
                    .1
                    .is_some()
            {
                let hand = LoadCursorW(null_mut(), IDC_HAND);
                if !hand.is_null() {
                    SetCursor(hand);
                    return 1;
                }
            }
        }
        WM_MOUSEMOVE => {
            let (x, y) = coords(l);
            if a.scrollbar_drag(h, y) || a.ctl.snapshot().scope == Scope::Settings {
                return 0;
            }
            let (over, choice) = a.suggestion_pointer(h, x, y, Instant::now());
            let prior_popup_hover = std::mem::replace(&mut a.suggestion_hover, choice);
            if prior_popup_hover != choice {
                a.invalidate(h);
            }
            let next = if over {
                Hit::Nothing
            } else {
                a.content_hit(h, x, y)
            };
            if a.search_edit
                .set_hovered(matches!(next, Hit::Search | Hit::SearchClear))
            {
                a.invalidate_search_pill(h);
            }
            if a.hover != next {
                if a.hover == Hit::Nothing && next != Hit::Nothing {
                    let mut track = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: h,
                        dwHoverTime: 0,
                    };
                    TrackMouseEvent(&mut track);
                }
                let layout = a.layout(h);
                for r in [
                    layout.hover_dirty_rect(a.hover),
                    layout.hover_dirty_rect(next),
                ]
                .into_iter()
                .flatten()
                {
                    InvalidateRect(h, &r.win(), 0);
                }
                a.hover = next;
            }
            if over && prior_popup_hover.is_none() {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: h,
                    dwHoverTime: 0,
                };
                TrackMouseEvent(&mut track);
            }
            return 0;
        }
        WM_MOUSELEAVE => {
            if a.suggestion_hover.take().is_some() {
                a.invalidate(h);
            }
            if a.search_edit.set_hovered(false) {
                a.invalidate_search_pill(h);
            }
            if let Some(r) = a.layout(h).hover_dirty_rect(a.hover) {
                InvalidateRect(h, &r.win(), 0);
            }
            a.hover = Hit::Nothing;
            return 0;
        }
        WM_LBUTTONUP if a.bulk_press.is_some() => {
            let (x, y) = coords(l);
            let pressed = a.bulk_press.take();
            if GetCapture() == h {
                ReleaseCapture();
            }
            if let Some((hit @ Hit::Bulk(_), ids)) = pressed
                && ids == a.ctl.snapshot().selected
                && a.content_hit(h, x, y) == hit
            {
                a.act_pointer(h, hit, false, cursor(), w);
            }
            return 0;
        }
        WM_LBUTTONUP if a.suggestion_capture => {
            let (x, y) = coords(l);
            if data.search_pending.get() {
                a.sync_search_input(h);
            }
            a.complete_suggestion_pointer(h, x, y, Instant::now());
            return 0;
        }
        WM_LBUTTONUP if a.scrollbar_cancel() => {
            drop(a);
            scroll_host::release_scroll_capture(h);
            return 0;
        }
        WM_LBUTTONUP if a.ctl.snapshot().scope == Scope::Settings => {
            if a.filter_grab.take().is_some() {
                a.end_filter_press(h);
                if GetCapture() == h {
                    ReleaseCapture();
                }
                return 0;
            }
            let (x, y) = coords(l);
            let accepted_at = a.smoke_tabs_only.then(Instant::now);
            if let Some(hit) = a.settings_pointer(h, x, y) {
                if let Some(at) = accepted_at
                    && let Err(error) =
                        tab_latency_smoke::observe_settings_release(&mut a, hit, x, y, at)
                {
                    a.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                    return 0;
                }
                a.settings_action(h, hit);
            }
            return 0;
        }
        WM_LBUTTONDBLCLK if a.ctl.snapshot().scope == Scope::Settings => return 0,
        WM_LBUTTONUP | WM_LBUTTONDBLCLK => {
            let (x, y) = coords(l);
            let now = Instant::now();
            if msg == WM_LBUTTONDBLCLK && a.follows_suggestion_click(x, y, now) {
                a.ignore_release = true;
                return 0;
            }
            if msg == WM_LBUTTONUP && a.ignore_release {
                a.ignore_release = false;
                if a.filter_grab.take().is_some() {
                    a.end_filter_press(h);
                    if GetCapture() == h {
                        ReleaseCapture();
                    }
                }
                return 0;
            }
            if msg == WM_LBUTTONDBLCLK {
                a.ignore_release = true;
            }

            if a.suggestion_pointer(h, x, y, now).0 {
                return 0;
            }
            let hit = a.content_hit(h, x, y);
            // A row drag ending over a floating action is not a button click.
            if matches!(hit, Hit::Bulk(_) | Hit::SelectionBar) && a.filter_grab.is_none() {
                return 0;
            }
            if msg == WM_LBUTTONUP {
                if let Some(grab) = a.filter_grab.take() {
                    a.end_filter_press(h);
                    if GetCapture() == h {
                        ReleaseCapture();
                    }
                    if grab != hit {
                        return 0; // no click on a different control or outside
                    }
                    if matches!(grab, Hit::DateFilter | Hit::SizeFilter | Hit::Filters) {
                        a.restore_filter_before_popup(h, grab);
                    }
                }
            }
            let mut point = POINT { x, y };
            ClientToScreen(h, &mut point);
            // Dispatch selection on button-up. A double-click opens only actual entries.
            if msg == WM_LBUTTONUP || matches!(hit, Hit::Cell(_)) {
                if a.smoke_tabs_only
                    && msg == WM_LBUTTONUP
                    && let Err(error) =
                        tab_latency_smoke::observe_drive_release(&mut a, hit, x, y, now)
                {
                    a.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                    return 0;
                }
                a.act_pointer(h, hit, msg == WM_LBUTTONDBLCLK, point, w);
            }
            return 0;
        }
        WM_CONTEXTMENU if a.ctl.snapshot().scope == Scope::Settings => return 0,
        WM_CONTEXTMENU => {
            let (sx, sy) = coords(l);
            let p = if sx == -1 && sy == -1 {
                cursor()
            } else {
                POINT { x: sx, y: sy }
            };
            let mut c = p;
            ScreenToClient(h, &mut c);
            if a.suggestion_pointer(h, c.x, c.y, Instant::now()).0 {
                return 0;
            }
            let d = a.content_hit(h, c.x, c.y);
            let frame = a.ctl.snapshot();
            if sx == -1 && sy == -1 && !frame.selected.is_empty() {
                // Shift+F10 / context-menu key targets the first selected item
                // at its actual row position instead of the mouse's location.
                if let Some(i) = frame
                    .rows
                    .iter()
                    .position(|row| frame.selected.contains(&row.id))
                {
                    let layout = a.layout(h);
                    let r = layout.cell(i).overlap(layout.list).unwrap_or(layout.list);
                    let mut at = POINT {
                        x: r.x + r.w / 2,
                        y: r.y + r.h / 2,
                    };
                    ClientToScreen(h, &mut at);
                    a.selection_menu(h, at);
                }
            } else if let Hit::Cell(i) | Hit::Check(i) | Hit::RowMenu(i) = d {
                if frame.selected.len() > 1
                    && frame
                        .rows
                        .get(i)
                        .is_some_and(|row| frame.selected.contains(&row.id))
                {
                    a.selection_menu(h, p);
                } else {
                    a.row_menu(h, i, p, false);
                }
            } else if !frame.selected.is_empty() {
                a.selection_menu(h, p);
            }
            return 0;
        }
        WM_KEYDOWN => {
            if a.welcome_visible() {
                if a.welcome_key(h, w as u16, down(VK_SHIFT)) {
                    return 0;
                }
            } else if a.ctl.snapshot().scope == Scope::Settings {
                if a.settings_key(h, w as u16) {
                    return 0;
                }
            } else if a.key(h, w as u16) {
                return 0;
            }
        }
        PREVIEW => {
            let snapshot = a.ctl.snapshot();
            let Some(item) = snapshot.preview.clone() else {
                return 0;
            };
            let dpi = a.depth;
            let colors = a.colors;
            let language = snapshot.language;
            let raster = snapshot.retained_thumbnail(&item.id);
            let caps = preview_dialog::Capabilities {
                download: snapshot.permits("download") && snapshot.row(&item.id).is_some(),
                motion: a.motion_policy() == crate::motion::Policy::Full && !colors.high_contrast,
            };
            let backdrop = if caps.motion { a.app_backdrop(h) } else { None };
            let observer: Option<preview_dialog::PreviewObserver> = (a.smoke
                && search_host::synthetic_suggestions_enabled())
            .then_some(search_smoke::observe_preview_open as preview_dialog::PreviewObserver);
            // Let this real Win32 owner process paint, actor and focus events.
            drop(a);
            drop(_after);
            let exit = preview_dialog::show(
                h,
                dpi,
                colors,
                language,
                &item,
                raster.as_deref(),
                backdrop,
                caps,
                observer,
            );
            if IsWindow(h) != 0 {
                let _after = FlushAfterState(data, h);
                if let Ok(mut state) = data.state.try_borrow_mut() {
                    state.dispatch(h, Action::DismissPreview);
                    if exit == preview_dialog::Exit::Download {
                        let live = state.ctl.snapshot();
                        if live.permits("download")
                            && let Some(row) = live.row(&item.id).cloned()
                        {
                            state.download(h, &row.id, &row.name);
                        }
                    }
                }
            }
            return 0;
        }
        WM_CLOSE => {
            if !a.closing {
                crate::window_lifecycle::record(crate::window_lifecycle::Event::MainClose);
                a.dismiss_suggestions(h);
                a.welcome_teardown(h);
                a.closing = true;
                a.settings_warm_disarm(h);
                a.ctl.request_shutdown();
                SetTimer(h, PULSE, 75, None);
            }
            if a.ctl.shutdown_ready() {
                drop(a);
                DestroyWindow(h);
            }
            return 0;
        }
        WM_DESTROY => {
            crate::window_lifecycle::record(crate::window_lifecycle::Event::MainDestroyed);
            a.welcome_teardown(h);
            a.desktop.tray.take();
            a.settings_warm_disarm(h);
            KillTimer(h, PRIVACY_SHIELD_TIMER);
            KillTimer(h, PULSE);
            a.frame_clock.stop(h);
            PostQuitMessage(0);
            return 0;
        }
        _ => {}
    }
    // DefWindowProc for the caption and sizing frame runs its own modal
    // message pump. Drop before calling it, not after it returns: WM_SIZE,
    // WM_DPICHANGED, and WM_PAINT must see an available app state there.
    drop(a);
    drop(_after);
    DefWindowProcW(h, msg, w, l)
}

fn diagnostic_window_kind(h: HWND) -> frame_diagnostics::WindowKind {
    if unsafe { IsZoomed(h) } != 0 {
        frame_diagnostics::WindowKind::Maximized
    } else {
        frame_diagnostics::WindowKind::Normal
    }
}

fn visible_motion(sample: crate::motion::Frame) -> bool {
    sample.opacity.is_finite() && sample.opacity.clamp(0.0, 1.0) * 255.0 >= 0.5
}
fn covers_damage(dirty: Rect, pane: Rect) -> bool {
    pane.w > 0
        && pane.h > 0
        && dirty.x <= pane.x
        && dirty.y <= pane.y
        && dirty.right() >= pane.right()
        && dirty.bottom() >= pane.bottom()
}

#[derive(Clone, Copy)]
struct PaintEvidence {
    serial: u64,
    scope: Scope,
    geometry: u64,
    client: Rect,
    dpi: u32,
    cleared: bool,
}
#[derive(Clone, Copy)]
struct SmokePending {
    step: SmokeStep,
    before: Rect,
    paint_serial: u64,
    geometry: u64,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SmokeStep {
    Grow,
    Shrink,
    Maximize,
    Restore,
}
const SMOKE_STEPS: [SmokeStep; 4] = [
    SmokeStep::Grow,
    SmokeStep::Shrink,
    SmokeStep::Maximize,
    SmokeStep::Restore,
];
impl SmokeStep {
    fn label(self) -> &'static str {
        match self {
            Self::Grow => "grow",
            Self::Shrink => "shrink",
            Self::Maximize => "maximize",
            Self::Restore => "restore",
        }
    }
    fn observes(self, before: Rect, after: Rect, maximized: bool) -> bool {
        match self {
            Self::Grow => !maximized && after.w > before.w && after.h > before.h,
            Self::Shrink => !maximized && after.w < before.w && after.h < before.h,
            Self::Maximize => maximized && after.w > before.w && after.h > before.h,
            Self::Restore => !maximized && after.w < before.w && after.h < before.h,
        }
    }
}

unsafe fn monitor_work(h: HWND) -> Rect {
    let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0 {
        Rect::from_win(info.rcWork)
    } else {
        Rect::new(
            0,
            0,
            GetSystemMetrics(SM_CXSCREEN),
            GetSystemMetrics(SM_CYSCREEN),
        )
    }
}

unsafe fn smoke_normal_size(h: HWND, big: bool) -> bool {
    let work = monitor_work(h);
    if work.w < 600 || work.h < 430 {
        return false;
    }
    let dpi = effective_dpi(h, 96);
    let small_w = (work.w * 72 / 100)
        .max(paint::px(dpi, 756))
        .min(paint::px(dpi, 840))
        .min(work.w - 70);
    let small_h = (work.h * 72 / 100)
        .max(paint::px(dpi, 525))
        .min(paint::px(dpi, 570))
        .min(work.h - 65);
    let (w, hgt, pad) = if big {
        (
            (work.w * 9 / 10).max(small_w + 30).min(work.w - 26),
            (work.h * 9 / 10).max(small_h + 25).min(work.h - 26),
            12,
        )
    } else {
        (small_w, small_h, 20)
    };
    SetWindowPos(
        h,
        null_mut(),
        work.x + pad,
        work.y + pad,
        w,
        hgt,
        SWP_NOZORDER | SWP_NOACTIVATE,
    ) != 0
}

/// Invoked from the outer GetMessage loop. The state borrow ends before
/// SetWindowPos/ShowWindow, so their synchronous HWND callbacks are real.
unsafe fn advance_resize_smoke(h: HWND, data: &WindowData) {
    enum Next {
        Step(SmokeStep),
        Close,
    }
    let next = {
        let Ok(mut s) = data.state.try_borrow_mut() else {
            return;
        };
        if !s.smoke || s.closing || s.confirmed_smoke || s.smoke_error.is_some() {
            return;
        }
        let frame = s.ctl.snapshot();
        let offline_ready = frame.mode == crate::state::Mode::Offline
            && frame.auth == Auth::Ready
            && frame.ready
            && frame.catalog_loaded
            && s.error.is_empty();
        if !offline_ready || s.ctl.has_pending() {
            return;
        }
        if s.smoke_multiselect_only {
            if IsZoomed(h) == 0 {
                s.smoke_error =
                    Some("Native multi-selection smoke did not get a maximized window.".into());
            } else {
                match multiselect_smoke::advance(h, &mut s) {
                    Ok(false) => return,
                    Ok(true) => {
                        s.confirmed_smoke = true;
                        s.smoke_offline_ready = offline_ready;
                    }
                    Err(error) => s.smoke_error = Some(error),
                }
            }
            PostMessageW(h, WM_CLOSE, 0, 0);
            return;
        }
        if s.smoke_settings_scroll_only {
            match settings_scroll_perf_smoke::advance(h, &mut s) {
                Ok(false) => return,
                Ok(true) => {
                    s.confirmed_smoke = true;
                    s.smoke_offline_ready = offline_ready;
                }
                Err(error) => s.smoke_error = Some(error),
            }
            PostMessageW(h, WM_CLOSE, 0, 0);
            return;
        }
        if s.smoke_tabs_only {
            match tab_latency_smoke::advance(h, &mut s) {
                Ok(false) => return,
                Ok(true) => {
                    s.confirmed_smoke = true;
                    s.smoke_offline_ready = offline_ready;
                }
                Err(error) => s.smoke_error = Some(error),
            }
            PostMessageW(h, WM_CLOSE, 0, 0);
            return;
        }
        if s.smoke_drive_only {
            if IsZoomed(h) == 0 {
                s.smoke_error = Some("The dedicated long-Drive test was not maximized.".into());
                PostMessageW(h, WM_CLOSE, 0, 0);
                return;
            }
            let outcome = drive_scroll_smoke::advance(h, &mut s);
            if s.smoke_scroll_vblank_start.is_none() && s.smoke_drive_scroll.measuring() {
                s.smoke_scroll_vblank_start = Some(s.frame_clock.vblank_frames());
            }
            match outcome {
                Ok(false) => return,
                Ok(true) => {
                    s.confirmed_smoke = true;
                    s.smoke_offline_ready = offline_ready;
                }
                Err(error) => s.smoke_error = Some(error),
            }
            PostMessageW(h, WM_CLOSE, 0, 0);
            return;
        }
        if s.smoke_results.len() == SMOKE_STEPS.len()
            && s.ready_at
                .is_some_and(|time| time.elapsed() >= Duration::from_millis(2250))
        {
            match settings_smoke::advance(h, &mut s) {
                Ok(false) => return,
                Err(error) => {
                    s.smoke_error = Some(error);
                    PostMessageW(h, WM_CLOSE, 0, 0);
                    return;
                }
                Ok(true) => {
                    if search_host::synthetic_suggestions_enabled() {
                        match search_smoke::advance_popout(h, &mut s) {
                            Ok(true) => {}
                            Ok(false) => return,
                            Err(error) => {
                                s.smoke_error = Some(error);
                                PostMessageW(h, WM_CLOSE, 0, 0);
                                return;
                            }
                        }
                    }
                    let work = (|| -> Result<bool, String> {
                        if !s.smoke_visual_done {
                            visual_smoke(h, &s, s.layout(h))?;
                            s.smoke_visual_done = true;
                        }
                        if s.smoke_create_enabled {
                            return create_smoke::advance(h, &mut s);
                        }
                        Ok(true)
                    })();
                    match work {
                        Ok(false) => return,
                        Ok(true) => {
                            s.confirmed_smoke = true;
                            s.smoke_offline_ready = offline_ready;
                        }
                        Err(error) => s.smoke_error = Some(error),
                    }
                    PostMessageW(h, WM_CLOSE, 0, 0);
                    return;
                }
            }
        }
        let l = s.layout(h);
        let Some(paint) = s
            .last_full_paint
            .filter(|e| e.client == l.client && e.dpi == l.dpi)
        else {
            return;
        };
        let maximized = IsZoomed(h) != 0;
        let now = Instant::now();
        if let Some(pending) = s.smoke_pending {
            if paint.serial <= pending.paint_serial
                || paint.geometry <= pending.geometry
                || !pending.step.observes(pending.before, l.client, maximized)
            {
                return;
            }
            let edit_moved = child_rect(h, s.edit) == Some(l.edit());
            let hit = l.smoke_hits(frame);
            if !(edit_moved && hit && paint.cleared) {
                s.smoke_error = Some(format!(
                    "{} resize check failed: edit={edit_moved}, hit={hit}, pixels={}.",
                    pending.step.label(),
                    paint.cleared
                ));
                Some(Next::Close)
            } else {
                s.smoke_results.push(pending.step);
                s.smoke_pending = None;
                None
            }
        } else {
            s.ready_at.get_or_insert(now);
            if let Some(step) = SMOKE_STEPS.get(s.smoke_results.len()).copied() {
                s.smoke_pending = Some(SmokePending {
                    step,
                    before: l.client,
                    paint_serial: paint.serial,
                    geometry: s.geometry_seq,
                });
                Some(Next::Step(step))
            } else {
                None
            }
        }
    };
    match next {
        Some(Next::Close) => {
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
        Some(Next::Step(step)) => {
            let ok = match step {
                SmokeStep::Grow => smoke_normal_size(h, true),
                SmokeStep::Shrink => smoke_normal_size(h, false),
                SmokeStep::Maximize => {
                    ShowWindow(h, SW_MAXIMIZE);
                    true
                }
                SmokeStep::Restore => {
                    ShowWindow(h, SW_RESTORE);
                    true
                }
            };
            if !ok {
                data.state.borrow_mut().smoke_error =
                    Some(format!("Could not apply {} to HWND.", step.label()));
                PostMessageW(h, WM_CLOSE, 0, 0);
            }
        }
        None => {}
    }
}

fn visual_smoke(h: HWND, state: &State, l: Layout) -> Result<(), String> {
    let Some(dir) = std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").map(PathBuf::from) else {
        return Ok(());
    };
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("Expected an existing absolute visual smoke directory.".into());
    }
    let frame = state.ctl.snapshot();
    for (name, dark) in [("drive-dark.bmp", true), ("drive-light.bmp", false)] {
        crate::visual_evidence::capture(h, &dir.join(name), l.client.w, l.client.h, |dc| unsafe {
            paint::render(
                dc,
                l,
                l.client,
                frame,
                Hit::Nothing,
                Palette::standard(dark),
                "",
                auth_label(frame),
                false,
                false,
            )
            .drawn
        })?;
    }
    for (dpi, dark, name) in [
        (96, false, "drive-light-96.bmp"),
        (96, true, "drive-dark-96.bmp"),
        (144, false, "drive-light-144.bmp"),
        (144, true, "drive-dark-144.bmp"),
    ] {
        let dimension = |n: i32| {
            ((i64::from(n) * i64::from(dpi) + i64::from(l.dpi) / 2) / i64::from(l.dpi)) as i32
        };
        let r = Rect::new(0, 0, dimension(l.client.w), dimension(l.client.h));
        let scaled = Layout::new(r, dpi, frame, 0);
        crate::visual_evidence::capture(h, &dir.join(name), r.w, r.h, |dc| unsafe {
            paint::render(
                dc,
                scaled,
                r,
                frame,
                Hit::Nothing,
                Palette::standard(dark),
                "",
                auth_label(frame),
                false,
                false,
            )
            .drawn
        })?;
    }
    Ok(())
}

fn report_resize_smoke(
    steps: &[SmokeStep],
    offline_ready: bool,
    settings: &settings_smoke::SettingsSmoke,
    search: &search_smoke::SearchSmoke,
    dpi: u32,
    state: &State,
) -> Result<(), String> {
    let Some(path) = std::env::var_os("RE_TELEDRIVE_RESIZE_SMOKE_REPORT").map(PathBuf::from) else {
        return Ok(());
    };
    if !path.is_absolute() {
        return Err("Resize smoke report path must be absolute.".into());
    }
    let expected = SMOKE_STEPS.as_slice();
    let isolated = state.smoke_drive_only
        || state.smoke_tabs_only
        || state.smoke_settings_scroll_only
        || state.smoke_multiselect_only;
    if !offline_ready || (isolated && !steps.is_empty()) || (!isolated && steps != expected) {
        return Err("Native offline smoke did not complete its expected stage sequence.".into());
    }
    let mut report = if state.smoke_multiselect_only {
        serde_json::json!({
            "schema":1,"status":"passed","multiselect_only":true,
            "offline_ready":offline_ready,"per_monitor_v2":true,"window_dpi":dpi,
            "motion_clock":state.frame_clock.evidence_mode(),
            "multiselect":state.smoke_multiselect.report()
        })
    } else if state.smoke_settings_scroll_only {
        serde_json::json!({
            "schema":1,"status":"passed","settings_scroll_only":true,
            "offline_ready":offline_ready,"per_monitor_v2":true,"window_dpi":dpi,
            "motion_clock":state.frame_clock.evidence_mode(),
            "nominal_monitor_hz":state.frame_clock.evidence_refresh_hz(),
            "output_vblank_wakes":state.frame_clock.vblank_frames(),
            "native_clock_diagnostic":state.frame_clock.native_diagnostic(),
            "settings_scroll":state.smoke_settings_scroll_perf.report(state.frame_clock.evidence_refresh_hz())
        })
    } else if state.smoke_tabs_only {
        serde_json::json!({
            "schema": 1, "status": "passed", "tab_latency_only": true,
            "offline_ready": offline_ready, "per_monitor_v2": true, "window_dpi": dpi,
            "mailbox_event_active": state.mailbox_event_active,
            "monitor_reported_hz": state.frame_clock.evidence_refresh_hz(),
            "motion_clock": state.frame_clock.evidence_mode(),
            "tab_latency": state.smoke_tab_latency.report(),
        })
    } else {
        serde_json::json!({"schema":1,"status":"passed","steps":steps.iter().map(|s|s.label()).collect::<Vec<_>>(),
       "paint_checks":steps.len(),"hit_checks":steps.len(),"pixel_checks":steps.len(),"edit_checks":steps.len(),"offline_ready":offline_ready,"settings_exercised":settings.exercised,"settings_reopened":settings.verified_reopen,"motion_paints":settings.motion_paints,"settings_tab_paints":settings.tab_paints,"scroll_intermediates":settings.scroll_intermediates,"reduced_tab_verified":settings.reduced_verified,
       "rapid_settings_paints":settings.rapid_settings_paints,"rapid_drive_paints":settings.rapid_drive_paints,
       "rapid_settings_interruptions":settings.rapid_settings_interruptions,"rapid_drive_interruptions":settings.rapid_drive_interruptions,
       "rapid_settings_destination_moved":settings.rapid_settings_destination_moved,"rapid_drive_destination_moved":settings.rapid_drive_destination_moved,
       "filter_press_paints":settings.filter_press_paints,"filter_release_paints":settings.filter_release_paints,
       "filter_reflow_verified":settings.filter_reflow_verified,"search_dark_verified":search.verified_dark,
       "search_light_verified":search.verified_light,"search_suggestions_dark":search.suggestions_dark_verified,
       "search_suggestions_light":search.suggestions_light_verified,"search_suggestions_open":search.suggestions_open_verified,
       "search_suggestions_motion_frames":search.suggestions_motion_frames,
       "search_hover_dark":search.hover_dark_verified,"search_hover_light":search.hover_light_verified,"search_hover_outside_checks":search.hover_outside_checks,
       "settings_panes":settings.panes_report(),
       "motion_clock":state.frame_clock.evidence_mode().unwrap_or("not_sampled"),
       "motion_clock_reported_hz":state.frame_clock.evidence_refresh_hz(),
       "output_vblank_wakes":state.frame_clock.vblank_frames(),
       "drive_scroll_vblank_wakes":state.smoke_scroll_vblank_start.map(|start| state.frame_clock.vblank_frames().saturating_sub(start)),
       "drive_scroll":state.smoke_drive_scroll.report(state.frame_clock.evidence_refresh_hz()),
       "backups_create":state.smoke_create.report(),
       "per_monitor_v2":true,"window_dpi":dpi})
    };
    report["drive_only"] = state.smoke_drive_only.into();
    report["scroll_caches_enabled"] = state.scroll_caches_enabled.into();
    report["native_clock_diagnostic"] = serde_json::json!(state.frame_clock.native_diagnostic());
    report["compositor_clock_wakes"] = state.frame_clock.compositor_wakes().into();
    report["output_clock_diagnostic"] = serde_json::json!(state.frame_clock.output_diagnostic());
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| "Could not create a new smoke report at the designated path.")?;
    file.write_all(report.to_string().as_bytes())
        .and_then(|_| file.write_all(b"\n"))
        .and_then(|_| file.sync_all())
        .map_err(|_| "Could not finish the resize smoke report.".to_owned())
}

pub(crate) use crate::state::LoginStartupCase;

pub(crate) struct Onboarding {
    pub profile: PathBuf,
    pub mode_navigation: bool,
    pub show_landing: bool,
    pub test_report: Option<PathBuf>,
    pub login_fixture: Option<(LoginStartupCase, PathBuf)>,
}

pub fn run(
    controller: Controller,
    smoke_test: bool,
    autostart: bool,
    frame_report: Option<PathBuf>,
    brand_report: Option<PathBuf>,
    activation: Option<crate::desktop_activation::Event>,
    onboarding: Onboarding,
) -> Result<(), String> {
    let mut welcome_probe = onboarding
        .test_report
        .map(|path| (welcome_smoke::WelcomeSmoke::new(), path));
    let login_probe_motion = match onboarding.login_fixture.as_ref().map(|(case, _)| case) {
        Some(LoginStartupCase::MissingConfigFresh) => Some(crate::motion::Policy::Full),
        Some(LoginStartupCase::InvalidConfigExistingLocal) => Some(crate::motion::Policy::Reduced),
        _ => None,
    };
    let phone_trial = onboarding
        .login_fixture
        .as_ref()
        .map(|(case, _)| *case)
        .filter(|case| case.is_phone_trial());
    let mut login_probe = onboarding
        .login_fixture
        .map(|(case, path)| (welcome_smoke::LoginStartupSmoke::new(case), path));
    let mut brand_probe = brand_report
        .map(|path| {
            let scenario = brand_startup_smoke::Scenario::from_environment()?.ok_or_else(|| {
                "A packaged brand/startup test requires an exact scenario.".to_owned()
            })?;
            if scenario.wants_autostart() != autostart {
                return Err(
                    "The packaged startup scenario did not use its matching real launch marker."
                        .into(),
                );
            }
            Ok::<_, String>((brand_startup_smoke::BrandStartupSmoke::new(scenario), path))
        })
        .transpose()?;
    unsafe {
        // Win32 application manifest may already set awareness; an existing setting is retained.
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance = GetModuleHandleW(null());
        if instance.is_null() {
            return Err("Could not identify RE-TeleDrive's Windows instance.".into());
        }
        let class = wide("RETeleDriveNative.Main");
        if !register(instance, &class, Some(wndproc), CS_DBLCLKS) {
            return Err("Could not register RE-TeleDrive's native window.".into());
        }
        let prompt_class = wide("RETeleDriveNative.Prompt");
        if !register(instance, &prompt_class, Some(prompt_proc), 0) {
            return Err("Could not register RE-TeleDrive's native dialog.".into());
        }
        let mut app = State::new(controller, smoke_test);
        app.profile = onboarding.profile;
        app.policy = crate::app_lock::Policy::load(&app.profile)
            .map_err(|_| "Cannot read app lock settings. The profile remains locked.".to_owned())?;
        app.locked = app.policy.method().is_some();
        app.welcome_landing = onboarding.show_landing;
        app.mode_navigation = onboarding.mode_navigation;
        app.brand_startup_pending = brand_probe.is_some();
        app.welcome_probe_pending = welcome_probe.is_some();
        app.login_probe_pending = login_probe.is_some();
        app.login_probe_motion = login_probe_motion;
        app.desktop.set_startup_intent(if autostart {
            desktop_host::StartupIntent::Autostart
        } else {
            desktop_host::StartupIntent::Manual
        });
        paint::set_table_tile_cache_enabled(app.scroll_caches_enabled);
        app.frame_diagnostics = frame_report
            .as_ref()
            .map(|_| frame_diagnostics::FrameDiagnostics::default());
        let data = Box::new(WindowData::new(app));
        let win = CreateWindowExW(
            0,
            class.as_ptr(),
            wide("RE-TeleDrive").as_ptr(),
            WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            1200,
            800,
            null_mut(),
            null_mut(),
            instance,
            (&*data as *const WindowData).cast(),
        );
        if win.is_null() {
            return Err("Could not create the native RE-TeleDrive window.".into());
        }
        crate::window_lifecycle::record(crate::window_lifecycle::Event::WindowCreated);
        if smoke_test {
            use windows_sys::Win32::UI::HiDpi::{
                AreDpiAwarenessContextsEqual, GetWindowDpiAwarenessContext,
            };
            if AreDpiAwarenessContextsEqual(
                GetWindowDpiAwarenessContext(win),
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            ) == 0
            {
                DestroyWindow(win);
                return Err("The real Windows HWND is not Per-Monitor V2 DPI aware.".into());
            }
            if read_edit(win, 80) != "RE-TeleDrive" {
                DestroyWindow(win);
                return Err("The real Windows HWND did not retain the application caption.".into());
            }
            if cfg!(target_env = "msvc") {
                let dpi = GetDpiForWindow(win).max(96);
                let mut state = data.state.borrow_mut();
                state.desktop.set_app_icon(win, dpi);
                if !crate::app_icon::verify_embedded()
                    || ![96, 120, 144].into_iter().all(paint::verify_header_brand)
                    || !state.desktop.verifies_app_icon(win, dpi)
                {
                    drop(state);
                    DestroyWindow(win);
                    return Err(
                        "The PE, real brand painter, or live window did not use the original app icon at its DPI."
                            .into(),
                    );
                }
                eprintln!(
                    "Native app icon: PE loaded at 96/144 DPI; main brand exact at 96/120/144; live WM_GETICON matches at {dpi} DPI."
                );
            }
            eprintln!(
                "Window DPI: {}; per-monitor v2 active",
                GetDpiForWindow(win)
            );
        }
        if (smoke_test || welcome_probe.is_some() || login_probe.is_some())
            && !smoke_normal_size(win, false)
        {
            DestroyWindow(win);
            return Err("The desktop work area could not host the native resize smoke.".into());
        }
        if let Some(case) = phone_trial {
            let work = monitor_work(win);
            let dpi = effective_dpi(win, 96);
            let compact = case == LoginStartupCase::PhoneReadyDark;
            let w = paint::px(dpi, if compact { 790 } else { 870 }).min(work.w - 16);
            let h = paint::px(dpi, if compact { 530 } else { 655 }).min(work.h - 16);
            if w < 600
                || h < 470
                || SetWindowPos(
                    win,
                    null_mut(),
                    work.x + 8,
                    work.y + 8,
                    w,
                    h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                ) == 0
            {
                DestroyWindow(win);
                return Err(
                    "The isolated desktop could not show both native phone densities.".into(),
                );
            }
        }
        if smoke_test {
            let scroll_workload = {
                let state = data.state.borrow();
                state.smoke_drive_only || state.smoke_multiselect_only
            };
            ShowWindow(
                win,
                if scroll_workload {
                    SW_MAXIMIZE
                } else {
                    SW_SHOWNOACTIVATE
                },
            );
            UpdateWindow(win);
        } else {
            {
                let mut state = data.state.borrow_mut();
                state.desktop.taskbar_created = crate::desktop_platform::taskbar_created_message();
                state.desktop.tray = crate::desktop_platform::TrayIcon::install(win).ok();
            }
            desktop_host::initial_visibility(win, &data);
            if let Err(error) = observe_startup(
                win,
                &data,
                &mut brand_probe,
                &mut welcome_probe,
                &mut login_probe,
            ) {
                DestroyWindow(win);
                return Err(error);
            }
        }
        let mut message = MSG::default();
        loop {
            match data.clock.next(
                win,
                &mut message,
                data.actor_wake.as_ref(),
                activation.as_ref(),
            ) {
                frame_clock::Wake::Failed => {
                    crate::window_lifecycle::record(
                        crate::window_lifecycle::Event::GetMessageFailed,
                    );
                    DestroyWindow(win);
                    return Err("The Windows message loop failed.".into());
                }
                frame_clock::Wake::Quit => break,
                frame_clock::Wake::Frame => {
                    if IsWindow(win) != 0 {
                        SendMessageW(win, FRAME_TICK, 0, 0);
                        if IsWindowVisible(win) != 0 && IsIconic(win) == 0 {
                            UpdateWindow(win);
                        }
                        if IsWindow(win) != 0 {
                            if smoke_test {
                                advance_resize_smoke(win, &data);
                            } else if let Err(error) = observe_startup(
                                win,
                                &data,
                                &mut brand_probe,
                                &mut welcome_probe,
                                &mut login_probe,
                            ) {
                                DestroyWindow(win);
                                return Err(error);
                            }
                        }
                    }
                    data.clock.after_present(win);
                    continue;
                }
                frame_clock::Wake::ActivateWindow => {
                    if IsWindow(win) != 0 {
                        let reopen = {
                            let mut state = data.state.borrow_mut();
                            if state.closing {
                                false
                            } else {
                                state
                                    .desktop
                                    .set_startup_intent(desktop_host::StartupIntent::Manual);
                                true
                            }
                        };
                        if reopen {
                            desktop_host::initial_visibility(win, &data);
                            if IsWindowVisible(win) == 0 || IsIconic(win) != 0 {
                                ShowWindow(win, SW_RESTORE);
                            }
                            SetForegroundWindow(win); // Windows may preserve foreground focus.
                            UpdateWindow(win);
                            if let Err(error) = observe_startup(
                                win,
                                &data,
                                &mut brand_probe,
                                &mut welcome_probe,
                                &mut login_probe,
                            ) {
                                DestroyWindow(win);
                                return Err(error);
                            }
                        }
                    }
                    continue;
                }
                frame_clock::Wake::Actor => {
                    if IsWindow(win) != 0 {
                        // Same nonblocking mailbox drain and route-adoption
                        // code as the fallback application timer.
                        SendMessageW(win, WM_TIMER, PULSE, 0);
                        if IsWindow(win) != 0 {
                            if smoke_test {
                                advance_resize_smoke(win, &data);
                            } else {
                                desktop_host::initial_visibility(win, &data);
                                if let Err(error) = observe_startup(
                                    win,
                                    &data,
                                    &mut brand_probe,
                                    &mut welcome_probe,
                                    &mut login_probe,
                                ) {
                                    DestroyWindow(win);
                                    return Err(error);
                                }
                            }
                        }
                    }
                    continue;
                }
                frame_clock::Wake::Message => {}
            }
            if matches!(message.message, WM_KEYDOWN | WM_MOUSEFIRST..=WM_MOUSELAST)
                && let Ok(mut state) = data.state.try_borrow_mut()
            {
                if !state.locked && state.policy.is_due(state.last_input.elapsed(), false) {
                    state.lock_profile(win);
                }
                if state.locked && message.hwnd != win {
                    continue;
                }
                state.last_input = Instant::now();
            }
            if message.message == WM_KEYDOWN {
                let _after = FlushAfterState(&data, win);
                // Native EDIT handles text, IME, Ctrl+A and clipboard itself.
                if let Ok(mut s) = data.state.try_borrow_mut()
                    && !s.locked
                {
                    if s.welcome_visible() {
                        if (message.hwnd == win || s.welcome.is_edit(message.hwnd))
                            && s.welcome_key(win, message.wParam as u16, down(VK_SHIFT))
                        {
                            continue;
                        }
                    } else {
                        let input = message.hwnd == s.edit && GetFocus() == s.edit;
                        if input && message.wParam == b'F' as usize && down(VK_CONTROL) {
                            s.focus_search(true);
                            continue;
                        }
                        if input && message.wParam as u16 == VK_RETURN {
                            s.search(win);
                            continue;
                        }
                        if input && message.wParam as u16 == VK_ESCAPE {
                            s.dismiss_suggestions(win);
                            SetFocus(win);
                            continue;
                        }
                        if message.wParam as u16 == VK_TAB
                            && s.ctl.snapshot().scope != Scope::Settings
                        {
                            if input {
                                SetFocus(win);
                            } else {
                                s.focus_search(false);
                            }
                            continue;
                        }
                    }
                }
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
            if IsWindow(win) != 0 {
                if smoke_test {
                    advance_resize_smoke(win, &data);
                } else {
                    desktop_host::initial_visibility(win, &data);
                    if let Err(error) = observe_startup(
                        win,
                        &data,
                        &mut brand_probe,
                        &mut welcome_probe,
                        &mut login_probe,
                    ) {
                        DestroyWindow(win);
                        return Err(error);
                    }
                }
            }
        }
        let s = data.state.borrow();
        if s.brand_startup_pending || s.welcome_probe_pending || s.login_probe_pending {
            return Err(
                "The real startup/brand/welcome fixture closed before producing evidence.".into(),
            );
        }
        if smoke_test {
            if let Some(e) = &s.smoke_error {
                return Err(e.clone());
            }
            if !s.confirmed_smoke {
                return Err(
                    "Native HWND smoke test did not verify and paint four window sizes.".into(),
                );
            }
            report_resize_smoke(
                &s.smoke_results,
                s.smoke_offline_ready,
                &s.smoke_settings,
                &s.smoke_search,
                s.depth,
                &s,
            )?;
        }
        if let Some(path) = frame_report.as_ref()
            && let Some(diagnostics) = s.frame_diagnostics.as_ref()
        {
            let synth_free = serde_json::json!({
                "kind": "Opt-in local Win32 window-paint aggregates; not physical display FPS",
                "clock_source": s.frame_clock.evidence_mode(),
                "nominal_monitor_hz": s.frame_clock.evidence_refresh_hz(),
                "output_vblank_wakes": s.frame_clock.vblank_frames(),
                "compositor_clock_wakes": s.frame_clock.compositor_wakes(),
                "native_clock_diagnostic": s.frame_clock.native_diagnostic(),
                "output_clock_diagnostic": s.frame_clock.output_diagnostic(),
                "summary": diagnostics.report(),
            });
            write_local_frame_report(path, &synth_free)?;
        }
        Ok(())
    }
}
unsafe fn observe_startup(
    h: HWND,
    data: &WindowData,
    brand: &mut Option<(brand_startup_smoke::BrandStartupSmoke, PathBuf)>,
    welcome: &mut Option<(welcome_smoke::WelcomeSmoke, PathBuf)>,
    login: &mut Option<(welcome_smoke::LoginStartupSmoke, PathBuf)>,
) -> Result<(), String> {
    if let Some((fixture, path)) = brand.as_mut() {
        let evidence = {
            let state = data.state.borrow();
            fixture.advance(
                h,
                &state,
                state.desktop.startup_decided(),
                state.brand_startup_presented,
            )?
        };
        if let Some(evidence) = evidence {
            write_local_frame_report(path, &evidence)?;
            data.state.borrow_mut().brand_startup_pending = false;
            *brand = None;
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
    if let Some((fixture, path)) = welcome.as_mut() {
        let evidence = {
            let state = data.state.borrow();
            fixture.advance(
                h,
                &state,
                state.welcome_probe_landing_presented,
                state.welcome_probe_drive_presented,
            )?
        };
        if let Some(evidence) = evidence {
            write_local_frame_report(path, &evidence)?;
            data.state.borrow_mut().welcome_probe_pending = false;
            *welcome = None;
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
    if let Some((fixture, path)) = login.as_mut() {
        let evidence = {
            let s = data.state.borrow();
            fixture.advance(h, &s, s.login_probe_paint)?
        };
        if let Some(evidence) = evidence {
            write_local_frame_report(path, &evidence)?;
            data.state.borrow_mut().login_probe_pending = false;
            *login = None;
            PostMessageW(h, WM_CLOSE, 0, 0);
        }
    }
    Ok(())
}

fn write_local_frame_report(
    path: &std::path::Path,
    report: &serde_json::Value,
) -> Result<(), String> {
    let error = || "Could not save a new local frame report. Pick another file name.".to_owned();
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or_else(error)?).map_err(|_| error())?;
    serde_json::to_writer_pretty(file.as_file_mut(), report).map_err(|_| error())?;
    file.write_all(b"\n")
        .and_then(|_| file.flush())
        .and_then(|_| file.as_file().sync_all())
        .map_err(|_| error())?;
    file.persist_noclobber(path).map_err(|_| error())?;
    Ok(())
}
unsafe fn register(instance: HMODULE, class: &[u16], proc: WNDPROC, flags: u32) -> bool {
    let c = WNDCLASSW {
        style: flags,
        lpfnWndProc: proc,
        hInstance: instance,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        hbrBackground: if flags == 0 {
            GetSysColorBrush(COLOR_BTNFACE)
        } else {
            null_mut()
        },
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    RegisterClassW(&c) != 0
}

unsafe fn popup<'a>(
    h: HWND,
    p: POINT,
    choices: impl IntoIterator<Item = &'a str>,
) -> Option<usize> {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return None;
    }
    let mut count = 0usize;
    for (i, name) in choices.into_iter().enumerate() {
        count = i + 1;
        AppendMenuW(menu, MF_STRING, count, wide(name).as_ptr());
    }
    let picked = TrackPopupMenu(
        menu,
        TPM_RETURNCMD | TPM_RIGHTBUTTON,
        p.x,
        p.y,
        0,
        h,
        null(),
    );
    DestroyMenu(menu);
    let picked = picked as usize;
    if (1..=count).contains(&picked) {
        Some(picked - 1)
    } else {
        None
    }
}
unsafe fn menu_pick(h: HWND, p: POINT, choices: &[(u32, &str)]) -> Option<u32> {
    let i = popup(h, p, choices.iter().map(|v| v.1))?;
    choices.get(i).map(|v| v.0)
}
fn screen_point_rect(p: POINT) -> RECT {
    RECT {
        left: p.x,
        top: p.y,
        right: p.x,
        bottom: p.y,
    }
}
enum NewMenu {
    Hidden,
    Consent([PopupRow<'static>; 1]),
    Operations([PopupRow<'static>; 3]),
}

fn new_menu_entries(frame: &Snapshot) -> NewMenu {
    let lang = frame.language;
    if frame.can_request_native_write() {
        return NewMenu::Consent([popup_row(
            0,
            lang.text("Retry storage check…", "Повторить проверку…"),
            Icon::Lock,
            false,
            false,
            true,
        )]);
    }
    if !paint::can_new(frame) {
        return NewMenu::Hidden;
    }
    NewMenu::Operations([
        popup_row(
            0,
            lang.text("New folder", "Новая папка"),
            Icon::FolderPlus,
            false,
            false,
            frame.permits("create_folder"),
        ),
        popup_row(
            1,
            lang.text("File upload", "Загрузить файлы"),
            Icon::Upload,
            true,
            false,
            frame.permits("upload"),
        ),
        popup_row(
            2,
            lang.text("Folder upload", "Загрузить папку"),
            Icon::Folder,
            false,
            false,
            frame.can_upload_folder(),
        ),
    ])
}

fn popup_row(
    id: usize,
    label: &'static str,
    icon: Icon,
    divider_before: bool,
    danger: bool,
    enabled: bool,
) -> PopupRow<'static> {
    PopupRow {
        id,
        label,
        icon: Some(icon),
        divider_before,
        danger,
        selected: false,
        enabled,
    }
}
unsafe fn ask(h: HWND, title: &str, text: &str) -> bool {
    MessageBoxW(
        h,
        wide(text).as_ptr(),
        wide(title).as_ptr(),
        MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
    ) == IDYES
}
unsafe fn read_edit(h: HWND, max: usize) -> String {
    let len = (GetWindowTextLengthW(h).max(0) as usize).min(max);
    let mut data = vec![0u16; len + 1];
    let n = GetWindowTextW(h, data.as_mut_ptr(), data.len() as i32).max(0) as usize;
    String::from_utf16_lossy(&data[..n.min(data.len())])
}
fn display_name(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .take(200)
        .collect()
}
unsafe fn file_dialog(owner: HWND, save: bool, name: Option<&str>) -> Vec<PathBuf> {
    let mut path = vec![0u16; 32768];
    if let Some(n) = name {
        let clean = display_name(n);
        for (i, x) in clean.encode_utf16().take(4094).enumerate() {
            path[i] = x;
        }
    }
    let filter: Vec<u16> = "All files\0*.*\0\0".encode_utf16().collect();
    let mut data = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner,
        lpstrFile: path.as_mut_ptr(),
        nMaxFile: path.len() as u32,
        lpstrFilter: filter.as_ptr(),
        nFilterIndex: 1,
        Flags: OFN_EXPLORER
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                0
            } else {
                OFN_FILEMUSTEXIST | OFN_ALLOWMULTISELECT
            },
        ..Default::default()
    };
    let ok = if save {
        GetSaveFileNameW(&mut data)
    } else {
        GetOpenFileNameW(&mut data)
    };
    if ok == 0 {
        return vec![];
    }
    let mut items = path.split(|i| *i == 0).take_while(|x| !x.is_empty());
    let Some(first) = items.next().map(|v| PathBuf::from(OsString::from_wide(v))) else {
        return vec![];
    };
    let tail: Vec<PathBuf> = items.map(|s| first.join(OsString::from_wide(s))).collect();
    if tail.is_empty() { vec![first] } else { tail }
}

struct Prompt {
    edit: HWND,
    ok: HWND,
    close: HWND,
    done: bool,
    accepted: bool,
    read_only: bool,
    fontsize: HFONT,
    value: String,
}
impl Drop for Prompt {
    fn drop(&mut self) {
        unsafe {
            if !self.fontsize.is_null() {
                DeleteObject(self.fontsize);
            }
        }
    }
}
unsafe extern "system" fn prompt_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let r = &*(l as *const CREATESTRUCTW);
        SetWindowLongPtrW(h, GWLP_USERDATA, r.lpCreateParams as isize);
        // The native preview caption must retain the supplied file name.
        return DefWindowProcW(h, msg, w, l);
    }
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        return DefWindowProcW(h, msg, w, l);
    }
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Prompt>;
    if p.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    if msg == WM_CLOSE || msg == WM_COMMAND && matches!(w as u16, 1 | 2) {
        if let Ok(mut a) = (&*p).try_borrow_mut() {
            if msg == WM_COMMAND && w as u16 == 1 && !a.read_only {
                a.value = read_edit(a.edit, 4097);
                if a.value.trim().is_empty() {
                    return 0;
                }
                a.accepted = true;
            }
            a.done = true;
        }
        return 0;
    }
    DefWindowProcW(h, msg, w, l)
}
unsafe fn input_dialog(
    owner: HWND,
    dpi: u32,
    title: &str,
    caption: &str,
    preset: &str,
    secure: bool,
) -> Option<String> {
    prompt(
        owner,
        dpi,
        title,
        caption,
        preset,
        secure,
        false,
        None,
        if secure { 1024 } else { 255 },
    )
}
type PreviewObserver = unsafe fn(HWND, HWND, HWND);
unsafe fn prompt(
    owner: HWND,
    dpi: u32,
    title: &str,
    caption: &str,
    initial: &str,
    secure: bool,
    read_only: bool,
    observe: Option<PreviewObserver>,
    edit_limit: usize,
) -> Option<String> {
    let px = |v| paint::px(dpi, v);
    let p = Box::new(RefCell::new(Prompt {
        edit: null_mut(),
        ok: null_mut(),
        close: null_mut(),
        done: false,
        accepted: false,
        read_only,
        fontsize: paint::font(dpi, 14, 400),
        value: String::new(),
    }));
    let hmod = GetModuleHandleW(null());
    let mut root = RECT::default();
    GetWindowRect(owner, &mut root);
    let (width, height) = (
        px(if read_only { 640 } else { 440 }),
        px(if read_only { 470 } else { 173 }),
    );
    let h = CreateWindowExW(
        WS_EX_DLGMODALFRAME | WS_EX_CONTROLPARENT,
        wide("RETeleDriveNative.Prompt").as_ptr(),
        wide(title).as_ptr(),
        WS_POPUP | WS_CAPTION | WS_SYSMENU,
        root.left + ((root.right - root.left - width) / 2).max(0),
        root.top + px(80),
        width,
        height,
        owner,
        null_mut(),
        hmod,
        (&*p as *const RefCell<Prompt>).cast(),
    );
    if h.is_null() {
        return None;
    }
    let edit = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        wide("EDIT").as_ptr(),
        wide(initial).as_ptr(),
        WS_VISIBLE
            | WS_CHILD
            | WS_TABSTOP
            | if read_only {
                WS_VSCROLL | ES_MULTILINE as u32 | ES_AUTOVSCROLL as u32 | ES_READONLY as u32
            } else {
                ES_AUTOHSCROLL as u32 | if secure { ES_PASSWORD as u32 } else { 0 }
            },
        px(16),
        px(if read_only { 14 } else { 39 }),
        width - px(47),
        px(if read_only { 360 } else { 27 }),
        h,
        null_mut(),
        hmod,
        null(),
    );
    let label = if read_only {
        null_mut()
    } else {
        CreateWindowExW(
            0,
            wide("STATIC").as_ptr(),
            wide(caption).as_ptr(),
            WS_VISIBLE | WS_CHILD,
            px(16),
            px(15),
            width - px(45),
            px(20),
            h,
            null_mut(),
            hmod,
            null(),
        )
    };
    let ok = if read_only {
        null_mut()
    } else {
        CreateWindowExW(
            0,
            wide("BUTTON").as_ptr(),
            wide("OK").as_ptr(),
            WS_VISIBLE | WS_CHILD | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            width - px(187),
            height - px(79),
            px(75),
            px(27),
            h,
            1usize as HMENU,
            hmod,
            null(),
        )
    };
    let cancel = CreateWindowExW(
        0,
        wide("BUTTON").as_ptr(),
        wide(if read_only { "Close" } else { "Cancel" }).as_ptr(),
        WS_VISIBLE | WS_CHILD | WS_TABSTOP,
        width - px(107),
        height - px(79),
        px(75),
        px(27),
        h,
        2usize as HMENU,
        hmod,
        null(),
    );
    {
        let mut s = p.borrow_mut();
        s.edit = edit;
        s.ok = ok;
        s.close = cancel;
        for x in [edit, label, ok, cancel] {
            if !x.is_null() {
                SendMessageW(x, WM_SETFONT, s.fontsize as usize, 1);
            }
        }
    }
    if edit.is_null() || cancel.is_null() || (!read_only && ok.is_null()) {
        DestroyWindow(h);
        return None;
    }
    if !read_only {
        SendMessageW(edit, EM_SETLIMITTEXT, edit_limit, 0);
    }
    EnableWindow(owner, 0);
    ShowWindow(h, SW_SHOW);
    SetFocus(if read_only { cancel } else { edit });
    if let Some(observe) = observe {
        observe(owner, h, edit);
    }
    if !read_only {
        SendMessageW(edit, EM_SETSEL, 0, -1);
    }
    let mut message = MSG::default();
    while IsWindow(h) != 0 && !p.borrow().done {
        let check = GetMessageW(&mut message, null_mut(), 0, 0);
        if check <= 0 {
            if check == 0 {
                PostQuitMessage(message.wParam as i32);
            }
            break;
        }
        if message.hwnd == edit && edit_keys::select_all(edit, message.message, message.wParam) {
            continue;
        }
        if message.message == WM_KEYDOWN {
            match message.wParam as u16 {
                VK_ESCAPE => {
                    SendMessageW(h, WM_COMMAND, 2, 0);
                    continue;
                }
                VK_RETURN if !read_only => {
                    SendMessageW(h, WM_COMMAND, if GetFocus() == cancel { 2 } else { 1 }, 0);
                    continue;
                }
                _ => {}
            }
        }
        if IsDialogMessageW(h, &mut message) == 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    if secure {
        SetWindowTextW(edit, wide("").as_ptr());
    }
    EnableWindow(owner, 1);
    DestroyWindow(h);
    SetFocus(owner);
    InvalidateRect(owner, null(), 0);
    let mut result = p.borrow_mut();
    if result.accepted {
        Some(std::mem::take(&mut result.value))
    } else {
        None
    }
}
