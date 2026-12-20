// SPDX-License-Identifier: GPL-3.0-only
//! Owned USER32 modal with the pinned Radix dialog backdrop and motion.
//! Never samples desktop pixels: only the supplied private owner-client render.
use crate::{
    dialog_backdrop::Backdrop,
    icons::{self, Icon},
    motion::{self, Effect, Policy, Transition},
    motion_surface::{self, Surface},
    paint::{self, Rect},
    state::Language,
    theme::{self, Palette, color},
};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{DRAWITEMSTRUCT, ODS_FOCUS, ODS_HOTLIGHT, ODS_SELECTED, WM_MOUSELEAVE},
        Input::KeyboardAndMouse::{
            GetFocus, IsWindowEnabled, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
            VK_END, VK_HOME, VK_NEXT, VK_PRIOR, VK_RETURN,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const TICK: usize = 791;
const PRESENT: u32 = WM_APP + 0x3a1;
const SCROLL_QUERY: u32 = WM_APP + 0x3a2;
const SCROLL_KEY: u32 = WM_APP + 0x3a3;
const BUTTON_HOVER: usize = 0x5444;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ButtonKind {
    Close,
    Cancel,
    Confirm,
}
impl ButtonKind {
    fn id(self) -> i32 {
        match self {
            Self::Close => 201,
            Self::Cancel => IDCANCEL,
            Self::Confirm => IDOK,
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct Button {
    pub kind: ButtonKind,
    pub rect: Rect,
    pub label: &'static str,
}

pub(super) trait Content {
    fn title(&self) -> &str;
    fn panel(&self) -> Rect;
    fn buttons(&self) -> &[Button];
    fn draw(&self, dc: HDC, pose: Pose);
    fn primary_confirm(&self) -> bool {
        false
    }
    fn scrollable(&self) -> bool {
        false
    }
    fn scroll(&self, _step: Scroll) -> bool {
        false
    }
}

#[derive(Clone, Copy)]
pub(super) enum Scroll {
    Lines(i32),
    Page(i32),
    Home,
    End,
}
fn scroll_key(key: u16) -> Option<Scroll> {
    match key {
        VK_PRIOR => Some(Scroll::Page(-1)),
        VK_NEXT => Some(Scroll::Page(1)),
        VK_HOME => Some(Scroll::Home),
        VK_END => Some(Scroll::End),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Pose {
    base: Rect,
    pub palette: Palette,
    pub dpi: u32,
    scale: f32,
}
impl Pose {
    pub(super) fn p(self, dip: i32) -> i32 {
        paint::px(self.dpi, dip)
    }
    pub(super) fn rect(self, r: Rect) -> Rect {
        scale_rect(r, self.base, self.scale)
    }
}
fn scale_rect(r: Rect, around: Rect, scale: f32) -> Rect {
    let cx = around.x + around.w / 2;
    let cy = around.y + around.h / 2;
    let map = |v: i32, c: i32| c + (((v - c) as f32) * scale).round() as i32;
    let x = map(r.x, cx);
    let y = map(r.y, cy);
    Rect::new(x, y, map(r.right(), cx) - x, map(r.bottom(), cy) - y)
}

#[derive(Clone, Copy)]
pub(super) struct Colors {
    pub sheet: COLORREF,
    pub border: COLORREF,
    pub title: COLORREF,
    pub description: COLORREF,
    pub muted: COLORREF,
}
impl Colors {
    pub(super) fn new(p: Palette) -> Self {
        if p.high_contrast {
            return Self {
                sheet: p.surface,
                border: p.border,
                title: p.text,
                description: p.text,
                muted: p.secondary_text,
            };
        }
        let sheet = p.by_theme(0xffffff, 0x0e1015);
        Self {
            sheet,
            border: if p.dark {
                theme::mix(sheet, color(0xffffff), 8)
            } else {
                p.by_theme(0xe4e9f0, 0xe4e9f0)
            },
            title: p.by_theme(0x0f172a, 0xffffff),
            description: p.by_theme(0x475569, 0x94a3b8),
            muted: p.by_theme(0x475569, 0xcbd5e1),
        }
    }
}
pub(super) fn box_fill(dc: HDC, r: Rect, radius: i32, c: COLORREF, stroke: Option<COLORREF>) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    if radius > 0 && unsafe { crate::native_aa::rounded_box(dc, r.win(), radius, c, stroke) } {
        return;
    }
    unsafe {
        if let Some(s) = stroke {
            motion_surface::fill(dc, r, s);
            motion_surface::fill(dc, r.inset(1, 1), c);
        } else {
            motion_surface::fill(dc, r, c);
        }
    }
}

pub(super) fn label(
    dc: HDC,
    r: Rect,
    value: &str,
    dpi: u32,
    dip: i32,
    weight: i32,
    ink: COLORREF,
    flags: u32,
) {
    if r.w <= 0 || r.h <= 0 || value.is_empty() {
        return;
    }
    let font = paint::font(dpi, dip, weight);
    native_label(dc, r, value, font, ink, flags);
    if !font.is_null() {
        unsafe {
            DeleteObject(font);
        }
    }
}
pub(super) fn native_label(dc: HDC, r: Rect, value: &str, font: HFONT, ink: COLORREF, flags: u32) {
    if r.w <= 0 || r.h <= 0 || value.is_empty() {
        return;
    }
    let s = theme::wide(value);
    let mut b = r.win();
    unsafe {
        let fallback = GetStockObject(DEFAULT_GUI_FONT);
        let prev = SelectObject(dc, if font.is_null() { fallback } else { font });
        SetTextColor(dc, ink);
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            s.as_ptr(),
            (s.len() - 1) as i32,
            &mut b,
            flags | DT_NOPREFIX,
        );
        if !prev.is_null() && prev as isize != -1 {
            SelectObject(dc, prev);
        }
    }
}

pub(super) const SINGLE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;

#[derive(Clone, Copy, Eq, PartialEq)]
enum Phase {
    Opening,
    Ready,
    Closing,
}

struct Host<'a> {
    owner: HWND,
    client: Rect,
    dpi: u32,
    colors: Colors,
    palette: Palette,
    policy: Policy,
    content: &'a dyn Content,
    backdrop: Option<Backdrop>,
    front: Cell<Transition>,
    back: Cell<Transition>,
    phase: Cell<Phase>,
    initialized: Cell<bool>,
    motion_possible: Cell<bool>,
    accepted: Cell<bool>,
    outside_press: Cell<bool>,
    children: RefCell<Vec<(ButtonKind, HWND)>>,
    buffer: RefCell<Option<Surface>>,
}
impl Host<'_> {
    fn pose(&self, scale: f32) -> Pose {
        Pose {
            base: self.content.panel(),
            palette: self.palette,
            dpi: (self.dpi as f32 * scale).round().max(72.0) as u32,
            scale,
        }
    }
    fn button_handle(&self, kind: ButtonKind) -> HWND {
        self.children
            .borrow()
            .iter()
            .find(|(k, _)| *k == kind)
            .map_or(null_mut(), |(_, h)| *h)
    }
    fn transitions(&self, now: Instant, enter: bool) {
        let make = if enter {
            Transition::enter
        } else {
            Transition::exit
        };
        self.front.set(make(Effect::Dialog, now));
        self.back.set(make(Effect::Backdrop, now));
    }
}

unsafe extern "system" fn watch_hover(
    h: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        if msg == WM_GETDLGCODE && w == VK_RETURN as usize && l != 0 {
            let message = &*(l as *const MSG);
            if message.message == WM_KEYDOWN {
                return DefSubclassProc(h, msg, w, l) | DLGC_WANTMESSAGE as isize;
            }
        }
        if scroll_key(w as u16).is_some() {
            let parent = GetParent(h);
            if msg == WM_GETDLGCODE
                && l != 0
                && (&*(l as *const MSG)).message == WM_KEYDOWN
                && SendMessageW(parent, SCROLL_QUERY, 0, 0) != 0
            {
                return DefSubclassProc(h, msg, w, l) | DLGC_WANTMESSAGE as isize;
            }
            if msg == WM_KEYDOWN && SendMessageW(parent, SCROLL_KEY, w, 0) != 0 {
                return 0;
            }
        }
        if msg == WM_KEYDOWN && w == VK_RETURN as usize && GetFocus() == h {
            // Run the native Button click. DialogBox must not substitute its
            // safe default Cancel when Confirm is deliberately keyboard-focused.
            SendMessageW(h, BM_CLICK, 0, 0);
            return 0;
        }
        if msg == WM_MOUSEMOVE {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            TrackMouseEvent(&mut track);
            InvalidateRect(h, null(), 0);
        } else if msg == WM_MOUSELEAVE {
            InvalidateRect(h, null(), 0);
        } else if msg == WM_NCDESTROY {
            RemoveWindowSubclass(h, Some(watch_hover), id);
        }
        DefSubclassProc(h, msg, w, l)
    }
}

fn draw_button(
    dc: HDC,
    r: Rect,
    kind: ButtonKind,
    label_str: &str,
    h: &Host<'_>,
    dpi: u32,
    hot: bool,
    focused: bool,
) {
    let pal = h.palette;
    let c = h.colors;
    let px = |n| paint::px(dpi, n);
    // The child rectangle is opaque Win32 content; match the real sheet
    // behind it before drawing the button's own rounded appearance.
    unsafe {
        motion_surface::fill(dc, r, c.sheet);
    }
    let (ink, fill, radius) = match kind {
        ButtonKind::Close => (
            if hot {
                pal.by_theme(0x334155, 0xf1f5f9)
            } else {
                pal.by_theme(0x94a3b8, 0x94a3b8)
            },
            hot.then_some(if pal.dark {
                theme::mix(c.sheet, color(0xffffff), 8)
            } else {
                color(0xf1f5f9)
            }),
            px(16),
        ),
        ButtonKind::Cancel => (
            c.muted,
            hot.then_some(if pal.dark {
                theme::mix(c.sheet, color(0xffffff), 6)
            } else {
                color(0xf1f5f9)
            }),
            px(11),
        ),
        ButtonKind::Confirm if h.content.primary_confirm() => (
            pal.primary_text,
            Some(if hot {
                theme::mix(pal.primary, c.sheet, 13)
            } else {
                pal.primary
            }),
            px(11),
        ),
        ButtonKind::Confirm => (
            color(0xffffff),
            Some(if hot {
                color(0xc10007)
            } else {
                color(0xe7000b)
            }),
            px(11),
        ),
    };
    let (ink, fill) = if pal.high_contrast {
        let active = kind == ButtonKind::Confirm || hot;
        (
            if active { pal.active_text } else { pal.text },
            active.then_some(pal.active),
        )
    } else {
        (ink, fill)
    };
    if let Some(bg) = fill {
        box_fill(dc, r, radius, bg, None);
    }
    if kind == ButtonKind::Close {
        icons::draw(dc, Icon::X, r.win(), 16, dpi, ink);
    } else {
        label(
            dc,
            r.inset(px(5), 0),
            label_str,
            dpi,
            12,
            if kind == ButtonKind::Confirm {
                600
            } else {
                500
            },
            ink,
            SINGLE | DT_CENTER,
        );
    }
    if focused && r.w > px(10) && r.h > px(10) {
        unsafe {
            DrawFocusRect(dc, &r.inset(px(3), px(3)).win());
        }
    }
}

fn draw_front(dc: HDC, h: &Host<'_>, pose: Pose, ghost: bool) {
    let r = pose.rect(h.content.panel());
    let c = h.colors;
    let radius = pose.p(22);
    if !h.palette.high_contrast {
        // A bounded soft perimeter, composited over the actual dim/blur,
        // keeps the transition rounded rather than revealing a square
        // backing surface. Do not blur the contents of the panel.
        for spread in [6, 3, 1] {
            let amount = if h.palette.dark { 35 } else { 8 };
            let rim = theme::mix(h.palette.background, color(0), amount + spread as u32);
            box_fill(
                dc,
                r.inset(-pose.p(spread), -pose.p(spread)),
                radius + pose.p(spread),
                rim,
                None,
            );
        }
    }
    box_fill(dc, r, radius, c.sheet, Some(c.border));
    h.content.draw(dc, pose);
    if ghost {
        for button in h.content.buttons() {
            draw_button(
                dc,
                pose.rect(button.rect),
                button.kind,
                button.label,
                h,
                pose.dpi,
                false,
                false,
            );
        }
    }
}

fn scene(dc: HDC, h: &Host<'_>, now: Instant) {
    let front = h.front.get().sample(now, h.policy);
    let back = h.back.get().sample(now, h.policy);
    let ready = h.phase.get() == Phase::Ready;
    if !h
        .backdrop
        .as_ref()
        .is_some_and(|b| unsafe { b.paint(dc, h.client.win(), back.opacity) })
    {
        let amount = if h.palette.high_contrast {
            0.0
        } else if h.palette.dark {
            60.0
        } else {
            40.0
        };
        unsafe {
            motion_surface::fill(
                dc,
                h.client,
                theme::mix(
                    h.palette.background,
                    color(0),
                    (amount * back.opacity) as u32,
                ),
            );
        }
    }
    if front.opacity <= 0.0 {
        return;
    }
    let pose = h.pose(front.scale);
    if front.opacity < 0.999 {
        let d = pose.rect(h.content.panel()).inset(-pose.p(8), -pose.p(8));
        if let Some(surface) = unsafe { Surface::new(dc, d) }
            && unsafe { BitBlt(surface.dc, d.x, d.y, d.w, d.h, dc, d.x, d.y, SRCCOPY) } != 0
        {
            draw_front(surface.dc, h, pose, true);
            if unsafe {
                motion_surface::blend(
                    dc,
                    d,
                    &surface,
                    d,
                    (front.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
                )
            } {
                return;
            }
        }
    }
    draw_front(dc, h, pose, !ready);
}

fn place(hwnd: HWND, host: &Host<'_>) -> bool {
    let mut origin = POINT::default();
    unsafe {
        IsWindow(host.owner) != 0
            && IsIconic(host.owner) == 0
            && ClientToScreen(host.owner, &mut origin) != 0
            && SetWindowPos(
                hwnd,
                null_mut(),
                origin.x,
                origin.y,
                host.client.w,
                host.client.h,
                SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
            ) != 0
    }
}
fn reveal(hwnd: HWND, h: &Host<'_>) {
    h.phase.set(Phase::Ready);
    unsafe {
        KillTimer(hwnd, TICK);
        let initial = if h.button_handle(ButtonKind::Cancel).is_null() {
            ButtonKind::Close
        } else {
            ButtonKind::Cancel
        };
        for &(_, child) in h.children.borrow().iter() {
            ShowWindow(child, SW_SHOWNOACTIVATE);
        }
        SendMessageW(hwnd, DM_SETDEFID, initial.id() as usize, 0);
        SetFocus(h.button_handle(initial));
        InvalidateRect(hwnd, null(), 0);
    }
    #[cfg(test)]
    tests::fire(hwnd, h);
}
fn show_ready(hwnd: HWND, h: &Host<'_>, now: Instant) {
    if unsafe { IsWindowVisible(hwnd) } == 0 || h.initialized.replace(true) {
        return;
    }
    h.transitions(now, true);
    if h.motion_possible.get() {
        unsafe {
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
        }
    } else {
        reveal(hwnd, h);
    }
}
fn command_confirms(id: i32, clicked_child: bool, phase: Phase) -> bool {
    id == IDOK && clicked_child && phase == Phase::Ready
}
fn close(hwnd: HWND, h: &Host<'_>, accept: bool) {
    if h.phase.get() == Phase::Closing {
        return;
    }
    h.accepted.set(accept && h.phase.get() == Phase::Ready);
    if !h.motion_possible.get() || !h.initialized.get() {
        unsafe {
            EndDialog(hwnd, 1);
        }
        return;
    }
    let now = Instant::now();
    if h.phase.get() == Phase::Opening {
        h.front.set(h.front.get().reversed(now, h.policy));
        h.back.set(h.back.get().reversed(now, h.policy));
    } else {
        h.transitions(now, false);
    }
    h.phase.set(Phase::Closing);
    unsafe {
        SetFocus(hwnd);
        for &(_, child) in h.children.borrow().iter() {
            ShowWindow(child, SW_HIDE);
        }
        if SetTimer(hwnd, TICK, motion::FRAME_INTERVAL_MS, None) == 0 {
            EndDialog(hwnd, 1);
        } else {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

unsafe extern "system" fn dialog_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    unsafe {
        if msg == WM_INITDIALOG {
            let Some(s) = (l as *const Host<'_>).as_ref() else {
                EndDialog(h, 0);
                return 1;
            };
            SetWindowLongPtrW(h, GWLP_USERDATA, l);
            if !place(h, s) {
                EndDialog(h, 0);
                return 1;
            }
            SetWindowTextW(h, theme::wide(s.content.title()).as_ptr());
            let module = GetModuleHandleW(null());
            for button in s.content.buttons() {
                let r = button.rect;
                let child = CreateWindowExW(
                    0,
                    theme::wide("BUTTON").as_ptr(),
                    theme::wide(button.label).as_ptr(),
                    WS_CHILD | WS_TABSTOP | BS_OWNERDRAW as u32,
                    r.x,
                    r.y,
                    r.w,
                    r.h,
                    h,
                    button.kind.id() as usize as HMENU,
                    module,
                    null(),
                );
                if child.is_null() {
                    EndDialog(h, 0);
                    return 1;
                }
                SetWindowSubclass(child, Some(watch_hover), BUTTON_HOVER, 0);
                s.children.borrow_mut().push((button.kind, child));
            }
            let armed =
                s.policy == Policy::Full && SetTimer(h, TICK, motion::FRAME_INTERVAL_MS, None) != 0;
            s.motion_possible.set(armed);
            PostMessageW(h, PRESENT, 0, 0);
            #[cfg(test)]
            if tests::armed() && SetTimer(h, tests::DEADLINE, 4000, None) == 0 {
                EndDialog(h, 0);
                return 1;
            }
            return 0;
        }
        if msg == WM_NCDESTROY {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
            return 0;
        }
        let Some(s) = (GetWindowLongPtrW(h, GWLP_USERDATA) as *const Host<'_>).as_ref() else {
            return 0;
        };
        match msg {
            WM_SHOWWINDOW if w != 0 => {
                PostMessageW(h, PRESENT, 0, 0);
                0
            }
            PRESENT => {
                show_ready(h, s, Instant::now());
                1
            }
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let now = Instant::now();
                show_ready(h, s, now);
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                if !dc.is_null() {
                    if let Ok(mut backing) = s.buffer.try_borrow_mut() {
                        if backing.is_none() {
                            *backing = Surface::new(dc, s.client);
                        }
                        if let Some(surface) = backing.as_ref() {
                            scene(surface.dc, s, now);
                            surface.copy_to(dc, Rect::from_win(ps.rcPaint));
                        } else {
                            scene(dc, s, now);
                        }
                    } else {
                        scene(dc, s, now);
                    }
                }
                EndPaint(h, &ps);
                1
            }
            WM_DRAWITEM if l != 0 => {
                let item = &*(l as *const DRAWITEMSTRUCT);
                if let Some(btn) = s
                    .content
                    .buttons()
                    .iter()
                    .find(|b| b.kind.id() as u32 == item.CtlID)
                {
                    let r = Rect::from_win(item.rcItem);
                    let mut pos = POINT::default();
                    let hot = item.itemState & (ODS_HOTLIGHT | ODS_SELECTED) != 0
                        || (GetCursorPos(&mut pos) != 0
                            && ScreenToClient(item.hwndItem, &mut pos) != 0
                            && r.contains(pos.x, pos.y));
                    draw_button(
                        item.hDC,
                        r,
                        btn.kind,
                        btn.label,
                        s,
                        s.dpi,
                        hot,
                        item.itemState & ODS_FOCUS != 0,
                    );
                    return 1;
                }
                0
            }
            #[cfg(test)]
            WM_TIMER if w == tests::DEADLINE => {
                tests::deadline();
                EndDialog(h, 0);
                1
            }
            WM_TIMER if w == TICK => {
                let now = Instant::now();
                show_ready(h, s, now);
                if !s.initialized.get() {
                    return 1;
                }
                if !s.front.get().is_active(now, s.policy) {
                    match s.phase.get() {
                        Phase::Opening => reveal(h, s),
                        Phase::Closing => {
                            EndDialog(h, 1);
                        }
                        Phase::Ready => {}
                    }
                } else {
                    InvalidateRect(h, null(), 0);
                }
                1
            }
            WM_COMMAND => {
                let id = (w & 0xffff) as i32;
                // Never treat focus/paint notifications from the Confirm
                // control as consent, even if styles change to BS_NOTIFY.
                if (w >> 16) & 0xffff != BN_CLICKED as usize {
                    return 0;
                }
                match id {
                    IDOK if command_confirms(
                        id,
                        l as HWND == s.button_handle(ButtonKind::Confirm) && l != 0,
                        s.phase.get(),
                    ) =>
                    {
                        close(h, s, true)
                    }
                    IDCANCEL | 201 => close(h, s, false),
                    _ => return 0,
                }
                1
            }
            SCROLL_QUERY => isize::from(s.phase.get() == Phase::Ready && s.content.scrollable()),
            SCROLL_KEY | WM_KEYDOWN if s.phase.get() == Phase::Ready && s.content.scrollable() => {
                if let Some(step) = scroll_key(w as u16) {
                    if s.content.scroll(step) {
                        InvalidateRect(h, &s.content.panel().win(), 0);
                    }
                    return 1;
                }
                0
            }
            WM_MOUSEWHEEL if s.phase.get() == Phase::Ready && s.content.scrollable() => {
                let delta = ((w >> 16) as i16) as i32;
                if delta != 0 && s.content.scroll(Scroll::Lines(-delta.signum() * 3)) {
                    InvalidateRect(h, &s.content.panel().win(), 0);
                }
                1
            }
            WM_CLOSE | WM_DPICHANGED | WM_DISPLAYCHANGE => {
                close(h, s, false);
                1
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((l as i16) as i32, ((l >> 16) as i16) as i32);
                s.outside_press.set(!s.content.panel().contains(x, y));
                1
            }
            WM_LBUTTONUP => {
                let (x, y) = ((l as i16) as i32, ((l >> 16) as i16) as i32);
                if s.outside_press.replace(false) && !s.content.panel().contains(x, y) {
                    close(h, s, false);
                }
                1
            }
            _ => 0,
        }
    }
}

pub(super) fn client(owner: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    if owner.is_null()
        || unsafe { IsWindowEnabled(owner) == 0 || GetClientRect(owner, &mut r) == 0 }
    {
        return None;
    }
    let r = Rect::from_win(r);
    (r.w > 0 && r.h > 0).then_some(r)
}
pub(super) fn close_label(lang: Language) -> &'static str {
    lang.text("Close", "Закрыть")
}

pub(super) unsafe fn run(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    policy: Policy,
    backdrop: Option<Backdrop>,
    content: &dyn Content,
) -> bool {
    let Some(client) = client(owner) else {
        return false;
    };
    let panel = content.panel();
    if panel.w <= 0
        || panel.h <= 0
        || !client.contains(panel.x, panel.y)
        || !client.contains(panel.right() - 1, panel.bottom() - 1)
        || content.buttons().is_empty()
    {
        return false;
    }
    let policy = if palette.high_contrast {
        Policy::Reduced
    } else {
        policy
    };
    let now = Instant::now();
    let host = Host {
        owner,
        client,
        dpi: dpi.clamp(72, 768),
        colors: Colors::new(palette),
        palette,
        policy,
        content,
        backdrop,
        front: Cell::new(Transition::enter(Effect::Dialog, now)),
        back: Cell::new(Transition::enter(Effect::Backdrop, now)),
        phase: Cell::new(Phase::Opening),
        initialized: Cell::new(false),
        motion_possible: Cell::new(false),
        accepted: Cell::new(false),
        outside_press: Cell::new(false),
        children: RefCell::new(Vec::with_capacity(content.buttons().len())),
        buffer: RefCell::new(None),
    };
    // Header + no menu/default class/empty title. A DWORD-aligned template is
    // kept alive for USER32; it performs the owner-disable and focus unwind.
    let template = [
        WS_POPUP | WS_CLIPCHILDREN | DS_NOIDLEMSG as u32,
        WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
        0,
        0x0001_0000,
        1,
        0,
    ];
    let result = unsafe {
        DialogBoxIndirectParamW(
            GetModuleHandleW(null()),
            template.as_ptr().cast(),
            owner,
            Some(dialog_proc),
            (&host as *const Host<'_>) as isize,
        )
    };
    result == 1 && host.accepted.get()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_actual_confirm_child_after_opening_is_actionable() {
        assert!(!command_confirms(IDOK, false, Phase::Ready));
        assert!(!command_confirms(IDCANCEL, true, Phase::Ready));
        assert!(!command_confirms(IDOK, true, Phase::Opening));
        assert!(!command_confirms(IDOK, true, Phase::Closing));
        assert!(command_confirms(IDOK, true, Phase::Ready));
    }
    #[test]
    fn dialog_drop_zoom_uses_the_fixed_panel_center() {
        let p = Rect::new(150, 100, 400, 200);
        let s = scale_rect(p, p, 0.95);
        assert_eq!(s, Rect::new(160, 105, 380, 190));
        assert_eq!(scale_rect(p, p, 1.0), p);
    }
    pub(super) const DEADLINE: usize = TICK + 1;
    #[derive(Clone, Copy)]
    enum Script {
        EnterOnConfirm,
        Escape,
        Outside,
    }
    struct Witness {
        script: Script,
        posted: bool,
        timed_out: bool,
        native_modal: bool,
    }
    thread_local! {
        static WITNESS: RefCell<Option<Witness>> = const { RefCell::new(None) };
    }
    pub(super) fn armed() -> bool {
        WITNESS.with(|w| w.borrow().is_some())
    }
    pub(super) fn deadline() {
        WITNESS.with(|w| {
            if let Some(w) = w.borrow_mut().as_mut() {
                w.timed_out = true;
            }
        });
    }
    pub(super) fn fire(h: HWND, host: &Host<'_>) {
        let script = WITNESS.with(|w| {
            let mut w = w.borrow_mut();
            let w = w.as_mut()?;
            w.native_modal = unsafe {
                IsWindowEnabled(host.owner) == 0
                    && IsWindowVisible(h) != 0
                    && GetWindow(h, GW_OWNER) == host.owner
            };
            Some(w.script)
        });
        let Some(script) = script else {
            return;
        };
        let posted = unsafe {
            match script {
                Script::EnterOnConfirm => {
                    let child = host.button_handle(ButtonKind::Confirm);
                    SetFocus(child);
                    GetFocus() == child
                        && PostMessageW(child, WM_KEYDOWN, VK_RETURN as usize, 1) != 0
                }
                Script::Escape => {
                    let child = host.button_handle(ButtonKind::Cancel);
                    GetFocus() == child
                        && PostMessageW(
                            child,
                            WM_KEYDOWN,
                            windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE as usize,
                            1,
                        ) != 0
                }
                Script::Outside => {
                    PostMessageW(h, WM_LBUTTONDOWN, 1, 0) != 0
                        && PostMessageW(h, WM_LBUTTONUP, 0, 0) != 0
                }
            }
        };
        WITNESS.with(|w| {
            if let Some(w) = w.borrow_mut().as_mut() {
                w.posted = posted;
            }
        });
    }

    #[test]
    fn user32_modal_buttons_and_outside_cancel_on_a_synthetic_owner() {
        struct Panel {
            panel: Rect,
            buttons: [Button; 3],
        }
        impl Content for Panel {
            fn title(&self) -> &str {
                "Synthetic modal only"
            }
            fn panel(&self) -> Rect {
                self.panel
            }
            fn buttons(&self) -> &[Button] {
                &self.buttons
            }
            fn draw(&self, _: HDC, _: Pose) {}
        }
        let owner = unsafe {
            CreateWindowExW(
                0,
                theme::wide("STATIC").as_ptr(),
                theme::wide("Synthetic owner").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                40,
                40,
                650,
                390,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!owner.is_null());
        struct Owner(HWND);
        impl Drop for Owner {
            fn drop(&mut self) {
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        let _release = Owner(owner);
        let content = Panel {
            panel: Rect::new(100, 40, 390, 200),
            buttons: [
                Button {
                    kind: ButtonKind::Cancel,
                    rect: Rect::new(120, 170, 165, 38),
                    label: "Cancel",
                },
                Button {
                    kind: ButtonKind::Confirm,
                    rect: Rect::new(300, 170, 165, 38),
                    label: "Confirm",
                },
                Button {
                    kind: ButtonKind::Close,
                    rect: Rect::new(445, 50, 32, 32),
                    label: "Close",
                },
            ],
        };
        for script in [Script::Escape, Script::Outside, Script::EnterOnConfirm] {
            WITNESS.with(|w| {
                *w.borrow_mut() = Some(Witness {
                    script,
                    posted: false,
                    timed_out: false,
                    native_modal: false,
                })
            });
            let result = unsafe {
                run(
                    owner,
                    96,
                    Palette::standard(false),
                    Policy::Reduced,
                    None,
                    &content,
                )
            };
            let witness = WITNESS.with(|w| w.borrow_mut().take()).unwrap();
            assert!(witness.posted && witness.native_modal && !witness.timed_out);
            assert_eq!(result, matches!(script, Script::EnterOnConfirm));
            assert_ne!(unsafe { IsWindowEnabled(owner) }, 0);
        }
    }
}
