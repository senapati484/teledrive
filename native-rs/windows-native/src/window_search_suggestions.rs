// SPDX-License-Identifier: GPL-3.0-only
//! The pinned SearchBar's quick results, painted inside its owning HWND.
//! This module neither changes focus nor creates a window or performs I/O.

use crate::{
    icons::{Icon, draw_original_stroke},
    motion::{Effect, Frame, Policy, Property, ScalarTransition, Transition},
    motion_surface::fill,
    native_aa::rounded_box,
    paint::{Rect, font, px},
    state::{Language, Row},
    theme::{Palette, color, mix},
};
use std::{
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::*};

pub(super) const ENTRANCE: Duration = Effect::FadeUp.duration();
pub(super) const FRESHNESS_DURATION: Duration = Property::Navigation.duration(Policy::Full);
const LIMIT: usize = 5;
const MAX_LAYER_PIXELS: i64 = 3_145_728; // at most 12 MiB of temporary BGRA

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Geometry {
    pub(super) outer: Rect,
    client: Rect,
    dpi: u32,
    count: usize,
}
impl Geometry {
    fn p(self, dip: i32) -> i32 {
        px(self.dpi, dip)
    }
    fn head(self) -> Rect {
        let inset = self.p(1);
        Rect::new(
            self.outer.x + inset,
            self.outer.y + inset + self.p(6),
            self.outer.w - 2 * inset,
            self.p(if self.count == 0 { 48 } else { 33 }),
        )
    }
    pub(super) fn row(self, index: usize) -> Option<Rect> {
        if index >= self.count {
            return None;
        }
        let h = self.p(51); // 16 + 15 line heights, 10-DIP vertical padding twice.
        let head = self.head();
        Some(Rect::new(
            head.x,
            head.bottom() + index as i32 * h,
            head.w,
            h,
        ))
    }
    pub(super) fn hit(self, x: i32, y: i32) -> Option<usize> {
        if !self.client.contains(x, y) {
            return None;
        }
        (0..self.count).find(|&i| self.row(i).is_some_and(|r| r.contains(x, y)))
    }
    pub(super) fn visual_outer(self, elapsed: Duration, reduced: bool) -> Rect {
        let source = self.layer();
        let dest = self.transform(source, sample(elapsed, reduced));
        // Project the menu's box through the same rounded backing raster
        // transform as AlphaBlend, not another independently rounded box.
        let project = |v: i32, src: i32, src_len: i32, dst: i32, dst_len: i32| {
            dst + ((i64::from(v - src) * i64::from(dst_len) + i64::from(src_len / 2))
                / i64::from(src_len)) as i32
        };
        let x = project(self.outer.x, source.x, source.w, dest.x, dest.w);
        let y = project(self.outer.y, source.y, source.h, dest.y, dest.h);
        Rect::new(
            x,
            y,
            project(self.outer.right(), source.x, source.w, dest.x, dest.w) - x,
            project(self.outer.bottom(), source.y, source.h, dest.y, dest.h) - y,
        )
    }
    pub(super) fn visual_opacity(self, elapsed: Duration, reduced: bool) -> f32 {
        f32::from(alpha(sample(elapsed, reduced), 1.0)) / 255.0
    }
    pub(super) fn visual_hit(
        self,
        x: i32,
        y: i32,
        elapsed: Duration,
        reduced: bool,
    ) -> Option<usize> {
        let frame = sample(elapsed, reduced);
        let source = self.layer();
        let dest = self.transform(source, frame);
        if alpha(frame, 0.6) == 0 || !dest.contains(x, y) || !self.client.contains(x, y) {
            return None;
        }
        // Same integer source/destination boxes as the actual AlphaBlend.
        let invert = |v: i32, start: i32, dest_len: i32, raw: i32, raw_len: i32| {
            raw + (i64::from(v - start) * i64::from(raw_len) / i64::from(dest_len)) as i32
        };
        self.hit(
            invert(x, dest.x, dest.w, source.x, source.w),
            invert(y, dest.y, dest.h, source.y, source.h),
        )
    }
    pub(super) fn damage(self) -> Rect {
        let l = self.layer();
        let swept = Rect::new(l.x, l.y, l.w, l.h + self.p(12));
        overlap(swept, self.client).unwrap_or(self.outer)
    }
    fn radius(self) -> i32 {
        self.p(22).min(self.outer.w / 2).min(self.outer.h / 2)
    }
    fn layer(self) -> Rect {
        let x = self.p(34);
        let top = self.p(18);
        let bottom = self.p(58);
        Rect::new(
            self.outer.x - x,
            self.outer.y - top,
            self.outer.w + 2 * x,
            self.outer.h + top + bottom,
        )
    }
    fn transform(self, r: Rect, frame: Frame) -> Rect {
        // CSS transform origin is the center of the menu, including its border,
        // not the padded shadow bitmap or the parent search pill.
        let center_x = f64::from(self.outer.x) + f64::from(self.outer.w) * 0.5;
        let center_y = f64::from(self.outer.y) + f64::from(self.outer.h) * 0.5;
        let f = f64::from(frame.scale);
        let dx = f64::from(frame.offset_x) * f64::from(self.dpi) / 96.0;
        let dy = f64::from(frame.offset_y) * f64::from(self.dpi) / 96.0;
        let point = |v: i32, center: f64, shift: f64| {
            (center + (f64::from(v) - center) * f + shift).round() as i32
        };
        let x = point(r.x, center_x, dx);
        let y = point(r.y, center_y, dy);
        Rect::new(
            x,
            y,
            (point(r.right(), center_x, dx) - x).max(1),
            (point(r.bottom(), center_y, dy) - y).max(1),
        )
    }
}

