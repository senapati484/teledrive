// SPDX-License-Identifier: GPL-3.0-only
//! TeleDrive's borderless New Folder form on ordinary, owned Win32 controls.
use crate::{
    dialog_backdrop::Backdrop,
    icons::{self, Icon},
    motion::{self, Effect, Frame, Policy, Transition},
    paint,
    state::Language,
    theme::{self, Palette, color},
};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
    time::Instant,
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{
            DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, EM_SETMARGINS, ODS_DISABLED,
            ODS_FOCUS, ODS_HOTLIGHT, ODS_SELECTED,
        },
        Input::KeyboardAndMouse::{
            EnableWindow, GetFocus, IsWindowEnabled, SetFocus, VK_ESCAPE, VK_RETURN,
        },
        WindowsAndMessaging::*,
    },
};

const EDIT: i32 = 100;
const CLOSE: i32 = 101;
const TIMER: usize = 1;
const PRESENT: u32 = WM_APP + 370;
const LIMIT: usize = 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct BoxPx {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}
impl BoxPx {
    fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    fn right(self) -> i32 {
        self.x + self.w
    }
    fn bottom(self) -> i32 {
        self.y + self.h
    }
    fn rect(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
    fn inset(self, a: i32) -> Self {
        Self::new(
            self.x + a,
            self.y + a,
            (self.w - a * 2).max(0),
            (self.h - a * 2).max(0),
        )
    }
    fn relative(self, x: i32, y: i32) -> Self {
        Self::new(self.x - x, self.y - y, self.w, self.h)
    }
    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.right() && y < self.bottom()
    }
}

#[derive(Clone, Copy)]
struct Layout {
    client: BoxPx,
    panel: BoxPx,
    title: BoxPx,
    input: BoxPx,
    edit: BoxPx,
    cancel: BoxPx,
    create: BoxPx,
    close: BoxPx,
}
impl Layout {
    fn make(w: i32, h: i32, dpi: u32) -> Option<Self> {
        let p = |n| paint::px(dpi, n);
        if w < p(250) || h < p(204) {
            return None;
        }
        let cw = (w - p(32)).min(p(448));
        let ch = p(182);
        let panel = BoxPx::new((w - cw) / 2, (h - ch) / 2, cw, ch);
        let pad = p(if cw < p(400) { 20 } else { 24 });
        let right = panel.right() - pad;
        let input = BoxPx::new(panel.x + pad, panel.y + p(62), cw - 2 * pad, p(40));
        let edit = BoxPx::new(input.x + p(14), input.y + p(10), input.w - p(28), p(21));
        let create = BoxPx::new(right - p(80), panel.y + p(120), p(80), p(36));
        let cancel = BoxPx::new(create.x - p(92), create.y, p(82), create.h);
        Some(Self {
            client: BoxPx::new(0, 0, w, h),
            panel,
            title: BoxPx::new(panel.x + pad, panel.y + p(23), cw - pad - p(58), p(26)),
            input,
            edit,
            cancel,
            create,
            close: BoxPx::new(panel.right() - p(48), panel.y + p(16), p(32), p(32)),
        })
    }
    fn scaled(self, scale: f32) -> Self {
        let center_x = self.panel.x + self.panel.w / 2;
        let center_y = self.panel.y + self.panel.h / 2;
        let map = |a: BoxPx| {
            let x = |x: i32| center_x + ((x - center_x) as f32 * scale).round() as i32;
            let y = |y: i32| center_y + ((y - center_y) as f32 * scale).round() as i32;
            BoxPx::new(
                x(a.x),
                y(a.y),
                x(a.right()) - x(a.x),
                y(a.bottom()) - y(a.y),
            )
        };
        Self {
            client: self.client,
            panel: map(self.panel),
            title: map(self.title),
            input: map(self.input),
            edit: map(self.edit),
            cancel: map(self.cancel),
            create: map(self.create),
            close: map(self.close),
        }
    }
}

#[derive(Clone, Copy)]
struct Colors {
    sheet: u32,
    border: u32,
    input: u32,
    input_border: u32,
    title: u32,
    placeholder: u32,
    cancel: u32,
    close: u32,
}
impl Colors {
    fn new(p: Palette) -> Self {
        if p.high_contrast {
            return Self {
                sheet: p.surface,
                border: p.border,
                input: p.background,
                input_border: p.border,
                title: p.text,
                placeholder: p.secondary_text,
                cancel: p.text,
                close: p.text,
            };
        }
        let t = |l, d| p.by_theme(l, d);
        Self {
            sheet: t(0xffffff, 0x0e1015),
            border: t(0xe0e5ec, 0x24262d),
            input: t(0xf8fafc, 0x060709),
            input_border: t(0xdce3ec, 0x242832),
            title: t(0x111827, 0xf4f5f7),
            placeholder: t(0x7e8a9b, 0x6e7170),
            cancel: t(0x475569, 0xcbd5e1),
            close: t(0x64748b, 0x94a3b8),
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Controls {
    edit: HWND,
    cancel: HWND,
    create: HWND,
    close: HWND,
}
impl Controls {
    fn all(self) -> [HWND; 4] {
        [self.edit, self.cancel, self.create, self.close]
    }
}
struct Font(HFONT);
impl Drop for Font {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}
struct Brush(HBRUSH);
impl Drop for Brush {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                DeleteObject(self.0);
            }
        }
    }
}

