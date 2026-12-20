//! Full-client Win32 preview projected from FilePreviewModal.tsx at upstream
//! 4b381a309d4921ea194fd48a2f25a483f0f2984c. No web, shell, or file access.
#![allow(unsafe_op_in_unsafe_fn)]

use crate::{
    dialog_backdrop::Backdrop,
    icons::{self, Icon},
    paint::{Rect, font, px},
    state::{Language, Preview},
    theme::{Palette, color, wide},
};
use re_teledrive::native_session::Thumbnail;
use std::{
    cell::RefCell,
    mem::size_of,
    ptr::{null, null_mut},
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        LibraryLoader::GetModuleHandleW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::{
        Controls::{EM_GETFIRSTVISIBLELINE, EM_GETSEL, EM_LINESCROLL, EM_SETMARGINS, EM_SETSEL},
        Input::KeyboardAndMouse::{
            EnableWindow, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_CONTROL,
            VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB,
        },
        WindowsAndMessaging::*,
    },
};

pub(super) type PreviewObserver = unsafe fn(HWND, HWND, HWND);

#[derive(Clone, Copy, Default)]
pub(super) struct Capabilities {
    pub download: bool,
    pub motion: bool,
}

#[derive(Clone, Copy, Default, Debug, Eq, PartialEq)]
pub(super) enum Exit {
    #[default]
    Closed,
    Download,
}

pub(super) const CLASS: &str = "RETeleDriveNative.FilePreview";
const TIMER: usize = 3931;
const FADE: Duration = Duration::from_millis(150);
const MAX_TEXT: usize = 256 * 1024;
const MAX_BITMAP_PIXELS: usize = 12_000_000;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Kind {
    Source,
    Extract,
    Raster,
    Metadata,
}

struct Model {
    name: String,
    mime: String,
    bytes: Option<u64>,
    source: Option<String>,
    truncated: bool,
    badge: String,
    kind: Kind,
    reason: Reason,
}

#[derive(Clone, Copy)]
enum Reason {
    Unavailable,
    Encrypted,
    TooLarge,
    Unreadable,
}
impl Reason {
    fn label(self, l: Language) -> &'static str {
        match self {
            Self::Unavailable => l.text(
                "A native preview is not available for this format.",
                "Для этого формата нет нативного предпросмотра.",
            ),
            Self::Encrypted => l.text(
                "This encrypted file cannot be previewed here.",
                "Этот зашифрованный файл нельзя просмотреть здесь.",
            ),
            Self::TooLarge => l.text(
                "This file exceeds the safe preview limit.",
                "Файл превышает лимит безопасного предпросмотра.",
            ),
            Self::Unreadable => l.text(
                "This file could not be read safely.",
                "Не удалось безопасно прочитать этот файл.",
            ),
        }
    }
}

fn inert(raw: &str, max: usize, multiline: bool) -> (String, bool) {
    let mut boundary = raw.len().min(max);
    while !raw.is_char_boundary(boundary) {
        boundary -= 1;
    }
    let partial = boundary != raw.len();
    let text = raw[..boundary]
        .chars()
        .map(|c| match c {
            '\t' | '\n' | '\r' if multiline => c,
            c if c.is_control()
                || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') =>
            {
                '�'
            }
            c => c,
        })
        .collect();
    (text, partial)
}

impl Model {
    fn new(item: &Preview, has_raster: bool) -> Self {
        let v = &item.content;
        let raw_kind = v["kind"].as_str().unwrap_or("");
        let (name, _) = inert(&item.name, 1024, false);
        let (mime, _) = inert(v["mime"].as_str().unwrap_or_default(), 96, false);
        let reason = match v["reason"].as_str() {
            Some("encrypted") => Reason::Encrypted,
            Some("document exceeds the preview limit") => Reason::TooLarge,
            Some("document could not be previewed safely") => Reason::Unreadable,
            _ => Reason::Unavailable,
        };
        let (source, local_limit) = match raw_kind {
            "text" | "documentText" => match v["text"].as_str() {
                Some(raw) => {
                    let (text, partial) = inert(raw, MAX_TEXT, true);
                    (Some(text), partial)
                }
                None => (None, false),
            },
            _ => (None, false),
        };
        let kind = if source.is_some() {
            if raw_kind == "text" {
                Kind::Source
            } else {
                Kind::Extract
            }
        } else if has_raster && !matches!(reason, Reason::Encrypted) {
            Kind::Raster
        } else {
            Kind::Metadata
        };
        let badge = name
            .rsplit_once('.')
            .map(|(_, ext)| ext)
            .filter(|ext| {
                (1..=12).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
            })
            .unwrap_or_default()
            .to_ascii_uppercase();
        Self {
            name,
            mime,
            bytes: v["size"].as_u64(),
            source,
            truncated: local_limit || v["truncated"].as_bool() == Some(true),
            badge,
            kind,
            reason,
        }
    }