fn overlap(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = (a.right().min(b.right()) - x, a.bottom().min(b.bottom()) - y);
    (w > 0 && h > 0).then_some(Rect::new(x, y, w, h))
}

pub(super) fn layout(anchor: Rect, client: Rect, dpi: u32, count: usize) -> Option<Geometry> {
    // Validate bounds before calculating any right/bottom or shadow extent.
    let sensible = |r: Rect| {
        r.w > 0
            && r.h > 0
            && r.x >= -32_768
            && r.y >= -32_768
            && r.x.checked_add(r.w).is_some_and(|x| x <= 32_768)
            && r.y.checked_add(r.h).is_some_and(|y| y <= 32_768)
    };
    if !sensible(anchor) || !sensible(client) {
        return None;
    }
    let dpi = if dpi == 0 { 96 } else { dpi.clamp(72, 768) };
    let p = |dip| px(dpi, dip);
    let bound = overlap(anchor, client)?;
    if bound.w < p(112) {
        return None;
    }
    let top = anchor.bottom() + p(8);
    let available = client.bottom() - top;
    let padding = 2 * (p(1) + p(6));
    let count = if count == 0 {
        if available < padding + p(48) {
            return None;
        }
        0
    } else {
        let fits = ((available - padding - p(33)).max(0) / p(51)) as usize;
        let limited = count.min(LIMIT).min(fits);
        if limited == 0 {
            return None; // Never expose a clipped/unpainted actionable row.
        }
        limited
    };
    let height = if count == 0 {
        padding + p(48)
    } else {
        padding + p(33) + count as i32 * p(51)
    };
    Some(Geometry {
        outer: Rect::new(bound.x, top, bound.w, height),
        client,
        dpi,
        count,
    })
}

fn sample(elapsed: Duration, reduced: bool) -> Frame {
    if reduced || elapsed >= ENTRANCE {
        return Frame::SHOWN;
    }
    // Same 450 ms cubic(.16,1,.3,1) and keyframes as pinned .animate-fade-in.
    // The relative sample is deterministic; the opaque Instant origin cancels.
    let origin = Instant::now();
    Transition::enter(Effect::FadeUp, origin).sample(origin + elapsed, Policy::Full)
}
fn bounded_freshness(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.6, 1.0)
    } else {
        1.0
    }
}
/// Pinned SearchBar transition-opacity/duration-150. Tailwind's default is
/// cubic-bezier(.4, 0, .2, 1), shared by our native Navigation scalar.
/// https://tailwindcss.com/docs/transition-property
pub(super) fn freshness_at(elapsed: Duration, from: f32, to: f32) -> f32 {
    let from = bounded_freshness(from);
    let to = bounded_freshness(to);
    if elapsed >= FRESHNESS_DURATION || from == to {
        return to;
    }
    if elapsed.is_zero() {
        return from;
    }
    let origin = Instant::now();
    ScalarTransition::new(from, to, Property::Navigation, origin)
        .sample(origin + elapsed, Policy::Full)
}
fn alpha(frame: Frame, freshness: f32) -> u8 {
    (frame.opacity.clamp(0.0, 1.0) * bounded_freshness(freshness) * 255.0).round() as u8
}

#[derive(Clone, Copy, Debug)]
struct Colors {
    body: u32,
    edge: u32,
    label: u32,
    title: u32,
    hover: u32,
    hot_label: u32,
    hot_title: u32,
}
fn colors(p: Palette) -> Colors {
    if p.high_contrast {
        return Colors {
            body: p.surface,
            edge: p.border,
            label: p.text,
            title: p.text,
            hover: p.active,
            hot_label: p.active_text,
            hot_title: p.active_text,
        };
    }
    let body = p.by_theme(0xffffff, 0x141518);
    let label = p.by_theme(0x444746, 0xc4c7c5);
    let title = p.by_theme(0x1f1f1f, 0xe3e3e3);
    Colors {
        body,
        edge: if p.dark {
            mix(body, color(0xffffff), 6)
        } else {
            mix(body, color(0xe2e8f0), 80)
        },
        label,
        title,
        hover: p.by_theme(0xf0f4f9, 0x141414),
        hot_label: label,
        hot_title: title,
    }
}