struct Buffer {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
}
impl Buffer {
    fn new(reference: HDC, w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 18_000_000 {
            return None;
        }
        unsafe {
            let dc = CreateCompatibleDC(reference);
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(reference, w, h);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() || old as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self { dc, bitmap, old })
        }
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

struct CopyText {
    title: &'static str,
    cue: &'static str,
    cancel: &'static str,
    create: &'static str,
    close: &'static str,
}
fn strings(language: Language) -> CopyText {
    CopyText {
        title: language.text("New folder", "Новая папка"),
        cue: language.text("Untitled folder", "Папка без названия"),
        cancel: language
            .settings_key("storage.recovery.cancel")
            .unwrap_or("Cancel"),
        create: language.text("Create", "Создать"),
        close: language.text("Close", "Закрыть"),
    }
}
#[derive(Clone, Copy)]
enum Phase {
    Opening(Instant),
    Open,
    Closing(Instant),
}
struct Dialog {
    owner: HWND,
    dpi: u32,
    palette: Palette,
    colors: Colors,
    layout: Layout,
    text: CopyText,
    policy: Policy,
    backdrop: Option<Backdrop>,
    phase: Cell<Phase>,
    presented: Cell<bool>,
    animate: Cell<bool>,
    motion: Cell<(Transition, Transition)>,
    controls: Cell<Controls>,
    draw_buffer: RefCell<Option<Buffer>>,
    input_brush: Brush,
    input_font: Font,
    title_font: Font,
    button_font: Font,
    result: Cell<Option<String>>,
    draft: RefCell<String>,
    can_create: Cell<bool>,
    outside: Cell<bool>,
    #[cfg(test)]
    probe: Option<Probe>,
}
impl Dialog {
    fn frames(&self, now: Instant) -> (Frame, Frame) {
        if matches!(self.phase.get(), Phase::Open) {
            // A failed Win32 animation timer must not leave a half-faded
            // panel behind already-live native controls.
            return (Frame::SHOWN, Frame::SHOWN);
        }
        let (panel, back) = self.motion.get();
        (
            panel.sample(now, self.policy),
            back.sample(now, self.policy),
        )
    }
}

fn folder_name(text: &str) -> Option<String> {
    // Mirror the current catalog validated_name restrictions for immediate UI
    // state; create_folder remains authoritative for races/collisions/paths.
    let name = re_teledrive_catalog::normalized_name(text);
    (!name.is_empty()
        && name.chars().count() <= 255
        && !matches!(name.as_str(), "." | "..")
        && !name
            .chars()
            .any(|c| matches!(c, '/' | '\\') || c.is_control()))
    .then_some(name)
}
unsafe fn read_edit(edit: HWND) -> String {
    let n = unsafe { GetWindowTextLengthW(edit) };
    if n <= 0 || n as usize > LIMIT {
        return String::new();
    }
    let mut data = [0u16; LIMIT + 1];
    let copied = unsafe { GetWindowTextW(edit, data.as_mut_ptr(), data.len() as i32) };
    if copied != n {
        return String::new();
    }
    String::from_utf16(&data[..n as usize]).unwrap_or_default()
}
fn fill(dc: HDC, r: BoxPx, c: u32) {
    unsafe {
        let brush = CreateSolidBrush(c);
        if !brush.is_null() {
            FillRect(dc, &r.rect(), brush);
            DeleteObject(brush);
        }
    }
}
fn shape(dc: HDC, r: BoxPx, radius: i32, c: u32, stroke: Option<u32>) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        if crate::native_aa::rounded_box(dc, r.rect(), radius, c, stroke) {
            return;
        }
        let brush = CreateSolidBrush(c);
        if brush.is_null() {
            return;
        }
        let pen = stroke.map_or(GetStockObject(NULL_PEN), |stroke| {
            CreatePen(PS_SOLID, 1, stroke)
        });
        let oldb = SelectObject(dc, brush);
        let oldp = SelectObject(dc, pen);
        RoundRect(dc, r.x, r.y, r.right(), r.bottom(), radius * 2, radius * 2);
        SelectObject(dc, oldp);
        SelectObject(dc, oldb);
        DeleteObject(brush);
        if stroke.is_some() && !pen.is_null() {
            DeleteObject(pen);
        }
    }
}
fn text(dc: HDC, r: BoxPx, value: &str, font: &Font, c: u32, center: bool) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let text = theme::wide(value);
    unsafe {
        let old = SelectObject(dc, font.0);
        SetTextColor(dc, c);
        SetBkMode(dc, TRANSPARENT as i32);
        let mut r = r.rect();
        DrawTextW(
            dc,
            text.as_ptr(),
            (text.len() - 1) as i32,
            &mut r,
            DT_END_ELLIPSIS
                | DT_VCENTER
                | DT_SINGLELINE
                | DT_NOPREFIX
                | if center { DT_CENTER } else { DT_LEFT },
        );
        if !old.is_null() && old as isize != -1 {
            SelectObject(dc, old);
        }
    }
}

fn button(dc: HDC, r: BoxPx, id: i32, d: &Dialog, focus: bool, hot: bool, enabled: bool) {
    let p = |n| paint::px(d.dpi, n);
    let palette = d.palette;
    let c = d.colors;
    if id == IDOK {
        let base = if enabled {
            if hot {
                palette.by_theme(0x0842a0, 0x7cacf8)
            } else {
                palette.primary
            }
        } else {
            theme::mix(c.sheet, palette.primary, 45)
        };
        let ink = if enabled {
            palette.primary_text
        } else {
            theme::mix(c.sheet, palette.primary_text, 72)
        };
        shape(dc, r, p(12), base, focus.then_some(palette.text));
        text(dc, r.inset(p(5)), d.text.create, &d.button_font, ink, true);
    } else {
        if hot || focus {
            shape(
                dc,
                r,
                p(if id == CLOSE { 16 } else { 12 }),
                palette.muted,
                focus.then_some(palette.primary),
            );
        }
        if id == CLOSE {
            icons::draw(dc, Icon::X, r.rect(), 16, d.dpi, c.close);
        } else {
            text(
                dc,
                r.inset(p(4)),
                d.text.cancel,
                &d.button_font,
                c.cancel,
                true,
            );
        }
    }
}

