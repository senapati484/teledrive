//! Native ownership and real controller dispatch for the welcome/sign-in panel.
//! Only the dedicated EDIT owns entered text; no credentials, matrices, or raw
//! controller messages reach window diagnostics, the clipboard or the Search EDIT.
use super::window_welcome::{self as panel, Feedback, Hit as WelcomeHit, InputKind, Model, Page};
use super::*;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::System::{
    DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard},
    Memory::{GlobalLock, GlobalSize, GlobalUnlock},
};
use windows_sys::Win32::UI::{
    Controls::{EM_EMPTYUNDOBUFFER, EM_GETSEL, EM_REPLACESEL, EM_SETMARGINS, EM_SETPASSWORDCHAR},
    Input::KeyboardAndMouse::{VK_INSERT, VK_MENU, VK_SPACE},
    Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
};

/// Expiry timer only. It invalidates an already-local QR matrix; it never
/// initiates a Telegram request or restarts a session.
pub(super) const WELCOME_TIMER: usize = 0x5254_5751;
/// Independent role on the existing per-HWND native publication clock.
pub(super) const WELCOME_MOTION: u8 = 4;
/// Deferred until the original owner message and pointer capture have returned.
pub(super) const SHOW_LANGUAGE: u32 = WM_APP + 64;
const EDIT_SUBCLASS: usize = 0x5254_5745;
const MAX_BRUSHES: usize = 12;

#[derive(Clone, Copy)]
struct EditTone {
    fill: u32,
    ink: u32,
    brush: HBRUSH,
}

#[derive(Clone, Copy)]
struct EditSlot {
    handle: HWND,
    kind: InputKind,
    sensitive: bool,
}