struct Locales {
    matching: &'static str,
    empty: &'static str,
    folder: &'static str,
    location: &'static str,
    drive: &'static str,
}
fn locale(lang: Language) -> Locales {
    // Pinned src/i18n/locales/*/drive.json: search and nav labels.
    let [matching, empty, folder, location, drive] = match lang {
        Language::English => [
            "Matching Files & Folders",
            "No matching files found",
            "Folder",
            "File • {{location}}",
            "My Drive",
        ],
        Language::BrazilianPortuguese => [
            "Arquivos e pastas correspondentes",
            "Nenhum arquivo correspondente encontrado",
            "Pasta",
            "Arquivo • {{location}}",
            "Meu Drive",
        ],
        Language::Spanish => [
            "Archivos y carpetas coincidentes",
            "No se encontraron archivos coincidentes",
            "Carpeta",
            "Archivo • {{location}}",
            "Mi Unidad",
        ],
        Language::TraditionalChinese => [
            "匹配檔案和資料夾",
            "沒有找到匹配的檔案",
            "資料夾",
            "檔案 • {{位置}}",
            "我的雲端硬碟",
        ],
        Language::SimplifiedChinese => [
            "匹配文件和文件夹",
            "没有找到匹配的文件",
            "文件夹",
            "文件 • {{位置}}",
            "我的云盘",
        ],
        Language::Hindi => [
            "मेल खाने वाली फ़ाइलें और फ़ोल्डर",
            "कोई मेल खाती फ़ाइल नहीं मिली",
            "फ़ोल्डर",
            "फ़ाइल • {{location}}",
            "मेरा ड्राइव",
        ],
        Language::French => [
            "Fichiers et dossiers correspondants",
            "Aucun fichier correspondant trouvé",
            "Dossier",
            "Fichier • {{location}}",
            "Mon Drive",
        ],
        Language::Indonesian => [
            "Berkas & Folder yang Cocok",
            "Tidak ada berkas yang cocok ditemukan",
            "Folder",
            "Berkas • {{location}}",
            "Drive Saya",
        ],
        Language::Japanese => [
            "一致するファイルとフォルダー",
            "一致するファイルが見つかりませんでした",
            "フォルダ",
            "ファイル • {{場所}}",
            "マイドライブ",
        ],
        Language::German => [
            "Passende Dateien und Ordner",
            "Keine passenden Dateien gefunden",
            "Ordner",
            "Datei • {{location}}",
            "Mein Laufwerk",
        ],
        Language::Russian => [
            "Подходящие файлы и папки",
            "Подходящие файлы не найдены",
            "Папка",
            "Файл • {{location}}",
            "Мой диск",
        ],
    };
    Locales {
        matching,
        empty,
        folder,
        location,
        drive,
    }
}
fn safe(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !c.is_control() && !matches!(*c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
        .take(512)
        .collect()
}
fn folder(row: &Row) -> bool {
    row.is_dir
        || matches!(
            row.mime.as_str(),
            "inode/directory" | "application/x-directory"
        )
}
fn caption(row: &Row, msg: &Locales) -> String {
    if folder(row) {
        msg.folder.into()
    } else {
        let path = if matches!(row.path.as_str(), "" | "/") {
            msg.drive.into()
        } else {
            safe(&row.path)
        };
        // A few pinned locales translate the placeholder's name too.
        // Bind its single slot by structure so the actual folder isn't lost.
        if let Some((before, after)) = msg.location.split_once("{{")
            && let Some((_, tail)) = after.split_once("}}")
        {
            format!("{before}{path}{tail}")
        } else {
            format!("{} {path}", msg.location)
        }
    }
}

// Pinned fileUtils.ts classification; no external decoding or asset lookup.
const IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "bmp", "webp", "svg", "tiff", "tif", "heic", "heif", "ico", "psd",
    "ai", "raw", "cr2", "nef", "orf", "arw", "dng", "avif", "jxl", "xbm", "ppm", "pgm", "pbm",
    "tga",
];
const VIDEO_EXTS: &[&str] = &[
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "3gp", "mpeg", "mpg", "ogv", "ts",
    "mts", "m2ts", "vob", "divx", "xvid", "rmvb", "rm", "asf", "amv",
];
const AUDIO_EXTS: &[&str] = &[
    "mp3", "wav", "ogg", "m4a", "flac", "aac", "wma", "opus", "amr", "mpga", "aiff", "aif", "mid",
    "midi", "ra", "au", "voc", "oga", "spx", "caf", "mka",
];
const ARCHIVE_EXTS: &[&str] = &[
    "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zipx", "iso", "dmg", "cab", "pkg", "deb", "rpm",
    "apk", "ipa", "jar", "war", "ear", "tgz",
];
const CODE_EXTS: &[&str] = &[
    "js",
    "ts",
    "jsx",
    "tsx",
    "html",
    "htm",
    "css",
    "scss",
    "sass",
    "less",
    "vue",
    "svelte",
    "json",
    "xml",
    "yaml",
    "yml",
    "toml",
    "ini",
    "conf",
    "cfg",
    "env",
    "properties",
    "plist",
    "lock",
    "py",
    "go",
    "rs",
    "c",
    "cpp",
    "cc",
    "cxx",
    "c++",
    "h",
    "hpp",
    "hh",
    "cs",
    "java",
    "kt",
    "kts",
    "scala",
    "groovy",
    "clj",
    "cljs",
    "erl",
    "ex",
    "exs",
    "hs",
    "lhs",
    "ml",
    "mli",
    "fs",
    "fsx",
    "fsi",
    "v",
    "sv",
    "vhd",
    "vhdl",
    "swift",
    "m",
    "mm",
    "dart",
    "gradle",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "psm1",
    "psd1",
    "bat",
    "cmd",
    "vbs",
    "rb",
    "pl",
    "pm",
    "lua",
    "r",
    "rmd",
    "jl",
    "matlab",
    "awk",
    "sed",
    "sql",
    "ddl",
    "dml",
    "graphql",
    "gql",
    "tf",
    "tfvars",
    "hcl",
    "dockerfile",
    "makefile",
    "cmake",
    "mak",
    "mk",
    "proto",
    "thrift",
    "avsc",
    "wsdl",
    "xsd",
    "asm",
    "s",
    "lisp",
    "scm",
    "clojure",
    "coffee",
    "elm",
    "nim",
    "zig",
    "odin",
    "php",
    "phtml",
    "asp",
    "aspx",
    "jsp",
    "erb",
    "haml",
    "jade",
    "pug",
    "mustache",
    "hbs",
];
const DOC_EXTS: &[&str] = &[
    "pdf", "txt", "md", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "csv", "rtf", "odt", "ods",
    "odp", "epub", "pages", "numbers", "key", "abw", "wpd", "wps", "tex", "latex", "bib", "ris",
    "enl", "djvu", "xps", "oxps",
];