fn panel(dc: HDC, l: Layout, d: &Dialog, origin: (i32, i32), draw_children: bool) {
    let p = |n| paint::px(d.dpi, n);
    let at = |r: BoxPx| r.relative(origin.0, origin.1);
    let c = d.colors;
    let pal = d.palette;
    let real_focus = unsafe { GetFocus() };
    let controls = d.controls.get();
    let field_focused = draw_children || real_focus == controls.edit;
    shape(
        dc,
        at(l.panel).inset(-1),
        p(23),
        theme::mix(c.sheet, c.border, 57),
        None,
    );
    shape(dc, at(l.panel), p(22), c.sheet, Some(c.border));
    text(dc, at(l.title), d.text.title, &d.title_font, c.title, false);
    if field_focused {
        shape(
            dc,
            at(l.input).inset(-2),
            p(19),
            theme::mix(c.sheet, pal.primary, 22),
            None,
        );
    }
    shape(
        dc,
        at(l.input),
        p(17),
        c.input,
        Some(if field_focused {
            pal.primary
        } else {
            c.input_border
        }),
    );
    if draw_children {
        let draft = d.draft.borrow();
        let (value, ink) = if draft.is_empty() {
            (d.text.cue, c.placeholder)
        } else {
            (draft.as_str(), c.title)
        };
        text(dc, at(l.edit), value, &d.input_font, ink, false);
        button(dc, at(l.cancel), IDCANCEL, d, false, false, true);
        button(dc, at(l.create), IDOK, d, false, false, d.can_create.get());
        button(dc, at(l.close), CLOSE, d, false, false, true);
    }
}
fn scene(dc: HDC, d: &Dialog, now: Instant) -> (Frame, bool) {
    let (front, back) = d.frames(now);
    let l = d.layout.scaled(front.scale);
    let painted = d
        .backdrop
        .as_ref()
        .is_some_and(|bg| unsafe { bg.paint(dc, l.client.rect(), back.opacity) });
    if !painted {
        let fallback = if d.palette.high_contrast {
            d.palette.background
        } else {
            theme::mix(
                d.palette.background,
                color(0),
                (if d.palette.dark { 60.0 } else { 40.0 } * back.opacity) as u32,
            )
        };
        fill(dc, l.client, fallback);
    }
    if front.opacity <= 0.0 {
        return (front, painted);
    }
    let draw_children = !matches!(d.phase.get(), Phase::Open);
    let rim = paint::px(d.dpi, 4);
    let rect = l.panel.inset(-rim);
    if front.opacity < 0.999
        && let Some(buf) = Buffer::new(dc, rect.w, rect.h)
        && unsafe { BitBlt(buf.dc, 0, 0, rect.w, rect.h, dc, rect.x, rect.y, SRCCOPY) } != 0
    {
        // Never blend the uninitialized backing bitmap if its RGB backdrop
        // copy failed (e.g. a DC was not compatible).
        panel(buf.dc, l, d, (rect.x, rect.y), draw_children);
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: (front.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
            // The dialog snapshot is an opaque GDI bitmap; the RGB samples
            // are already composited on its backdrop. Do not interpret the
            // bitmap's unset high bytes as per-pixel alpha.
            AlphaFormat: 0,
        };
        if unsafe {
            GdiAlphaBlend(
                dc, rect.x, rect.y, rect.w, rect.h, buf.dc, 0, 0, rect.w, rect.h, blend,
            )
        } != 0
        {
            return (front, painted);
        }
    }
    panel(dc, l, d, (0, 0), draw_children);
    (front, painted)
}

fn update_edit(hwnd: HWND, d: &Dialog) {
    let controls = d.controls.get();
    let raw = unsafe { read_edit(controls.edit) };
    let can = folder_name(&raw).is_some();
    d.draft.replace(raw);
    if d.can_create.replace(can) != can {
        unsafe {
            EnableWindow(controls.create, i32::from(can));
            if can && GetFocus() == controls.edit {
                SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
            }
            InvalidateRect(controls.create, null(), 0);
        }
    }
    unsafe {
        InvalidateRect(hwnd, &d.layout.input.inset(-3).rect(), 0);
    }
}
unsafe fn place_on_owner(hwnd: HWND, d: &Dialog) -> bool {
    let mut pt = POINT::default();
    if unsafe { ClientToScreen(d.owner, &mut pt) } == 0 {
        return false;
    }
    unsafe {
        SetWindowPos(
            hwnd,
            null_mut(),
            pt.x,
            pt.y,
            d.layout.client.w,
            d.layout.client.h,
            SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOSENDCHANGING,
        ) != 0
    }
}

/// USER32 runs WM_INITDIALOG before its modal loop actually shows the window.
/// Never expose/focus child controls against that hidden ancestor, and use
/// the first genuine visible frame as time zero for the entrance animation.
unsafe fn begin_visible(hwnd: HWND, d: &Dialog, now: Instant) {
    if d.presented.get()
        || unsafe { IsWindowVisible(hwnd) } == 0
        || !matches!(d.phase.get(), Phase::Opening(_))
    {
        return;
    }
    d.presented.set(true); // Set before the synchronous geometry/focus messages.
    if !unsafe { place_on_owner(hwnd, d) } {
        unsafe {
            EndDialog(hwnd, 0);
        }
        return;
    }
    d.phase.set(Phase::Opening(now));
    d.motion.set((
        Transition::enter(Effect::Dialog, now),
        Transition::enter(Effect::Backdrop, now),
    ));
    unsafe {
        if d.animate.get() {
            SetFocus(hwnd);
            InvalidateRect(hwnd, null(), 0);
        } else {
            KillTimer(hwnd, TIMER);
            reveal(hwnd, d);
        }
    }
}

