// SPDX-License-Identifier: GPL-3.0-only
//! Owned Win32/GDI popup for the Drive. It returns a command ID, never dispatches
//! a command itself, and does not modify an owner's enabled state or focus.
use crate::{
    icons::{self, Icon},
    motion::{Effect, Policy, Side, Transition},
    paint,
    theme::{self, Palette},
};
use std::{
    cell::Cell,
    marker::PhantomData,
    ptr::{null, null_mut},
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Input::KeyboardAndMouse::{
            GetCapture, GetKeyState, ReleaseCapture, SetCapture, VK_DOWN, VK_END, VK_ESCAPE, VK_F4,
            VK_F10, VK_HOME, VK_MENU, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP,
        },
        WindowsAndMessaging::*,
    },
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PopupKind {
    New,
    File,
    Filter,
}

pub(super) struct PopupRow<'a> {
    pub id: usize,
    pub label: &'a str,
    pub icon: Option<Icon>,
    pub divider_before: bool,
    pub danger: bool,
    pub selected: bool,
    pub enabled: bool,
}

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
        self.x.saturating_add(self.w)
    }
    fn bottom(self) -> i32 {
        self.y.saturating_add(self.h)
    }
    fn rect(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
    fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    fn inset(self, a: i32) -> Self {
        Self::new(
            self.x + a,
            self.y + a,
            (self.w - a * 2).max(0),
            (self.h - a * 2).max(0),
        )
    }
}

#[derive(Clone, Copy)]
struct Metrics {
    width: i32,
    row: i32,
    pad: i32,
    div: i32,
    radius: i32,
    item_radius: i32,
    gap: i32,
}
impl PopupKind {
    fn metrics(self) -> Metrics {
        match self {
            Self::New => Metrics {
                width: 224,
                row: 36,
                pad: 6,
                div: 13,
                radius: 22,
                item_radius: 17,
                gap: 8,
            },
            Self::File => Metrics {
                width: 208,
                row: 32,
                pad: 6,
                div: 9,
                radius: 22,
                item_radius: 17,
                gap: 4,
            },
            Self::Filter => Metrics {
                width: 160,
                row: 24,
                pad: 4,
                div: 9,
                radius: 17,
                item_radius: 12,
                gap: 4,
            },
        }
    }
}