fn glyph(row: &Row, p: Palette) -> (Icon, u32) {
    if folder(row) {
        return (Icon::FolderGlyph, p.by_theme(0x444746, 0xc4c7c5));
    }
    let mime = row.mime.trim().to_ascii_lowercase();
    let extension = row
        .name
        .rsplit_once('.')
        .map_or("", |(_, ext)| ext)
        .to_ascii_lowercase();
    let ext = extension.as_str();
    let ext_in = |items: &[&str]| items.contains(&ext);
    let m = |words: &[&str]| words.iter().any(|word| mime.contains(word));
    let color = |icon, light, dark| (icon, p.by_theme(light, dark));
    if mime.starts_with("image/") || ext_in(IMAGE_EXTS) {
        color(Icon::FileImage, 0xea4335, 0xf28b82)
    } else if mime.starts_with("video/") || ext_in(VIDEO_EXTS) {
        color(Icon::FileVideo, 0xea4335, 0xf28b82)
    } else if mime.starts_with("audio/") || ext_in(AUDIO_EXTS) {
        color(Icon::FileAudio, 0xa142f4, 0xd7aefb)
    } else if mime == "application/pdf" || ext == "pdf" {
        color(Icon::FileText, 0xea4335, 0xf28b82)
    } else if m(&["spreadsheet", "excel"])
        || mime == "text/csv"
        || ext_in(&["xls", "xlsx", "csv", "ods", "numbers"])
    {
        color(Icon::FileSpreadsheet, 0x1e8e3e, 0x81c995)
    } else if m(&["presentation", "powerpoint"]) || ext_in(&["ppt", "pptx", "odp", "key"]) {
        color(Icon::FileText, 0xf9ab00, 0xfdd663)
    } else if m(&["zip", "tar", "rar", "gzip", "archive"]) || ext_in(ARCHIVE_EXTS) {
        color(Icon::FileArchive, 0xf29900, 0xfdd663)
    } else if m(&["javascript", "typescript", "json", "html", "css", "xml"]) || ext_in(CODE_EXTS) {
        color(Icon::FileCode, 0x1a73e8, 0x8ab4f8)
    } else if mime.starts_with("text/") || m(&["document", "msword"]) || ext_in(DOC_EXTS) {
        color(Icon::FileText, 0x1a73e8, 0x8ab4f8)
    } else {
        color(Icon::File, 0x5f6368, 0x9aa0a6)
    }
}