unsafe fn reveal(hwnd: HWND, d: &Dialog) {
    d.phase.set(Phase::Open);
    let controls = d.controls.get();
    unsafe {
        for child in controls.all() {
            ShowWindow(child, SW_SHOWNOACTIVATE);
        }
        EnableWindow(controls.create, i32::from(d.can_create.get()));
        SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
        SetFocus(controls.edit);
        InvalidateRect(hwnd, null(), 0);
    }
    #[cfg(test)]
    if d.probe.is_some() {
        unsafe {
            PostMessageW(hwnd, TEST_ACTION, 0, 0);
        }
    }
}
unsafe fn close(hwnd: HWND, d: &Dialog, result: Option<String>) {
    if matches!(d.phase.get(), Phase::Closing(_)) {
        return;
    }
    #[cfg(test)]
    if let Some(probe) = &d.probe {
        probe.closed_normally.set(true);
    }
    d.result.set(result);
    if d.policy == Policy::Reduced || !d.animate.get() || !d.presented.get() {
        unsafe {
            EndDialog(hwnd, 1);
        }
        return;
    }
    let now = Instant::now();
    let started = d.phase.get();
    let (panel, back) = d.motion.get();
    d.motion.set(if matches!(started, Phase::Opening(_)) {
        (panel.reversed(now, d.policy), back.reversed(now, d.policy))
    } else {
        (
            Transition::exit(Effect::Dialog, now),
            Transition::exit(Effect::Backdrop, now),
        )
    });
    d.phase.set(Phase::Closing(now));
    unsafe {
        SetFocus(hwnd);
        for child in d.controls.get().all() {
            ShowWindow(child, SW_HIDE);
        }
        if SetTimer(hwnd, TIMER, motion::FRAME_INTERVAL_MS, None) == 0 {
            EndDialog(hwnd, 1);
        } else {
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

unsafe fn build_controls(hwnd: HWND, d: &Dialog) -> Option<Controls> {
    let module = unsafe { GetModuleHandleW(null()) };
    let l = d.layout;
    let place = |class: &str, title: &str, id: i32, r: BoxPx, style: u32| unsafe {
        let child = CreateWindowExW(
            0,
            theme::wide(class).as_ptr(),
            theme::wide(title).as_ptr(),
            WS_CHILD | WS_TABSTOP | style,
            r.x,
            r.y,
            r.w,
            r.h,
            hwnd,
            id as usize as HMENU,
            module,
            null(),
        );
        if !child.is_null() {
            SetWindowPos(
                child,
                HWND_BOTTOM,
                0,
                0,
                0,
                0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
            );
        }
        child
    };
    let edit = place(
        "EDIT",
        "",
        EDIT,
        l.edit,
        WS_CLIPSIBLINGS | ES_AUTOHSCROLL as u32,
    );
    let cancel = place(
        "BUTTON",
        d.text.cancel,
        IDCANCEL,
        l.cancel,
        BS_OWNERDRAW as u32,
    );
    let create = place("BUTTON", d.text.create, IDOK, l.create, BS_OWNERDRAW as u32);
    let close = place("BUTTON", d.text.close, CLOSE, l.close, BS_OWNERDRAW as u32);
    let controls = Controls {
        edit,
        cancel,
        create,
        close,
    };
    if controls.all().into_iter().any(|h| h.is_null()) {
        return None;
    }
    unsafe {
        super::proxy_dialog::flat_edit(edit);
        SendMessageW(edit, WM_SETFONT, d.input_font.0 as usize, 0);
        SendMessageW(edit, EM_SETLIMITTEXT, LIMIT, 0);
        SendMessageW(edit, EM_SETMARGINS, 3, 0);
        let cue = theme::wide(d.text.cue);
        SendMessageW(edit, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
        EnableWindow(create, 0);
    }
    Some(controls)
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> isize {
    if msg == WM_INITDIALOG {
        let Some(d) = (unsafe { (l as *const Dialog).as_ref() }) else {
            unsafe {
                EndDialog(hwnd, 0);
            }
            return 1;
        };
        #[cfg(test)]
        if let Some(probe) = &d.probe {
            probe.init.set(1);
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, l);
        }
        if !unsafe { place_on_owner(hwnd, d) } {
            unsafe {
                EndDialog(hwnd, 0);
            }
            return 1;
        }
        #[cfg(test)]
        if let Some(probe) = &d.probe {
            probe.init.set(2);
        }
        unsafe {
            SetWindowTextW(hwnd, theme::wide(d.text.title).as_ptr());
        }
        let Some(controls) = (unsafe { build_controls(hwnd, d) }) else {
            unsafe {
                EndDialog(hwnd, 0);
            }
            return 1;
        };
        d.controls.set(controls);
        #[cfg(test)]
        if let Some(probe) = &d.probe {
            probe.init.set(3);
        }
        d.phase.set(Phase::Opening(Instant::now()));
        let armed = unsafe { SetTimer(hwnd, TIMER, motion::FRAME_INTERVAL_MS, None) } != 0;
        d.animate.set(d.policy == Policy::Full && armed);
        // Normally WM_SHOWWINDOW/WM_PAINT supplies the first presentation.
        // Keep a queued wake even on hosts that defer showing until the queue
        // is empty; the timer validates visibility before revealing children.
        if !armed && unsafe { PostMessageW(hwnd, PRESENT, 0, 0) } == 0 {
            unsafe {
                EndDialog(hwnd, 0);
            }
            return 1;
        }
        #[cfg(test)]
        if d.probe.is_some() {
            unsafe {
                SetTimer(hwnd, TEST_DEADLINE, 5000, None);
            }
        }
        return 0;
    }
    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        }
        return 0;
    }
    let Some(d) = (unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Dialog).as_ref() })
    else {
        return 0;
    };
    if msg == WM_SHOWWINDOW && w != 0 {
        unsafe {
            PostMessageW(hwnd, PRESENT, 0, 0);
        }
    }
    if msg == PRESENT {
        unsafe {
            begin_visible(hwnd, d, Instant::now());
        }
        return 1;
    }
    if msg == WM_ERASEBKGND {
        return 1;
    }
    if msg == WM_PAINT {
        unsafe {
            begin_visible(hwnd, d, Instant::now());
        }
        let mut ps = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(hwnd, &mut ps) };
        if !dc.is_null() {
            let l = d.layout;
            let now = Instant::now();
            let mut stored = d.draw_buffer.try_borrow_mut().ok();
            let back_buffer = stored.as_mut().and_then(|buffer| {
                if buffer.is_none() {
                    **buffer = Buffer::new(dc, l.client.w, l.client.h);
                }
                buffer.as_ref()
            });
            let (frame, backdrop) = if let Some(buffer) = back_buffer {
                let f = scene(buffer.dc, d, now);
                unsafe {
                    BitBlt(
                        dc,
                        ps.rcPaint.left,
                        ps.rcPaint.top,
                        ps.rcPaint.right - ps.rcPaint.left,
                        ps.rcPaint.bottom - ps.rcPaint.top,
                        buffer.dc,
                        ps.rcPaint.left,
                        ps.rcPaint.top,
                        SRCCOPY,
                    );
                }
                #[cfg(test)]
                observe_synthetic_blur(hwnd, buffer.dc, d, f);
                f
            } else {
                let f = scene(dc, d, now);
                #[cfg(test)]
                observe_synthetic_blur(hwnd, dc, d, f);
                f
            };
            #[cfg(test)]
            if let Some(probe) = &d.probe
                && frame.opacity > 0.0
                && frame.opacity < 1.0
                && frame.scale > 0.95
                && frame.scale < 1.0
            {
                match d.phase.get() {
                    Phase::Opening(_) => probe.entry_frames.set(probe.entry_frames.get() + 1),
                    Phase::Closing(_) => probe.exit_frames.set(probe.exit_frames.get() + 1),
                    Phase::Open => {}
                }
            }
            let _ = (frame, backdrop);
        }
        unsafe {
            EndPaint(hwnd, &ps);
        }
        return 1;
    }
    if matches!(msg, WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC) && l as HWND == d.controls.get().edit {
        return unsafe {
            super::proxy_dialog::opaque_control_color(
                w as HDC,
                d.colors.title,
                d.colors.input,
                d.input_brush.0,
            )
        };
    }
    if msg == WM_DRAWITEM {
        let Some(item) = (unsafe { (l as *const DRAWITEMSTRUCT).as_ref() }) else {
            return 0;
        };
        let id = item.CtlID as i32;
        if matches!(id, IDOK | IDCANCEL | CLOSE) {
            let r = item.rcItem;
            let r = BoxPx::new(r.left, r.top, r.right - r.left, r.bottom - r.top);
            fill(item.hDC, r, d.colors.sheet);
            button(
                item.hDC,
                r,
                id,
                d,
                item.itemState & ODS_FOCUS != 0,
                item.itemState & (ODS_SELECTED | ODS_HOTLIGHT) != 0,
                item.itemState & ODS_DISABLED == 0,
            );
            return 1;
        }
    }
    if msg == WM_TIMER && w == TIMER {
        let now = Instant::now();
        if !d.presented.get() && matches!(d.phase.get(), Phase::Opening(_)) {
            unsafe {
                begin_visible(hwnd, d, now);
            }
            if !d.presented.get() {
                if matches!(d.phase.get(), Phase::Opening(start)
                    if now.saturating_duration_since(start) > std::time::Duration::from_secs(2))
                {
                    unsafe {
                        EndDialog(hwnd, 0);
                    }
                }
                return 1;
            }
        }
        match d.phase.get() {
            Phase::Opening(start)
                if now.saturating_duration_since(start) >= Effect::Dialog.duration() =>
            unsafe {
                KillTimer(hwnd, TIMER);
                reveal(hwnd, d);
            },
            Phase::Closing(start)
                if now.saturating_duration_since(start) >= Effect::Dialog.duration() =>
            unsafe {
                KillTimer(hwnd, TIMER);
                EndDialog(hwnd, 1);
            },
            _ => unsafe {
                InvalidateRect(hwnd, null(), 0);
            },
        };
        return 1;
    }
    if msg == WM_COMMAND {
        let id = (w & 0xffff) as i32;
        let notify = (w >> 16) as u32;
        if id == EDIT {
            if notify == EN_CHANGE {
                update_edit(hwnd, d);
            }
            if matches!(notify, EN_SETFOCUS | EN_KILLFOCUS) {
                unsafe {
                    InvalidateRect(hwnd, &d.layout.input.inset(-3).rect(), 0);
                }
            }
            return 1;
        }
        if matches!(id, IDOK | IDCANCEL | CLOSE) {
            #[cfg(test)]
            if let Some(probe) = &d.probe {
                probe.commands.set(
                    probe.commands.get()
                        | if id == IDOK {
                            1
                        } else if id == IDCANCEL {
                            2
                        } else {
                            4
                        },
                );
            }
            if id != IDOK {
                unsafe {
                    close(hwnd, d, None);
                }
            } else if matches!(d.phase.get(), Phase::Open)
                && let Some(name) = folder_name(&unsafe { read_edit(d.controls.get().edit) })
            {
                unsafe {
                    close(hwnd, d, Some(name));
                }
            }
            return 1;
        }
    }
    if msg == WM_CLOSE || (msg == WM_KEYDOWN && w as u16 == VK_ESCAPE) {
        unsafe {
            close(hwnd, d, None);
        }
        return 1;
    }
    if msg == WM_KEYDOWN && w as u16 == VK_RETURN {
        unsafe {
            SendMessageW(hwnd, WM_COMMAND, IDOK as usize, 0);
        }
        return 1;
    }
    if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONUP) {
        let (x, y) = (l as u16 as i16 as i32, (l >> 16) as u16 as i16 as i32);
        let outside = !d.layout.panel.contains(x, y);
        if msg == WM_LBUTTONDOWN {
            d.outside.set(outside);
        } else if d.outside.replace(false) && outside {
            unsafe {
                close(hwnd, d, None);
            }
        }
        return 1;
    }
    #[cfg(test)]
    if let Some(probe) = &d.probe {
        if msg == WM_TIMER && w == TEST_DEADLINE {
            probe.deadline.set(true);
            unsafe {
                EndDialog(hwnd, 0);
            }
            return 1;
        }
        if msg == TEST_ACTION || (msg == WM_TIMER && w == TEST_VISIBLE) {
            if unsafe { IsWindowVisible(hwnd) != 0 && IsWindowVisible(d.controls.get().edit) != 0 }
            {
                unsafe {
                    KillTimer(hwnd, TEST_VISIBLE);
                    exercise(hwnd, d, probe);
                }
            } else {
                // Do not simulate a keyboard/click on an HWND USER32 has
                // not presented. The independent deadline still fails the test.
                unsafe {
                    SetTimer(hwnd, TEST_VISIBLE, 16, None);
                }
            }
            return 1;
        }
    }
    0
}