struct Geometry {
    placed: BoxPx, // Physical screen frame without shadow margins.
    panel: BoxPx,  // Same panel in DIB/client edge coordinates.
    body: BoxPx,
    shadow: i32,
    radius: i32,
    row_radius: i32,
    rows: Vec<(i32, Option<i32>)>,
    row_h: i32,
    offset_max: i32,
    slide: i32,
}
impl Geometry {
    fn make(
        kind: PopupKind,
        rows: &[PopupRow<'_>],
        anchor: RECT,
        work: RECT,
        dpi: u32,
        measured: i32,
    ) -> Option<Self> {
        if rows.is_empty() || rows.len() > 96 {
            return None;
        }
        let m = kind.metrics();
        let p = |n| paint::px(dpi, n);
        let available_w = work.right.checked_sub(work.left)?.checked_sub(p(8))?;
        let available_h = work.bottom.checked_sub(work.top)?.checked_sub(p(8))?;
        if available_w < p(90) || available_h < p(m.row + 2 * m.pad) {
            return None;
        }
        let pad = p(m.pad);
        let row_h = p(m.row);
        let div_h = p(m.div);
        let width = p(m.width).max(measured).min(p(385)).min(available_w);
        let mut yy = 0;
        let rows = rows
            .iter()
            .enumerate()
            .map(|(i, row)| {
                let divider = (i > 0 && row.divider_before).then_some(yy + div_h / 2);
                if divider.is_some() {
                    yy += div_h;
                }
                let top = yy;
                yy += row_h;
                (top, divider)
            })
            .collect();
        let height = (yy + pad * 2).min(available_h).min(p(540));
        let shadow = p(9).max(2);
        // Reject exceptional display/resource sizes instead of wrapping memory sizes.
        if i64::from(width + shadow * 2) * i64::from(height + shadow * 2) > 2_500_000 {
            return None;
        }
        let point = anchor.left == anchor.right && anchor.top == anchor.bottom;
        let gap = if point { 0 } else { p(m.gap) };
        let border = p(4);
        let below = anchor.bottom.saturating_add(gap);
        let above = anchor.top.saturating_sub(gap).saturating_sub(height);
        let flip =
            below.saturating_add(height) > work.bottom - border && above >= work.top + border;
        let start_x = if kind == PopupKind::File && !point {
            anchor.right.saturating_sub(width)
        } else {
            anchor.left
        };
        let x = start_x.clamp(work.left + border, work.right - border - width);
        let y = (if flip { above } else { below })
            .clamp(work.top + border, work.bottom - border - height);
        let panel = BoxPx::new(shadow, shadow, width, height);
        let body = panel.inset(pad);
        let slide = if flip {
            p(8).min(work.bottom - border - y - height)
        } else {
            -p(8).min(y - work.top - border)
        };
        Some(Self {
            placed: BoxPx::new(x, y, width, height),
            panel,
            body,
            shadow,
            radius: p(m.radius),
            row_radius: p(m.item_radius),
            rows,
            row_h,
            offset_max: (yy - body.h).max(0),
            slide,
        })
    }
    fn row(&self, index: usize, offset: i32) -> BoxPx {
        BoxPx::new(
            self.body.x,
            self.body.y + self.rows[index].0 - offset,
            self.body.w,
            self.row_h,
        )
    }
    fn at(&self, x: i32, y: i32, offset: i32) -> Option<usize> {
        if !self.body.contains(x, y) || distance(self.panel, self.radius, x, y) > 0.0 {
            return None;
        }
        self.rows
            .iter()
            .enumerate()
            .position(|(i, _)| self.row(i, offset).contains(x, y))
    }
    fn reveal(&self, index: usize, offset: i32) -> i32 {
        let top = self.rows[index].0;
        if top < offset {
            return top;
        }
        (top + self.row_h - self.body.h)
            .max(offset)
            .min(self.offset_max)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Outcome {
    Keep,
    Cancel,
    Pick(usize),
}
#[derive(Default)]
struct Input {
    hot: Option<usize>,
    press: Option<(u32, Option<usize>)>,
    offset: i32,
}
impl Input {
    fn down(&mut self, button: u32, hit: Option<usize>) {
        // Only one complete press/release pair may commit a command.
        if self.press.is_none() {
            self.press = Some((button, hit));
        }
    }
    fn up(&mut self, button: u32, hit: Option<usize>, rows: &[PopupRow<'_>]) -> Outcome {
        let Some((pressed_button, pressed)) = self.press else {
            return Outcome::Keep;
        };
        if pressed_button != button {
            return Outcome::Keep;
        }
        self.press = None;
        match (pressed, hit) {
            (Some(a), Some(b)) if a == b && rows[a].enabled => Outcome::Pick(rows[a].id),
            // Dismiss on release, not down: the owner must not receive the
            // outside release, since Drive actions also run on button-up.
            (None, _) | (_, None) => Outcome::Cancel,
            _ => Outcome::Keep,
        }
    }
    fn next(&mut self, rows: &[PopupRow<'_>], geometry: &Geometry, direction: i32, edge: bool) {
        let n = rows.len() as i32;
        let start = if edge || self.hot.is_none() {
            if direction > 0 { -1 } else { n }
        } else {
            self.hot.unwrap_or(0) as i32
        };
        self.hot = (1..=n)
            .map(|i| (start + i * direction).rem_euclid(n) as usize)
            .find(|&i| rows[i].enabled);
        if let Some(i) = self.hot {
            self.offset = geometry.reveal(i, self.offset);
        }
    }
}

struct Layer {
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    w: i32,
    h: i32,
}
impl Layer {
    fn new(w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 || i64::from(w) * i64::from(h) > 2_500_000 {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut pixels = null_mut();
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bmp.is_null() || pixels.is_null() {
                if !bmp.is_null() {
                    DeleteObject(bmp);
                }
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bmp);
            if old.is_null() || old as isize == -1 {
                DeleteObject(bmp);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bmp,
                old,
                pixels: pixels.cast(),
                w,
                h,
            })
        }
    }
    fn present(&self, hwnd: HWND, geometry: &Geometry, dy: i32, opacity: u8) -> bool {
        let pt = POINT {
            x: geometry.placed.x - geometry.shadow,
            y: geometry.placed.y - geometry.shadow + dy,
        };
        let size = SIZE {
            cx: self.w,
            cy: self.h,
        };
        let src = POINT::default();
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: opacity,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                hwnd,
                null_mut(),
                &pt,
                &size,
                self.dc,
                &src,
                0,
                &blend,
                ULW_ALPHA,
            ) != 0
        }
    }
}
impl Drop for Layer {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteDC(self.dc);
            DeleteObject(self.bmp);
        }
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
fn fill(dc: HDC, r: BoxPx, color: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.is_null() {
            FillRect(dc, &r.rect(), brush);
            DeleteObject(brush);
        }
    }
}
fn text(dc: HDC, r: BoxPx, value: &str, color: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let value = theme::wide(value);
    let mut rect = r.rect();
    unsafe {
        SetTextColor(dc, color);
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(
            dc,
            value.as_ptr(),
            (value.len() - 1) as i32,
            &mut rect,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
    }
}
fn distance(r: BoxPx, radius: i32, x: i32, y: i32) -> f32 {
    let rr = radius.min(r.w / 2).min(r.h / 2) as f32;
    let x = ((x - r.x) as f32 + 0.5 - r.w as f32 * 0.5).abs() - r.w as f32 * 0.5 + rr;
    let y = ((y - r.y) as f32 + 0.5 - r.h as f32 * 0.5).abs() - r.h as f32 * 0.5 + rr;
    (x.max(0.0).powi(2) + y.max(0.0).powi(2)).sqrt() + x.max(y).min(0.0) - rr
}
fn apply_matte(layer: &mut Layer, menu: &Geometry, palette: Palette, bg: u32, border: u32) {
    // All GDI drawing is complete before touching the DIB's pixels. Text and
    // Lucide strokes keep their native-size RGB. The only CPU antialiasing is
    // the panel silhouette and its small exterior shadow, never the owner.
    unsafe {
        GdiFlush();
    }
    let pixels = unsafe {
        std::slice::from_raw_parts_mut(layer.pixels, layer.w as usize * layer.h as usize * 4)
    };
    let radius = menu.radius.min(menu.panel.w / 2).min(menu.panel.h / 2);
    for (y, scan) in pixels.chunks_exact_mut(layer.w as usize * 4).enumerate() {
        let y = y as i32;
        for (x, px) in scan.chunks_exact_mut(4).enumerate() {
            let x = x as i32;
            let p = menu.panel;
            // The vast majority of pixels are interior and remain as GDI drew them.
            if p.inset(2).contains(x, y)
                && ((x >= p.x + radius && x < p.right() - radius)
                    || (y >= p.y + radius && y < p.bottom() - radius))
            {
                px[3] = 255;
                continue;
            }
            let d = distance(p, radius, x, y);
            if d <= -1.5 {
                px[3] = 255;
                continue;
            }
            let cover = (0.5 - d).clamp(0.0, 1.0);
            let inside = (-0.5 - d).clamp(0.0, 1.0);
            let stroke = (cover - inside).max(0.0);
            let shadow = if palette.high_contrast {
                0.0
            } else {
                (1.0 - d.max(0.0) / menu.shadow as f32)
                    .clamp(0.0, 1.0)
                    .powi(2)
                    * if palette.dark { 0.38 } else { 0.17 }
            };
            for (i, shift) in [16, 8, 0].into_iter().enumerate() {
                px[i] = ((((bg >> shift) & 255) as f32 * inside)
                    + (((border >> shift) & 255) as f32 * stroke))
                    .round() as u8;
            }
            px[3] = ((cover + shadow * (1.0 - cover)) * 255.0).round() as u8;
        }
    }
}
fn palette_roles(
    p: Palette,
    kind: PopupKind,
    item: &PopupRow<'_>,
    active: bool,
) -> (Option<u32>, u32, u32) {
    if !item.enabled {
        return (None, p.muted_label(), p.muted_label());
    }
    if p.high_contrast {
        return (
            active.then_some(p.active),
            if active { p.active_text } else { p.text },
            if active { p.active_text } else { p.text },
        );
    }
    if item.danger {
        let red = p.by_theme(0xdc2626, 0xff6467);
        return (active.then_some(p.by_theme(0xfef2f2, 0x321a1d)), red, red);
    }
    if active && kind == PopupKind::Filter {
        let ink = p.by_theme(0x001d35, 0xc2e7ff);
        return (Some(p.by_theme(0xc2e7ff, 0x004a77)), ink, ink);
    }
    let icon =
        if kind == PopupKind::New && matches!(item.icon, Some(Icon::FolderPlus | Icon::Upload)) {
            p.primary
        } else {
            p.secondary_text
        };
    (
        active.then_some(p.by_theme(0xf1f1f1, 0x1f2124)),
        p.text,
        icon,
    )
}

fn draw(
    layer: &mut Layer,
    g: &Geometry,
    rows: &[PopupRow<'_>],
    input: &Input,
    kind: PopupKind,
    dpi: u32,
    p: Palette,
    font: &Font,
) {
    let px = |n| paint::px(dpi, n);
    let bg = if p.high_contrast {
        p.surface
    } else {
        p.by_theme(0xffffff, 0x141518)
    };
    let border = if p.high_contrast {
        p.border
    } else {
        p.by_theme(0xe2e6ed, 0x242528)
    };
    let dc = layer.dc;
    fill(dc, g.panel, bg);
    let save = unsafe { SaveDC(dc) };
    if save != 0 {
        unsafe {
            IntersectClipRect(dc, g.body.x, g.body.y, g.body.right(), g.body.bottom());
        }
        let old = if font.0.is_null() {
            null_mut()
        } else {
            unsafe { SelectObject(dc, font.0) }
        };
        for (i, item) in rows.iter().enumerate() {
            let r = g.row(i, input.offset);
            if let Some(separator) = g.rows[i].1 {
                let y = g.body.y + separator - input.offset;
                fill(dc, BoxPx::new(r.x + px(3), y, r.w - px(6), 1), border);
            }
            if r.bottom() <= g.body.y || r.y >= g.body.bottom() {
                continue;
            }
            let (back, ink, glyph) = palette_roles(p, kind, item, input.hot == Some(i));
            if let Some(back) = back {
                unsafe {
                    crate::native_aa::rounded_box(dc, r.rect(), g.row_radius, back, None);
                }
            }
            let leading = item.icon.is_some() || kind != PopupKind::Filter;
            let inset = px(if kind == PopupKind::New {
                14
            } else if kind == PopupKind::File {
                12
            } else {
                7
            });
            let icon_size = if kind == PopupKind::New { 18 } else { 16 };
            let x = r.x + inset;
            let mut label_x = x;
            if leading {
                if let Some(icon) = item.icon {
                    icons::draw_with_stroke(
                        dc,
                        icon,
                        BoxPx::new(x, r.y, px(icon_size), r.h).rect(),
                        icon_size,
                        dpi,
                        glyph,
                        if kind == PopupKind::File { 1.75 } else { 2.0 },
                    );
                }
                label_x += px(icon_size + if kind == PopupKind::New { 12 } else { 10 });
            }
            let trailing = if item.selected || kind == PopupKind::Filter {
                px(24)
            } else {
                0
            };
            text(
                dc,
                BoxPx::new(label_x, r.y, r.right() - inset - trailing - label_x, r.h),
                item.label,
                ink,
            );
            if item.selected {
                icons::draw(
                    dc,
                    Icon::Check,
                    BoxPx::new(r.right() - inset - px(17), r.y, px(17), r.h).rect(),
                    14,
                    dpi,
                    glyph,
                );
            }
        }
        if !old.is_null() && old as isize != -1 {
            unsafe {
                SelectObject(dc, old);
            }
        }
        if g.offset_max > 0 {
            let total = i64::from(g.body.h) + i64::from(g.offset_max);
            let h = ((i64::from(g.body.h) * i64::from(g.body.h) / total) as i32)
                .max(px(12))
                .min(g.body.h);
            let top = g.body.y
                + (i64::from(g.body.h - h) * i64::from(input.offset) / i64::from(g.offset_max))
                    as i32;
            fill(
                dc,
                BoxPx::new(g.body.right() - px(2), top, px(2), h),
                p.muted_label(),
            );
        }
        unsafe {
            RestoreDC(dc, save);
        }
    }
    apply_matte(layer, g, p, bg, border);
}

fn width_for_rows(rows: &[PopupRow<'_>], font: &Font, dpi: u32, kind: PopupKind) -> i32 {
    unsafe {
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
            return 0;
        }
        if !font.0.is_null() {
            SelectObject(dc, font.0);
        }
        let mut width = 0;
        for row in rows {
            let text = theme::wide(row.label);
            let mut size = SIZE::default();
            if GetTextExtentPoint32W(dc, text.as_ptr(), (text.len() - 1) as i32, &mut size) != 0 {
                let overhead = if kind == PopupKind::Filter { 49 } else { 63 }
                    + if row.selected { 19 } else { 0 };
                width = width.max(size.cx.saturating_add(paint::px(dpi, overhead)));
            }
        }
        DeleteDC(dc);
        width
    }
}

const TICK: usize = 1;
const WINDOW_CLASS: &str = "RETeleDriveNative.DrivePopup";
const ENTER: Duration = Duration::from_millis(100);

struct Signal(Cell<bool>);
unsafe fn cancel(hwnd: HWND) {
    let signal = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Signal;
    if let Some(signal) = unsafe { signal.as_ref() }
        && !signal.0.replace(true)
    {
        // A synchronous destruction/capture cancellation can run inside
        // GetMessage's sent-message pump. A thread wake prevents it waiting
        // indefinitely for a timer owned by an already-destroyed window.
        unsafe {
            PostMessageW(null_mut(), WM_NULL, 0, 0);
        }
    }
}
unsafe extern "system" fn popup_proc(hwnd: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_NCCREATE => {
                let creation = &*(l as *const CREATESTRUCTW);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, creation.lpCreateParams as isize);
                1
            }
            WM_NCDESTROY => {
                cancel(hwnd);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, m, w, l)
            }
            WM_MOUSEACTIVATE => MA_NOACTIVATE as isize,
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                BeginPaint(hwnd, &mut ps);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CAPTURECHANGED | WM_CANCELMODE | WM_CLOSE | WM_DPICHANGED => {
                cancel(hwnd);
                0
            }
            _ => DefWindowProcW(hwnd, m, w, l),
        }
    }
}
struct Popup<'a>(HWND, PhantomData<&'a Signal>);
impl<'a> Popup<'a> {
    fn new(owner: HWND, geometry: &Geometry, layer: &Layer, signal: &'a Signal) -> Option<Self> {
        if !register() {
            return None;
        }
        let surface = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                theme::wide(WINDOW_CLASS).as_ptr(),
                [0u16].as_ptr(),
                WS_POPUP,
                geometry.placed.x,
                geometry.placed.y,
                layer.w,
                layer.h,
                owner,
                null_mut(),
                GetModuleHandleW(null()),
                (signal as *const Signal).cast(),
            )
        };
        (!surface.is_null()).then_some(Self(surface, PhantomData))
    }
}
impl Drop for Popup<'_> {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.0, TICK);
            if GetCapture() == self.0 {
                ReleaseCapture();
            }
            if IsWindow(self.0) != 0 {
                DestroyWindow(self.0);
            }
        }
    }
}

