// SPDX-License-Identifier: GPL-3.0-only
//! Owned Win32/GDI menu used by Drive and the welcome-language picker. It
//! returns a command ID, never dispatches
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
    Sort,
    Language,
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
    fn sort_chrome(self) -> bool {
        matches!(self, Self::Sort | Self::Language)
    }
    fn align_end(self) -> bool {
        self == Self::File || self.sort_chrome()
    }
    fn fixed_width(self) -> bool {
        self == Self::File || self.sort_chrome()
    }
    fn checkmark(self, selected: bool) -> bool {
        selected && !matches!(self, Self::Sort | Self::File)
    }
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
            Self::Sort | Self::Language => Metrics {
                width: 192,
                row: 32,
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
    side: Side,
    origin: (i32, i32),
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
        let border = p(4);
        let available_w = work.right.checked_sub(work.left)?.checked_sub(2 * border)?;
        let available_h = work.bottom.checked_sub(work.top)?.checked_sub(2 * border)?;
        if available_w < p(90) || available_h < p(m.row + 2 * m.pad) {
            return None;
        }
        let pad = p(m.pad);
        let row_h = p(m.row);
        let div_h = p(m.div);
        let width = if kind.fixed_width() {
            p(m.width).min(available_w)
        } else {
            p(m.width).max(measured).min(p(385)).min(available_w)
        };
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
        let below = anchor.bottom.saturating_add(gap);
        let above = anchor.top.saturating_sub(gap).saturating_sub(height);
        let flip =
            below.saturating_add(height) > work.bottom - border && above >= work.top + border;
        let end = kind.align_end() && !point;
        let anchor_x = if end { anchor.right } else { anchor.left };
        let start_x = if end {
            anchor_x.saturating_sub(width)
        } else {
            anchor_x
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
            side: if flip { Side::Top } else { Side::Bottom },
            origin: (
                panel.x + anchor_x.saturating_sub(x).clamp(0, width),
                if flip { panel.bottom() } else { panel.y },
            ),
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
    keyboard_focus: Option<usize>,
    press: Option<(u32, Option<usize>)>,
    offset: i32,
}
impl Input {
    fn opened(kind: PopupKind, rows: &[PopupRow<'_>], geometry: &Geometry) -> Self {
        if kind != PopupKind::Language {
            return Self::default();
        }
        // Unlike Sort, the picker opens on the current setting, including
        // when the chosen locale must be scrolled into a constrained menu.
        let hot = rows.iter().position(|row| row.enabled && row.selected);
        Self {
            hot,
            keyboard_focus: hot,
            offset: hot.map_or(0, |index| geometry.reveal(index, 0)),
            press: None,
        }
    }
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
        let current = self.hot.or(self.keyboard_focus);
        let start = if edge || current.is_none() {
            if direction > 0 { -1 } else { n }
        } else {
            current.unwrap_or(0) as i32
        };
        self.hot = (1..=n)
            .map(|i| (start + i * direction).rem_euclid(n) as usize)
            .find(|&i| rows[i].enabled);
        if self.keyboard_focus.is_some() {
            self.keyboard_focus = self.hot;
        }
        if let Some(i) = self.hot {
            self.offset = geometry.reveal(i, self.offset);
        }
    }
    fn mouse_move(&mut self, hit: Option<usize>) -> bool {
        let next = hit.or(self.keyboard_focus);
        let changed = self.hot != next;
        self.hot = next;
        changed
    }
    fn keyboard(
        &mut self,
        rows: &[PopupRow<'_>],
        geometry: &Geometry,
        key: u16,
        system: bool,
        repeated: bool,
        shift: bool,
    ) -> (Outcome, bool) {
        if matches!(key, VK_ESCAPE | VK_MENU | VK_F10) || (system && key == VK_F4) {
            return (Outcome::Cancel, false);
        }
        if matches!(key, VK_RETURN | VK_SPACE) {
            if !repeated
                && let Some(i) = self
                    .hot
                    .or(self.keyboard_focus)
                    .filter(|&i| rows[i].enabled)
            {
                return (Outcome::Pick(rows[i].id), false);
            }
        } else if matches!(key, VK_UP | VK_DOWN | VK_HOME | VK_END | VK_TAB) {
            let before = (self.hot, self.offset);
            let backwards = matches!(key, VK_UP | VK_END) || (key == VK_TAB && shift);
            self.next(
                rows,
                geometry,
                if backwards { -1 } else { 1 },
                matches!(key, VK_HOME | VK_END),
            );
            return (Outcome::Keep, before != (self.hot, self.offset));
        }
        (Outcome::Keep, false)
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
    fn bgra_at(&self, x: i32, y: i32) -> Option<(u32, u8)> {
        if !(0..self.w).contains(&x) || !(0..self.h).contains(&y) {
            return None;
        }
        // The premultiplied BGRA DIB is already synchronized by apply_matte.
        let index = (y as usize * self.w as usize + x as usize) * 4;
        let [b, g, r, alpha] = unsafe { self.pixels.add(index).cast::<[u8; 4]>().read_unaligned() };
        Some((u32::from(r) | u32::from(g) << 8 | u32::from(b) << 16, alpha))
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
// Limit CPU resampling and scratch memory even on an extreme DPI/monitor.
// If this budget/allocation fails, keep the same fade and translation at 1x.
const MAX_ZOOM_PIXELS: i64 = 512 * 1024;
const ZOOM_SCALE: f32 = 0.95;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Pose {
    dy: i32,
    opacity: u8,
    scale: f32,
}
impl Pose {
    const SHOWN: Self = Self {
        dy: 0,
        opacity: 255,
        scale: 1.0,
    };

    fn entering(g: &Geometry, started: Option<Instant>, now: Instant) -> Self {
        let Some(started) = started else {
            return Self::SHOWN;
        };
        let sample = Transition::enter(Effect::Menu(g.side), started).sample(now, Policy::Full);
        Self {
            dy: (g.slide as f32 * (sample.offset_y.abs() / 8.0)).round() as i32,
            opacity: (sample.opacity * 255.0).round() as u8,
            scale: sample.scale,
        }
    }

    fn exiting(self, g: &Geometry, started: Instant, now: Instant) -> Self {
        let remaining = Transition::exit(Effect::Menu(g.side), started)
            .sample(now, Policy::Full)
            .opacity;
        Self {
            dy: self.dy, // An interrupted entrance never jumps or slides on exit.
            opacity: (f32::from(self.opacity) * remaining).round() as u8,
            scale: ZOOM_SCALE + (self.scale - ZOOM_SCALE) * remaining,
        }
    }

    fn raster_point(self, g: &Geometry, x: i32, y: i32) -> Option<(i32, i32)> {
        if self.opacity == 0 {
            return None;
        }
        Some((
            inverse_pixel(x, g.origin.0, self.scale).floor() as i32,
            inverse_pixel(y, g.origin.1, self.scale).floor() as i32,
        ))
    }
}

// Destination center -> continuous coordinate in the original bitmap.
// This edge-space convention is used identically for pixels and hit tests.
fn inverse_pixel(pixel: i32, origin: i32, scale: f32) -> f32 {
    ((pixel as f32 + 0.5) - origin as f32) / scale + origin as f32
}

#[derive(Clone, Copy)]
struct Tap {
    near: Option<usize>,
    far: Option<usize>,
    amount: u32,
}
fn tap(pixel: i32, origin: i32, scale: f32, limit: i32) -> Tap {
    let source = inverse_pixel(pixel, origin, scale) - 0.5;
    let base = source.floor() as i32;
    let valid = |n: i32| (n >= 0 && n < limit).then_some(n as usize);
    Tap {
        near: valid(base),
        far: valid(base + 1),
        amount: ((source - base as f32) * 256.0).round() as u32,
    }
}

struct Zoom {
    layer: Layer,
    x: Vec<Tap>,
}
impl Zoom {
    fn new(source: &Layer) -> Option<Self> {
        if i64::from(source.w) * i64::from(source.h) > MAX_ZOOM_PIXELS {
            return None;
        }
        let mut x = Vec::new();
        x.try_reserve_exact(source.w as usize).ok()?;
        Some(Self {
            layer: Layer::new(source.w, source.h)?,
            x,
        })
    }

    fn render(&mut self, source: &Layer, origin: (i32, i32), scale: f32) {
        let w = source.w as usize;
        let byte_count = w * source.h as usize * 4;
        // Draw/matte completed on the source. Flush any use of the destination
        // by the GDI batch as well before touching either mapped DIB.
        unsafe {
            GdiFlush();
        }
        let from = unsafe { std::slice::from_raw_parts(source.pixels, byte_count) };
        let into = unsafe { std::slice::from_raw_parts_mut(self.layer.pixels, byte_count) };
        self.x.clear();
        self.x
            .extend((0..source.w).map(|x| tap(x, origin.0, scale, source.w)));
        let pixel = |row: Option<usize>, col: Option<usize>| {
            let (Some(row), Some(col)) = (row, col) else {
                return [0; 4];
            };
            let offset = (row * w + col) * 4;
            [
                from[offset],
                from[offset + 1],
                from[offset + 2],
                from[offset + 3],
            ]
        };
        for (y, out_row) in into.chunks_exact_mut(w * 4).enumerate() {
            let yy = tap(y as i32, origin.1, scale, source.h);
            for (xx, out) in self.x.iter().zip(out_row.chunks_exact_mut(4)) {
                let a = pixel(yy.near, xx.near);
                let b = pixel(yy.near, xx.far);
                let c = pixel(yy.far, xx.near);
                let d = pixel(yy.far, xx.far);
                // Blend all premultiplied BGRA channels identically. Zero-fill
                // out-of-bounds taps so fractional silhouette stays transparent.
                for i in 0..4 {
                    let ab = u32::from(a[i]) * (256 - xx.amount) + u32::from(b[i]) * xx.amount;
                    let cd = u32::from(c[i]) * (256 - xx.amount) + u32::from(d[i]) * xx.amount;
                    out[i] = ((ab * (256 - yy.amount) + cd * yy.amount + 32_768) >> 16) as u8;
                }
            }
        }
    }
}

fn present_pose(
    hwnd: HWND,
    g: &Geometry,
    source: &Layer,
    zoom: Option<&mut Zoom>,
    mut pose: Pose,
) -> Option<Pose> {
    if let Some(zoom) = zoom
        && pose.opacity > 0
        && pose.scale < 1.0
    {
        zoom.render(source, g.origin, pose.scale);
        if zoom.layer.present(hwnd, g, pose.dy, pose.opacity) {
            return Some(pose);
        }
        // Compatible scale path unavailable. Try the ordinary layer, and
        // expose the actual successful geometry to pointer inversion.
    }
    pose.scale = 1.0;
    source
        .present(hwnd, g, pose.dy, pose.opacity)
        .then_some(pose)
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
    if kind.sort_chrome() && item.selected {
        let ink = if p.high_contrast {
            p.active_text
        } else {
            p.by_theme(0x0b57d0, 0xa8c7fa)
        };
        let tint = if p.high_contrast {
            p.active
        } else {
            theme::mix(
                p.by_theme(0xffffff, 0x141518),
                p.by_theme(0xc2e7ff, 0x004a77),
                30,
            )
        };
        return (Some(tint), ink, ink);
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
        let back = if kind == PopupKind::File && p.dark {
            // Pinned file menu: dark red-950 at 20% over the actual menu.
            theme::mix(theme::color(0x141518), theme::color(0x460809), 20)
        } else {
            p.by_theme(0xfef2f2, 0x321a1d)
        };
        return (active.then_some(back), red, red);
    }
    if active && kind == PopupKind::Filter {
        let ink = p.by_theme(0x001d35, 0xc2e7ff);
        return (Some(p.by_theme(0xc2e7ff, 0x004a77)), ink, ink);
    }
    let icon = if kind == PopupKind::File && item.selected && item.icon == Some(Icon::Star) {
        theme::color(0xffb900)
    } else if kind == PopupKind::New && matches!(item.icon, Some(Icon::FolderPlus | Icon::Upload)) {
        p.primary
    } else {
        p.secondary_text
    };
    (
        active.then_some(p.by_theme(
            if kind == PopupKind::File {
                0xf0f4f9
            } else {
                0xf1f1f1
            },
            0x1f2124,
        )),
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
    } else if kind == PopupKind::File {
        p.by_theme(0xe8edf3, 0x222326)
    } else {
        p.by_theme(0xe2e6ed, 0x242528)
    };
    let dc = layer.dc;
    fill(dc, g.panel, bg);
    if kind == PopupKind::File {
        // The upstream separator cancels the side padding. It stays clipped
        // to the scrolled body vertically and the rounded matte horizontally.
        let separator_ink = if p.high_contrast {
            p.border
        } else {
            p.by_theme(0xebeff5, 0x222326)
        };
        for (_, separator) in &g.rows {
            if let Some(separator) = separator {
                let y = g.body.y + separator - input.offset;
                if (g.body.y..g.body.bottom()).contains(&y) {
                    fill(dc, BoxPx::new(g.panel.x, y, g.panel.w, 1), separator_ink);
                }
            }
        }
    }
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
        let bold = (kind.sort_chrome() && rows.iter().any(|r| r.selected))
            .then(|| Font(paint::font(dpi, 12, 700)));
        for (i, item) in rows.iter().enumerate() {
            let r = g.row(i, input.offset);
            if kind != PopupKind::File
                && let Some(separator) = g.rows[i].1
            {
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
            let leading = item.icon.is_some() || matches!(kind, PopupKind::New | PopupKind::File);
            let inset = px(match kind {
                PopupKind::New => 14,
                PopupKind::File | PopupKind::Sort | PopupKind::Language => 12,
                PopupKind::Filter => 7,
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
            let check = kind.checkmark(item.selected);
            let trailing = if check || matches!(kind, PopupKind::Filter | PopupKind::Language) {
                px(24)
            } else {
                0
            };
            let selected_font = if kind.sort_chrome() && item.selected {
                bold.as_ref().filter(|f| !f.0.is_null())
            } else {
                None
            };
            let old_font =
                selected_font.map_or(null_mut(), |font| unsafe { SelectObject(dc, font.0) });
            text(
                dc,
                BoxPx::new(label_x, r.y, r.right() - inset - trailing - label_x, r.h),
                item.label,
                ink,
            );
            if !old_font.is_null() && old_font as isize != -1 {
                unsafe {
                    SelectObject(dc, old_font);
                }
            }
            if check {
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
fn local_hit(hwnd: HWND, mut point: POINT, g: &Geometry, offset: i32, pose: Pose) -> Option<usize> {
    if unsafe { ScreenToClient(hwnd, &mut point) } == 0 {
        return None;
    }
    let (x, y) = pose.raster_point(g, point.x, point.y)?;
    g.at(x, y, offset)
}
fn mouse_button(message: u32, w: WPARAM) -> Option<(bool, u32)> {
    match message {
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => Some((true, 1)),
        WM_LBUTTONUP => Some((false, 1)),
        WM_RBUTTONDOWN | WM_RBUTTONDBLCLK => Some((true, 2)),
        WM_RBUTTONUP => Some((false, 2)),
        WM_MBUTTONDOWN | WM_MBUTTONDBLCLK => Some((true, 3)),
        WM_MBUTTONUP => Some((false, 3)),
        WM_XBUTTONDOWN | WM_XBUTTONDBLCLK => Some((true, if w >> 16 == 2 { 5 } else { 4 })),
        WM_XBUTTONUP => Some((false, if w >> 16 == 2 { 5 } else { 4 })),
        _ => None,
    }
}

/// A closing menu is visual only. Hold its capture across the fade and
/// any mouse presses it has swallowed, so a later release cannot click the
/// Drive owner underneath the menu.
struct Closing {
    started: Instant,
    from: Pose,
    picked: Option<usize>,
    buttons: u32,
}
impl Closing {
    fn begin(started: Instant, from: Pose, picked: Option<usize>, buttons: u32) -> Self {
        Self {
            started,
            from,
            picked,
            buttons,
        }
    }

    fn button(&mut self, down: bool, button: u32) {
        let bit = 1 << button;
        if down {
            self.buttons |= bit;
        } else {
            self.buttons &= !bit;
        }
    }

    fn finished(&self, now: Instant) -> bool {
        self.buttons == 0
            && (self.from.opacity == 0 || now.saturating_duration_since(self.started) >= ENTER)
    }
}

fn still_owns_popup(owner: HWND, surface: HWND) -> bool {
    unsafe { GetForegroundWindow() == owner && IsWindow(owner) != 0 && GetCapture() == surface }
}

/// Read-only details of the actually presented layered HWND, collected only
/// by isolated native fixtures. Coordinates (except dy/offset) are the
/// final screen pose. This does not capture the screen, owner or editor.
#[derive(Clone, Copy)]
pub(super) struct PopupProof {
    owner: HWND,
    body: RECT,
    pub hwnd: HWND,
    pub panel: RECT,
    pub row_count: usize,
    pub row_height: i32,
    pub offset: i32,
    pub hot: Option<usize>,
    pub selected: Option<usize>,
    pub checkmarks: usize,
    pub opacity: u8,
    pub scale: f32,
    pub dy: i32,
    pub animated: bool,
    pub palette: Palette,
    pub pixels: Option<PopupPixels>,
}
#[derive(Clone, Copy)]
pub(super) struct PopupPixels {
    pub body: u32,
    pub hot: Option<u32>,
    pub rounded_corner_alpha: u8,
}
impl PopupPixels {
    fn settled(layer: &Layer, g: &Geometry, input: &Input, pose: Pose) -> Option<Self> {
        if pose != Pose::SHOWN {
            return None;
        }
        // The padding has no text/pictogram, and the row sample at its
        // center-right avoids the check lane, rounded edge and scrollbar.
        let (body, _) = layer.bgra_at(g.panel.x + 2, g.panel.y + g.panel.h / 2)?;
        let (_, rounded_corner_alpha) = layer.bgra_at(g.panel.x, g.panel.y)?;
        let hot = input.hot.and_then(|index| {
            let row = g.row(index, input.offset);
            let x = row.right() - (g.row_h / 5).max(3);
            let y = row.y + row.h / 2;
            g.body
                .contains(x, y)
                .then(|| layer.bgra_at(x, y).map(|(rgb, _)| rgb))
                .flatten()
        });
        Some(Self {
            body,
            hot,
            rounded_corner_alpha,
        })
    }
}
impl PopupProof {
    /// The visible portion of a row after the opening animation finishes.
    pub(super) fn row_rect(self, index: usize) -> Option<RECT> {
        if index >= self.row_count || self.opacity != 255 || self.scale != 1.0 || self.dy != 0 {
            return None;
        }
        let y = self.body.top + index as i32 * self.row_height - self.offset;
        let top = y.max(self.body.top);
        let bottom = (y + self.row_height).min(self.body.bottom);
        (top < bottom).then_some(RECT {
            top,
            bottom,
            ..self.body
        })
    }
}

thread_local! {
    static LANGUAGE_PROOF: Cell<Option<PopupProof>> = const { Cell::new(None) };
}

pub(super) fn language_proof(owner: HWND) -> Option<PopupProof> {
    LANGUAGE_PROOF.with(|state| {
        state
            .get()
            .filter(|proof| proof.owner == owner && still_owns_popup(owner, proof.hwnd))
    })
}

struct ProofScope(PopupProof);
impl ProofScope {
    fn new(
        owner: HWND,
        hwnd: HWND,
        g: &Geometry,
        rows: &[PopupRow<'_>],
        palette: Palette,
        animated: bool,
    ) -> Self {
        let body = BoxPx::new(
            g.placed.x + g.body.x - g.panel.x,
            g.placed.y + g.body.y - g.panel.y,
            g.body.w,
            g.body.h,
        );
        Self(PopupProof {
            owner,
            hwnd,
            panel: g.placed.rect(),
            body: body.rect(),
            row_count: rows.len(),
            row_height: g.row_h,
            offset: 0,
            hot: None,
            selected: rows.iter().position(|r| r.selected),
            checkmarks: rows
                .iter()
                .filter(|r| PopupKind::Language.checkmark(r.selected))
                .count(),
            opacity: 0,
            scale: 1.0,
            dy: 0,
            animated,
            palette,
            pixels: None,
        })
    }

    fn show(&self, input: &Input, pose: Pose, pixels: Option<PopupPixels>) -> PopupProof {
        let proof = PopupProof {
            offset: input.offset,
            hot: input.hot,
            opacity: pose.opacity,
            scale: pose.scale,
            dy: pose.dy,
            pixels,
            ..self.0
        };
        LANGUAGE_PROOF.with(|state| state.set(Some(proof)));
        proof
    }
}
impl Drop for ProofScope {
    fn drop(&mut self) {
        LANGUAGE_PROOF.with(|state| {
            if state.get().is_some_and(|proof| proof.hwnd == self.0.hwnd) {
                state.set(None);
            }
        });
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
    unsafe { pick_with_policy(owner, anchor, dpi, palette, kind, rows, Policy::Full, None) }
}

/// Same native popup, with the calling panel's additional motion preference.
/// The caller may disable effects but may not override Windows or HC.
pub(super) unsafe fn pick_with_policy(
    owner: HWND,
    anchor: RECT,
    dpi: u32,
    palette: Palette,
    kind: PopupKind,
    rows: &[PopupRow<'_>],
    policy: Policy,
    observer: Option<fn(HWND, PopupProof)>,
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
        if kind.fixed_width() { 12 } else { 13 },
        match kind {
            PopupKind::New => 600,
            PopupKind::Sort | PopupKind::Language => 400,
            _ => 500,
        },
    ));
    let geometry = Geometry::make(
        kind,
        rows,
        anchor,
        work_area(&anchor, owner)?,
        dpi,
        if kind.fixed_width() {
            0
        } else {
            width_for_rows(rows, &font, dpi, kind)
        },
    )?;
    let mut layer = Layer::new(
        geometry.panel.w + geometry.shadow * 2,
        geometry.panel.h + geometry.shadow * 2,
    )?;
    let signal = Signal(Cell::new(false));
    let popup = Popup::new(owner, &geometry, &layer, &signal)?;
    let surface = popup.0;
    let mut input = Input::opened(kind, rows, &geometry);
    draw(
        &mut layer, &geometry, rows, &input, kind, dpi, palette, &font,
    );
    let animated = policy == Policy::Full && !palette.high_contrast && !reduce_motion();
    let mut zoom = animated.then(|| Zoom::new(&layer)).flatten();
    let now = Instant::now();
    let mut started = animated.then_some(now);
    let mut rendered = present_pose(
        surface,
        &geometry,
        &layer,
        zoom.as_mut(),
        Pose::entering(&geometry, started, now),
    )?;
    unsafe {
        ShowWindow(surface, SW_SHOWNOACTIVATE);
        SetCapture(surface);
        if GetCapture() != surface
            || SetTimer(surface, TICK, if animated { 16 } else { 65 }, None) == 0
        {
            return None;
        }
    }
    let proof = observer
        .filter(|_| kind == PopupKind::Language || cfg!(test) && kind == PopupKind::New)
        .map(|callback| {
            (
                ProofScope::new(owner, surface, &geometry, rows, palette, animated),
                callback,
            )
        });
    let presented = |layer: &Layer, input: &Input, pose| {
        if let Some((proof, callback)) = &proof {
            let frame = proof.show(
                input,
                pose,
                PopupPixels::settled(layer, &geometry, input, pose),
            );
            callback(owner, frame);
        }
    };
    presented(&layer, &input, rendered);
    let mut message = MSG::default();
    let mut postpone = None;
    let mut quit = None;
    let mut closing: Option<Closing> = None;
    let mut held_buttons = 0u32;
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
        let tick = message.hwnd == surface && m == WM_TIMER && message.wParam == TICK;
        let button = mouse_button(m, message.wParam);

        if let Some(exit) = &mut closing {
            let now = Instant::now();
            if let Some((down, button)) = button {
                exit.button(down, button);
            // No keyboard, pointer or command handling after the closing edge.
            } else if tick {
                if !still_owns_popup(owner, surface) {
                    break None;
                }
                let pose = exit.from.exiting(&geometry, exit.started, now);
                if pose.opacity != 0 || rendered.opacity != 0 {
                    let Some(shown) = present_pose(surface, &geometry, &layer, zoom.as_mut(), pose)
                    else {
                        break None;
                    };
                    rendered = shown;
                    presented(&layer, &input, rendered);
                }
                if rendered.opacity == 0 && exit.buttons != 0 {
                    // Await the remaining complete captured click without
                    // regularly recompositing a fully transparent bitmap.
                    unsafe {
                        SetTimer(surface, TICK, 65, None);
                    }
                }
            } else if !matches!(
                m,
                WM_MOUSEMOVE
                    | WM_MOUSEWHEEL
                    | WM_MOUSEHWHEEL
                    | WM_CONTEXTMENU
                    | WM_CHAR
                    | WM_SYSCHAR
                    | WM_KEYUP
                    | WM_SYSKEYUP
                    | WM_KEYDOWN
                    | WM_SYSKEYDOWN
            ) {
                unsafe {
                    DispatchMessageW(&message);
                }
            }
            if exit.finished(now) && still_owns_popup(owner, surface) {
                break exit.picked;
            }
            continue;
        }

        let hit = || local_hit(surface, message.pt, &geometry, input.offset, rendered);
        let mut redraw = false;
        let mut outcome = Outcome::Keep;
        if let Some((down, button)) = button {
            let at = hit();
            if down {
                held_buttons |= 1 << button;
                input.down(button, at);
            } else {
                held_buttons &= !(1 << button);
                outcome = input.up(button, at, rows);
            }
        } else if m == WM_MOUSEMOVE {
            redraw = input.mouse_move(hit().filter(|&i| rows[i].enabled));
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
            (outcome, redraw) = input.keyboard(
                rows,
                &geometry,
                message.wParam as u16,
                m == WM_SYSKEYDOWN,
                message.lParam as usize & (1usize << 30) != 0,
                unsafe { GetKeyState(VK_SHIFT as i32) } < 0,
            );
        } else if tick {
            if !still_owns_popup(owner, surface) {
                break None;
            }
            if let Some(start) = started {
                let now = Instant::now();
                if now.saturating_duration_since(start) >= ENTER {
                    started = None;
                    unsafe {
                        SetTimer(surface, TICK, 65, None);
                    }
                }
                let pose = Pose::entering(&geometry, started, now);
                let Some(shown) = present_pose(surface, &geometry, &layer, zoom.as_mut(), pose)
                else {
                    break None;
                };
                rendered = shown;
                presented(&layer, &input, rendered);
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
        if outcome != Outcome::Keep {
            if !still_owns_popup(owner, surface) {
                break None;
            }
            let picked = match outcome {
                Outcome::Pick(id) => Some(id),
                _ => None,
            };
            let now = Instant::now();
            let from = if animated {
                rendered
            } else {
                Pose {
                    opacity: 0,
                    ..rendered
                }
            };
            let exit = Closing::begin(now, from, picked, held_buttons);
            if exit.finished(now) {
                break picked;
            }
            if !animated {
                // Reduced-motion dismissal hides immediately, but a held
                // click must still be swallowed before returning to Drive.
                let Some(shown) = present_pose(surface, &geometry, &layer, None, from) else {
                    break None;
                };
                rendered = shown;
                presented(&layer, &input, rendered);
            }
            closing = Some(exit);
            unsafe {
                if SetTimer(surface, TICK, 16, None) == 0 {
                    break picked;
                }
            }
            continue;
        }
        if redraw {
            draw(
                &mut layer, &geometry, rows, &input, kind, dpi, palette, &font,
            );
            let pose = Pose::entering(&geometry, started, Instant::now());
            let Some(shown) = present_pose(surface, &geometry, &layer, zoom.as_mut(), pose) else {
                break None;
            };
            rendered = shown;
            presented(&layer, &input, rendered);
        }
    };
    drop(proof);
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
                (PopupKind::Sort, 192, 32, 17),
                (PopupKind::Language, 192, 32, 17),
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
                assert_eq!(g.placed.x, if kind.align_end() { 160 - p(w) } else { 80 });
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

    #[test]
    fn sort_exact_trigger_edge_width_padding_and_selected_ink() {
        let mut selected = row(2, true, false);
        selected.selected = true;
        selected.icon = None;
        let rows = [selected, row(3, true, false)];
        let anchor = RECT {
            left: 312,
            right: 463,
            top: 180,
            bottom: 212,
        };
        let g = Geometry::make(PopupKind::Sort, &rows, anchor, work(), 96, 999).unwrap();
        assert_eq!(g.placed, BoxPx::new(271, 216, 192, 72));
        assert_eq!(g.body, g.panel.inset(4));
        assert_eq!(g.row(1, 0).y - g.row(0, 0).y, 32);
        assert_eq!(g.origin, (g.panel.right(), g.panel.y));
        let near_bottom = RECT {
            top: 742,
            bottom: 774,
            ..anchor
        };
        let g = Geometry::make(PopupKind::Sort, &rows, near_bottom, work(), 96, 0).unwrap();
        assert_eq!(g.placed.bottom(), near_bottom.top - 4);
        assert_eq!(g.origin, (g.panel.right(), g.panel.bottom()));
        assert!(g.slide > 0);
        for dark in [false, true] {
            let p = Palette::standard(dark);
            let expected = theme::mix(
                p.by_theme(0xffffff, 0x141518),
                p.by_theme(0xc2e7ff, 0x004a77),
                30,
            );
            assert_eq!(
                palette_roles(p, PopupKind::Sort, &rows[0], false),
                (
                    Some(expected),
                    p.by_theme(0x0b57d0, 0xa8c7fa),
                    p.by_theme(0x0b57d0, 0xa8c7fa)
                )
            );
            assert_ne!(
                palette_roles(p, PopupKind::Filter, &rows[0], false).0,
                Some(expected)
            );
        }
    }

    #[test]
    fn language_menu_shares_sort_chrome_but_checks_only_the_current_locale() {
        let mut rows = std::array::from_fn::<_, 11, _>(|i| row(i, true, false));
        rows[10].selected = true;
        let anchor = RECT {
            left: 312,
            right: 463,
            top: 40,
            bottom: 72,
        };
        for dpi in [96, 120, 144] {
            let sort = Geometry::make(PopupKind::Sort, &rows, anchor, work(), dpi, 0).unwrap();
            let lang =
                Geometry::make(PopupKind::Language, &rows, anchor, work(), dpi, 950).unwrap();
            assert_eq!(lang.placed, sort.placed);
            assert_eq!(lang.panel, sort.panel);
            assert_eq!(lang.body, sort.body);
            assert_eq!(
                (lang.shadow, lang.radius, lang.row_radius),
                (sort.shadow, sort.radius, sort.row_radius)
            );
            for dark in [false, true] {
                let p = Palette::standard(dark);
                for hovered in [false, true] {
                    for option in &rows {
                        assert_eq!(
                            palette_roles(p, PopupKind::Language, option, hovered),
                            palette_roles(p, PopupKind::Sort, option, hovered)
                        );
                    }
                }
            }
        }
        assert!(!PopupKind::Sort.checkmark(true));
        assert!(PopupKind::Language.checkmark(true));
        assert!(!PopupKind::Language.checkmark(false));

        let short = RECT {
            bottom: 190,
            ..work()
        };
        let geom = Geometry::make(PopupKind::Language, &rows, anchor, short, 96, 0).unwrap();
        let mut input = Input::opened(PopupKind::Language, &rows, &geom);
        assert_eq!(input.hot, Some(10));
        assert!(!input.mouse_move(None)); // Pointer is still over the owner trigger.
        assert_eq!(input.hot, Some(10));
        assert!(input.offset > 0);
        assert_eq!(geom.row(10, input.offset).bottom(), geom.body.bottom());
        assert_eq!(
            input.keyboard(&rows, &geom, VK_DOWN, false, false, false),
            (Outcome::Keep, true)
        );
        assert_eq!((input.hot, input.offset), (Some(0), 0));
        assert_eq!(
            input.keyboard(&rows, &geom, VK_UP, false, false, false),
            (Outcome::Keep, true)
        );
        assert_eq!(input.hot, Some(10));
        assert_eq!(
            input.keyboard(&rows, &geom, VK_RETURN, false, false, false),
            (Outcome::Pick(10), false)
        );
        assert_eq!(
            input.keyboard(&rows, &geom, VK_ESCAPE, false, false, false),
            (Outcome::Cancel, false)
        );
    }

    #[test]
    fn language_fixture_proof_tracks_only_laid_out_rows_and_retires_on_close() {
        let mut rows = std::array::from_fn::<_, 11, _>(|i| row(i, true, false));
        rows[0].selected = true;
        let g = Geometry::make(PopupKind::Language, &rows, RECT::default(), work(), 96, 0).unwrap();
        let owner = 1usize as HWND;
        let popup = 2usize as HWND;
        let proof = ProofScope::new(owner, popup, &g, &rows, Palette::standard(true), true);
        let input = Input::opened(PopupKind::Language, &rows, &g);
        proof.show(
            &input,
            Pose {
                opacity: 120,
                scale: 0.97,
                dy: 2,
            },
            None,
        );
        assert!(
            LANGUAGE_PROOF
                .with(Cell::get)
                .unwrap()
                .row_rect(0)
                .is_none()
        );
        proof.show(&input, Pose::SHOWN, None);
        let live = LANGUAGE_PROOF.with(Cell::get).unwrap();
        assert_eq!(
            (live.hot, live.selected, live.checkmarks),
            (Some(0), Some(0), 1)
        );
        let first = live.row_rect(0).unwrap();
        assert_eq!((first.left, first.top), (g.placed.x + 4, g.placed.y + 4));
        assert_eq!(first.bottom - first.top, 32);
        assert!(live.row_rect(rows.len()).is_none());
        drop(proof);
        assert!(LANGUAGE_PROOF.with(Cell::get).is_none());
    }

    #[test]
    fn language_layer_has_the_sort_matte_and_paints_a_real_trailing_check() {
        let mut rows = [row(0, true, false), row(1, true, false)];
        rows[0].selected = true;
        for dpi in [96, 144] {
            for dark in [false, true] {
                let palette = Palette::standard(dark);
                let g = Geometry::make(PopupKind::Language, &rows, RECT::default(), work(), dpi, 0)
                    .unwrap();
                let surface = || {
                    Layer::new(g.panel.w + g.shadow * 2, g.panel.h + g.shadow * 2)
                        .expect("bounded offscreen native surface")
                };
                let (mut lang, mut sort) = (surface(), surface());
                let f = Font(paint::font(dpi, 12, 400));
                let input = Input {
                    hot: Some(1),
                    ..Input::default()
                };
                draw(
                    &mut lang,
                    &g,
                    &rows,
                    &input,
                    PopupKind::Language,
                    dpi,
                    palette,
                    &f,
                );
                draw(
                    &mut sort,
                    &g,
                    &rows,
                    &input,
                    PopupKind::Sort,
                    dpi,
                    palette,
                    &f,
                );
                let sampled = PopupPixels::settled(&lang, &g, &input, Pose::SHOWN).unwrap();
                let baseline = PopupPixels::settled(&sort, &g, &input, Pose::SHOWN).unwrap();
                assert_eq!(sampled.body, palette.by_theme(0xffffff, 0x141518));
                assert_eq!(sampled.hot, Some(palette.by_theme(0xf1f1f1, 0x1f2124)));
                assert!(sampled.rounded_corner_alpha < 255);
                assert_eq!(
                    (sampled.body, sampled.hot, sampled.rounded_corner_alpha),
                    (baseline.body, baseline.hot, baseline.rounded_corner_alpha)
                );

                let selected = g.row(0, 0);
                let right = selected.right() - paint::px(dpi, 12);
                let left = right - paint::px(dpi, 17);
                assert!(
                    (selected.y..selected.bottom()).any(
                        |y| (left..right).any(|x| { lang.bgra_at(x, y) != sort.bgra_at(x, y) })
                    ),
                    "the check was not present in the selected pixel lane"
                );
            }
        }
    }

    #[test]
    fn file_menu_keeps_reference_width_on_long_captions_and_small_odd_dpi_work_areas() {
        let rows = [
            row(0, true, false),
            row(1, false, false),
            row(2, true, true),
        ];
        let anchor = RECT {
            left: 600,
            top: 181,
            right: 632,
            bottom: 213,
        };
        for dpi in [96, 120, 137, 144] {
            let p = |n| paint::px(dpi, n);
            let g = Geometry::make(PopupKind::File, &rows, anchor, work(), dpi, 1800).unwrap();
            assert_eq!(g.placed.w, p(208));
            assert_eq!(g.placed.right(), anchor.right);
            assert_eq!(g.placed.y, anchor.bottom + p(4));
            assert_eq!(g.row_h, p(32));
            assert_eq!(g.radius, p(22));
            assert_eq!(g.row(2, 0).y - g.row(1, 0).y, p(32) + p(9));
            let compact = RECT {
                left: 0,
                top: 0,
                right: p(118),
                bottom: p(85),
            };
            let g = Geometry::make(PopupKind::File, &rows, anchor, compact, dpi, 450).unwrap();
            assert!(g.placed.right() + p(4) <= compact.right && g.placed.x >= p(4));
            assert!(g.placed.bottom() + p(4) <= compact.bottom && g.placed.y >= p(4));
        }
    }

    #[test]
    fn file_menu_paints_group_rules_through_its_padding_not_over_the_matte() {
        for dpi in [96, 120, 144] {
            for dark in [false, true] {
                let mut options =
                    std::array::from_fn::<_, 9, _>(|i| row(i, i != 2, matches!(i, 3 | 7 | 8)));
                options[8].danger = true;
                let p = Palette::standard(dark);
                let g =
                    Geometry::make(PopupKind::File, &options, RECT::default(), work(), dpi, 999)
                        .unwrap();
                let mut layer =
                    Layer::new(g.panel.w + g.shadow * 2, g.panel.h + g.shadow * 2).unwrap();
                draw(
                    &mut layer,
                    &g,
                    &options,
                    &Input::default(),
                    PopupKind::File,
                    dpi,
                    p,
                    &Font(paint::font(dpi, 12, 500)),
                );
                let rule = p.by_theme(0xebeff5, 0x222326);
                let face = p.by_theme(0xffffff, 0x141518);
                for at in [3, 7, 8] {
                    let y = g.body.y + g.rows[at].1.unwrap();
                    for x in [g.panel.x + 2, g.body.x + g.body.w / 2, g.panel.right() - 3] {
                        assert_eq!(layer.bgra_at(x, y), Some((rule, 255)));
                        assert_eq!(layer.bgra_at(x, y + 1), Some((face, 255)));
                    }
                }
                assert!(
                    layer
                        .bgra_at(g.panel.x, g.panel.y)
                        .is_some_and(|(_, a)| a < 255)
                );
                assert_eq!(
                    palette_roles(p, PopupKind::File, &options[8], false).1,
                    p.by_theme(0xdc2626, 0xff6467)
                );
            }
        }
    }

    #[test]
    fn popup_keyboard_skips_disabled_rows_and_exit_cannot_click_through() {
        let rows = [
            row(1, true, false),
            row(2, false, false),
            row(3, true, false),
        ];
        let g = Geometry::make(PopupKind::Sort, &rows, RECT::default(), work(), 96, 0).unwrap();
        let mut input = Input::default();
        assert_eq!(
            input.keyboard(&rows, &g, VK_DOWN, false, false, false),
            (Outcome::Keep, true)
        );
        assert_eq!(input.hot, Some(0));
        assert_eq!(
            input.keyboard(&rows, &g, VK_TAB, false, false, true),
            (Outcome::Keep, true)
        );
        assert_eq!(input.hot, Some(2));
        assert_eq!(
            input.keyboard(&rows, &g, VK_RETURN, false, true, false),
            (Outcome::Keep, false)
        );
        assert_eq!(
            input.keyboard(&rows, &g, VK_RETURN, false, false, false),
            (Outcome::Pick(3), false)
        );
        assert_eq!(
            input.keyboard(&rows, &g, VK_ESCAPE, false, false, false),
            (Outcome::Cancel, false)
        );
        let t = Instant::now();
        let mut closing = Closing::begin(t, Pose::SHOWN, Some(3), 1 << 1);
        closing.button(true, 2);
        closing.button(false, 1);
        assert!(!closing.finished(t + ENTER));
        closing.button(false, 2);
        assert!(closing.finished(t + ENTER));
        assert_eq!(closing.picked, Some(3));
    }

    #[test]
    fn intermediate_menu_pose_inverts_pointer_and_exit_never_slides() {
        let rows = [
            row(1, true, false),
            row(2, true, false),
            row(3, true, false),
        ];
        let rect = RECT {
            left: 360,
            right: 410,
            top: 195,
            bottom: 227,
        };
        let g = Geometry::make(PopupKind::Sort, &rows, rect, work(), 144, 0).unwrap();
        let t = Instant::now();
        let a = Pose::entering(&g, Some(t), t);
        assert_eq!(a.scale, 0.95);
        assert_eq!(a.opacity, 0);
        assert_eq!(a.dy, -12);
        assert_eq!(a.raster_point(&g, g.body.x, g.body.y), None);
        let b = Pose::entering(&g, Some(t), t + Duration::from_millis(40));
        assert!(b.scale > 0.95 && b.scale < 1.0);
        assert!(b.opacity > 0 && b.opacity < 255);
        assert!(b.dy > -12 && b.dy < 0);
        let r = g.row(2, 0);
        let forward = |n: i32, origin: i32| {
            (origin as f32 + (n as f32 + 0.5 - origin as f32) * b.scale).floor() as i32
        };
        let (x, y) = b
            .raster_point(
                &g,
                forward(r.x + r.w / 2, g.origin.0),
                forward(r.y + 2, g.origin.1),
            )
            .unwrap();
        assert_eq!(g.at(x, y, 0), Some(2));
        assert_eq!(Pose::entering(&g, Some(t), t + ENTER), Pose::SHOWN);
        let c = b.exiting(&g, t, t + Duration::from_millis(50));
        assert!(c.opacity < b.opacity && c.opacity > 0);
        assert!(c.scale < b.scale && c.scale > 0.95);
        assert_eq!(c.dy, b.dy);
        assert_eq!(
            b.exiting(&g, t, t + ENTER),
            Pose {
                dy: b.dy,
                opacity: 0,
                scale: 0.95
            }
        );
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
    fn sort_intermediate_bgra_lands_on_a_real_layered_window_without_desktop_reads() {
        let mut selected = row(12, true, false);
        selected.icon = None;
        selected.selected = true;
        let rows = [selected, row(13, true, false), row(14, true, false)];
        let anchor = RECT {
            left: 260,
            right: 390,
            top: 180,
            bottom: 212,
        };
        let g = Geometry::make(PopupKind::Sort, &rows, anchor, work(), 96, 0).unwrap();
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
        let owner = Popup(owner, PhantomData::<&Signal>);
        let signal = Signal(Cell::new(false));
        let mut source = Layer::new(g.panel.w + g.shadow * 2, g.panel.h + g.shadow * 2).unwrap();
        let palette = Palette::standard(true);
        let font = Font(paint::font(96, 12, 400));
        draw(
            &mut source,
            &g,
            &rows,
            &Input::default(),
            PopupKind::Sort,
            96,
            palette,
            &font,
        );
        let popup = Popup::new(owner.0, &g, &source, &signal).unwrap();
        let mut zoom = Zoom::new(&source).unwrap();
        let t = Instant::now();
        let mut pose = Pose::entering(&g, Some(t), t + Duration::from_millis(24));
        assert!(pose.opacity > 0 && pose.opacity < 255 && pose.scale < 1.0);
        pose = present_pose(popup.0, &g, &source, Some(&mut zoom), pose).unwrap();
        assert!(pose.scale < 1.0);
        let mut bounds = RECT::default();
        assert_ne!(unsafe { GetWindowRect(popup.0, &mut bounds) }, 0);
        assert_eq!(bounds.top, g.placed.y - g.shadow + pose.dy);
        let focus = unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus() };
        assert_ne!(focus, popup.0);
        let from_bgra = |layer: &Layer, x: i32, y: i32| {
            let px = unsafe {
                std::slice::from_raw_parts(layer.pixels.add(((y * layer.w + x) * 4) as usize), 4)
            };
            [px[0], px[1], px[2], px[3]]
        };
        let plain = from_bgra(&source, g.panel.x + 1, g.panel.y + g.panel.h / 2);
        let inset = from_bgra(&zoom.layer, g.panel.x + 1, g.panel.y + g.panel.h / 2);
        assert_eq!(plain[3], 255);
        assert!(inset[3] < 255); // shape has shrunk inward, not just moved/faded
        assert!(inset[..3].iter().all(|c| *c <= inset[3]));
        let selected_row = g.row(0, 0);
        let tint = theme::mix(
            palette.by_theme(0xffffff, 0x141518),
            palette.by_theme(0xc2e7ff, 0x004a77),
            30,
        );
        let right = from_bgra(
            &source,
            selected_row.right() - 22,
            selected_row.y + selected_row.h / 2,
        );
        // The selected Sort row has its accent fill, not a duplicate right-side Check.
        assert_eq!(
            right,
            [(tint >> 16) as u8, (tint >> 8) as u8, tint as u8, 255]
        );
        let exit = pose.exiting(&g, t, t + Duration::from_millis(55));
        assert_eq!(exit.dy, pose.dy);
        assert!(exit.opacity < pose.opacity);
        assert!(present_pose(popup.0, &g, &source, Some(&mut zoom), exit).is_some());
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