    fn icon(&self) -> Icon {
        match self.kind {
            Kind::Source
                if matches!(
                    self.badge.as_str(),
                    "RS" | "JS" | "TS" | "PY" | "JSON" | "HTML" | "CSS" | "XML"
                ) =>
            {
                Icon::FileCode
            }
            Kind::Source | Kind::Extract => Icon::FileText,
            Kind::Raster => Icon::FileImage,
            Kind::Metadata if self.mime.starts_with("video/") => Icon::FileVideo,
            Kind::Metadata if self.mime.starts_with("audio/") => Icon::FileAudio,
            Kind::Metadata if self.mime.starts_with("image/") => Icon::FileImage,
            _ => Icon::File,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Control {
    Wrap,
    Font,
    Copy,
    Format,
    Info,
    Download,
    FallbackDownload,
    Close,
    ZoomOut,
    Fit,
    ZoomIn,
    Rotate,
    Grid,
}

#[derive(Clone, Copy, Debug)]
struct Target {
    action: Control,
    rect: Rect,
}
struct Layout {
    client: Rect,
    bar: Rect,
    name: Rect,
    file_icon: Rect,
    badge: Option<Rect>,
    body: Rect,
    editor: Rect,
    status: Option<Rect>,
    image: Rect,
    details: Option<Rect>,
    fallback: Rect,
    targets: Vec<Target>,
}
impl Layout {
    fn new(
        client: Rect,
        dpi: u32,
        kind: Kind,
        badge: bool,
        caps: Capabilities,
        format: bool,
        details: bool,
    ) -> Self {
        let p = |n| px(dpi, n);
        let bar = Rect::new(0, 0, client.w, p(44).min(client.h));
        let text = matches!(kind, Kind::Source | Kind::Extract);
        let status = text.then(|| {
            Rect::new(
                0,
                (client.h - p(26)).max(bar.h),
                client.w,
                p(26).min((client.h - bar.h).max(0)),
            )
        });
        let end = status.map_or(client.h, |rect| rect.y);
        let body = Rect::new(0, bar.bottom(), client.w, (end - bar.bottom()).max(0));
        let editor = body.inset(p(14), p(9));
        let mut x = client.w - p(12);
        let mut targets = Vec::new();
        let mut append_right = |action, w| {
            x -= p(w);
            if x >= p(40) {
                targets.push(Target {
                    action,
                    rect: Rect::new(x, (bar.h - p(28)) / 2, p(w), p(28)),
                });
            }
            x -= p(4);
        };
        append_right(Control::Close, 32);
        if caps.download {
            append_right(Control::Download, 32);
        }
        if kind == Kind::Raster {
            append_right(Control::Info, 32);
        }
        if text {
            append_right(Control::Copy, 32);
            append_right(Control::Font, 44);
            append_right(Control::Wrap, 32);
            if format {
                append_right(Control::Format, 32);
            }
        }
        targets.reverse();
        let file_icon = Rect::new(p(16), 0, p(23), bar.h);
        let badge = (badge && x - file_icon.right() >= p(138))
            .then(|| Rect::new(x - p(56), p(13), p(52), p(18)));
        let name = Rect::new(
            file_icon.right() + p(5),
            0,
            (badge.map_or(x, |r| r.x - p(8)) - (file_icon.right() + p(5))).max(0),
            bar.h,
        );
        let detail_w = if kind == Kind::Raster && details {
            p(288).min(client.w / 2)
        } else {
            0
        };
        let details =
            (detail_w > 0).then(|| Rect::new(body.right() - detail_w, body.y, detail_w, body.h));
        let mut image = Rect::new(body.x, body.y, body.w - detail_w, body.h);
        if kind == Kind::Raster {
            let btnw = p(29);
            let group_w = btnw * 5 + p(22);
            let image_toolbar = Rect::new(
                image.x + (image.w - group_w) / 2,
                image.bottom() - p(44),
                group_w,
                p(31),
            );
            if image.w >= group_w + p(16) && image.h >= p(72) {
                for (i, action) in [
                    Control::ZoomOut,
                    Control::Fit,
                    Control::ZoomIn,
                    Control::Rotate,
                    Control::Grid,
                ]
                .into_iter()
                .enumerate()
                {
                    targets.push(Target {
                        action,
                        rect: Rect::new(
                            image_toolbar.x + p(11) + i as i32 * btnw,
                            image_toolbar.y,
                            btnw,
                            image_toolbar.h,
                        ),
                    });
                }
                image.h -= p(48);
            }
        }
        let fw = p(430).min((body.w - p(32)).max(0));
        let fh = p(225).min((body.h - p(24)).max(0));
        let fallback = Rect::new(
            body.x + (body.w - fw) / 2,
            body.y + (body.h - fh) / 2,
            fw,
            fh,
        );
        if kind == Kind::Metadata && caps.download && fallback.h >= p(218) && fallback.w >= p(190) {
            targets.push(Target {
                action: Control::FallbackDownload,
                rect: Rect::new(
                    fallback.x + (fallback.w - p(134)) / 2,
                    fallback.bottom() - p(43),
                    p(134),
                    p(30),
                ),
            });
        }
        Self {
            client,
            bar,
            name,
            file_icon,
            badge,
            body,
            editor,
            status,
            image,
            details,
            fallback,
            targets,
        }
    }

    fn hit(&self, x: i32, y: i32) -> Option<Control> {
        self.targets
            .iter()
            .find(|t| t.rect.contains(x, y))
            .map(|t| t.action)
    }
}

#[derive(Clone, Copy)]
struct Ink {
    bg: u32,
    top: u32,
    border: u32,
    text: u32,
    muted: u32,
    hover: u32,
    badge: u32,
    card: u32,
}
impl Ink {
    fn new(p: Palette) -> Self {
        if p.high_contrast {
            return Self {
                bg: p.background,
                top: p.surface,
                border: p.border,
                text: p.text,
                muted: p.secondary_text,
                hover: p.secondary,
                badge: p.secondary,
                card: p.surface,
            };
        }
        if p.dark {
            Self {
                bg: color(0),
                top: color(0x0a0a0a),
                border: color(0x151515),
                text: color(0xe3e3e3),
                muted: color(0x8e918f),
                hover: color(0x1f2124),
                badge: color(0x161719),
                card: color(0x111214),
            }
        } else {
            Self {
                bg: color(0xf8fafd),
                top: color(0xffffff),
                border: color(0xe0e2e7),
                text: color(0x1f1f1f),
                muted: color(0x444746),
                hover: color(0xf0f4f9),
                badge: color(0xf0f4f9),
                card: color(0xffffff),
            }
        }
    }
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u8,
    w: i32,
    h: i32,
}
impl Dib {
    unsafe fn new(w: i32, h: i32) -> Option<Self> {
        if w < 1 || h < 1 || (w as usize).checked_mul(h as usize)? > MAX_BITMAP_PIXELS {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if dc.is_null() {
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
        let mut bits = null_mut();
        let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bitmap.is_null() || bits.is_null() {
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            return None;
        }
        let old = SelectObject(dc, bitmap);
        if old.is_null() || old as isize == -1 {
            DeleteObject(bitmap);
            DeleteDC(dc);
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            old,
            bits: bits.cast(),
            w,
            h,
        })
    }
    unsafe fn alpha(&self, dst: HDC, r: Rect, alpha: u8, source_alpha: bool) -> bool {
        GdiAlphaBlend(
            dst,
            r.x,
            r.y,
            r.w,
            r.h,
            self.dc,
            0,
            0,
            self.w,
            self.h,
            BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: if source_alpha { AC_SRC_ALPHA as u8 } else { 0 },
            },
        ) != 0
    }
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn valid_raster(t: &Thumbnail) -> bool {
    t.width > 0
        && t.width <= 128
        && t.height > 0
        && t.height <= 128
        && t.bgra.len() == t.width as usize * t.height as usize * 4
        && t.bgra
            .chunks_exact(4)
            .all(|px| px[0] <= px[3] && px[1] <= px[3] && px[2] <= px[3])
}
fn rotated(t: &Thumbnail, turn: u8) -> Option<(i32, i32, Vec<u8>)> {
    if !valid_raster(t) {
        return None;
    }
    let (sw, sh) = (t.width as usize, t.height as usize);
    let turn = turn % 4;
    let (w, h) = if turn % 2 == 0 { (sw, sh) } else { (sh, sw) };
    let mut out = vec![0; w * h * 4];
    for y in 0..sh {
        for x in 0..sw {
            let (xx, yy) = match turn {
                0 => (x, y),
                1 => (sh - 1 - y, x),
                2 => (sw - 1 - x, sh - 1 - y),
                _ => (y, sw - 1 - x),
            };
            let a = (y * sw + x) * 4;
            let b = (yy * w + xx) * 4;
            out[b..b + 4].copy_from_slice(&t.bgra[a..a + 4]);
        }
    }
    Some((w as i32, h as i32, out))
}
unsafe fn raster_dib(t: &Thumbnail, turn: u8) -> Option<Dib> {
    let (w, h, bgra) = rotated(t, turn)?;
    let dib = Dib::new(w, h)?;
    std::ptr::copy_nonoverlapping(bgra.as_ptr(), dib.bits, bgra.len());
    Some(dib)
}
fn placement(slot: Rect, w: i32, h: i32, zoom: u16, pan: (i32, i32)) -> Rect {
    let fit = (f64::from(slot.w.max(1)) / f64::from(w.max(1)))
        .min(f64::from(slot.h.max(1)) / f64::from(h.max(1)));
    let out_w = (f64::from(w) * fit * f64::from(zoom) / 100.)
        .round()
        .max(1.) as i32;
    let out_h = (f64::from(h) * fit * f64::from(zoom) / 100.)
        .round()
        .max(1.) as i32;
    let dx = (out_w - slot.w).max(0) / 2;
    let dy = (out_h - slot.h).max(0) / 2;
    Rect::new(
        slot.x + (slot.w - out_w) / 2 + pan.0.clamp(-dx, dx),
        slot.y + (slot.h - out_h) / 2 + pan.1.clamp(-dy, dy),
        out_w,
        out_h,
    )
}
fn alpha(start: Instant, now: Instant) -> u8 {
    (now.saturating_duration_since(start).as_secs_f64() / FADE.as_secs_f64() * 255.)
        .round()
        .clamp(0., 255.) as u8
}
unsafe fn source_font(dpi: u32, dip: i32) -> HFONT {
    let mut face = LOGFONTW {
        lfHeight: -px(dpi, dip),
        lfWeight: 400,
        lfCharSet: DEFAULT_CHARSET,
        lfQuality: ANTIALIASED_QUALITY,
        lfPitchAndFamily: FIXED_PITCH | FF_MODERN,
        ..Default::default()
    };
    for (to, from) in face.lfFaceName.iter_mut().zip("Consolas".encode_utf16()) {
        *to = from;
    }
    CreateFontIndirectW(&face)
}

fn zoom_pan(slot: Rect, bitmap: &Dib, zoom: u16, pan: (i32, i32)) -> (i32, i32) {
    let scaled = placement(slot, bitmap.w, bitmap.h, zoom, (0, 0));
    let x = (scaled.w - slot.w).max(0) / 2;
    let y = (scaled.h - slot.h).max(0) / 2;
    (pan.0.clamp(-x, x), pan.1.clamp(-y, y))
}

fn crlf(value: &str) -> String {
    value
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

struct Dialog<'a> {
    model: Model,
    raster: Option<&'a Thumbnail>,
    bitmap: Option<Dib>,
    backdrop: Option<Backdrop>,
    fade_dib: Option<Dib>,
    since: Option<Instant>,
    caps: Capabilities,
    language: Language,
    colors: Palette,
    ink: Ink,
    dpi: u32,
    brush: HBRUSH,
    fonts: [HFONT; 4],
    layout: Layout,
    edit: HWND,
    wrap: bool,
    text_dip: i32,
    format: bool,
    copied: Option<Instant>,
    focus: Option<usize>,
    hover: Option<Control>,
    press: Option<Control>,
    zoom: u16,
    turn: u8,
    grid: bool,
    details: bool,
    pan: (i32, i32),
    drag: Option<(i32, i32)>,
    done: bool,
    result: Exit,
}
impl Drop for Dialog<'_> {
    fn drop(&mut self) {
        unsafe {
            if !self.brush.is_null() {
                DeleteObject(self.brush);
            }
            for font in self.fonts {
                if !font.is_null() {
                    DeleteObject(font);
                }
            }
        }
    }
}
impl Dialog<'_> {
    unsafe fn size_for_dpi(&mut self, h: HWND, dpi: u32) {
        if dpi == self.dpi || !(72..=768).contains(&dpi) {
            return;
        }
        self.dpi = dpi;
        let fonts = [
            font(dpi, 13, 600),
            font(dpi, 11, 500),
            font(dpi, 16, 600),
            source_font(dpi, self.text_dip),
        ];
        if !self.edit.is_null() {
            SendMessageW(self.edit, WM_SETFONT, fonts[3] as usize, 0);
            let margin = px(dpi, 3).max(1) as isize;
            SendMessageW(
                self.edit,
                EM_SETMARGINS,
                (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
                margin | (margin << 16),
            );
        }
        for old in std::mem::replace(&mut self.fonts, fonts) {
            if !old.is_null() {
                DeleteObject(old);
            }
        }
        self.set_layout(h);
        self.settle(h);
    }
    unsafe fn set_layout(&mut self, h: HWND) {
        let mut r = RECT::default();
        if GetClientRect(h, &mut r) == 0 {
            return;
        }
        self.layout = Layout::new(
            Rect::from_win(r),
            self.dpi,
            self.model.kind,
            !self.model.badge.is_empty(),
            self.caps,
            self.format,
            self.details,
        );
        if !self.edit.is_null() {
            let r = self.layout.editor;
            SetWindowPos(
                self.edit,
                null_mut(),
                r.x,
                r.y,
                r.w,
                r.h,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
        }
    }
    unsafe fn native_text(&mut self, h: HWND) -> bool {
        let Some(text) = self.model.source.as_deref() else {
            return true;
        };
        let mut start = 0u32;
        let mut end = 0u32;
        let mut row = 0;
        let focus = GetFocus() == self.edit && !self.edit.is_null();
        if !self.edit.is_null() {
            SendMessageW(
                self.edit,
                EM_GETSEL,
                &mut start as *mut u32 as usize,
                &mut end as *mut u32 as isize,
            );
            row = SendMessageW(self.edit, EM_GETFIRSTVISIBLELINE, 0, 0);
            let old = self.edit;
            self.edit = null_mut();
            DestroyWindow(old);
        }
        let r = self.layout.editor;
        let text = wide(&crlf(text));
        let edit = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            text.as_ptr(),
            WS_CHILD
                | WS_TABSTOP
                | WS_VSCROLL
                | ES_MULTILINE as u32
                | ES_READONLY as u32
                | ES_AUTOVSCROLL as u32
                | if self.wrap {
                    0
                } else {
                    WS_HSCROLL | ES_AUTOHSCROLL as u32
                },
            r.x,
            r.y,
            r.w,
            r.h,
            h,
            null_mut(),
            GetModuleHandleW(null()),
            null(),
        );
        if edit.is_null() {
            return false;
        }
        self.edit = edit;
        SendMessageW(edit, WM_SETFONT, self.fonts[3] as usize, 0);
        let margin = px(self.dpi, 3).max(1) as isize;
        SendMessageW(
            edit,
            EM_SETMARGINS,
            (EC_LEFTMARGIN | EC_RIGHTMARGIN) as usize,
            margin | (margin << 16),
        );
        SendMessageW(edit, EM_SETSEL, start as usize, end as isize);
        SendMessageW(edit, EM_LINESCROLL, 0, row);
        if self.since.is_none() {
            ShowWindow(edit, SW_SHOWNOACTIVATE);
        }
        if focus {
            SetFocus(edit);
        }
        true
    }
    unsafe fn settle(&mut self, h: HWND) {
        self.since = None;
        self.backdrop = None;
        self.fade_dib = None;
        if !self.edit.is_null() {
            ShowWindow(self.edit, SW_SHOWNOACTIVATE);
        }
        InvalidateRect(h, null(), 0);
    }
    unsafe fn apply(&mut self, h: HWND, action: Control) {
        match action {
            Control::Close => self.done = true,
            Control::Download | Control::FallbackDownload if self.caps.download => {
                self.result = Exit::Download;
                self.done = true;
            }
            Control::Wrap => {
                self.wrap = !self.wrap;
                if !self.native_text(h) {
                    self.done = true;
                }
            }
            Control::Font => {
                self.text_dip = match self.text_dip {
                    12 => 13,
                    13 => 15,
                    15 => 16,
                    _ => 12,
                };
                let f = source_font(self.dpi, self.text_dip);
                if !f.is_null() {
                    if !self.edit.is_null() {
                        SendMessageW(self.edit, WM_SETFONT, f as usize, 1);
                    }
                    let old = std::mem::replace(&mut self.fonts[3], f);
                    if !old.is_null() {
                        DeleteObject(old);
                    }
                }
            }
            Control::Copy => {
                if let Some(text) = self.model.source.as_deref() {
                    if copy_text(h, &crlf(text)) {
                        self.copied = Some(Instant::now());
                        SetTimer(h, TIMER, 40, None);
                    }
                }
            }
            Control::Format if self.format => {
                if let Some(value) = self
                    .model
                    .source
                    .as_deref()
                    .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok())
                    .and_then(|v| serde_json::to_string_pretty(&v).ok())
                    .filter(|s| s.len() <= MAX_TEXT)
                {
                    self.model.source = Some(value);
                    if !self.native_text(h) {
                        self.done = true;
                    }
                }
            }
            Control::Info => {
                self.details = !self.details;
                self.set_layout(h);
            }
            Control::ZoomOut => self.zoom = self.zoom.saturating_sub(25).max(50),
            Control::ZoomIn => self.zoom = self.zoom.saturating_add(25).min(400),
            Control::Fit => {
                self.zoom = 100;
                self.pan = (0, 0);
            }
            Control::Rotate => {
                let next = (self.turn + 1) % 4;
                if let Some(bitmap) = self.raster.and_then(|t| raster_dib(t, next)) {
                    self.turn = next;
                    self.bitmap = Some(bitmap);
                    self.pan = (0, 0);
                }
            }
            Control::Grid => self.grid = !self.grid,
            _ => {}
        }
        if !self.done {
            InvalidateRect(h, null(), 0);
        }
    }
}

unsafe fn copy_text(h: HWND, text: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let wide = wide(text);
    let size = wide.len() * size_of::<u16>();
    let mem = GlobalAlloc(GMEM_MOVEABLE, size);
    if mem.is_null() {
        return false;
    }
    let p = GlobalLock(mem).cast::<u16>();
    if p.is_null() {
        GlobalFree(mem);
        return false;
    }
    std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
    GlobalUnlock(mem);
    if OpenClipboard(h) == 0 {
        GlobalFree(mem);
        return false;
    }
    let ok = EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, mem).is_null();
    CloseClipboard();
    if !ok {
        GlobalFree(mem);
    }
    ok
}

unsafe fn fill(dc: HDC, r: Rect, c: u32) {
    let brush = CreateSolidBrush(c);
    if !brush.is_null() {
        FillRect(dc, &r.win(), brush);
        DeleteObject(brush);
    }
}
unsafe fn text(dc: HDC, r: Rect, f: HFONT, c: u32, s: &str, flags: u32) {
    if r.w < 1 || r.h < 1 || s.is_empty() {
        return;
    }
    let old = if f.is_null() {
        null_mut()
    } else {
        SelectObject(dc, f)
    };
    let text = wide(s);
    SetBkMode(dc, TRANSPARENT as i32);
    SetTextColor(dc, c);
    let mut r = r.win();
    DrawTextW(
        dc,
        text.as_ptr(),
        text.len().saturating_sub(1) as i32,
        &mut r,
        flags | DT_NOPREFIX,
    );
    if !old.is_null() {
        SelectObject(dc, old);
    }
}
const SINGLE: u32 = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
fn size_text(size: Option<u64>) -> String {
    let Some(size) = size else {
        return "—".to_owned();
    };
    if size < 1024 {
        format!("{size} B")
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.)
    } else {
        format!("{:.1} MB", size as f64 / (1024. * 1024.))
    }
}
unsafe fn paint(dc: HDC, a: &Dialog<'_>, editor_ghost: bool) -> bool {
    let saved = SaveDC(dc);
    if saved == 0 {
        return false;
    }
    let l = &a.layout;
    let p = |n| px(a.dpi, n);
    let ink = a.ink;
    let tr = a.language;
    fill(dc, l.client, ink.bg);
    fill(dc, l.bar, ink.top);
    fill(dc, Rect::new(0, l.bar.bottom() - 1, l.bar.w, 1), ink.border);
    icons::draw(dc, a.model.icon(), l.file_icon.win(), 19, a.dpi, ink.muted);
    text(dc, l.name, a.fonts[0], ink.text, &a.model.name, SINGLE);
    if let Some(r) = l.badge {
        crate::native_aa::rounded_box(dc, r.win(), p(5), ink.badge, Some(ink.border));
        text(
            dc,
            r,
            a.fonts[1],
            ink.muted,
            &a.model.badge,
            SINGLE | DT_CENTER,
        );
    }
    if let Some(status) = l.status {
        fill(dc, status, ink.top);
        fill(dc, Rect::new(0, status.y, status.w, 1), ink.border);
        let lines = a
            .model
            .source
            .as_deref()
            .map_or(0, |s| 1 + s.bytes().filter(|&b| b == b'\n').count());
        let info = format!(
            "{lines} {}    {}    {} px    Unicode{}",
            tr.text("lines", "строк"),
            if a.wrap {
                tr.text("Wrap on", "Перенос включён")
            } else {
                tr.text("Wrap off", "Перенос выключен")
            },
            a.text_dip,
            if a.model.truncated {
                tr.text("    Preview truncated", "    Предпросмотр сокращён")
            } else if a.model.kind == Kind::Extract {
                tr.text("    Text extraction", "    Извлечённый текст")
            } else {
                ""
            }
        );
        text(
            dc,
            status.inset(p(14), 0),
            a.fonts[1],
            ink.muted,
            &info,
            SINGLE,
        );
        if editor_ghost {
            let ghost = a.model.source.as_deref().unwrap_or("");
            let end = ghost
                .char_indices()
                .nth(2048)
                .map_or(ghost.len(), |(n, _)| n);
            text(
                dc,
                l.editor.inset(p(3), 0),
                a.fonts[3],
                ink.text,
                &ghost[..end],
                if a.wrap {
                    DT_WORDBREAK | DT_EDITCONTROL
                } else {
                    DT_EDITCONTROL
                },
            );
        }
    } else if a.model.kind == Kind::Metadata {
        let card = l.fallback;
        crate::native_aa::rounded_box(dc, card.win(), p(24), ink.card, Some(ink.border));
        let tile = Rect::new(card.x + (card.w - p(62)) / 2, card.y + p(27), p(62), p(62));
        crate::native_aa::rounded_box(dc, tile.win(), p(15), ink.badge, None);
        icons::draw(dc, a.model.icon(), tile.win(), 29, a.dpi, ink.muted);
        text(
            dc,
            Rect::new(
                card.x + p(14),
                tile.bottom() + p(11),
                (card.w - p(28)).max(0),
                p(24),
            ),
            a.fonts[2],
            ink.text,
            &a.model.name,
            SINGLE | DT_CENTER,
        );
        let meta = if a.model.badge.is_empty() {
            size_text(a.model.bytes)
        } else {
            format!("{}   {}", a.model.badge, size_text(a.model.bytes))
        };
        text(
            dc,
            Rect::new(
                card.x + p(14),
                card.y + p(130),
                (card.w - p(28)).max(0),
                p(22),
            ),
            a.fonts[1],
            ink.muted,
            &meta,
            SINGLE | DT_CENTER,
        );
        text(
            dc,
            Rect::new(
                card.x + p(18),
                card.y + p(159),
                (card.w - p(36)).max(0),
                (card.h - p(170)).max(0),
            ),
            a.fonts[0],
            ink.muted,
            a.model.reason.label(tr),
            DT_WORDBREAK | DT_CENTER,
        );
    } else if let Some(bitmap) = a.bitmap.as_ref() {
        let clipping = SaveDC(dc);
        if clipping != 0
            && IntersectClipRect(dc, l.image.x, l.image.y, l.image.right(), l.image.bottom())
                != ERROR as i32
        {
            if a.grid && !a.colors.high_contrast {
                let brush = CreateSolidBrush(ink.border);
                let step = p(15)
                    .max(
                        ((f64::from(l.image.w) * f64::from(l.image.h)) / 12_000.0)
                            .sqrt()
                            .ceil() as i32,
                    )
                    .max(1);
                if !brush.is_null() {
                    let r = RECT {
                        left: 0,
                        top: 0,
                        right: 1,
                        bottom: 1,
                    };
                    for y in (l.image.y + p(9)..l.image.bottom()).step_by(step as usize) {
                        for x in (l.image.x + p(9)..l.image.right()).step_by(step as usize) {
                            let point = RECT {
                                left: x,
                                top: y,
                                right: x + r.right,
                                bottom: y + r.bottom,
                            };
                            FillRect(dc, &point, brush);
                        }
                    }
                    DeleteObject(brush);
                }
            }
            let slot = l.image.inset(p(18), p(18));
            bitmap.alpha(
                dc,
                placement(slot, bitmap.w, bitmap.h, a.zoom, a.pan),
                255,
                true,
            );
        }
        if clipping != 0 {
            RestoreDC(dc, clipping);
        }
        if let Some(d) = l.details {
            fill(dc, d, ink.top);
            fill(dc, Rect::new(d.x, d.y, 1, d.h), ink.border);
            let line = |index| {
                Rect::new(
                    d.x + p(15),
                    d.y + p(12 + index * 26),
                    (d.w - p(30)).max(0),
                    p(24),
                )
            };
            text(
                dc,
                line(0),
                a.fonts[0],
                ink.text,
                tr.text("Details", "Сведения"),
                SINGLE,
            );
            text(dc, line(1), a.fonts[0], ink.muted, &a.model.name, SINGLE);
            text(dc, line(2), a.fonts[0], ink.muted, &a.model.mime, SINGLE);
            text(
                dc,
                line(3),
                a.fonts[0],
                ink.muted,
                &size_text(a.model.bytes),
                SINGLE,
            );
            text(
                dc,
                line(4),
                a.fonts[1],
                ink.muted,
                &format!(
                    "{}: {} × {}",
                    tr.text("Preview pixels", "Пиксели эскиза"),
                    bitmap.w,
                    bitmap.h
                ),
                SINGLE,
            );
        }
        text(
            dc,
            Rect::new(l.body.x + p(12), l.body.bottom() - p(24), p(140), p(20)),
            a.fonts[1],
            ink.muted,
            tr.text("Low-resolution preview", "Эскиз низкого разрешения"),
            SINGLE,
        );
    }
    for (n, t) in l.targets.iter().enumerate() {
        let on = matches!(t.action, Control::Wrap) && a.wrap
            || matches!(t.action, Control::Info) && a.details
            || matches!(t.action, Control::Grid) && a.grid;
        let hover = a.hover == Some(t.action);
        if on || hover || a.focus == Some(n) {
            crate::native_aa::rounded_box(dc, t.rect.win(), p(8), ink.hover, None);
        }
        let draw = |glyph| {
            icons::draw(
                dc,
                glyph,
                t.rect.win(),
                16,
                a.dpi,
                if t.action == Control::Close && hover {
                    a.colors.danger
                } else if on {
                    a.colors.primary
                } else {
                    ink.muted
                },
            )
        };
        match t.action {
            Control::Close => draw(Icon::X),
            Control::Download => draw(Icon::Download),
            Control::FallbackDownload => {
                crate::native_aa::rounded_box(dc, t.rect.win(), p(15), a.colors.primary, None);
                let icon = Rect::new(t.rect.x + p(12), t.rect.y, p(20), t.rect.h);
                icons::draw(
                    dc,
                    Icon::Download,
                    icon.win(),
                    15,
                    a.dpi,
                    a.colors.primary_text,
                );
                text(
                    dc,
                    Rect::new(
                        icon.right() + p(5),
                        t.rect.y,
                        t.rect.right() - icon.right() - p(7),
                        t.rect.h,
                    ),
                    a.fonts[0],
                    a.colors.primary_text,
                    tr.text("Download", "Скачать"),
                    SINGLE,
                );
            }
            Control::Info => draw(Icon::Info),
            Control::Copy => draw(if a.copied.is_some() {
                Icon::Check
            } else {
                Icon::Copy
            }),
            Control::Format => draw(Icon::Sparkles),
            Control::Rotate => draw(Icon::RotateCcw),
            Control::Grid => draw(Icon::Grid),
            Control::Wrap => text(
                dc,
                t.rect,
                a.fonts[0],
                if on { a.colors.primary } else { ink.muted },
                "↩",
                SINGLE | DT_CENTER,
            ),
            Control::Font => text(
                dc,
                t.rect,
                a.fonts[1],
                ink.muted,
                &format!("Aa {}", a.text_dip),
                SINGLE | DT_CENTER,
            ),
            Control::Fit => text(
                dc,
                t.rect,
                a.fonts[1],
                ink.muted,
                &format!("{}%", a.zoom),
                SINGLE | DT_CENTER,
            ),
            Control::ZoomIn => draw(Icon::Plus),
            Control::ZoomOut => text(dc, t.rect, a.fonts[2], ink.muted, "−", SINGLE | DT_CENTER),
        }
        if a.focus == Some(n) {
            DrawFocusRect(dc, &t.rect.inset(p(2), p(2)).win());
        }
    }
    RestoreDC(dc, saved) != 0
}