/// UI-thread-only lifetime independent of `WindowData.state`. Native EDIT
/// can synchronously ask for its brush while layout holds `RefMut<State>`.
pub(super) struct WelcomeEditColors {
    children: [Cell<Option<EditSlot>>; 2],
    tone: Cell<EditTone>,
    brushes: RefCell<Vec<(u32, HBRUSH)>>,
}
impl Default for WelcomeEditColors {
    fn default() -> Self {
        let p = Palette::standard(false);
        Self {
            children: [const { Cell::new(None) }; 2],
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
    fn locate(&self, h: HWND) -> Option<usize> {
        if h.is_null() {
            return None;
        }
        self.children
            .iter()
            .position(|slot| slot.get().is_some_and(|s| s.handle == h))
    }
    pub(super) fn owns(&self, h: HWND) -> bool {
        self.locate(h).is_some()
    }
    fn kind(&self, h: HWND) -> Option<InputKind> {
        self.locate(h)
            .and_then(|i| self.children[i].get().map(|slot| slot.kind))
    }
    fn editor_for(&self, kind: InputKind) -> HWND {
        self.children
            .iter()
            .filter_map(Cell::get)
            .find(|slot| slot.kind == kind)
            .map_or(null_mut(), |slot| slot.handle)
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

/// Only the focused Phone EDIT can perform this explicit paste. Clipboard
/// memory is never logged, retained, freed by us or sent to Telegram here.
unsafe fn paste_phone_digits(target: HWND) {
    // CF_UNICODETEXT from the documented Standard Clipboard Formats list.
    const UNICODE_TEXT: u32 = 13;
    if !unsafe { IsWindowEnabled(target) != 0 && GetFocus() == target }
        || unsafe { OpenClipboard(target) } == 0
    {
        return;
    }
    struct Close;
    impl Drop for Close {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }
    let open = Close;
    if unsafe { IsClipboardFormatAvailable(UNICODE_TEXT) } == 0 {
        return;
    }
    let memory = unsafe { GetClipboardData(UNICODE_TEXT) };
    if memory.is_null() {
        return;
    }
    let size = unsafe { GlobalSize(memory) };
    // Bound even an invalid/nonterminated pasted format before constructing a slice.
    if size < 2 || size > 4096 {
        return;
    }
    let address = unsafe { GlobalLock(memory) }.cast::<u16>();
    if address.is_null() {
        return;
    }
    let normalized = {
        let data = unsafe { std::slice::from_raw_parts(address, size / 2) };
        data.iter().position(|v| *v == 0).and_then(|length| {
            String::from_utf16(&data[..length])
                .ok()
                .and_then(|s| panel::normalize_phone(&s))
        })
    };
    unsafe {
        GlobalUnlock(memory);
    }
    drop(open);
    let Some(digits) = normalized else {
        return;
    };
    if unsafe { GetFocus() } != target || unsafe { IsWindowEnabled(target) } == 0 {
        return;
    }
    let (mut first, mut last) = (0u32, 0u32);
    unsafe {
        SendMessageW(
            target,
            EM_GETSEL,
            (&mut first as *mut u32) as usize,
            (&mut last as *mut u32) as isize,
        );
    }
    let length = unsafe { GetWindowTextLengthW(target) }.max(0) as usize;
    let selection = last
        .min(length as u32)
        .saturating_sub(first.min(length as u32)) as usize;
    if length.saturating_sub(selection) + digits.len() > InputKind::Phone.max_chars() {
        return;
    }
    let digits = wide(&digits);
    // Preserve normal selection, caret and Undo behavior.
    unsafe {
        SendMessageW(target, EM_REPLACESEL, 1, digits.as_ptr() as LPARAM);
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
    let slot = colors.locate(h);
    if slot.is_some_and(|i| colors.children[i].get().is_some_and(|s| s.sensitive)) {
        let control = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
        let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
        let copy_or_cut = msg == WM_KEYDOWN
            && ((control && matches!(w as u16, 0x43 | 0x58 | VK_INSERT))
                || (shift && w as u16 == VK_DELETE));
        if matches!(msg, WM_COPY | WM_CUT | WM_CONTEXTMENU)
            || (msg == WM_CHAR && matches!(w, 0x03 | 0x18))
            || copy_or_cut
        {
            return 0;
        }
    }
    if slot.is_some() && matches!(msg, WM_PRINT | WM_PRINTCLIENT) && w != 0 {
        let dc = w as HDC;
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return 0;
        }
        let mut client = RECT::default();
        let has_clip = unsafe {
            GetClientRect(h, &mut client) != 0
                && IntersectClipRect(dc, client.left, client.top, client.right, client.bottom)
                    > NULLREGION
        };
        let result = if has_clip {
            unsafe { DefSubclassProc(h, msg, w, l) }
        } else {
            0
        };
        unsafe {
            RestoreDC(dc, saved);
        }
        return result;
    }
    if colors.kind(h) == Some(InputKind::Phone)
        && (msg == WM_PASTE || (msg == WM_CHAR && w == 0x16))
    {
        unsafe {
            paste_phone_digits(h);
        }
        return 0;
    }
    if slot.is_some() && unsafe { super::edit_keys::select_all(h, msg, w) } {
        return 0;
    }
    if msg == WM_NCDESTROY {
        if let Some(slot) = slot {
            colors.children[slot].set(None);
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
    Editor(InputKind),
    Control(WelcomeHit),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PressTarget {
    Control(WelcomeHit),
    Field(InputKind),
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
    ChangePhone,
}
fn welcome_effects_enabled(full_motion: bool, high_contrast: bool, visible: bool) -> bool {
    full_motion && !high_contrast && visible
}

pub(super) struct WelcomeUi {
    colors: Rc<WelcomeEditColors>,
    font: HFONT,
    font_line: i32,
    font_box: i32,
    font_dpi: u32,
    focus: Option<Focus>,
    pressed: Option<PressTarget>,
    qr_selected: bool,
    configure_selected: bool,
    qr_timer_for: Option<u64>,
    language: Option<Language>,
    language_pending: bool,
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
            font: null_mut(),
            font_line: 0,
            font_box: 0,
            font_dpi: 0,
            focus: None,
            pressed: None,
            qr_selected: false,
            configure_selected: false,
            qr_timer_for: None,
            language: None,
            language_pending: false,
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
        self.colors.children[0]
            .get()
            .map_or(null_mut(), |slot| slot.handle)
    }
    pub(super) fn editor_for(&self, kind: InputKind) -> HWND {
        self.colors.editor_for(kind)
    }
    // There is never a routed secret value outside these native EDIT handles.
    unsafe fn clear_one(child: HWND) {
        if !child.is_null() {
            unsafe {
                SetWindowTextW(child, [0u16].as_ptr());
                SendMessageW(child, EM_EMPTYUNDOBUFFER, 0, 0);
            }
        }
    }
    unsafe fn clear_value(&self) {
        for slot in self.colors.children.iter().filter_map(Cell::get) {
            unsafe {
                Self::clear_one(slot.handle);
            }
        }
    }

    unsafe fn destroy_slot(&mut self, index: usize) {
        if let Some(slot) = self.colors.children[index].get() {
            unsafe {
                Self::clear_one(slot.handle);
                DestroyWindow(slot.handle);
            }
            self.colors.children[index].set(None);
        }
    }
    unsafe fn destroy_edit(&mut self) {
        for index in 0..2 {
            unsafe {
                self.destroy_slot(index);
            }
        }
    }

    fn release_font(&mut self) {
        if !self.font.is_null() {
            unsafe {
                DeleteObject(self.font);
            }
        }
        self.font = null_mut();
        self.font_dpi = 0;
        self.font_box = 0;
        self.font_line = 0;
    }
    unsafe fn ensure_edit(&mut self, owner: HWND, index: usize, input: InputKind) -> HWND {
        if let Some(slot) = self.colors.children[index].get()
            && slot.kind == input
        {
            return slot.handle;
        }
        unsafe {
            self.destroy_slot(index);
        }
        let style = WS_CHILD
            | WS_TABSTOP
            | WS_CLIPSIBLINGS
            | ES_AUTOHSCROLL as u32
            | if input.secure() {
                ES_PASSWORD as u32
            } else {
                0
            }
            | if input.numeric() { ES_NUMBER as u32 } else { 0 };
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
            return child;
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
            return null_mut();
        }
        self.colors.children[index].set(Some(EditSlot {
            handle: child,
            kind: input,
            sensitive: input.secure() || input == InputKind::Code,
        }));
        unsafe {
            // The extra sentinel character lets Submit reject oversized paste
            // instead of treating a silently truncated prefix as credentials.
            let cap = input.max_chars()
                + usize::from(matches!(
                    input,
                    InputKind::TelegramId | InputKind::TelegramHash
                ));
            SendMessageW(child, EM_SETLIMITTEXT, cap, 0);
            if input.secure() {
                // The ordinary dot in the edit face has much less ink than
                // the fallback-heavy black circle in the previous build.
                SendMessageW(child, EM_SETPASSWORDCHAR, 0x2022, 0);
            }
        }
        child
    }

    unsafe fn fit_font(&mut self, h: HWND, dpi: u32, box_height: i32) {
        if self.font_dpi == dpi && self.font_box == box_height && !self.font.is_null() {
            return;
        }
        let dc = unsafe { GetDC(h) };
        if dc.is_null() {
            return;
        }
        let mut picked = None;
        for dip in (10..=panel::INPUT_FONT_DIP).rev() {
            let font = paint::font(dpi, dip, 400);
            if font.is_null() {
                continue;
            }
            let old = unsafe { SelectObject(dc, font) };
            let mut metric = TEXTMETRICW::default();
            let valid = !old.is_null() && unsafe { GetTextMetricsW(dc, &mut metric) } != 0;
            if !old.is_null() {
                unsafe {
                    SelectObject(dc, old);
                }
            }
            let line = metric.tmHeight.saturating_add(paint::px(dpi, 2));
            if valid && line <= box_height {
                picked = Some((font, line));
                break;
            }
            unsafe {
                DeleteObject(font);
            }
        }
        unsafe {
            ReleaseDC(h, dc);
        }
        if let Some((font, line)) = picked {
            // Rebind every already-existing EDIT before retiring the old HFONT.
            for slot in self.colors.children.iter().filter_map(Cell::get) {
                unsafe {
                    SendMessageW(slot.handle, WM_SETFONT, font as usize, 0);
                }
            }
            self.release_font();
            self.font = font;
            self.font_line = line;
            self.font_dpi = dpi;
            self.font_box = box_height;
        }
    }

    unsafe fn edit_layout(
        &mut self,
        h: HWND,
        inputs: &[panel::Input],
        dpi: u32,
        language: Language,
        enabled: bool,
        refocus: bool,
    ) -> bool {
        if inputs.len() > 2 {
            return false;
        }
        for index in inputs.len()..2 {
            unsafe {
                self.destroy_slot(index);
            }
        }
        if inputs.is_empty() {
            return true;
        }
        let mut editors = [null_mut(); 2];
        for (index, input) in inputs.iter().enumerate() {
            editors[index] = unsafe { self.ensure_edit(h, index, input.kind) };
            if editors[index].is_null() {
                unsafe {
                    self.destroy_edit();
                }
                return false;
            }
        }
        let min_height = inputs.iter().map(|input| input.rect.h).min().unwrap_or(0);
        unsafe {
            self.fit_font(h, dpi, min_height);
        }
        if self.font.is_null() || self.font_box != min_height || self.font_dpi != dpi {
            unsafe {
                self.destroy_edit();
            }
            return false;
        }
        for (index, input) in inputs.iter().enumerate() {
            let edit = editors[index];
            let cue = wide(input.kind.cue(language));
            let height = self.font_line.clamp(1, input.rect.h);
            let rect = Rect::new(
                input.rect.x,
                input.rect.y + (input.rect.h - height) / 2,
                input.rect.w,
                height,
            );
            unsafe {
                if SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT != self.font {
                    SendMessageW(edit, WM_SETFONT, self.font as usize, 0);
                }
                SendMessageW(edit, EM_SETCUEBANNER, 1, cue.as_ptr() as LPARAM);
                let edge = paint::px(dpi, 2).max(1) as isize;
                SendMessageW(
                    edit,
                    EM_SETMARGINS,
                    (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                    edge | (edge << 16),
                );
                if child_rect(h, edit) != Some(rect) {
                    SetWindowPos(
                        edit,
                        null_mut(),
                        rect.x,
                        rect.y,
                        rect.w,
                        rect.h,
                        SWP_NOACTIVATE | SWP_NOZORDER,
                    );
                }
                EnableWindow(edit, i32::from(enabled));
                if IsWindowVisible(edit) == 0 {
                    ShowWindow(edit, SW_SHOWNOACTIVATE);
                }
            }
        }
        if refocus && enabled && unsafe { GetForegroundWindow() == h } {
            unsafe {
                SetFocus(editors[0]);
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
            can_change_phone: snap.current_phone_challenge(snap.login_challenge),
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
        unsafe { panel::render(dc, &layout, &model, self.colors, highlighted, visual) }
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
                if auth_failed || (attempt == Attempt::ChangePhone && s.auth == Auth::Code) {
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
            self.welcome.language_pending = false;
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
        let inputs = layout.inputs();
        if !unsafe {
            self.welcome
                .edit_layout(h, inputs, self.depth, language, enabled, changed)
        } {
            self.welcome.feedback = Some(Feedback::SignInFailed);
        } else if changed
            && enabled
            && let Some(first) = inputs.first()
        {
            self.welcome.focus = Some(Focus::Editor(first.kind));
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

    pub(super) fn welcome_focused_control(&self) -> Option<WelcomeHit> {
        if let Some(Focus::Control(hit)) = self.welcome.focus {
            Some(hit)
        } else {
            None
        }
    }

    pub(super) unsafe fn take_welcome_language(
        &mut self,
        h: HWND,
    ) -> Option<(RECT, u32, Palette, Language, crate::motion::Policy, Page)> {
        if !std::mem::take(&mut self.welcome.language_pending)
            || self.closing
            || unsafe { GetForegroundWindow() != h }
        {
            return None;
        }
        let model = self.welcome_model()?;
        let layout = unsafe { self.welcome_layout(h) }?;
        let control = layout
            .targets()
            .iter()
            .find(|target| target.hit == WelcomeHit::Language)?
            .rect;
        let mut a = POINT {
            x: control.x,
            y: control.y,
        };
        let mut b = POINT {
            x: control.right(),
            y: control.bottom(),
        };
        if unsafe { ClientToScreen(h, &mut a) } == 0 || unsafe { ClientToScreen(h, &mut b) } == 0 {
            return None;
        }
        Some((
            RECT {
                left: a.x,
                top: a.y,
                right: b.x,
                bottom: b.y,
            },
            self.depth,
            self.colors,
            model.language,
            if self.colors.high_contrast {
                crate::motion::Policy::Reduced
            } else {
                self.login_probe_motion
                    .unwrap_or_else(|| self.motion_policy())
            },
            model.page,
        ))
    }

    pub(super) unsafe fn finish_welcome_language(
        &mut self,
        h: HWND,
        before: Page,
        selected: Option<Language>,
    ) {
        if self.closing || self.welcome_page() != Some(before) {
            return;
        }
        if let Some(lang) = selected {
            self.welcome.language = Some(lang);
        }
        self.welcome.focus = Some(Focus::Control(WelcomeHit::Language));
        unsafe {
            if GetForegroundWindow() == h {
                SetFocus(h);
            }
            self.welcome_sync(h, false);
            self.invalidate(h);
        }
    }

    unsafe fn welcome_pointer_target(&self, h: HWND, x: i32, y: i32) -> Option<PressTarget> {
        let layout = unsafe { self.welcome_layout(h) }?;
        if let Some(hit) = layout.hit(x, y) {
            return Some(PressTarget::Control(hit));
        }
        layout.field_hit(x, y).map(PressTarget::Field)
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
            Some(PressTarget::Control(hit)) => unsafe {
                self.welcome_activate(h, hit);
            },
            Some(PressTarget::Field(kind)) => {
                let edit = self.welcome.editor_for(kind);
                if !edit.is_null() {
                    self.welcome.focus = Some(Focus::Editor(kind));
                    unsafe {
                        SetFocus(edit);
                    }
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
        let Some(layout) = (unsafe { self.welcome_layout(h) }) else {
            return false;
        };
        let focused_hwnd = unsafe { GetFocus() };
        let edit_kind = self.welcome.colors.kind(focused_hwnd);
        let is_edit = edit_kind.is_some();
        if edit_kind == Some(InputKind::Phone) && unsafe { GetKeyState(i32::from(VK_MENU)) } >= 0 {
            let control = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
            if (key == b'V' as u16 && control) || (key == VK_INSERT && shift && !control) {
                // Pretranslation means no second translated Ctrl+V runs.
                unsafe {
                    SendMessageW(focused_hwnd, WM_PASTE, 0, 0);
                }
                return true;
            }
        }
        match key {
            VK_TAB => {
                let mut order: Vec<Focus> = layout
                    .targets()
                    .iter()
                    .map(|t| Focus::Control(t.hit))
                    .collect();
                if self.welcome.pending.is_none() && !self.ctl.snapshot().busy {
                    let i = order
                        .iter()
                        .position(|f| *f == Focus::Control(WelcomeHit::Submit))
                        .unwrap_or(order.len());
                    order.splice(
                        i..i,
                        layout
                            .inputs()
                            .iter()
                            .filter(|i| !self.welcome.editor_for(i.kind).is_null())
                            .map(|i| Focus::Editor(i.kind)),
                    );
                }
                if order.is_empty() {
                    return true;
                }
                let current = edit_kind.map(Focus::Editor).or(self.welcome.focus);
                let index = current.and_then(|f| order.iter().position(|x| *x == f));
                let index = if shift {
                    index.map_or(order.len() - 1, |i| (i + order.len() - 1) % order.len())
                } else {
                    index.map_or_else(
                        || {
                            order
                                .iter()
                                .position(|f| matches!(f, Focus::Editor(_)))
                                .unwrap_or(0)
                        },
                        |i| (i + 1) % order.len(),
                    )
                };
                let next = order[index];
                self.welcome.focus = Some(next);
                unsafe {
                    SetFocus(match next {
                        Focus::Editor(kind) => self.welcome.editor_for(kind),
                        Focus::Control(_) => h,
                    });
                    self.invalidate(h);
                }
                true
            }
            VK_RETURN if edit_kind == Some(InputKind::TelegramId) => {
                let hash = self.welcome.editor_for(InputKind::TelegramHash);
                if !hash.is_null() {
                    self.welcome.focus = Some(Focus::Editor(InputKind::TelegramHash));
                    unsafe {
                        SetFocus(hash);
                    }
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
                        WelcomeUi::clear_one(focused_hwnd);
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
            WelcomeHit::ChangePhone
                if page == Page::Code && snap.current_phone_challenge(snap.login_challenge) =>
            {
                let challenge = snap.login_challenge;
                self.welcome.feedback = None;
                self.welcome.pending = Some(Attempt::ChangePhone);
                unsafe {
                    self.welcome.clear_value();
                    SetFocus(h);
                    self.dispatch(h, Action::ChangePhone { challenge });
                }
            }
            WelcomeHit::Submit => {
                let (outcome, focus, attempt) = if page == Page::Unconfigured {
                    let id = self.welcome.editor_for(InputKind::TelegramId);
                    let hash = self.welcome.editor_for(InputKind::TelegramHash);
                    if id.is_null() || hash.is_null() {
                        return;
                    }
                    let id_text = unsafe { read_edit(id, 12) };
                    let hash_text = unsafe { read_edit(hash, 34) };
                    let focus = if panel::valid_api_id(&id_text) {
                        InputKind::TelegramHash
                    } else {
                        InputKind::TelegramId
                    };
                    (
                        panel::submit_setup(id_text, hash_text),
                        focus,
                        Attempt::Connection,
                    )
                } else {
                    let edit = self.welcome.editor_handle();
                    let Some(kind) = self.welcome.colors.kind(edit) else {
                        return;
                    };
                    (
                        panel::submit(kind, unsafe {
                            read_edit(edit, kind.max_chars() as usize + 1)
                        }),
                        kind,
                        Attempt::Credential(kind),
                    )
                };
                let outcome = outcome.map(|action| match action {
                    Action::LoginCode(code) => Action::VerifyPhoneCode {
                        code,
                        challenge: snap.login_challenge,
                    },
                    other => other,
                });
                match outcome {
                    Ok(action) => {
                        unsafe {
                            self.welcome.clear_value();
                            SetFocus(h);
                        }
                        self.welcome.feedback = None;
                        if attempt == Attempt::Connection {
                            self.welcome.configure_selected = false;
                        }
                        self.welcome.pending = Some(attempt);
                        unsafe {
                            self.dispatch(h, action);
                        }
                    }
                    Err(reason) => {
                        self.welcome.feedback = Some(reason);
                        self.welcome.focus = Some(Focus::Editor(focus));
                        unsafe {
                            SetFocus(self.welcome.editor_for(focus));
                        }
                    }
                }
            }
            WelcomeHit::Proxy if snap.can_open_login_network_settings() => {
                self.welcome.language_pending = false;
                unsafe {
                    self.welcome.destroy_edit();
                    self.open_settings(h);
                }
            }
            WelcomeHit::Language => {
                if !self.welcome.language_pending {
                    self.welcome.language_pending =
                        unsafe { PostMessageW(h, SHOW_LANGUAGE, 0, 0) } != 0;
                }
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
        assert_eq!(
            matching_press(Some(PressTarget::Field(InputKind::Phone)), Some(submit)),
            None
        );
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
}