fn empty_template() -> Vec<u32> {
    // DLGTEMPLATE (18 bytes) followed by no menu, default dialog class and
    // an empty title. DWORD alignment matters even with no inline controls.
    let style = WS_POPUP | WS_CLIPCHILDREN | DS_NOIDLEMSG as u32;
    // A positive bootstrap size is immediately replaced by the owner's
    // exact client rectangle before any controls can be visible.
    vec![
        style,
        WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
        0,
        0x0001_0000,
        1,
        0,
    ]
}
unsafe fn launch(d: &Dialog) -> Option<String> {
    let t = empty_template();
    let module = unsafe { GetModuleHandleW(null()) };
    let rc = unsafe {
        DialogBoxIndirectParamW(
            module,
            t.as_ptr().cast(),
            d.owner,
            Some(proc),
            (d as *const Dialog) as isize,
        )
    };
    #[cfg(test)]
    if let Some(probe) = &d.probe {
        probe.return_code.set(rc);
        if rc == -1 {
            probe
                .last_error
                .set(unsafe { windows_sys::Win32::Foundation::GetLastError() });
        }
    }
    if rc == 1 { d.result.take() } else { None }
}
fn build(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    policy: Policy,
    backdrop: Option<Backdrop>,
) -> Option<Dialog> {
    if owner.is_null() || unsafe { IsWindow(owner) == 0 || IsWindowEnabled(owner) == 0 } {
        return None;
    }
    let mut client = RECT::default();
    if unsafe { GetClientRect(owner, &mut client) } == 0 {
        return None;
    }
    let dpi = dpi.clamp(72, 768);
    let layout = Layout::make(client.right - client.left, client.bottom - client.top, dpi)?;
    let colors = Colors::new(palette);
    let now = Instant::now();
    Some(Dialog {
        owner,
        dpi,
        palette,
        colors,
        layout,
        text: strings(language),
        policy,
        backdrop,
        phase: Cell::new(Phase::Opening(now)),
        presented: Cell::new(false),
        animate: Cell::new(false),
        motion: Cell::new((
            Transition::enter(Effect::Dialog, now),
            Transition::enter(Effect::Backdrop, now),
        )),
        controls: Cell::new(Controls::default()),
        draw_buffer: RefCell::new(None),
        input_brush: Brush(unsafe { CreateSolidBrush(colors.input) }),
        input_font: Font(paint::font(dpi, 13, 400)),
        title_font: Font(paint::font(dpi, 16, 600)),
        button_font: Font(paint::font(dpi, 12, 600)),
        result: Cell::new(None),
        draft: RefCell::new(String::new()),
        can_create: Cell::new(false),
        outside: Cell::new(false),
        #[cfg(test)]
        probe: None,
    })
}