fn register() -> bool {
    static REGISTERED: OnceLock<bool> = OnceLock::new();
    *REGISTERED.get_or_init(|| unsafe {
        let name = theme::wide(WINDOW_CLASS);
        let module = GetModuleHandleW(null());
        !module.is_null()
            && RegisterClassW(&WNDCLASSW {
                lpfnWndProc: Some(popup_proc),
                hInstance: module,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                lpszClassName: name.as_ptr(),
                ..Default::default()
            }) != 0
    })
}
fn work_area(anchor: &RECT, owner: HWND) -> Option<RECT> {
    unsafe {
        let mut monitor = MonitorFromRect(anchor, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            monitor = MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST);
        }
        let mut info = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        (!monitor.is_null() && GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork)
    }
}
fn reduce_motion() -> bool {
    let mut animated = 0i32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            (&mut animated as *mut i32).cast(),
            0,
        ) == 0
            || animated == 0
    }
}
fn frame(g: &Geometry, started: Option<Instant>) -> (i32, u8) {
    let Some(started) = started else {
        return (0, 255);
    };
    let side = if g.slide > 0 { Side::Top } else { Side::Bottom };
    let motion =
        Transition::enter(Effect::Menu(side), started).sample(Instant::now(), Policy::Full);
    // Keep the baked physical-pixel text crisp rather than scaling the raster.
    (
        (g.slide as f32 * (motion.offset_y.abs() / 8.0)).round() as i32,
        (motion.opacity * 255.0).round() as u8,
    )
}
fn local_hit(hwnd: HWND, mut point: POINT, g: &Geometry, offset: i32) -> Option<usize> {
    unsafe {
        (ScreenToClient(hwnd, &mut point) != 0)
            .then(|| g.at(point.x, point.y, offset))
            .flatten()
    }
}
fn mouse_button(message: u32) -> Option<(bool, u32)> {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => Some((true, 1)),
        WM_LBUTTONUP => Some((false, 1)),
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => Some((true, 2)),
        WM_RBUTTONUP => Some((false, 2)),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => Some((true, 3)),
        WM_MBUTTONUP => Some((false, 3)),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => Some((true, 4)),
        WM_XBUTTONUP => Some((false, 4)),
        _ => None,
    }
}

