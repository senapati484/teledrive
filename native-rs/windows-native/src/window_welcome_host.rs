//! Native ownership and real controller dispatch for the welcome/sign-in panel.
//! Only the dedicated EDIT owns entered text; no credentials, matrices, or raw
//! controller messages reach window diagnostics, the clipboard or the Search EDIT.
use super::window_welcome::{self as panel, Feedback, Hit as WelcomeHit, InputKind, Model, Page};
use super::*;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::UI::{
    Controls::{EM_EMPTYUNDOBUFFER, EM_SETPASSWORDCHAR},
    Input::KeyboardAndMouse::VK_SPACE,
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};

/// Expiry timer only. It invalidates an already-local QR matrix; it never
/// initiates a Telegram request or restarts a session.
pub(super) const WELCOME_TIMER: usize = 0x5254_5751;
/// Independent role on the existing per-HWND native publication clock.
pub(super) const WELCOME_MOTION: u8 = 4;
const EDIT_SUBCLASS: usize = 0x5254_5745;
const MAX_BRUSHES: usize = 12;

#[derive(Clone, Copy)]
struct EditTone {
    fill: u32,
    ink: u32,
    brush: HBRUSH,
}

/// UI-thread-only lifetime independent of `WindowData.state`. Native EDIT can
/// synchronously ask for its brush while focus/layout holds `RefMut<State>`.
pub(super) struct WelcomeEditColors {
    child: Cell<HWND>,
    sensitive: Cell<bool>,
    tone: Cell<EditTone>,
    brushes: RefCell<Vec<(u32, HBRUSH)>>,
}
impl Default for WelcomeEditColors {
    fn default() -> Self {
        let p = Palette::standard(false);
        Self {
            child: Cell::new(null_mut()),
            sensitive: Cell::new(false),
            tone: Cell::new(EditTone {
                fill: p.background,
                ink: p.text,
                brush: null_mut(),
            }),
            brushes: RefCell::default(),
        }
    }
}
impl WelcomeEditColors {
    pub(super) fn owns(&self, h: HWND) -> bool {
        !h.is_null() && self.child.get() == h
    }

    fn palette(&self, p: Palette) {
        let fill = p.background;
        let brush = self
            .brushes
            .try_borrow_mut()
            .ok()
            .and_then(|mut cache| {
                if let Some((_, brush)) = cache.iter().find(|(c, _)| *c == fill) {
                    return Some(*brush);
                }
                if cache.len() >= MAX_BRUSHES {
                    return None;
                }
                let next = unsafe { CreateSolidBrush(fill) };
                if next.is_null() {
                    return None;
                }
                cache.push((fill, next));
                Some(next)
            })
            .unwrap_or(null_mut());
        self.tone.set(EditTone {
            fill,
            ink: p.text,
            brush,
        });
    }

    pub(super) unsafe fn reply(&self, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        if !self.owns(l as HWND) || w == 0 {
            return None;
        }
        let dc = w as HDC;
        let tone = self.tone.get();
        unsafe {
            SetTextColor(dc, tone.ink);
            SetBkColor(dc, tone.fill);
            SetBkMode(dc, OPAQUE as i32);
        }
        if tone.brush.is_null() {
            unsafe {
                SetDCBrushColor(dc, tone.fill);
            }
            Some(unsafe { GetStockObject(DC_BRUSH) } as LRESULT)
        } else {
            Some(tone.brush as LRESULT)
        }
    }
}
impl Drop for WelcomeEditColors {
    fn drop(&mut self) {
        for (_, h) in self.brushes.get_mut().drain(..) {
            unsafe {
                DeleteObject(h);
            }
        }
    }
}