/// No writes or actions inside this dialog. The caller can dispatch one validated
/// name after the visual close; Cancel, Escape, outside, and failure yield None.
pub(super) unsafe fn prompt(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    policy: Policy,
    backdrop: Option<Backdrop>,
) -> Option<String> {
    let d = build(owner, dpi, palette, language, policy, backdrop)?;
    unsafe { launch(&d) }
}

#[cfg(test)]
fn observe_synthetic_blur(hwnd: HWND, dc: HDC, d: &Dialog, (frame, prepared): (Frame, bool)) {
    if !prepared || !(0.1..0.9).contains(&frame.opacity) {
        return;
    }
    let Some(probe) = &d.probe else {
        return;
    };
    // Test fixture's high-contrast vertical edge ends at x=45. True blur
    // brightens adjacent pixels to its right; uniform dimming alone cannot.
    let y = d.layout.client.h / 2;
    let near = unsafe { GetPixel(dc, 48, y) };
    let far = unsafe { GetPixel(dc, 80, y) };
    if near != u32::MAX && far != u32::MAX && (near & 255) > (far & 255) + 3 {
        probe.blurred.set(true);
    }
    if let Some(evidence) = &probe.evidence {
        let (flag, file) = match d.phase.get() {
            Phase::Opening(_) => (1, "folder-modal-early.bmp"),
            Phase::Closing(_) => (4, "folder-modal-exit.bmp"),
            Phase::Open => return,
        };
        let r = d.layout.client;
        evidence.render(hwnd, r, flag, file, |target| unsafe {
            BitBlt(target, 0, 0, r.w, r.h, dc, 0, 0, SRCCOPY) != 0
        });
    }
}

#[cfg(test)]
struct Evidence {
    dir: std::path::PathBuf,
    written: Cell<u8>,
    failed: Cell<bool>,
}
#[cfg(test)]
impl Evidence {
    fn requested() -> Option<Self> {
        use std::os::windows::fs::MetadataExt;
        let dir =
            std::path::PathBuf::from(std::env::var_os("RE_TELEDRIVE_FOLDER_MODAL_EVIDENCE_DIR")?);
        assert!(
            dir.is_absolute(),
            "folder-modal evidence directory is not absolute"
        );
        let metadata =
            std::fs::symlink_metadata(&dir).expect("folder-modal evidence directory unavailable");
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        assert!(
            metadata.is_dir() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
        );
        Some(Self {
            dir,
            written: Cell::new(0),
            failed: Cell::new(false),
        })
    }
    fn render(&self, hwnd: HWND, r: BoxPx, flag: u8, name: &str, draw: impl FnOnce(HDC) -> bool) {
        if self.failed.get() || self.written.get() & flag != 0 {
            return;
        }
        let done =
            crate::visual_evidence::capture(hwnd, &self.dir.join(name), r.w, r.h, draw).is_ok();
        if done {
            self.written.set(self.written.get() | flag);
        } else {
            self.failed.set(true);
        }
    }
}