/// The calling owner must be active on this thread. A zero-sized screen RECT
/// means existing context-menu coordinates, not client coordinates.
pub(super) unsafe fn pick(
    owner: HWND,
    anchor: RECT,
    dpi: u32,
    palette: Palette,
    kind: PopupKind,
    rows: &[PopupRow<'_>],
) -> Option<usize> {
    if owner.is_null()
        || rows.is_empty()
        || rows.len() > 96
        || rows.iter().any(|r| r.label.len() > 1024)
    {
        return None;
    }
    if unsafe { IsWindow(owner) == 0 || GetForegroundWindow() != owner || !GetCapture().is_null() }
    {
        return None;
    }
    let dpi = dpi.clamp(72, 768);
    let font = Font(paint::font(
        dpi,
        13,
        if kind == PopupKind::New { 600 } else { 500 },
    ));
    let geometry = Geometry::make(
        kind,
        rows,
        anchor,
        work_area(&anchor, owner)?,
        dpi,
        width_for_rows(rows, &font, dpi, kind),
    )?;
    let mut layer = Layer::new(
        geometry.panel.w + geometry.shadow * 2,
        geometry.panel.h + geometry.shadow * 2,
    )?;
    let signal = Signal(Cell::new(false));
    let popup = Popup::new(owner, &geometry, &layer, &signal)?;
    let surface = popup.0;
    let mut input = Input::default();
    draw(
        &mut layer, &geometry, rows, &input, kind, dpi, palette, &font,
    );
    let mut started = (!palette.high_contrast && !reduce_motion()).then(Instant::now);
    let (dy, opacity) = frame(&geometry, started);
    if !layer.present(surface, &geometry, dy, opacity) {
        return None;
    }
    unsafe {
        ShowWindow(surface, SW_SHOWNOACTIVATE);
        SetCapture(surface);
        if GetCapture() != surface
            || SetTimer(surface, TICK, if started.is_some() { 16 } else { 65 }, None) == 0
        {
            return None;
        }
    }
    let mut message = MSG::default();
    let mut postpone = None;
    let mut quit = None;
    let picked = loop {
        if signal.0.get() {
            break None;
        }
        let status = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
        if status <= 0 {
            if status == 0 {
                quit = Some(message.wParam as i32);
            }
            break None;
        }
        if signal.0.get() {
            break None;
        }
        let m = message.message;
        if message.hwnd == owner
            && (m == WM_CLOSE
                || (m == WM_SYSCOMMAND && message.wParam & 0xfff0 == SC_CLOSE as usize))
        {
            postpone = Some(message);
            break None;
        }
        let hit = || local_hit(surface, message.pt, &geometry, input.offset);
        let mut redraw = false;
        if let Some((down, button)) = mouse_button(m) {
            let at = hit();
            if down {
                input.down(button, at);
            } else {
                match input.up(button, at, rows) {
                    Outcome::Pick(id) => break Some(id),
                    Outcome::Cancel => break None,
                    Outcome::Keep => {}
                }
            }
        } else if m == WM_MOUSEMOVE {
            let next = hit().filter(|&i| rows[i].enabled);
            redraw = input.hot != next;
            input.hot = next;
        } else if m == WM_MOUSEWHEEL {
            let wheel = ((message.wParam >> 16) as u16 as i16) as i32;
            let next =
                (input.offset - wheel.signum() * geometry.row_h * 3).clamp(0, geometry.offset_max);
            redraw = next != input.offset;
            input.offset = next;
            if redraw {
                input.hot = None;
                input.press = None;
            }
        } else if matches!(m, WM_KEYDOWN | WM_SYSKEYDOWN) {
            let key = message.wParam as u16;
            if matches!(key, VK_ESCAPE | VK_MENU | VK_F10) || (m == WM_SYSKEYDOWN && key == VK_F4) {
                break None;
            }
            if matches!(key, VK_RETURN | VK_SPACE) {
                let repeated = message.lParam as usize & (1usize << 30) != 0;
                if !repeated && let Some(i) = input.hot.filter(|&i| rows[i].enabled) {
                    break Some(rows[i].id);
                }
            } else if matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END | VK_TAB) {
                let before = (input.hot, input.offset);
                let backwards = matches!(key, VK_UP | VK_END)
                    || (key == VK_TAB && unsafe { GetKeyState(VK_SHIFT as i32) } < 0);
                input.next(
                    rows,
                    &geometry,
                    if backwards { -1 } else { 1 },
                    matches!(key, VK_HOME | VK_END),
                );
                redraw = before != (input.hot, input.offset);
            }
        } else if message.hwnd == surface && m == WM_TIMER && message.wParam == TICK {
            if unsafe {
                GetForegroundWindow() != owner || IsWindow(owner) == 0 || GetCapture() != surface
            } {
                break None;
            }
            if let Some(start) = started {
                if start.elapsed() >= ENTER {
                    started = None;
                    unsafe {
                        SetTimer(surface, TICK, 65, None);
                    }
                }
                let (dy, opacity) = frame(&geometry, started);
                if !layer.present(surface, &geometry, dy, opacity) {
                    break None;
                }
            }
        } else if !matches!(
            m,
            WM_CONTEXTMENU | WM_CHAR | WM_SYSCHAR | WM_KEYUP | WM_SYSKEYUP
        ) {
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if redraw {
            draw(
                &mut layer, &geometry, rows, &input, kind, dpi, palette, &font,
            );
            let (dy, opacity) = frame(&geometry, started);
            if !layer.present(surface, &geometry, dy, opacity) {
                break None;
            }
        }
    };
    drop(popup);
    if let Some(m) = postpone {
        unsafe {
            PostMessageW(m.hwnd, m.message, m.wParam, m.lParam);
        }
    }
    if let Some(code) = quit {
        unsafe {
            PostQuitMessage(code);
        }
    }
    picked
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: usize, enabled: bool, divider: bool) -> PopupRow<'static> {
        PopupRow {
            id,
            label: "Document",
            icon: Some(Icon::Folder),
            divider_before: divider,
            danger: false,
            selected: false,
            enabled,
        }
    }
    fn work() -> RECT {
        RECT {
            left: -500,
            top: -100,
            right: 1000,
            bottom: 800,
        }
    }
    #[test]
    fn anchored_menus_match_reference_geometry_and_clamp_without_reordering() {
        let rows = [
            row(4, true, false),
            row(7, false, true),
            row(15, true, false),
        ];
        for dpi in [96, 120, 144] {
            for (kind, w, h, radius) in [
                (PopupKind::New, 224, 36, 22),
                (PopupKind::File, 208, 32, 22),
                (PopupKind::Filter, 160, 24, 17),
            ] {
                let anchor = RECT {
                    left: 80,
                    top: 32,
                    right: 160,
                    bottom: 57,
                };
                let g = Geometry::make(kind, &rows, anchor, work(), dpi, 0).unwrap();
                let p = |n| paint::px(dpi, n);
                assert_eq!(g.panel.w, p(w));
                assert_eq!(g.row_h, p(h));
                assert_eq!(g.radius, p(radius));
                assert_eq!(g.placed.y, 57 + p(kind.metrics().gap));
                assert_eq!(
                    g.placed.x,
                    if kind == PopupKind::File {
                        160 - p(w)
                    } else {
                        80
                    }
                );
                let at = g.row(1, 0);
                assert_eq!(g.at(at.x + at.w / 2, at.y + at.h / 2, 0), Some(1));
                assert_eq!(
                    g.at(at.x + at.w / 2, g.body.y + g.rows[1].1.unwrap(), 0),
                    None
                );
                let flipped = RECT {
                    left: 990,
                    right: 990,
                    top: 774,
                    bottom: 774,
                };
                let edge = Geometry::make(kind, &rows, flipped, work(), dpi, 0).unwrap();
                assert!(edge.placed.right() <= work().right - p(4));
                assert!(edge.placed.bottom() <= 774);
                assert!(edge.placed.x >= work().left);
            }
        }
    }
    #[test]
    fn click_and_keyboard_never_select_a_disabled_row_or_a_release_without_press() {
        let rows = [
            row(10, true, false),
            row(30, false, true),
            row(70, true, false),
        ];
        let g = Geometry::make(PopupKind::File, &rows, RECT::default(), work(), 96, 0).unwrap();
        let mut s = Input::default();
        assert_eq!(s.up(1, Some(0), &rows), Outcome::Keep);
        s.down(1, Some(0));
        assert_eq!(s.up(1, Some(2), &rows), Outcome::Keep);
        s.down(1, Some(1));
        assert_eq!(s.up(1, Some(1), &rows), Outcome::Keep);
        s.down(1, None);
        assert_eq!(s.up(1, Some(2), &rows), Outcome::Cancel);
        s.down(1, Some(2));
        assert_eq!(s.up(2, Some(2), &rows), Outcome::Keep);
        assert_eq!(s.up(1, Some(2), &rows), Outcome::Pick(70));
        s.next(&rows, &g, 1, false);
        assert_eq!(s.hot, Some(0));
        s.next(&rows, &g, 1, false);
        assert_eq!(s.hot, Some(2));
        s.next(&rows, &g, -1, false);
        assert_eq!(s.hot, Some(0));
    }

    #[cfg(windows)]
    #[test]
    fn hidden_owner_receives_genuine_native_layer_and_popup_cancel_is_observed() {
        let rows = [row(11, true, false), row(15, true, false)];
        let anchor = RECT {
            left: 100,
            right: 140,
            top: 100,
            bottom: 125,
        };
        let g = Geometry::make(PopupKind::New, &rows, anchor, work(), 96, 0).unwrap();
        let owner = unsafe {
            CreateWindowExW(
                0,
                theme::wide("STATIC").as_ptr(),
                [0u16].as_ptr(),
                WS_OVERLAPPEDWINDOW,
                200,
                150,
                480,
                380,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!owner.is_null());
        let owner_signal = Signal(Cell::new(false));
        // RAII: this test's owner is never shown, does not need focus, and is
        // destroyed even if a later assertion fails.
        let owner = Popup(owner, PhantomData::<&Signal>);
        let mut layer = Layer::new(g.panel.w + g.shadow * 2, g.panel.h + g.shadow * 2).unwrap();
        let font = Font(paint::font(96, 13, 600));
        draw(
            &mut layer,
            &g,
            &rows,
            &Input::default(),
            PopupKind::New,
            96,
            Palette::standard(true),
            &font,
        );
        let popup = Popup::new(owner.0, &g, &layer, &owner_signal).unwrap();
        assert!(layer.present(popup.0, &g, 0, 255));
        let mut bounds = RECT::default();
        assert_ne!(unsafe { GetWindowRect(popup.0, &mut bounds) }, 0);
        assert_eq!(bounds.left, g.placed.x - g.shadow);
        assert_eq!(bounds.top, g.placed.y - g.shadow);
        assert_eq!(bounds.right - bounds.left, layer.w);
        assert_eq!(bounds.bottom - bounds.top, layer.h);
        unsafe {
            SendMessageW(popup.0, WM_CANCELMODE, 0, 0);
        }
        assert!(owner_signal.0.get());
        assert_ne!(
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(owner.0) },
            0
        );
    }

    #[cfg(windows)]
    #[test]
    fn native_layer_renders_opaque_content_and_real_transparent_corners() {
        let rows = [
            row(10, true, false),
            row(30, false, true),
            row(70, true, false),
        ];
        for dark in [false, true] {
            let g =
                Geometry::make(PopupKind::File, &rows, RECT::default(), work(), 120, 0).unwrap();
            let mut layer = Layer::new(g.panel.w + 2 * g.shadow, g.panel.h + 2 * g.shadow).unwrap();
            let font = Font(paint::font(120, 13, 500));
            draw(
                &mut layer,
                &g,
                &rows,
                &Input::default(),
                PopupKind::File,
                120,
                Palette::standard(dark),
                &font,
            );
            let channel =
                |x, y, a| unsafe { *layer.pixels.add(((y * layer.w + x) * 4 + a) as usize) };
            assert_eq!(channel(0, 0, 3), 0);
            assert!(channel(g.panel.x, g.panel.y, 3) < 255);
            assert_eq!(channel(g.panel.x + g.panel.w / 2, g.panel.y + 2, 3), 255);
            let right = g.panel.right() - 12;
            let yy = g.panel.y + g.panel.h / 2;
            assert_eq!(channel(right, yy, 2), if dark { 0x14 } else { 255 });
        }
    }
}