fn xy(l: LPARAM) -> (i32, i32) {
    (l as i16 as i32, (l >> 16) as i16 as i32)
}
unsafe extern "system" fn procedure(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCCREATE {
        let p = (*(l as *const CREATESTRUCTW)).lpCreateParams;
        SetWindowLongPtrW(h, GWLP_USERDATA, p as isize);
        return DefWindowProcW(h, msg, w, l);
    }
    if msg == WM_NCDESTROY {
        SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        return DefWindowProcW(h, msg, w, l);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Dialog<'_>>;
    if ptr.is_null() {
        return DefWindowProcW(h, msg, w, l);
    }
    let cell = &*ptr;
    match msg {
        WM_ERASEBKGND => return 1,
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            if let Ok(a) = cell.try_borrow() {
                let dc = w as HDC;
                SetTextColor(dc, a.ink.text);
                SetBkColor(dc, a.ink.bg);
                SetBkMode(dc, OPAQUE as i32);
                return a.brush as LRESULT;
            }
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(h, &mut ps);
            if let Ok(a) = cell.try_borrow() {
                let fade = a.since.zip(a.backdrop.as_ref()).zip(a.fade_dib.as_ref());
                let shown = fade.is_some_and(|((since, backdrop), buffer)| {
                    let opacity = alpha(since, Instant::now());
                    backdrop.paint(dc, a.layout.client.win(), 0.)
                        && paint(buffer.dc, &a, true)
                        && buffer.alpha(dc, a.layout.client, opacity, false)
                });
                if !shown {
                    paint(dc, &a, a.since.is_some());
                }
            }
            EndPaint(h, &ps);
            return 0;
        }
        _ => {}
    }
    let Ok(mut a) = cell.try_borrow_mut() else {
        return DefWindowProcW(h, msg, w, l);
    };
    match msg {
        WM_CLOSE => {
            a.done = true;
            return 0;
        }
        WM_DPICHANGED => {
            a.size_for_dpi(h, (w & 0xffff) as u32);
            return 0;
        }
        WM_SIZE => {
            let before = a.layout.client;
            a.set_layout(h);
            if a.since.is_some() && a.layout.client != before {
                a.settle(h);
            }
            return 0;
        }
        WM_TIMER if w == TIMER => {
            let now = Instant::now();
            if let Some(since) = a.since {
                if alpha(since, now) == 255 {
                    a.settle(h);
                } else {
                    InvalidateRect(h, null(), 0);
                }
            }
            if a.copied.is_some_and(|since| {
                now.saturating_duration_since(since) >= Duration::from_millis(1300)
            }) {
                a.copied = None;
                InvalidateRect(h, null(), 0);
            }
            if a.since.is_none() && a.copied.is_none() {
                KillTimer(h, TIMER);
            }
            return 0;
        }
        WM_MOUSEMOVE => {
            let (x, y) = xy(l);
            if let Some(old) = a.drag {
                if let Some(bitmap) = a.bitmap.as_ref() {
                    let pad = px(a.dpi, 18);
                    let pan = (
                        a.pan.0.saturating_add(x - old.0),
                        a.pan.1.saturating_add(y - old.1),
                    );
                    a.pan = zoom_pan(a.layout.image.inset(pad, pad), bitmap, a.zoom, pan);
                }
                a.drag = Some((x, y));
                InvalidateRect(h, null(), 0);
            }
            let hit = a.layout.hit(x, y);
            if a.hover != hit {
                a.hover = hit;
                InvalidateRect(h, null(), 0);
            }
            return 0;
        }
        WM_LBUTTONDOWN => {
            if a.since.is_some() {
                a.settle(h);
            }
            let (x, y) = xy(l);
            a.press = a.layout.hit(x, y);
            if a.press.is_some() {
                let hit = a.press;
                a.focus = a.layout.targets.iter().position(|t| Some(t.action) == hit);
                SetFocus(h);
            } else if a.model.kind == Kind::Raster && a.layout.image.contains(x, y) {
                a.drag = Some((x, y));
                SetCapture(h);
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let (x, y) = xy(l);
            let press = a.press.take();
            let hit = a.layout.hit(x, y);
            if a.drag.take().is_some() {
                ReleaseCapture();
            }
            if press == hit {
                if let Some(hit) = hit {
                    a.apply(h, hit);
                }
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            a.drag = None;
            a.press = None;
            return 0;
        }
        WM_MOUSEWHEEL if a.model.kind == Kind::Raster => {
            let delta = (w >> 16) as i16;
            if delta != 0 {
                a.apply(
                    h,
                    if delta > 0 {
                        Control::ZoomIn
                    } else {
                        Control::ZoomOut
                    },
                );
            }
            return 0;
        }
        _ => {}
    }
    drop(a);
    DefWindowProcW(h, msg, w, l)
}

unsafe fn owner_client(owner: HWND) -> Option<(POINT, Rect)> {
    let mut r = RECT::default();
    let mut pos = POINT::default();
    if GetClientRect(owner, &mut r) == 0 || ClientToScreen(owner, &mut pos) == 0 {
        return None;
    }
    let r = Rect::from_win(r);
    if r.w < 1 || r.h < 1 {
        return None;
    }
    Some((pos, r))
}

/// Same UI-thread owner. Inputs are existing typed session results; no
/// network/files/shell operations occur here. Return a verified menu action,
/// leaving any file-save path and authoritative catalog id to the caller.
pub(super) unsafe fn show(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    item: &Preview,
    raster: Option<&Thumbnail>,
    backdrop: Option<Backdrop>,
    caps: Capabilities,
    observe: Option<PreviewObserver>,
) -> Exit {
    let Some((pos, client)) = owner_client(owner) else {
        return Exit::Closed;
    };
    let hmod = GetModuleHandleW(null());
    let class = wide(CLASS);
    let wc = WNDCLASSW {
        lpfnWndProc: Some(procedure),
        hInstance: hmod,
        hCursor: LoadCursorW(null_mut(), IDC_ARROW),
        lpszClassName: class.as_ptr(),
        ..Default::default()
    };
    if RegisterClassW(&wc) == 0 {
        let mut prior = WNDCLASSW::default();
        if GetClassInfoW(hmod, class.as_ptr(), &mut prior) == 0
            || !prior.lpfnWndProc.is_some_and(|p| {
                std::ptr::fn_addr_eq(
                    p,
                    procedure as unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
                )
            })
        {
            return Exit::Closed;
        }
    }
    let raster = raster.filter(|t| valid_raster(t));
    let bitmap = raster.and_then(|t| raster_dib(t, 0));
    let model = Model::new(item, bitmap.is_some());
    let ink = Ink::new(palette);
    let format = model.kind == Kind::Source
        && model.badge == "JSON"
        && !model.truncated
        && model.source.as_deref().is_some_and(|t| {
            t.len() < 64 * 1024 && serde_json::from_str::<serde_json::Value>(t).is_ok()
        });
    let layout = Layout::new(
        client,
        dpi,
        model.kind,
        !model.badge.is_empty(),
        caps,
        format,
        false,
    );
    let state = RefCell::new(Dialog {
        layout,
        model,
        raster,
        bitmap,
        backdrop,
        fade_dib: None,
        since: None,
        caps,
        language,
        colors: palette,
        ink,
        dpi,
        brush: CreateSolidBrush(ink.bg),
        fonts: [
            font(dpi, 13, 600),
            font(dpi, 11, 500),
            font(dpi, 16, 600),
            source_font(dpi, 13),
        ],
        edit: null_mut(),
        wrap: false,
        text_dip: 13,
        format,
        copied: None,
        focus: None,
        hover: None,
        press: None,
        zoom: 100,
        turn: 0,
        grid: true,
        details: false,
        pan: (0, 0),
        drag: None,
        done: false,
        result: Exit::Closed,
    });
    let title = wide(&state.borrow().model.name);
    let h = CreateWindowExW(
        WS_EX_TOOLWINDOW | WS_EX_CONTROLPARENT,
        class.as_ptr(),
        title.as_ptr(),
        WS_POPUP | WS_CLIPCHILDREN,
        pos.x,
        pos.y,
        client.w,
        client.h,
        owner,
        null_mut(),
        hmod,
        (&state as *const RefCell<Dialog<'_>>).cast(),
    );
    if h.is_null() {
        return Exit::Closed;
    }
    let last_focus = GetFocus();
    let edit = {
        let mut a = state.borrow_mut();
        if caps.motion && !palette.high_contrast && observe.is_none() && a.backdrop.is_some() {
            a.fade_dib = Dib::new(client.w, client.h);
            if a.fade_dib.is_some() {
                a.since = Some(Instant::now());
            }
        }
        if !a.native_text(h) {
            drop(a);
            DestroyWindow(h);
            return Exit::Closed;
        }
        a.edit
    };
    let owner_enabled =
        windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(owner) != 0;
    if owner_enabled {
        EnableWindow(owner, 0);
    }
    ShowWindow(h, SW_SHOW);
    SetFocus(if edit.is_null() || state.borrow().since.is_some() {
        h
    } else {
        edit
    });
    if state.borrow().since.is_some() && SetTimer(h, TIMER, 15, None) == 0 {
        state.borrow_mut().settle(h);
    }
    if let Some(observer) = observe {
        observer(owner, h, edit);
    }
    let mut message = MSG::default();
    while IsWindow(h) != 0 && IsWindow(owner) != 0 && !state.borrow().done {
        let result = GetMessageW(&mut message, null_mut(), 0, 0);
        if result <= 0 {
            if result == 0 {
                PostQuitMessage(message.wParam as i32);
            }
            break;
        }
        let inside = message.hwnd == h || IsChild(h, message.hwnd) != 0;
        if inside && message.message == WM_KEYDOWN {
            let key = message.wParam as u16;
            let mut a = state.borrow_mut();
            if key == VK_ESCAPE {
                a.done = true;
                continue;
            }
            if a.since.is_some() {
                a.settle(h);
                if !a.edit.is_null() && key != VK_TAB {
                    SetFocus(a.edit);
                }
            }
            if key == VK_TAB {
                let k = a.layout.targets.len();
                let has_edit = !a.edit.is_null();
                let total = k + usize::from(has_edit);
                if total > 0 {
                    let prior = a.focus.unwrap_or(if has_edit { k } else { total - 1 });
                    let next = if GetKeyState(VK_SHIFT as i32) < 0 {
                        (prior + total - 1) % total
                    } else {
                        (prior + 1) % total
                    };
                    if next == k {
                        a.focus = None;
                        SetFocus(a.edit);
                    } else {
                        a.focus = Some(next);
                        SetFocus(h);
                    }
                    InvalidateRect(h, null(), 0);
                }
                continue;
            }
            if message.hwnd == h && matches!(key, VK_RETURN | VK_SPACE) {
                if let Some(target) = a.focus.and_then(|i| a.layout.targets.get(i)).copied() {
                    a.apply(h, target.action);
                    continue;
                }
            }
            if !a.edit.is_null()
                && message.hwnd == a.edit
                && key == b'A' as u16
                && GetKeyState(VK_CONTROL as i32) < 0
            {
                SendMessageW(a.edit, EM_SETSEL, 0, -1);
                continue;
            }
        }
        TranslateMessage(&message);
        DispatchMessageW(&message);
        if message.hwnd == owner && matches!(message.message, WM_SIZE | WM_MOVE | WM_DPICHANGED) {
            if let Some((pos, rect)) = owner_client(owner) {
                SetWindowPos(
                    h,
                    null_mut(),
                    pos.x,
                    pos.y,
                    rect.w,
                    rect.h,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
            }
        }
    }
    KillTimer(h, TIMER);
    if owner_enabled && IsWindow(owner) != 0 {
        EnableWindow(owner, 1);
    }
    if IsWindow(h) != 0 {
        DestroyWindow(h);
    }
    if owner_enabled && IsWindow(owner) != 0 {
        SetFocus(
            if !last_focus.is_null() && IsChild(owner, last_focus) != 0 {
                last_focus
            } else {
                owner
            },
        );
        InvalidateRect(owner, null(), 0);
    }
    let result = state.borrow().result;
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_is_inert_and_metadata_does_not_fake_formats() {
        let p = Preview {
            id: "fixture-source".into(),
            name: "sample.html".into(),
            content: serde_json::json!({"kind":"text","text":"<script>plain only</script>\u{0}","mime":"text/html"}),
        };
        let m = Model::new(&p, false);
        assert_eq!(m.kind, Kind::Source);
        assert_eq!(m.source.as_deref(), Some("<script>plain only</script>�"));
        let p = Preview {
            id: "fixture-metadata".into(),
            name: "file.pdf".into(),
            content: serde_json::json!({"kind":"metadata","mime":"application/pdf"}),
        };
        assert_eq!(Model::new(&p, false).kind, Kind::Metadata);
    }
    #[test]
    fn actions_match_real_capabilities_and_full_client_at_each_dpi() {
        for dpi in [96, 120, 144, 192] {
            let (w, h) = (px(dpi, 756), px(dpi, 480));
            for kind in [Kind::Source, Kind::Extract, Kind::Metadata, Kind::Raster] {
                let l = Layout::new(
                    Rect::new(0, 0, w, h),
                    dpi,
                    kind,
                    true,
                    Capabilities {
                        download: false,
                        motion: true,
                    },
                    false,
                    false,
                );
                assert_eq!(l.bar.h, px(dpi, 44));
                assert!(l.body.h > 0 && l.body.bottom() <= h);
                assert!(
                    !l.targets
                        .iter()
                        .any(|t| t.action == Control::Download || t.action == Control::Format)
                );
                assert!(l.targets.iter().any(|t| t.action == Control::Close));
                assert_eq!(
                    l.targets.iter().any(|t| t.action == Control::Copy),
                    l.status.is_some()
                );
                assert!(
                    l.targets
                        .iter()
                        .all(|t| l.hit(t.rect.x + 1, t.rect.y + 1) == Some(t.action))
                );
            }
        }
    }
    #[test]
    fn genuine_premultiplied_pixels_rotate_and_fit_with_clamped_pan() {
        let t = Thumbnail {
            width: 2,
            height: 1,
            bgra: vec![0, 0, 255, 255, 0, 255, 0, 255],
        };
        let (w, h, c) = rotated(&t, 1).unwrap();
        assert_eq!((w, h), (1, 2));
        assert_eq!(c, t.bgra);
        let slot = Rect::new(0, 0, 100, 100);
        assert_eq!(
            placement(slot, 2, 1, 100, (999, 999)),
            Rect::new(0, 25, 100, 50)
        );
        assert_eq!(
            placement(slot, 2, 1, 200, (999, 999)),
            Rect::new(0, 0, 200, 100)
        );
        let bad = Thumbnail {
            width: 1,
            height: 1,
            bgra: vec![255, 255, 255, 5],
        };
        assert!(rotated(&bad, 1).is_none());
    }
    #[test]
    fn fade_is_bounded_to_original_duration_and_unicode_truncation_safe() {
        let t = Instant::now();
        assert_eq!(alpha(t, t), 0);
        assert_eq!(alpha(t, t + FADE), 255);
        assert_eq!(alpha(t, t + Duration::from_millis(75)), 128);
        assert_eq!(inert("аб", 3, true), ("а".into(), true));
        assert_eq!(crlf("a\r\nb\rc\nd"), "a\r\nb\r\nc\r\nd");
    }
}