struct Fonts {
    header: HFONT,
    regular: HFONT,
    title: HFONT,
    detail: HFONT,
}
impl Fonts {
    fn new(dpi: u32) -> Self {
        Self {
            header: font(dpi, 11, 600),
            regular: font(dpi, 12, 500),
            title: font(dpi, 12, 600),
            detail: font(dpi, 10, 400),
        }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.header, self.regular, self.title, self.detail] {
            if !f.is_null() {
                unsafe {
                    DeleteObject(f);
                }
            }
        }
    }
}
unsafe fn text(dc: HDC, r: Rect, label: &str, font: HFONT, ink: u32, align: u32, spacing: i32) {
    if r.w <= 0 || r.h <= 0 || label.is_empty() {
        return;
    }
    let label: Vec<u16> = label.encode_utf16().collect();
    let mut r = r.win();
    unsafe {
        let saved = SaveDC(dc);
        if saved == 0 {
            return;
        }
        let use_font = if font.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            font
        };
        SelectObject(dc, use_font);
        SetTextColor(dc, ink);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextCharacterExtra(dc, spacing);
        DrawTextW(
            dc,
            label.as_ptr(),
            label.len() as i32,
            &mut r,
            align | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
        );
        RestoreDC(dc, saved);
    }
}

unsafe fn art(
    dc: HDC,
    g: Geometry,
    rows: &[Row],
    language: Language,
    p: Palette,
    hovered: Option<usize>,
) -> bool {
    let c = colors(p);
    let msg = locale(language);
    let fonts = Fonts::new(g.dpi);
    let outline = g.outer;
    let body = outline.inset(g.p(1), g.p(1));
    unsafe {
        if !fill(dc, outline, c.edge) {
            return false;
        }
        if !rounded_box(dc, body.win(), (g.radius() - g.p(1)).max(0), c.body, None) {
            // Same interior for GDI drivers without the rounded AA helper;
            // the final alpha mask still owns the real rounded contour.
            if !fill(dc, body, c.body) {
                return false;
            }
        }
        let head = g.head().inset(g.p(16), 0);
        if rows.is_empty() || g.count == 0 {
            text(dc, head, msg.empty, fonts.regular, c.label, DT_CENTER, 0);
            return true;
        }
        text(
            dc,
            head,
            &msg.matching.to_uppercase(),
            fonts.header,
            c.label,
            DT_LEFT,
            (g.p(11) + 10) / 20,
        );
        for (i, item) in rows.iter().take(g.count).enumerate() {
            let Some(r) = g.row(i) else { break };
            let hot = hovered == Some(i);
            if hot && !fill(dc, r, c.hover) {
                return false;
            }
            let content = r.inset(g.p(16), 0);
            let icon = Rect::new(content.x, r.y, g.p(18), r.h);
            let (vector, ink) = glyph(item, p);
            draw_original_stroke(
                dc,
                vector,
                icon.win(),
                14,
                g.dpi,
                if p.high_contrast && hot {
                    c.hot_title
                } else {
                    ink
                },
            );
            let x = icon.right() + g.p(12);
            let w = content.right() - x;
            let (name_h, sub_h) = (g.p(16), g.p(15));
            let top = r.y + (r.h - name_h - sub_h) / 2;
            text(
                dc,
                Rect::new(x, top, w, name_h),
                &safe(&item.name),
                fonts.title,
                if hot { c.hot_title } else { c.title },
                DT_LEFT,
                0,
            );
            text(
                dc,
                Rect::new(x, top + name_h, w, sub_h),
                &caption(item, &msg),
                fonts.detail,
                if hot { c.hot_label } else { c.label },
                DT_LEFT,
                0,
            );
        }
    }
    true
}

struct Raster {
    dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
    bits: *mut u8,
    extent: Rect,
}
impl Raster {
    unsafe fn new(target: HDC, extent: Rect) -> Option<Self> {
        let pixels = i64::from(extent.w).checked_mul(i64::from(extent.h))?;
        if extent.w <= 0 || extent.h <= 0 || pixels > MAX_LAYER_PIXELS {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: extent.w,
                biHeight: -extent.h, // Explicit top-down BGRA rows.
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let dc = CreateCompatibleDC(target);
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            let surface = Self {
                dc,
                bitmap,
                previous,
                bits: bits.cast(),
                extent,
            };
            (SetViewportOrgEx(dc, -extent.x, -extent.y, null_mut()) != 0).then_some(surface)
        }
    }