#[cfg(test)]
const TEST_ACTION: u32 = WM_APP + 371;
#[cfg(test)]
const TEST_DEADLINE: usize = 2;
#[cfg(test)]
const TEST_VISIBLE: usize = 3;
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
enum Script {
    Enter,
    Escape,
    Blank,
    Outside,
    Close,
}
#[cfg(test)]
struct Probe {
    script: Script,
    ready: Cell<bool>,
    modal_visible: Cell<bool>,
    edit_visible: Cell<bool>,
    owner_disabled: Cell<bool>,
    exact_bounds: Cell<bool>,
    deadline: Cell<bool>,
    key_posted: Cell<bool>,
    default_button: Cell<usize>,
    edit_dialog_code: Cell<usize>,
    commands: Cell<u8>,
    init: Cell<u8>,
    return_code: Cell<isize>,
    last_error: Cell<u32>,
    entry_frames: Cell<u32>,
    exit_frames: Cell<u32>,
    blurred: Cell<bool>,
    blank_disabled: Cell<bool>,
    timed: Cell<bool>,
    closed_normally: Cell<bool>,
    tab_order: Cell<bool>,
    evidence: Option<Evidence>,
    hover: RefCell<Option<Result<(), String>>>,
}
#[cfg(test)]
unsafe fn post_hardware_key(edit: HWND, key: u16) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW};
    // Post a single pressed key with a real scan-code/repeat-count format.
    // The system dialog loop and native EDIT still decide how to dispatch it.
    let scan = unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) };
    unsafe {
        PostMessageW(
            edit,
            WM_KEYDOWN,
            usize::from(key),
            ((scan & 255) << 16 | 1) as isize,
        ) != 0
    }
}