unsafe extern "system" fn credential_edit_proc(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let owner = data as *const WelcomeEditColors;
    if owner.is_null() {
        return unsafe { DefSubclassProc(h, msg, w, l) };
    }
    let colors = unsafe { &*owner };
    if colors.sensitive.get() && colors.owns(h) && matches!(msg, WM_COPY | WM_CUT | WM_CONTEXTMENU)
    {
        return 0;
    }
    if msg == WM_NCDESTROY {
        if colors.owns(h) {
            colors.child.set(null_mut());
            colors.sensitive.set(false);
        }
        unsafe {
            RemoveWindowSubclass(h, Some(credential_edit_proc), id);
        }
        let result = unsafe { DefSubclassProc(h, msg, w, l) };
        // The subclass receives exactly one strong reference at installation.
        unsafe {
            drop(Rc::from_raw(owner));
        }
        return result;
    }
    unsafe { DefSubclassProc(h, msg, w, l) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Focus {
    Editor,
    Control(WelcomeHit),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressTarget {
    Control(WelcomeHit),
    Field,
    Language(usize),
    CloseLanguage,
}

fn matching_press(
    pressed: Option<PressTarget>,
    released: Option<PressTarget>,
) -> Option<PressTarget> {
    pressed.filter(|&target| Some(target) == released)
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Attempt {
    Credential(InputKind),
    Qr,
    Setup,
    Connection,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKey {
    Previous,
    Next,
    Select,
    Close,
}

fn welcome_effects_enabled(full_motion: bool, high_contrast: bool, visible: bool) -> bool {
    full_motion && !high_contrast && visible
}

fn selection(current: usize, command: MenuKey, count: usize) -> Option<usize> {
    if count == 0 {
        return None;
    }
    let i = current % count;
    match command {
        MenuKey::Previous => Some((i + count - 1) % count),
        MenuKey::Next => Some((i + 1) % count),
        MenuKey::Select => Some(i),
        MenuKey::Close => None,
    }
}

pub(super) struct WelcomeUi {
    colors: Rc<WelcomeEditColors>,
    input: Option<InputKind>,
    font: HFONT,
    font_dpi: u32,
    focus: Option<Focus>,
    pressed: Option<PressTarget>,
    qr_selected: bool,
    configure_selected: bool,
    qr_timer_for: Option<u64>,
    language: Option<Language>,
    language_menu: Option<usize>,
    pending: Option<Attempt>,
    feedback: Option<Feedback>,
    last_page: Option<Page>,
    motion: panel::AuthMotion,
    motion_damage: Option<(Rect, Option<Rect>)>,
}
impl Default for WelcomeUi {
    fn default() -> Self {
        Self {
            colors: Rc::new(WelcomeEditColors::default()),
            input: None,
            font: null_mut(),
            font_dpi: 0,
            focus: None,
            pressed: None,
            qr_selected: false,
            configure_selected: false,
            qr_timer_for: None,
            language: None,
            language_menu: None,
            pending: None,
            feedback: None,
            last_page: None,
            motion: panel::AuthMotion::default(),
            motion_damage: None,
        }
    }
}
impl WelcomeUi {
    pub(super) fn edit_colors(&self) -> Rc<WelcomeEditColors> {
        Rc::clone(&self.colors)
    }
    pub(super) fn is_edit(&self, h: HWND) -> bool {
        self.colors.owns(h)
    }
    pub(super) fn editor_handle(&self) -> HWND {
        self.colors.child.get()
    }

    unsafe fn clear_value(&self) {
        let child = self.colors.child.get();
        if !child.is_null() {
            unsafe {
                SetWindowTextW(child, [0u16].as_ptr());
                SendMessageW(child, EM_EMPTYUNDOBUFFER, 0, 0);
            }
        }
    }
    unsafe fn destroy_edit(&mut self) {
        let child = self.colors.child.get();
        if !child.is_null() {
            // Clear accessible window/control text and Undo before destroying
            // the child. This is not a promise to wipe platform memory.
            unsafe {
                self.clear_value();
                DestroyWindow(child);
            }
            if self.colors.owns(child) {
                self.colors.child.set(null_mut());
                self.colors.sensitive.set(false);
            }
        }
        self.input = None;
    }
    fn release_font(&mut self) {
        if !self.font.is_null() {
            unsafe {
                DeleteObject(self.font);
            };
            self.font = null_mut();
            self.font_dpi = 0;
        }
    }
    unsafe fn ensure_edit(&mut self, owner: HWND, input: InputKind) -> bool {
        let child = self.colors.child.get();
        if self.input == Some(input) && !child.is_null() {
            return true;
        }
        unsafe {
            self.destroy_edit();
        }
        let style = WS_CHILD
            | WS_TABSTOP
            | WS_CLIPSIBLINGS
            | ES_AUTOHSCROLL as u32
            | if input.secure() {
                ES_PASSWORD as u32
            } else {
                0
            };
        let child = unsafe {
            CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                [0u16].as_ptr(),
                style,
                0,
                0,
                8,
                8,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if child.is_null() {
            return false;
        }
        let data = Rc::into_raw(Rc::clone(&self.colors));
        if unsafe {
            SetWindowSubclass(
                child,
                Some(credential_edit_proc),
                EDIT_SUBCLASS,
                data as usize,
            )
        } == 0
        {
            unsafe {
                drop(Rc::from_raw(data));
                DestroyWindow(child);
            }
            return false;
        }
        self.colors.child.set(child);
        self.colors
            .sensitive
            .set(input.secure() || input == InputKind::Code);
        self.input = Some(input);
        let limit = match input {
            InputKind::Phone => 96,
            InputKind::Code => 18,
            InputKind::Password => 512,
            InputKind::TelegramApi => 64,
        };
        unsafe {
            SendMessageW(child, EM_SETLIMITTEXT, limit, 0);
            if input.secure() {
                SendMessageW(child, EM_SETPASSWORDCHAR, 0x25cf, 0);
            }
        }
        true
    }
    unsafe fn edit_layout(
        &mut self,
        h: HWND,
        input: panel::Input,
        dpi: u32,
        language: Language,
        enabled: bool,
        show: bool,
        refocus: bool,
    ) -> bool {
        let fresh = self.input != Some(input.kind) || self.colors.child.get().is_null();
        if !unsafe { self.ensure_edit(h, input.kind) } {
            return false;
        }
        let edit = self.colors.child.get();
        if self.font_dpi != dpi || self.font.is_null() {
            let next = paint::font(dpi, 15, 400);
            if !next.is_null() {
                unsafe {
                    SendMessageW(edit, WM_SETFONT, next as usize, 0);
                }
                self.release_font();
                self.font = next;
                self.font_dpi = dpi;
            }
        } else if fresh {
            unsafe {
                SendMessageW(edit, WM_SETFONT, self.font as usize, 0);
            }
        }
        let cue = wide(input.kind.cue(language));
        unsafe {
            SendMessageW(edit, EM_SETCUEBANNER, 0, cue.as_ptr() as LPARAM);
            if child_rect(h, edit) != Some(input.rect) {
                SetWindowPos(
                    edit,
                    null_mut(),
                    input.rect.x,
                    input.rect.y,
                    input.rect.w,
                    input.rect.h,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
            EnableWindow(edit, i32::from(enabled));
            if show != (IsWindowVisible(edit) != 0) {
                ShowWindow(edit, if show { SW_SHOWNOACTIVATE } else { SW_HIDE });
            }
            if refocus && show && enabled && GetForegroundWindow() == h {
                SetFocus(edit);
            }
        }
        true
    }
}
impl Drop for WelcomeUi {
    fn drop(&mut self) {
        unsafe {
            self.destroy_edit();
        }
        self.release_font();
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
fn what_page(frame: &Snapshot, landing: bool, qr: bool) -> Option<Page> {
    if frame.scope == Scope::Settings {
        return None;
    }
    if frame.mode.is_telegram() {
        panel::Page::for_auth(frame.auth, frame.catalog_loaded, qr)
    } else if landing {
        Some(Page::Welcome)
    } else {
        None
    }
}

struct Menu {
    outer: Rect,
    row_h: i32,
}
impl Menu {
    fn new(client: Rect, anchor: Rect, dpi: u32) -> Option<Self> {
        let w = paint::px(dpi, 203).min((client.w - 2 * paint::px(dpi, 8)).max(0));
        let y = anchor.bottom() + paint::px(dpi, 4);
        let available = client.bottom() - y - paint::px(dpi, 8);
        let n = Language::ALL.len() as i32;
        let row_h = (available / n).min(paint::px(dpi, 28));
        if w < paint::px(dpi, 110) || row_h < paint::px(dpi, 19) {
            return None;
        }
        let x = (anchor.right() - w).max(client.x + paint::px(dpi, 8));
        Some(Self {
            outer: Rect::new(x, y, w, row_h * n),
            row_h,
        })
    }
    fn row(&self, i: usize) -> Rect {
        Rect::new(
            self.outer.x,
            self.outer.y + self.row_h * i as i32,
            self.outer.w,
            self.row_h,
        )
    }
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.outer
            .contains(x, y)
            .then(|| ((y - self.outer.y) / self.row_h) as usize)
    }
    unsafe fn draw(&self, dc: HDC, p: Palette, dpi: u32, current: Language, highlight: usize) {
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return;
        }
        let fill = |rect: Rect, color: u32| unsafe {
            let b = CreateSolidBrush(color);
            if !b.is_null() {
                FillRect(dc, &rect.win(), b);
                DeleteObject(b);
            }
        };
        fill(self.outer, p.border);
        fill(self.outer.inset(1, 1), p.surface);
        let inset = paint::px(dpi, 8);
        let f = paint::font(dpi, 13, 400);
        let old = if f.is_null() {
            null_mut()
        } else {
            unsafe { SelectObject(dc, f) }
        };
        for (i, lang) in Language::ALL.into_iter().enumerate() {
            let r = self.row(i);
            if i == highlight {
                fill(r.inset(1, 1), p.active);
            }
            let mut box_r = r.inset(inset, 0).win();
            let name = wide(lang.endonym());
            unsafe {
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(
                    dc,
                    if i == highlight {
                        p.active_text
                    } else {
                        p.text
                    },
                );
                DrawTextW(
                    dc,
                    name.as_ptr(),
                    (name.len() - 1) as i32,
                    &mut box_r,
                    DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
                );
            }
            if lang == current {
                let check = Rect::new(
                    r.right() - inset - paint::px(dpi, 20),
                    r.y,
                    paint::px(dpi, 20),
                    r.h,
                );
                crate::icons::draw(
                    dc,
                    Icon::Check,
                    check.win(),
                    14,
                    dpi,
                    if i == highlight {
                        p.active_text
                    } else {
                        p.primary
                    },
                );
            }
        }
        if !old.is_null() {
            unsafe {
                SelectObject(dc, old);
            }
        }
        unsafe {
            RestoreDC(dc, saved);
        }
        if !f.is_null() {
            unsafe {
                DeleteObject(f);
            }
        }
    }
}

impl State {
    fn welcome_page(&self) -> Option<Page> {
        let frame = self.ctl.snapshot();
        if frame.scope != Scope::Settings
            && frame.mode.is_telegram()
            && frame.auth == Auth::Unavailable
            && frame.login_recovery
            && (self.welcome.configure_selected
                || frame
                    .login_issue
                    .is_some_and(crate::state::LoginIssue::needs_configuration))
        {
            return Some(Page::Unconfigured);
        }
        what_page(frame, self.welcome_landing, self.welcome.qr_selected)
    }
    pub(super) fn welcome_visible(&self) -> bool {
        self.welcome_page().is_some()
    }

    pub(super) fn welcome_model(&self) -> Option<Model<'_>> {
        let snap = self.ctl.snapshot();
        let page = self.welcome_page()?;
        let busy = page != Page::Welcome && (snap.busy || self.welcome.pending.is_some());
        use crate::state::LoginIssue;
        let fallback = match (page, snap.login_issue) {
            (_, Some(LoginIssue::MissingConfiguration)) => Some(Feedback::MissingConfiguration),
            (_, Some(LoginIssue::InvalidConfiguration)) => Some(Feedback::InvalidConfiguration),
            (_, Some(LoginIssue::ConfigurationUnavailable)) => {
                Some(Feedback::ConfigurationSaveFailed)
            }
            (_, Some(LoginIssue::RouteUnavailable)) => Some(Feedback::RouteUnavailable),
            (_, Some(LoginIssue::SessionUnavailable)) => Some(Feedback::SessionUnavailable),
            (_, Some(LoginIssue::ProfileUnavailable)) => Some(Feedback::ProfileUnavailable),
            (_, Some(LoginIssue::ApplicationRejected)) => Some(Feedback::AppCredentialsRejected),
            (Page::Unavailable, _) => Some(Feedback::ConnectionUnavailable),
            (Page::Setup, _) if !busy => Some(Feedback::StorageUnavailable),
            _ => None,
        };
        Some(Model {
            page,
            language: self.welcome.language.unwrap_or(snap.language),
            busy,
            can_proxy: snap.can_open_login_network_settings(),
            can_qr: snap.permits("login_qr"),
            can_retry_setup: snap.permits("refresh"),
            can_open_config: snap.login_recovery && snap.auth == Auth::Unavailable,
            can_retry_connection: snap.login_recovery && snap.auth == Auth::Unavailable,
            can_open_offline: self.mode_navigation,
            qr: (page == Page::Qr).then_some(snap.qr.as_ref()).flatten(),
            now_unix: unix_now(),
            feedback: self.welcome.feedback.or(fallback),
        })
    }

    unsafe fn welcome_client(&self, h: HWND) -> Option<Rect> {
        let mut client = RECT::default();
        (unsafe { GetClientRect(h, &mut client) } != 0).then(|| Rect::from_win(client))
    }
    pub(super) unsafe fn welcome_layout(&self, h: HWND) -> Option<panel::Layout> {
        let bounds = unsafe { self.welcome_client(h) }?;
        Some(panel::Layout::new(
            bounds,
            self.depth,
            &self.welcome_model()?,
        ))
    }
    unsafe fn welcome_menu(&self, h: HWND, layout: &panel::Layout) -> Option<Menu> {
        let anchor = layout
            .targets()
            .iter()
            .find(|t| t.hit == WelcomeHit::Language)?
            .rect;
        Menu::new(unsafe { self.welcome_client(h) }?, anchor, self.depth)
    }
    pub(super) unsafe fn paint_welcome(&self, h: HWND, dc: HDC) -> bool {
        let Some(model) = self.welcome_model() else {
            return false;
        };
        let Some(bounds) = (unsafe { self.welcome_client(h) }) else {
            return false;
        };
        let layout = panel::Layout::new(bounds, self.depth, &model);
        let highlighted = if let Some(Focus::Control(hit)) = self.welcome.focus {
            Some(hit)
        } else {
            None
        };
        let allowed = self.welcome.motion.active() && unsafe { self.welcome_effects_allowed(h) };
        let visual = self
            .welcome
            .motion
            .sample(Some(model.page), Instant::now(), allowed);
        let drawn = unsafe { panel::render(dc, &layout, &model, self.colors, highlighted, visual) };
        if drawn
            && let Some(index) = self.welcome.language_menu
            && let Some(menu) = unsafe { self.welcome_menu(h, &layout) }
        {
            unsafe {
                menu.draw(dc, self.colors, self.depth, model.language, index);
            }
        }
        drawn
    }

    unsafe fn welcome_effects_allowed(&self, h: HWND) -> bool {
        !self.closing
            && welcome_effects_enabled(
                self.motion_policy() == crate::motion::Policy::Full,
                self.colors.high_contrast,
                self.welcome_visible() && unsafe { IsWindowVisible(h) != 0 && IsIconic(h) == 0 },
            )
    }

    fn sync_welcome_motion_role(&mut self, h: HWND) {
        let active = self.welcome.motion.active();
        let armed = self.frame_clock.roles() & WELCOME_MOTION != 0;
        if active != armed && !self.frame_clock.set(h, WELCOME_MOTION, active) && active {
            // Native and fallback both unavailable: static rather than a
            // half-visible form waiting for a clock which never arrives.
            self.frame_clock.set(h, WELCOME_MOTION, false);
            self.welcome.motion = panel::AuthMotion::default();
        }
    }

    pub(super) unsafe fn welcome_motion_pulse(&mut self, h: HWND, now: Instant) {
        let allowed = unsafe { self.welcome_effects_allowed(h) };
        let (form, dots) = self.welcome.motion.tick(now, allowed);
        if let Some((form_rect, dot_rect)) = self.welcome.motion_damage {
            if form && form_rect.w > 0 && form_rect.h > 0 {
                unsafe {
                    InvalidateRect(h, &form_rect.win(), 0);
                }
            }
            if dots && let Some(r) = dot_rect {
                unsafe {
                    InvalidateRect(h, &r.win(), 0);
                }
            }
        }
        self.sync_welcome_motion_role(h);
    }

    /// Close hooks call this while the owner and its children still belong to
    /// the current UI thread. Never destroy the Search EDIT here.
    pub(super) unsafe fn welcome_teardown(&mut self, h: HWND) {
        unsafe {
            KillTimer(h, WELCOME_TIMER);
            self.welcome.destroy_edit();
        }
        self.welcome.qr_timer_for = None;
        self.welcome.motion = panel::AuthMotion::default();
        self.welcome.motion_damage = None;
        self.sync_welcome_motion_role(h);
        self.welcome.release_font();
    }

    pub(super) unsafe fn welcome_timer(&mut self, h: HWND) {
        unsafe {
            KillTimer(h, WELCOME_TIMER);
        }
        self.welcome.qr_timer_for = None;
        unsafe {
            self.welcome_sync(h, false);
            self.invalidate(h);
        }
    }

    /// Run after the actual controller adopts a snapshot, and after layout or
    /// theme changes. WM_CTLCOLOREDIT is served from separate WindowData Rc.
    pub(super) unsafe fn welcome_sync(&mut self, h: HWND, _apply_font: bool) {
        if self.closing {
            unsafe {
                self.welcome_teardown(h);
            };
            return;
        }
        if self.welcome.pending.is_some() && !self.ctl.snapshot().busy && !self.ctl.has_pending() {
            if let Some(attempt) = self.welcome.pending.take() {
                let s = self.ctl.snapshot();
                // Exact closed controller marker, never the string displayed.
                let auth_failed = s.login_issue.is_none()
                    && (s.status == "Sign-in step could not be completed"
                        || match attempt {
                            Attempt::Credential(InputKind::Phone) => s.auth == Auth::Phone,
                            Attempt::Credential(InputKind::Code) => s.auth == Auth::Code,
                            Attempt::Credential(InputKind::Password) => s.auth == Auth::Password,
                            _ => false,
                        });
                if auth_failed {
                    self.welcome.feedback = Some(Feedback::SignInFailed);
                } else if attempt == Attempt::Setup && !s.catalog_loaded {
                    self.welcome.feedback = Some(Feedback::StorageUnavailable);
                }
            }
        }
        let page = self.welcome_page();
        let prior = self.welcome.last_page;
        let changed = page != prior;
        if changed {
            self.welcome.focus = None;
            self.welcome.pressed = None;
            self.welcome.language_menu = None;
            self.welcome.last_page = page;
            if !matches!(page, Some(Page::Qr) | None) {
                self.welcome.qr_selected = false;
            }
            if !matches!(page, Some(Page::Welcome) | Some(Page::Unavailable))
                && self.welcome.feedback == Some(Feedback::ConnectionUnavailable)
            {
                self.welcome.feedback = None;
            }
        }
        let Some(page) = page else {
            unsafe {
                self.welcome_teardown(h);
            }
            if self.ctl.snapshot().scope != Scope::Settings
                && !self.welcome_landing
                && !self.ctl.has_pending()
                && self.ctl.snapshot().permits("settings")
                && let Some(lang) = self.welcome.language.take()
                && lang != self.ctl.snapshot().language
            {
                unsafe {
                    self.dispatch(h, Action::SetLanguage(lang));
                }
            }
            return;
        };
        if !self.edit.is_null() && unsafe { IsWindowVisible(self.edit) } != 0 {
            unsafe {
                ShowWindow(self.edit, SW_HIDE);
            }
        }
        self.welcome.colors.palette(self.colors);
        let Some((layout, language, enabled, qr_expires, now)) = (|| {
            let vm = self.welcome_model()?;
            let client = unsafe { self.welcome_client(h) }?;
            Some((
                panel::Layout::new(client, self.depth, &vm),
                vm.language,
                !vm.busy,
                vm.qr.map(|q| q.expires_at),
                vm.now_unix,
            ))
        })() else {
            return;
        };
        if let Some(input) = layout.input() {
            let show = self.welcome.language_menu.is_none();
            if !unsafe {
                self.welcome
                    .edit_layout(h, input, self.depth, language, enabled, show, changed)
            } {
                self.welcome.feedback = Some(Feedback::SignInFailed);
            } else if changed && show && enabled {
                self.welcome.focus = Some(Focus::Editor);
            }
        } else {
            unsafe {
                self.welcome.destroy_edit();
            };
        }
        let allowed = unsafe { self.welcome_effects_allowed(h) };
        self.welcome.motion_damage = Some(layout.motion_damage());
        self.welcome
            .motion
            .observe(prior, Some(page), Instant::now(), allowed);
        self.sync_welcome_motion_role(h);
        let expiry = qr_expires.filter(|end| page == Page::Qr && now > 0 && *end > now);
        if self.welcome.qr_timer_for != expiry {
            unsafe {
                KillTimer(h, WELCOME_TIMER);
            }
            self.welcome.qr_timer_for = expiry.filter(|&end| {
                // Capped polling of local time only; not a Telegram QR refresh.
                let delay = end
                    .saturating_sub(now)
                    .saturating_mul(1000)
                    .clamp(1, 30_000) as u32;
                (unsafe { SetTimer(h, WELCOME_TIMER, delay, None) }) != 0
            });
        }
    }

    unsafe fn welcome_select_language(&mut self, h: HWND, index: usize) {
        if let Some(&lang) = Language::ALL.get(index) {
            self.welcome.language = Some(lang);
        }
        self.welcome.language_menu = None;
        self.welcome.focus = Some(Focus::Control(WelcomeHit::Language));
        unsafe {
            self.welcome_sync(h, false);
            self.invalidate(h);
        }
    }

    unsafe fn welcome_pointer_target(&self, h: HWND, x: i32, y: i32) -> Option<PressTarget> {
        let layout = unsafe { self.welcome_layout(h) }?;
        if self.welcome.language_menu.is_some() {
            return Some(
                unsafe { self.welcome_menu(h, &layout) }
                    .and_then(|m| m.hit(x, y))
                    .map_or(PressTarget::CloseLanguage, PressTarget::Language),
            );
        }
        if let Some(hit) = layout.hit(x, y) {
            return Some(PressTarget::Control(hit));
        }
        layout
            .input()
            .filter(|input| input.rect.contains(x, y))
            .map(|_| PressTarget::Field)
    }

    pub(super) unsafe fn welcome_press(&mut self, h: HWND, x: i32, y: i32) -> bool {
        if !self.welcome_visible() {
            return false;
        }
        self.welcome.pressed = unsafe { self.welcome_pointer_target(h, x, y) };
        true
    }

    pub(super) fn welcome_cancel_press(&mut self) {
        self.welcome.pressed = None;
    }

    /// Only a matching native down/up pair can trigger an authentication
    /// command. All welcome releases are consumed, never routed to Drive.
    pub(super) unsafe fn welcome_release(&mut self, h: HWND, x: i32, y: i32) -> bool {
        let pressed = self.welcome.pressed.take();
        if !self.welcome_visible() {
            return false;
        }
        let released = unsafe { self.welcome_pointer_target(h, x, y) };
        match matching_press(pressed, released) {
            Some(PressTarget::Language(i)) => unsafe {
                self.welcome_select_language(h, i);
            },
            Some(PressTarget::CloseLanguage) => {
                self.welcome.language_menu = None;
                unsafe {
                    self.welcome_sync(h, false);
                    self.invalidate(h);
                }
            }
            Some(PressTarget::Control(hit)) => unsafe {
                self.welcome_activate(h, hit);
            },
            Some(PressTarget::Field) if !self.welcome.colors.child.get().is_null() => {
                self.welcome.focus = Some(Focus::Editor);
                unsafe {
                    SetFocus(self.welcome.colors.child.get());
                }
            }
            _ => {}
        }
        true
    }

    pub(super) unsafe fn welcome_key(&mut self, h: HWND, key: u16, shift: bool) -> bool {
        if !self.welcome_visible() {
            return false;
        }
        if let Some(i) = self.welcome.language_menu {
            let command = match key {
                VK_UP => MenuKey::Previous,
                VK_DOWN | VK_TAB => {
                    if shift {
                        MenuKey::Previous
                    } else {
                        MenuKey::Next
                    }
                }
                VK_RETURN | VK_SPACE => MenuKey::Select,
                VK_ESCAPE => MenuKey::Close,
                _ => return true,
            };
            if command == MenuKey::Select {
                unsafe {
                    self.welcome_select_language(h, i);
                }
            } else {
                self.welcome.language_menu = selection(i, command, Language::ALL.len());
                unsafe {
                    self.welcome_sync(h, false);
                    self.invalidate(h);
                }
            }
            return true;
        }
        let Some(layout) = (unsafe { self.welcome_layout(h) }) else {
            return false;
        };
        let is_edit = self.welcome.is_edit(unsafe { GetFocus() });
        match key {
            VK_TAB => {
                let mut order: Vec<Focus> = layout
                    .targets()
                    .iter()
                    .map(|t| Focus::Control(t.hit))
                    .collect();
                if layout.input().is_some()
                    && self.welcome.pending.is_none()
                    && !self.ctl.snapshot().busy
                    && !self.welcome.colors.child.get().is_null()
                {
                    let i = order
                        .iter()
                        .position(|x| *x == Focus::Control(WelcomeHit::Submit))
                        .unwrap_or(order.len());
                    order.insert(i, Focus::Editor);
                }
                if order.is_empty() {
                    return true;
                }
                let current = if is_edit {
                    Some(Focus::Editor)
                } else {
                    self.welcome.focus
                };
                let index = current.and_then(|f| order.iter().position(|x| *x == f));
                let index = if shift {
                    index.map_or(order.len() - 1, |i| (i + order.len() - 1) % order.len())
                } else {
                    index.map_or(0, |i| (i + 1) % order.len())
                };
                let next = order[index];
                self.welcome.focus = Some(next);
                unsafe {
                    SetFocus(if next == Focus::Editor {
                        self.welcome.colors.child.get()
                    } else {
                        h
                    });
                    self.invalidate(h);
                }
                true
            }
            VK_RETURN | VK_SPACE if key == VK_RETURN || !is_edit => {
                let focused = if is_edit {
                    Some(WelcomeHit::Submit)
                } else if let Some(Focus::Control(hit)) = self.welcome.focus {
                    Some(hit)
                } else {
                    layout
                        .targets()
                        .iter()
                        .find(|t| {
                            matches!(
                                t.hit,
                                WelcomeHit::OpenTelegram
                                    | WelcomeHit::Submit
                                    | WelcomeHit::RefreshQr
                                    | WelcomeHit::RetrySetup
                                    | WelcomeHit::RetryConnection
                            )
                        })
                        .map(|t| t.hit)
                };
                if let Some(hit) = focused
                    && layout.targets().iter().any(|t| t.hit == hit)
                {
                    unsafe {
                        self.welcome_activate(h, hit);
                    }
                }
                true
            }
            VK_ESCAPE => {
                if is_edit {
                    unsafe {
                        self.welcome.clear_value();
                        SetFocus(h);
                    };
                    self.welcome.focus = None;
                    unsafe {
                        self.invalidate(h);
                    };
                }
                true
            }
            _ => false, // Standard EDIT/caret/IME keeps ordinary editing.
        }
    }

    unsafe fn welcome_activate(&mut self, h: HWND, hit: WelcomeHit) {
        let Some(page) = self.welcome_page() else {
            return;
        };
        let snap = self.ctl.snapshot();
        if self.welcome.pending.is_some()
            || (page != Page::Welcome && (snap.busy || self.ctl.has_pending()))
        {
            return;
        }
        self.welcome.focus = Some(Focus::Control(hit));
        match hit {
            WelcomeHit::OpenTelegram | WelcomeHit::OpenOffline => {
                // A guarded explicit choice. Do not call remote APIs directly.
                if !self.mode_navigation
                    || (hit == WelcomeHit::OpenTelegram && page != Page::Welcome)
                {
                    return;
                }
                unsafe {
                    self.welcome.clear_value();
                }
                if !unsafe { self.launch_profile_mode(h, hit == WelcomeHit::OpenTelegram) } {
                    self.welcome.feedback = Some(Feedback::ProfileUnavailable);
                } else {
                    self.welcome.feedback = None;
                }
            }
            WelcomeHit::OpenTelegramConfig if page == Page::Unavailable && snap.login_recovery => {
                self.welcome.configure_selected = true;
                self.welcome.feedback = None;
            }
            WelcomeHit::RetryConnection
                if snap.auth == Auth::Unavailable && snap.login_recovery =>
            {
                self.welcome.configure_selected = false;
                self.welcome.feedback = None;
                self.welcome.pending = Some(Attempt::Connection);
                unsafe {
                    self.dispatch(h, Action::RetryTelegram);
                }
            }
            WelcomeHit::Phone if page == Page::Qr => {
                self.welcome.qr_selected = false;
                self.welcome.feedback = None;
            }
            WelcomeHit::Qr if page == Page::Phone && snap.permits("login_qr") => {
                self.welcome.qr_selected = true;
                self.welcome.feedback = None;
                unsafe {
                    self.welcome.destroy_edit();
                }
                self.welcome.pending = Some(Attempt::Qr);
                unsafe {
                    self.dispatch(h, Action::LoginQr);
                }
            }
            WelcomeHit::RefreshQr if page == Page::Qr && snap.permits("login_qr") => {
                // Recheck only after the user scanned or pressed Refresh.
                self.welcome.feedback = None;
                self.welcome.pending = Some(Attempt::Qr);
                unsafe {
                    self.dispatch(h, Action::LoginQr);
                }
            }
            WelcomeHit::Submit => {
                let Some(kind) = self.welcome.input else {
                    return;
                };
                let edit = self.welcome.colors.child.get();
                if edit.is_null() {
                    return;
                }
                let value = unsafe { read_edit(edit, 513) };
                match panel::submit(kind, value) {
                    Ok(action) => {
                        unsafe {
                            self.welcome.clear_value();
                            SetFocus(h);
                        }
                        self.welcome.feedback = None;
                        self.welcome.pending = Some(if kind == InputKind::TelegramApi {
                            self.welcome.configure_selected = false;
                            Attempt::Connection
                        } else {
                            Attempt::Credential(kind)
                        });
                        unsafe {
                            self.dispatch(h, action);
                        }
                    }
                    Err(reason) => {
                        self.welcome.feedback = Some(reason);
                        self.welcome.focus = Some(Focus::Editor);
                        unsafe {
                            SetFocus(edit);
                        }
                    }
                }
            }
            WelcomeHit::Proxy if snap.can_open_login_network_settings() => {
                self.welcome.language_menu = None;
                unsafe {
                    self.welcome.destroy_edit();
                    self.open_settings(h);
                }
            }
            WelcomeHit::Language => {
                let current = self.welcome.language.unwrap_or(snap.language);
                self.welcome.language_menu = Language::ALL.iter().position(|l| *l == current);
                unsafe {
                    SetFocus(h);
                }
            }
            WelcomeHit::RetrySetup if page == Page::Setup && snap.permits("refresh") => {
                self.welcome.feedback = None;
                self.welcome.pending = Some(Attempt::Setup);
                unsafe {
                    self.dispatch(h, Action::Refresh);
                }
            }
            _ => {}
        }
        if self.welcome.pending.is_some() && !self.error.is_empty() && !self.ctl.has_pending() {
            self.welcome.pending = None;
            self.welcome.feedback = Some(Feedback::SignInFailed);
        }
        unsafe {
            self.welcome_sync(h, false);
            self.invalidate(h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn landing_never_replaces_explicit_live_startup_or_native_network_settings() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        assert_eq!(what_page(&s, true, false), Some(Page::Welcome));
        assert_eq!(what_page(&s, false, false), None);
        s.mode = crate::state::Mode::TelegramReadOnly;
        assert_eq!(what_page(&s, true, false), Some(Page::Connecting));
        s.auth = Auth::Phone;
        assert_eq!(what_page(&s, true, true), Some(Page::Qr));
        s.scope = Scope::Settings;
        assert_eq!(what_page(&s, true, true), None);
    }
    #[test]
    fn release_cannot_activate_a_control_without_its_own_press() {
        let submit = PressTarget::Control(WelcomeHit::Submit);
        let qr = PressTarget::Control(WelcomeHit::Qr);
        assert_eq!(matching_press(None, Some(submit)), None);
        assert_eq!(matching_press(Some(PressTarget::Field), Some(submit)), None);
        assert_eq!(matching_press(Some(qr), Some(submit)), None);
        assert_eq!(matching_press(Some(submit), Some(submit)), Some(submit));
    }
    #[test]
    fn high_contrast_hidden_and_reduced_motion_do_not_schedule_effects() {
        assert!(welcome_effects_enabled(true, false, true));
        assert!(!welcome_effects_enabled(false, false, true));
        assert!(!welcome_effects_enabled(true, true, true));
        assert!(!welcome_effects_enabled(true, false, false));
    }
    #[test]
    fn language_dropdown_keyboard_wraps_without_other_actions() {
        assert_eq!(selection(0, MenuKey::Previous, 11), Some(10));
        assert_eq!(selection(10, MenuKey::Next, 11), Some(0));
        assert_eq!(selection(3, MenuKey::Select, 11), Some(3));
        assert_eq!(selection(3, MenuKey::Close, 11), None);
    }
}