    unsafe fn premultiply(&mut self, g: Geometry, shadow: bool) {
        let size = (self.extent.w as usize) * (self.extent.h as usize) * 4;
        // Only after GdiFlush, and before any future drawing/copy from this DC.
        let pixels = unsafe { std::slice::from_raw_parts_mut(self.bits, size) };
        let shade = Shadow::new(g);
        for (j, row) in pixels
            .chunks_exact_mut(self.extent.w as usize * 4)
            .enumerate()
        {
            let y = j as i32 + self.extent.y;
            for (i, pixel) in row.chunks_exact_mut(4).enumerate() {
                let x = i as i32 + self.extent.x;
                let a = u32::from(coverage(g.outer, g.radius(), x, y));
                if a == 255 {
                    pixel[3] = 255;
                    continue;
                }
                let back = if shadow { shade.opacity(x, y) } else { 0 };
                for c in &mut pixel[..3] {
                    *c = ((u32::from(*c) * a + 127) / 255) as u8;
                }
                pixel[3] = (a + ((255 - a) * u32::from(back) + 127) / 255) as u8;
            }
        }
    }
}
impl Drop for Raster {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn coverage(r: Rect, radius: i32, x: i32, y: i32) -> u8 {
    if !r.contains(x, y) {
        return 0;
    }
    let edge_x = (x - r.x).min(r.right() - 1 - x);
    let edge_y = (y - r.y).min(r.bottom() - 1 - y);
    if edge_x >= radius || edge_y >= radius {
        return 255;
    }
    let radius = radius as f32;
    let mut covered = 0u32;
    for sy in [0.125, 0.375, 0.625, 0.875] {
        for sx in [0.125, 0.375, 0.625, 0.875] {
            if (edge_x as f32 + sx - radius).powi(2) + (edge_y as f32 + sy - radius).powi(2)
                <= radius * radius
            {
                covered += 1;
            }
        }
    }
    ((covered * 255 + 8) / 16) as u8
}

struct Shadow {
    center: (f32, f32),
    half: (f32, f32),
    radius: f32,
    feather: f32,
}
impl Shadow {
    fn new(g: Geometry) -> Self {
        let spread = g.p(12) as f32;
        let half_x = (g.outer.w as f32 * 0.5 - spread).max(1.0);
        let half_y = (g.outer.h as f32 * 0.5 - spread).max(1.0);
        let radius = (g.radius() as f32 - spread).clamp(0.0, half_x.min(half_y));
        Self {
            center: (
                g.outer.x as f32 + g.outer.w as f32 * 0.5,
                g.outer.y as f32 + g.outer.h as f32 * 0.5 + g.p(25) as f32,
            ),
            half: (half_x - radius, half_y - radius),
            radius,
            feather: (g.p(50) as f32 * 0.75).max(1.0),
        }
    }
    fn opacity(&self, x: i32, y: i32) -> u8 {
        // Bounded GDI approximation of CSS shadow-2xl: black 25%, offset 25,
        // blur 50, spread -12 DIP. Fades smoothly to transparent at its bounds.
        let qx = (x as f32 + 0.5 - self.center.0).abs() - self.half.0;
        let qy = (y as f32 + 0.5 - self.center.1).abs() - self.half.1;
        let distance = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - self.radius;
        let t = (0.50 - distance / (2.0 * self.feather)).clamp(0.0, 1.0);
        (64.0 * t * t * (3.0 - 2.0 * t)).round() as u8
    }
}

unsafe fn static_fallback(
    target: HDC,
    g: Geometry,
    rows: &[Row],
    lang: Language,
    p: Palette,
    hovered: Option<usize>,
) -> bool {
    let r = g.outer;
    let Some(clip) = overlap(g.client, r) else {
        return true;
    };
    unsafe {
        let saved = SaveDC(target);
        if saved == 0 {
            return false;
        }
        let success = (|| {
            if IntersectClipRect(target, clip.x, clip.y, clip.right(), clip.bottom()) <= NULLREGION
            {
                return false;
            }
            // Region functions use device coordinates, including the viewport
            // offset of an enclosing offscreen target.
            let mut corners = [
                POINT { x: r.x, y: r.y },
                POINT {
                    x: r.right(),
                    y: r.bottom(),
                },
            ];
            if LPtoDP(target, corners.as_mut_ptr(), 2) == 0 {
                return false;
            }
            let diameter = 2 * g.radius();
            let clip = CreateRoundRectRgn(
                corners[0].x,
                corners[0].y,
                corners[1].x,
                corners[1].y,
                diameter,
                diameter,
            );
            if clip.is_null() {
                return false;
            }
            let kind = ExtSelectClipRgn(target, clip, RGN_AND);
            DeleteObject(clip);
            kind > NULLREGION as i32 && art(target, g, rows, lang, p, hovered)
        })();
        RestoreDC(target, saved);
        success
    }
}

/// Draw one nonactivating overlay on an initialized client-coordinate DC.
/// The existing update clip is respected, so the native EDIT remains owned
/// by its HWND. The caller invalidates old/new damage on retarget or close.
pub(super) unsafe fn render(
    target: HDC,
    geometry: Geometry,
    rows: &[Row],
    language: Language,
    palette: Palette,
    elapsed: Duration,
    reduced: bool,
    freshness_alpha: f32,
    hovered: Option<usize>,
) -> bool {
    if target.is_null() {
        return false;
    }
    let accessibility = palette.high_contrast;
    let frame = sample(elapsed, reduced || accessibility);
    let a = alpha(frame, if accessibility { 1.0 } else { freshness_alpha });
    if a == 0 || unsafe { RectVisible(target, &geometry.damage().win()) } == 0 {
        return true;
    }
    let area = if accessibility {
        geometry.outer
    } else {
        geometry.layer()
    };
    unsafe {
        let draw_layer = || {
            let Some(mut surface) = Raster::new(target, area) else {
                return false;
            };
            if !fill(surface.dc, area, colors(palette).body)
                || !art(surface.dc, geometry, rows, language, palette, hovered)
                || GdiFlush() == 0
            {
                return false;
            }
            surface.premultiply(geometry, !accessibility);
            let dest = geometry.transform(area, frame);
            let saved = SaveDC(target);
            if saved == 0 {
                return false;
            }
            let view = geometry.client;
            let clip = IntersectClipRect(target, view.x, view.y, view.right(), view.bottom());
            let success = clip == NULLREGION as i32
                || (clip > NULLREGION as i32
                    && GdiAlphaBlend(
                        target,
                        dest.x,
                        dest.y,
                        dest.w,
                        dest.h,
                        surface.dc,
                        area.x,
                        area.y,
                        area.w,
                        area.h,
                        BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: a,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        },
                    ) != 0);
            RestoreDC(target, saved);
            success
        };
        draw_layer() || static_fallback(target, geometry, rows, language, palette, hovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Row {
        Row {
            id: "synthetic-result".into(),
            name: "пример.txt".into(),
            path: "/".into(),
            is_dir: false,
            size: 4,
            modified: 0,
            mime: "text/plain".into(),
            starred: false,
            archived: false,
            trashed: false,
        }
    }

    #[test]
    fn search_aligned_geometry_caps_rows_and_refuses_a_partially_clipped_result() {
        for dpi in [96, 144] {
            let p = |n| px(dpi, n);
            let client = Rect::new(0, 0, p(960), p(550));
            let anchor = Rect::new(p(243), p(10), p(568), p(44));
            let g = layout(anchor, client, dpi, 100).unwrap();
            assert_eq!(g.outer.x, anchor.x);
            assert_eq!(g.outer.w, anchor.w);
            assert_eq!(g.outer.y - anchor.bottom(), p(8));
            assert!(g.row(4).is_some());
            assert!(g.row(5).is_none());
            for i in 0..5 {
                let row = g.row(i).unwrap();
                assert_eq!(row.h, p(51));
                assert_eq!(g.hit(row.x + 1, row.y + row.h / 2), Some(i));
            }

            let second_bottom = g.row(1).unwrap().bottom();
            let tight_client = Rect::new(0, 0, client.w, second_bottom + p(3));
            let tight = layout(anchor, tight_client, dpi, 4).unwrap();
            assert!(tight.row(0).is_some());
            assert!(tight.row(1).is_none());
            assert!(tight.outer.bottom() <= tight_client.bottom());
            assert!(tight.damage().bottom() <= tight_client.bottom());
            let empty = layout(anchor, client, dpi, 0).unwrap();
            assert!(empty.row(0).is_none());
            assert_eq!(empty.outer.h, 2 * (p(1) + p(6)) + p(48));
            assert!(
                layout(
                    anchor,
                    Rect::new(0, 0, client.w, anchor.bottom() + p(15)),
                    dpi,
                    0
                )
                .is_none()
            );
        }
    }

    #[test]
    fn entrance_and_inverse_hits_share_physical_geometry_and_reduced_motion_snaps() {
        let a = Rect::new(236, 10, 600, 44);
        let c = Rect::new(0, 0, 1000, 600);
        let g = layout(a, c, 96, 5).unwrap();
        let initial = g.visual_outer(Duration::ZERO, false);
        assert!(initial.y >= g.outer.y + 12);
        assert!(initial.w < g.outer.w);
        assert_eq!(g.visual_opacity(Duration::ZERO, false), 0.0);
        let first = g.row(0).unwrap();
        assert_eq!(
            g.visual_hit(first.x + 5, first.y + 5, Duration::ZERO, false),
            None
        );

        let elapsed = Duration::from_millis(60);
        let v = g.visual_outer(elapsed, false);
        assert!(v.y > g.outer.y && v.y < initial.y);
        assert!(g.visual_opacity(elapsed, false) > 0.0 && g.visual_opacity(elapsed, false) < 1.0);
        for i in 0..5 {
            let r = g.row(i).unwrap();
            let mx = v.x + v.w / 2;
            let ry = r.y + r.h / 2 - g.outer.y;
            let my = v.y + ry * v.h / g.outer.h;
            assert_eq!(g.visual_hit(mx, my, elapsed, false), Some(i));
        }
        assert_eq!(g.visual_outer(Duration::ZERO, true), g.outer);
        assert_eq!(g.visual_opacity(Duration::ZERO, true), 1.0);
        assert_eq!(
            g.visual_hit(first.x + 5, first.y + 5, Duration::ZERO, true),
            Some(0)
        );
        assert_eq!(g.visual_outer(ENTRANCE, false), g.outer);
        assert_eq!(alpha(sample(ENTRANCE, false), 0.6), 153);
    }

    #[test]
    fn freshness_transition_uses_tailwind_opacity_curve_and_clamps_bad_inputs() {
        assert_eq!(FRESHNESS_DURATION, Duration::from_millis(150));
        assert_eq!(freshness_at(Duration::ZERO, 0.6, 1.0), 0.6);
        assert_eq!(freshness_at(FRESHNESS_DURATION, 0.6, 1.0), 1.0);
        // CSS default (.4,0,.2,1) is already about 0.776 eased at halfway.
        let mid = freshness_at(Duration::from_millis(75), 0.6, 1.0);
        assert!((0.90..0.92).contains(&mid));
        let reverse = freshness_at(Duration::ZERO, mid, 0.6);
        assert_eq!(reverse, mid);
        assert_eq!(freshness_at(FRESHNESS_DURATION, mid, 0.6), 0.6);
        assert_eq!(freshness_at(Duration::ZERO, -2.0, 4.0), 0.6);
        assert_eq!(freshness_at(Duration::ZERO, f32::NAN, 0.6), 1.0);
    }

    #[test]
    fn theme_labels_and_file_class_follow_the_pinned_quick_search() {
        let light = Palette::standard(false);
        let dark = Palette::standard(true);
        assert_eq!(colors(light).body, color(0xffffff));
        assert_eq!(colors(dark).body, color(0x141518));
        assert_eq!(colors(dark).hover, color(0x141414));
        assert_eq!(colors(light).hover, color(0xf0f4f9));
        let mut row = fixture();
        assert_eq!(caption(&row, &locale(Language::Russian)), "Файл • Мой диск");
        assert_eq!(
            caption(&row, &locale(Language::TraditionalChinese)),
            "檔案 • 我的雲端硬碟"
        );
        assert_eq!(glyph(&row, light), (Icon::FileText, color(0x1a73e8)));
        row.mime = "application/octet-stream".into();
        row.name = "clip.AVIF".into();
        assert_eq!(glyph(&row, dark), (Icon::FileImage, color(0xf28b82)));
        row.is_dir = true;
        assert_eq!(glyph(&row, dark), (Icon::FolderGlyph, color(0xc4c7c5)));
        assert_eq!(caption(&row, &locale(Language::Russian)), "Папка");
        assert_eq!(safe("A\u{202e}b\r\nc"), "Abc");
    }

    #[test]
    fn rounded_viewport_mask_and_bounded_shadow_leave_backdrop_outside_damage() {
        let g = layout(Rect::new(60, 10, 320, 44), Rect::new(0, 0, 440, 430), 96, 3).unwrap();
        assert_eq!(coverage(g.outer, g.radius(), g.outer.x, g.outer.y), 0);
        assert_eq!(
            coverage(g.outer, g.radius(), g.outer.x + g.outer.w / 2, g.outer.y),
            255
        );
        let shadow = Shadow::new(g);
        assert!(shadow.opacity(g.outer.x + g.outer.w / 2, g.outer.bottom() + 4) > 0);
        let extent = g.layer();
        // Adapt CSS 25/50/-12 to a bounded sampled raster; the stencil
        // tapers to zero before the permitted physical padding ends.
        assert_eq!(
            shadow.opacity(g.outer.x + g.outer.w / 2, extent.bottom()),
            0
        );
        assert_eq!(shadow.opacity(extent.x, g.outer.bottom()), 0);
        assert_eq!(shadow.opacity(g.outer.x + g.outer.w / 2, extent.y), 0);
    }

    #[test]
    fn windows_native_frames_alpha_blend_on_an_initialized_gdi_target() {
        use crate::motion_surface::tests::{OLD, Pixels};

        let viewport = Rect::new(0, 0, 460, 360);
        let a = Rect::new(60, 10, 360, 44);
        let g = layout(a, viewport, 96, 2).unwrap();
        let rows = [fixture(), fixture()];
        let palette = Palette::standard(true);
        let center = g.row(0).unwrap();
        let x = center.x + 10; // Solid hover color, away from the icon/text.
        let y = center.y + center.h / 2;

        let start = Pixels::new(viewport.w, viewport.h);
        assert!(unsafe {
            render(
                start.dc,
                g,
                &rows,
                Language::English,
                palette,
                Duration::ZERO,
                false,
                1.0,
                Some(0),
            )
        });
        assert_eq!(start.pixel(x, y), OLD);

        let mid = Pixels::new(viewport.w, viewport.h);
        assert!(unsafe {
            render(
                mid.dc,
                g,
                &rows,
                Language::English,
                palette,
                Duration::from_millis(60),
                false,
                1.0,
                Some(0),
            )
        });
        let hovered = colors(palette).hover;
        assert_ne!(mid.pixel(x, y), OLD);
        assert_ne!(mid.pixel(x, y), hovered);

        let end = Pixels::new(viewport.w, viewport.h);
        assert!(unsafe {
            render(
                end.dc,
                g,
                &rows,
                Language::English,
                palette,
                Duration::ZERO,
                true,
                1.0,
                Some(0),
            )
        });
        assert_eq!(end.pixel(x, y), hovered);
        let second = g.row(1).unwrap();
        assert_eq!(end.pixel(x, second.y + second.h / 2), colors(palette).body);
        assert_eq!(end.pixel(0, 0), OLD);
        assert_eq!(end.pixel(1, 100), OLD);
    }
}