#[cfg(test)]
unsafe fn exercise(hwnd: HWND, d: &Dialog, p: &Probe) {
    let c = d.controls.get();
    p.modal_visible.set(unsafe { IsWindowVisible(hwnd) } != 0);
    p.edit_visible.set(unsafe { IsWindowVisible(c.edit) } != 0);
    p.owner_disabled
        .set(unsafe { IsWindowEnabled(d.owner) } == 0);
    p.ready
        .set(p.modal_visible.get() && p.edit_visible.get() && p.owner_disabled.get());
    let mut pt = POINT::default();
    let mut actual = RECT::default();
    p.exact_bounds.set(unsafe {
        ClientToScreen(d.owner, &mut pt) != 0
            && GetWindowRect(hwnd, &mut actual) != 0
            && actual.left == pt.x
            && actual.top == pt.y
            && actual.right - actual.left == d.layout.client.w
            && actual.bottom - actual.top == d.layout.client.h
    });
    p.default_button
        .set(unsafe { SendMessageW(hwnd, DM_GETDEFID, 0, 0) } as usize);
    p.edit_dialog_code
        .set(unsafe { SendMessageW(c.edit, WM_GETDLGCODE, VK_RETURN as usize, 0) } as usize);
    p.blank_disabled
        .set(unsafe { IsWindowEnabled(c.create) == 0 });
    p.tab_order.set(unsafe {
        GetNextDlgTabItem(hwnd, c.edit, 0) == c.cancel
            && GetNextDlgTabItem(hwnd, c.cancel, 0) == c.close
            && GetNextDlgTabItem(hwnd, c.close, 1) == c.cancel
    });
    if matches!(p.script, Script::Enter | Script::Escape) {
        p.hover.replace(Some(unsafe {
            super::proxy_dialog::probe_native_edit_hover(hwnd, c.edit, c.cancel, d.colors.input)
        }));
    }
    if let Some(evidence) = &p.evidence {
        let r = d.layout.client;
        evidence.render(hwnd, r, 2, "folder-modal-settled.bmp", |target| {
            let (_, prepared) = scene(target, d, Instant::now());
            panel(target, d.layout, d, (0, 0), true);
            prepared
        });
    }
    unsafe {
        match p.script {
            Script::Enter => {
                SetWindowTextW(c.edit, theme::wide("  Новая папка  ").as_ptr());
                p.timed.set(IsWindowEnabled(c.create) != 0);
                p.key_posted.set(post_hardware_key(c.edit, VK_RETURN));
            }
            Script::Escape => {
                p.key_posted.set(post_hardware_key(c.edit, VK_ESCAPE));
            }
            Script::Blank => {
                SetWindowTextW(c.edit, theme::wide("     ").as_ptr());
                SendMessageW(hwnd, WM_COMMAND, IDOK as usize, 0);
                p.timed
                    .set(matches!(d.phase.get(), Phase::Open) && IsWindowEnabled(c.create) == 0);
                p.key_posted.set(post_hardware_key(c.edit, VK_ESCAPE));
            }
            Script::Outside => {
                SendMessageW(hwnd, WM_LBUTTONDOWN, 0, 0);
                SendMessageW(hwnd, WM_LBUTTONUP, 0, 0);
            }
            Script::Close => {
                SendMessageW(hwnd, WM_NEXTDLGCTL, c.close as usize, 1);
                p.timed.set(GetFocus() == c.close);
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(hwnd);
                SendMessageW(c.close, BM_CLICK, 0, 0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_form_stays_centered_and_preserves_exact_125_percent_metrics() {
        for dpi in [96, 120, 144] {
            let px = |x| paint::px(dpi, x);
            let l = Layout::make(px(880), px(610), dpi).unwrap();
            assert_eq!((l.panel.w, l.panel.h), (px(448), px(182)));
            assert_eq!(l.input.h, px(40));
            assert_eq!(l.create.h, px(36));
            assert_eq!(l.input.x - l.panel.x, px(24));
            assert_eq!(l.panel.right() - l.create.right(), px(24));
            assert!(l.edit.x > l.input.x && l.edit.right() < l.input.right());
            let entered = l.scaled(0.95);
            assert!(entered.panel.w < l.panel.w && entered.panel.h < l.panel.h);
            assert!((entered.panel.x + entered.panel.w / 2 - l.panel.x - l.panel.w / 2).abs() <= 1);
        }
    }
    #[test]
    fn text_validation_matches_drive_catalog_whitespace_nfc_and_shape() {
        assert_eq!(folder_name("  e\u{301}  ").as_deref(), Some("é"));
        assert_eq!(folder_name(&"Ж".repeat(255)).unwrap().chars().count(), 255);
        for invalid in ["", "   ", "..", "/", r"a\b", "a\nb", &"B".repeat(256)] {
            assert!(folder_name(invalid).is_none());
        }
    }
    #[cfg(windows)]
    #[test]
    fn actual_folder_dialog_edit_enter_escape_outside_blank_and_owner_restore() {
        let owner = unsafe {
            CreateWindowExW(
                0,
                theme::wide("STATIC").as_ptr(),
                [0u16].as_ptr(),
                WS_OVERLAPPEDWINDOW,
                220,
                140,
                740,
                520,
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
        let owner = Owner(owner);
        for script in [
            Script::Enter,
            Script::Escape,
            Script::Blank,
            Script::Outside,
            Script::Close,
        ] {
            let dark = !matches!(script, Script::Escape);
            let dpi = if dark { 96 } else { 144 };
            let palette = Palette::standard(dark);
            let policy = if matches!(script, Script::Enter) {
                Policy::Full
            } else {
                Policy::Reduced
            };
            let mut d = build(owner.0, dpi, palette, Language::Russian, policy, None).unwrap();
            if policy == Policy::Full {
                let r = d.layout.client;
                d.backdrop = unsafe {
                    Backdrop::capture(r.w, r.h, dpi, palette, |dc| {
                        fill(dc, r, color(0x333333));
                        fill(dc, BoxPx::new(0, 0, 45, r.h), color(0xfafafa));
                        true
                    })
                };
                assert!(d.backdrop.is_some());
            }
            d.probe = Some(Probe {
                script,
                ready: Cell::new(false),
                modal_visible: Cell::new(false),
                edit_visible: Cell::new(false),
                owner_disabled: Cell::new(false),
                exact_bounds: Cell::new(false),
                deadline: Cell::new(false),
                key_posted: Cell::new(false),
                default_button: Cell::new(0),
                edit_dialog_code: Cell::new(0),
                commands: Cell::new(0),
                init: Cell::new(0),
                return_code: Cell::new(-2),
                last_error: Cell::new(0),
                entry_frames: Cell::new(0),
                exit_frames: Cell::new(0),
                blurred: Cell::new(false),
                blank_disabled: Cell::new(false),
                timed: Cell::new(false),
                closed_normally: Cell::new(false),
                tab_order: Cell::new(false),
                evidence: (policy == Policy::Full).then(Evidence::requested).flatten(),
                hover: Default::default(),
            });
            let start = Instant::now();
            let result = unsafe { launch(&d) };
            let p = d.probe.as_ref().unwrap();
            let trace = format!(
                "script={:?} elapsed_ms={} init={} presented={} modal_visible={} edit_visible={} owner_disabled={} exact_bounds={} blank_disabled={} tab_order={} normal_close={} deadline={} posted_key={} dialog_code={:#x} default_id={:#x} commands={} return_code={} win32_error={}",
                script,
                start.elapsed().as_millis(),
                p.init.get(),
                d.presented.get(),
                p.modal_visible.get(),
                p.edit_visible.get(),
                p.owner_disabled.get(),
                p.exact_bounds.get(),
                p.blank_disabled.get(),
                p.tab_order.get(),
                p.closed_normally.get(),
                p.deadline.get(),
                p.key_posted.get(),
                p.edit_dialog_code.get(),
                p.default_button.get(),
                p.commands.get(),
                p.return_code.get(),
                p.last_error.get(),
            );
            assert!(
                p.ready.get() && p.blank_disabled.get() && p.closed_normally.get(),
                "{trace}"
            );
            assert!(p.tab_order.get() && p.exact_bounds.get(), "{trace}");
            assert_ne!(unsafe { IsWindowEnabled(owner.0) }, 0, "{trace}");
            let expected = match script {
                Script::Enter => 1,
                Script::Escape => 2,
                Script::Blank => 3,
                Script::Outside => 0,
                Script::Close => 4,
            };
            assert_eq!(p.commands.get(), expected, "{trace}");
            if matches!(script, Script::Enter | Script::Escape | Script::Blank) {
                assert!(p.key_posted.get(), "{trace}");
            }
            if matches!(script, Script::Enter | Script::Escape) {
                assert_eq!(
                    p.hover.borrow().as_ref(),
                    Some(&Ok(())),
                    "native folder EDIT hover bounds dark={dark} dpi={dpi}: {:?}",
                    p.hover.borrow(),
                );
            }
            if let Some(evidence) = &p.evidence {
                assert!(
                    !evidence.failed.get() && evidence.written.get() == 7,
                    "expected fresh intermediate, settled and closing app-client frames"
                );
            }
            if matches!(script, Script::Enter) {
                assert_eq!(result.as_deref(), Some("Новая папка"));
                assert!(
                    p.timed.get()
                        && p.entry_frames.get() > 0
                        && p.exit_frames.get() > 0
                        && p.blurred.get()
                );
                assert!(start.elapsed() >= std::time::Duration::from_millis(390));
            } else {
                assert!(result.is_none());
                if matches!(script, Script::Blank | Script::Close) {
                    assert!(p.timed.get());
                }
            }
        }
    }
}
