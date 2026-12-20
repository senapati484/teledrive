// SPDX-License-Identifier: GPL-3.0-only
//! Native Get Info from the pinned FileInfoDialog, not a generic message box.
//! Bounded read-only metadata; missing full-profile totals are never fabricated.
use super::window_modal_dialog_shell as shell;
use crate::{
    dialog_backdrop::Backdrop,
    icons::{self, Icon},
    motion::Policy,
    paint::{self, Rect},
    state::{Language, Row},
    theme::{self, Palette, color},
};
use cat::{FileCategory, TeleFile};
use re_teledrive_catalog as cat;
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{FILETIME, HWND, POINT, SYSTEMTIME},
    Graphics::Gdi::*,
};

#[derive(Clone)]
pub(super) struct FileInfo {
    pub name: String,
    pub mime: String,
    pub parent: String,
    pub is_directory: bool,
    pub total_bytes: Option<u64>,
    pub modified_ms: Option<u64>,
    pub encrypted: bool,
    pub offline: bool,
    pub starred: bool,
    pub folder: Option<FolderTotals>,
}
#[derive(Clone)]
pub(super) struct FolderTotals {
    pub files: u64,
    pub folders: u64,
    pub breakdown: Vec<Breakdown>,
}
#[derive(Clone, Copy)]
pub(super) struct Breakdown {
    pub category: FileCategory,
    pub count: u64,
    pub bytes: u64,
    /// Fraction in tenths of one percent, matching upstream Math.round.
    pub percent_tenths: u16,
}

impl FileInfo {
    /// Use only known ordinary navigation fields when the action has not
    /// opened the full account catalog. A directory Row size is not a sum.
    pub(super) fn from_row(row: &Row) -> Self {
        let parent = if row.is_dir {
            row.path.rsplit_once('/').map_or(
                "/",
                |(parent, _)| if parent.is_empty() { "/" } else { parent },
            )
        } else if row.path.is_empty() {
            "/"
        } else {
            &row.path
        };
        Self {
            name: row.name.clone(),
            mime: row.mime.clone(),
            parent: parent.into(),
            is_directory: row.is_dir,
            total_bytes: (!row.is_dir).then_some(row.size),
            modified_ms: (row.modified > 0 && !row.is_dir).then_some(row.modified),
            encrypted: false,
            offline: false,
            starred: row.starred,
            folder: None,
        }
    }
    /// Caller supplies the actual in-profile catalog, not a page or filter.
    /// No network query is made here; use None when a full index is unknown.
    pub(super) fn from_catalog(item: &TeleFile, all: &[TeleFile]) -> Self {
        let modified = |f: &TeleFile| f.number("uploadedAt").max(f.number("lastOpenedAt"));
        let is_directory = item.is_dir();
        let mut newest = modified(item);
        let mut bytes = (!is_directory).then_some(item.number("size"));
        let mut folder = None;
        if is_directory {
            let root = item.full_path();
            let prefix = format!("{root}/");
            let mut parts: Vec<Breakdown> = Vec::with_capacity(6);
            let (mut files, mut folders, mut total) = (0u64, 0u64, 0u64);
            for f in all {
                if f.id() == item.id() || f.flag("trashed") != item.flag("trashed") {
                    continue;
                }
                let parent = cat::normalize_path(f.folder_path());
                if parent != root && !parent.starts_with(&prefix) {
                    continue;
                }
                newest = newest.max(modified(f));
                if f.is_dir() {
                    folders = folders.saturating_add(1);
                    continue;
                }
                let n = f.number("size");
                files = files.saturating_add(1);
                total = total.saturating_add(n);
                let kind = cat::file_category(f);
                if let Some(p) = parts.iter_mut().find(|p| p.category == kind) {
                    p.count = p.count.saturating_add(1);
                    p.bytes = p.bytes.saturating_add(n);
                } else {
                    parts.push(Breakdown {
                        category: kind,
                        count: 1,
                        bytes: n,
                        percent_tenths: 0,
                    });
                }
            }
            for p in &mut parts {
                let (num, den) = if total > 0 {
                    (p.bytes, total)
                } else {
                    (p.count, files)
                };
                p.percent_tenths = if den == 0 {
                    0
                } else {
                    ((u128::from(num) * 1000 + u128::from(den) / 2) / u128::from(den)).min(1000)
                        as u16
                };
            }
            parts.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| b.count.cmp(&a.count)));
            bytes = Some(total);
            folder = Some(FolderTotals {
                files,
                folders,
                breakdown: parts,
            });
        }
        let encrypted = item.0.get("enc").is_some_and(|v| {
            !v.is_null()
                && v.as_bool() != Some(false)
                && v.as_str() != Some("")
                && v.as_u64() != Some(0)
        });
        Self {
            name: item.name().into(),
            mime: item.mime().into(),
            parent: cat::normalize_path(item.folder_path()),
            is_directory,
            total_bytes: bytes,
            modified_ms: (newest > 0).then_some(newest),
            encrypted,
            offline: item.flag("offline"),
            starred: item.flag("starred"),
            folder,
        }
    }
}

#[derive(Clone, Copy)]
enum Badge {
    Encrypted,
    Offline,
    Starred,
}
impl Badge {
    fn icon(self) -> Icon {
        match self {
            Self::Encrypted => Icon::Lock,
            Self::Offline => Icon::CheckCircle,
            Self::Starred => Icon::Star,
        }
    }
    fn label(self) -> &'static str {
        // The pinned files.info namespace has no translations for these
        // keys; React shows these English defaultValue strings even in ru.
        match self {
            Self::Encrypted => "End-to-end encrypted",
            Self::Offline => "Available offline",
            Self::Starred => "Starred",
        }
    }
    fn natural(self) -> i32 {
        match self {
            Self::Encrypted => 147,
            Self::Offline => 115,
            Self::Starred => 73,
        }
    }
    fn tone(self, p: Palette) -> (u32, u32, u32) {
        if p.high_contrast {
            return (p.surface, p.border, p.text);
        }
        let (bg, edge, text) = match self {
            Self::Encrypted => (
                p.by_theme(0xecfdf5, 0x002c22),
                color(0x00bc7d),
                p.by_theme(0x007a55, 0x5ee9b5),
            ),
            Self::Offline => (
                p.by_theme(0xeff6ff, 0x162456),
                color(0x2b7fff),
                p.by_theme(0x1447e6, 0x8ec5ff),
            ),
            Self::Starred => (
                p.by_theme(0xfffbeb, 0x461901),
                color(0xf59e0b),
                p.by_theme(0xbb4d00, 0xffd230),
            ),
        };
        let bg = if p.dark {
            theme::mix(shell::Colors::new(p).sheet, bg, 40)
        } else {
            bg
        };
        (bg, theme::mix(bg, edge, 20), text)
    }
}
#[derive(Clone, Copy)]
enum MetaKind {
    Size,
    Contents,
    Type,
    Location,
    Modified,
}
struct Meta {
    kind: MetaKind,
    label: &'static str,
    value: String,
}
struct Info<'a> {
    source: &'a FileInfo,
    panel: Rect,
    icon: Rect,
    title: Rect,
    badge: Vec<(Badge, Rect)>,
    meta: Rect,
    row_h: i32,
    rows: Vec<Meta>,
    breakdown: Option<LayoutBreakdown>,
    actions: [shell::Button; 1],
}
struct LayoutBreakdown {
    summary: Rect,
    bar: Rect,
    list: Rect,
    parts: Vec<Breakdown>,
    line: i32,
}

impl<'a> Info<'a> {
    fn new(client: Rect, dpi: u32, lang: Language, source: &'a FileInfo) -> Option<Self> {
        let mut rows = Vec::with_capacity(5);
        rows.push(Meta {
            kind: MetaKind::Size,
            label: if source.is_directory {
                "Total size"
            } else {
                "Size"
            },
            value: source.total_bytes.map_or_else(|| "—".into(), bytes_label),
        });
        if source.is_directory {
            rows.push(Meta {
                kind: MetaKind::Contents,
                label: "Contents",
                value: source.folder.as_ref().map_or_else(
                    || "—".into(),
                    |f| format!("{} files, {} folders", f.files, f.folders),
                ),
            });
        }
        rows.extend([
            Meta {
                kind: MetaKind::Type,
                label: "Type",
                value: if source.is_directory {
                    "Folder".into()
                } else if source.mime.is_empty() {
                    "application/octet-stream".into()
                } else {
                    source.mime.clone()
                },
            },
            Meta {
                kind: MetaKind::Location,
                label: "Location",
                value: if source.parent.is_empty() {
                    "/".into()
                } else {
                    source.parent.clone()
                },
            },
            Meta {
                kind: MetaKind::Modified,
                label: "Last modified",
                value: source.modified_ms.map_or_else(|| "—".into(), datetime),
            },
        ]);
        let p = |n| paint::px(dpi, n);
        let width = (client.w - p(32)).min(p(448));
        if width < p(250) {
            return None;
        }
        let pad = if client.w >= p(640) { p(24) } else { p(20) };
        let body = width - 2 * pad;
        let has_parts = source
            .folder
            .as_ref()
            .is_some_and(|t| !t.breakdown.is_empty());
        let mut badges = Vec::with_capacity(3);
        let (mut bx, mut by) = (0, 0);
        for (yes, b) in [
            (source.encrypted, Badge::Encrypted),
            (source.offline, Badge::Offline),
            (source.starred, Badge::Starred),
        ] {
            if !yes {
                continue;
            }
            let w = p(b.natural()).min(body);
            if bx + w > body {
                bx = 0;
                by += p(26);
            }
            badges.push((b, Rect::new(bx, by, w, p(20))));
            bx += w + p(6);
        }
        let badge_h = if badges.is_empty() { 0 } else { by + p(20) };
        let max_h = client.h - p(28);
        let meta_y = pad + p(40) + p(16) + badge_h + p(14);
        let mut row_h = p(36);
        let mut line_h = p(22);
        let parts_count = source
            .folder
            .as_ref()
            .map_or(0, |f| f.breakdown.len().min(6));
        let block = |line| {
            if has_parts {
                p(18) + p(16) + p(10) + p(10) + p(10) + ((parts_count + 1) / 2) as i32 * line
            } else {
                0
            }
        };
        let mut h = meta_y + rows.len() as i32 * row_h + 2 + block(line_h) + pad;
        if h > max_h {
            row_h = p(30);
            line_h = p(17);
            h = meta_y + rows.len() as i32 * row_h + 2 + block(line_h) + pad;
        }
        if h > max_h {
            return None;
        }
        let x = client.x + (client.w - width) / 2;
        let y = client.y + (client.h - h) / 2;
        let panel = Rect::new(x, y, width, h);
        for (_, r) in &mut badges {
            r.x += x + pad;
            r.y += y + pad + p(56);
        }
        let meta = Rect::new(x + pad, y + meta_y, body, rows.len() as i32 * row_h + 2);
        let breakdown = source
            .folder
            .as_ref()
            .filter(|f| !f.breakdown.is_empty())
            .map(|f| {
                let start = meta.bottom() + p(18);
                LayoutBreakdown {
                    summary: Rect::new(x + pad, start, body, p(16)),
                    bar: Rect::new(x + pad, start + p(26), body, p(10)),
                    list: Rect::new(
                        x + pad,
                        start + p(46),
                        body,
                        ((parts_count + 1) / 2) as i32 * line_h,
                    ),
                    parts: f.breakdown.iter().take(6).copied().collect(),
                    line: line_h,
                }
            });
        let icon = Rect::new(x + pad, y + pad, p(40), p(40));
        let title = Rect::new(
            icon.right() + p(12),
            icon.y,
            (panel.right() - p(53) - (icon.right() + p(12))).max(0),
            icon.h,
        );
        Some(Self {
            source,
            panel,
            icon,
            title,
            badge: badges,
            meta,
            row_h,
            rows,
            breakdown,
            actions: [shell::Button {
                kind: shell::ButtonKind::Close,
                rect: Rect::new(panel.right() - p(48), y + p(16), p(32), p(32)),
                label: shell::close_label(lang),
            }],
        })
    }
}
impl shell::Content for Info<'_> {
    fn title(&self) -> &str {
        &self.source.name
    }
    fn panel(&self) -> Rect {
        self.panel
    }
    fn buttons(&self) -> &[shell::Button] {
        &self.actions
    }
    fn draw(&self, dc: HDC, pose: shell::Pose) {
        let p = pose.palette;
        let colors = shell::Colors::new(p);
        let d = |n| pose.p(n);
        let icon = pose.rect(self.icon);
        let icon_bg = if p.high_contrast {
            p.surface
        } else {
            p.by_theme(0xf0f4f9, 0x1e2024)
        };
        shell::box_fill(dc, icon, d(12), icon_bg, None);
        let (shape, ink, bg) = file_visual(self.source, p);
        if !self.source.is_directory && !p.high_contrast {
            // Pinned FileIcon uses its own faint type-aware rounded inner tile.
            shell::box_fill(dc, icon.inset(d(3), d(3)), d(11), bg, None);
        }
        icons::draw_with_stroke(
            dc,
            shape,
            icon.win(),
            if self.source.is_directory { 24 } else { 28 },
            pose.dpi,
            ink,
            1.75,
        );
        shell::label(
            dc,
            pose.rect(self.title),
            &self.source.name,
            pose.dpi,
            16,
            600,
            colors.title,
            shell::SINGLE,
        );
        for &(badge, r) in &self.badge {
            let r = pose.rect(r);
            let (bg, border, ink) = badge.tone(p);
            shell::box_fill(dc, r, d(10), bg, Some(border));
            let glyph = Rect::new(r.x + d(9), r.y, d(12), r.h);
            icons::draw(dc, badge.icon(), glyph.win(), 12, pose.dpi, ink);
            let text = Rect::new(
                glyph.right() + d(4),
                r.y,
                (r.right() - d(5) - glyph.right()).max(0),
                r.h,
            );
            shell::label(
                dc,
                text,
                badge.label(),
                pose.dpi,
                11,
                500,
                ink,
                shell::SINGLE,
            );
        }
        self.draw_rows(dc, pose);
        if let Some(layout) = &self.breakdown {
            draw_breakdown(dc, layout, pose);
        }
    }
}
impl Info<'_> {
    fn draw_rows(&self, dc: HDC, pose: shell::Pose) {
        let p = pose.palette;
        let d = |n| pose.p(n);
        let surface = if p.high_contrast {
            p.surface
        } else {
            p.by_theme(0xf8fafc, 0x0c0d0f)
        };
        let edge = if p.high_contrast {
            p.border
        } else if p.dark {
            theme::mix(surface, color(0xffffff), 6)
        } else {
            p.by_theme(0xe9edf2, 0xe9edf2)
        };
        let separator = if p.high_contrast {
            p.border
        } else if p.dark {
            edge
        } else {
            p.by_theme(0xf1f5f9, 0xf1f5f9)
        };
        let hint = if p.high_contrast {
            p.text
        } else {
            p.by_theme(0x747775, 0x8e918f)
        };
        let value = if p.high_contrast {
            p.text
        } else {
            p.by_theme(0x1f1f1f, 0xe3e3e3)
        };
        let secondary = if p.high_contrast {
            p.text
        } else {
            p.by_theme(0x444746, 0xc4c7c5)
        };
        let outer = pose.rect(self.meta);
        shell::box_fill(dc, outer, d(12), surface, Some(edge));
        let mut mono = LOGFONTW {
            lfHeight: -d(11),
            lfWeight: 400,
            lfQuality: paint::font_quality() as u8,
            ..Default::default()
        };
        let name = theme::wide("Consolas");
        mono.lfFaceName[..name.len()].copy_from_slice(&name);
        let mono = unsafe { CreateFontIndirectW(&mono) };
        for (i, row) in self.rows.iter().enumerate() {
            let r = pose.rect(Rect::new(
                self.meta.x + paint::px(pose.dpi, 14),
                self.meta.y + 1 + i as i32 * self.row_h,
                self.meta.w - 2 * paint::px(pose.dpi, 14),
                self.row_h,
            ));
            if i > 0 {
                unsafe {
                    crate::motion_surface::fill(dc, Rect::new(r.x, r.y, r.w, 1), separator);
                }
            }
            let slot = Rect::new(r.x, r.y, d(14), r.h);
            match row.kind {
                MetaKind::Size => icons::draw(dc, Icon::HardDrive, slot.win(), 14, pose.dpi, hint),
                MetaKind::Contents => icons::draw(dc, Icon::Folder, slot.win(), 14, pose.dpi, hint),
                MetaKind::Type => icons::draw(dc, Icon::FileText, slot.win(), 14, pose.dpi, hint),
                MetaKind::Location => pin_icon(dc, slot, hint, pose.dpi),
                MetaKind::Modified => icons::draw(dc, Icon::Clock, slot.win(), 14, pose.dpi, hint),
            }
            let label_x = slot.right() + d(8);
            let right = r.right();
            let left_width = (r.w * 45 / 100).max(d(45));
            let val = Rect::new(
                label_x + left_width,
                r.y,
                (right - label_x - left_width).max(0),
                r.h,
            );
            shell::label(
                dc,
                Rect::new(label_x, r.y, left_width - d(8), r.h),
                row.label,
                pose.dpi,
                12,
                400,
                hint,
                shell::SINGLE,
            );
            match row.kind {
                MetaKind::Location | MetaKind::Type => shell::native_label(
                    dc,
                    val,
                    &row.value,
                    mono,
                    secondary,
                    shell::SINGLE | DT_RIGHT,
                ),
                MetaKind::Size => shell::label(
                    dc,
                    val,
                    &row.value,
                    pose.dpi,
                    12,
                    600,
                    value,
                    shell::SINGLE | DT_RIGHT,
                ),
                MetaKind::Contents => shell::label(
                    dc,
                    val,
                    &row.value,
                    pose.dpi,
                    12,
                    500,
                    value,
                    shell::SINGLE | DT_RIGHT,
                ),
                MetaKind::Modified => shell::label(
                    dc,
                    val,
                    &row.value,
                    pose.dpi,
                    12,
                    500,
                    secondary,
                    shell::SINGLE | DT_RIGHT,
                ),
            }
        }
        if !mono.is_null() {
            unsafe {
                DeleteObject(mono);
            }
        }
    }
}
fn file_visual(f: &FileInfo, p: Palette) -> (Icon, u32, u32) {
    let c = |a, b| p.by_theme(a, b);
    let m = f.mime.as_str();
    let n = f.name.to_ascii_lowercase();
    let ext = n.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    let (icon, ink, bg) = if f.is_directory {
        (Icon::FolderGlyph, p.secondary_text, c(0xf1f5f9, 0x161719))
    } else if m.starts_with("image/") {
        (
            Icon::FileImage,
            c(0xea4335, 0xf28b82),
            c(0xfef2f2, 0x301a21),
        )
    } else if m.starts_with("video/") {
        (
            Icon::FileVideo,
            c(0xea4335, 0xf28b82),
            c(0xfef2f2, 0x301a21),
        )
    } else if m.starts_with("audio/") {
        (
            Icon::FileAudio,
            c(0xa142f4, 0xd7aefb),
            c(0xfaf5ff, 0x271b34),
        )
    } else if m == "application/pdf" || ext == "pdf" {
        (Icon::FileText, c(0xea4335, 0xf28b82), c(0xfef2f2, 0x301a21))
    } else if matches!(ext, "csv" | "ods" | "xls" | "xlsx") || m.contains("spreadsheet") {
        (
            Icon::FileSpreadsheet,
            c(0x1e8e3e, 0x81c995),
            c(0xecfdf5, 0x132c2c),
        )
    } else if matches!(ext, "ppt" | "pptx" | "odp") || m.contains("presentation") {
        (Icon::FileText, c(0xf9ab00, 0xfdd663), c(0xfffbeb, 0x2d2318))
    } else if matches!(ext, "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "xz") || m.contains("zip")
    {
        (
            Icon::FileArchive,
            c(0xf29900, 0xfdd663),
            c(0xfffbeb, 0x2d2318),
        )
    } else if matches!(
        ext,
        "js" | "ts"
            | "rs"
            | "json"
            | "xml"
            | "py"
            | "html"
            | "css"
            | "c"
            | "cpp"
            | "java"
            | "sh"
            | "kt"
    ) {
        (Icon::FileCode, c(0x1a73e8, 0x8ab4f8), c(0xeff6ff, 0x17243b))
    } else if m.starts_with("text/")
        || m.contains("wordprocessing")
        || matches!(ext, "doc" | "docx" | "odt" | "md" | "txt")
    {
        (Icon::FileText, c(0x1a73e8, 0x8ab4f8), c(0xeff6ff, 0x17243b))
    } else {
        (Icon::File, c(0x5f6368, 0x9aa0a6), c(0xf1f5f9, 0x161719))
    };
    (icon, if p.high_contrast { p.text } else { ink }, bg)
}
fn category(c: FileCategory) -> (&'static str, u32) {
    match c {
        FileCategory::Images => ("Images", color(0x0ea5e9)),
        FileCategory::Videos => ("Videos", color(0x8b5cf6)),
        FileCategory::Audio => ("Audio", color(0xf59e0b)),
        FileCategory::Documents => ("Documents", color(0x10b981)),
        FileCategory::Archives => ("Archives", color(0xf43f5e)),
        FileCategory::Other => ("Other", color(0x94a3b8)),
    }
}
fn part_widths(parts: &[Breakdown], width: i32) -> Vec<i32> {
    if width <= 0 || parts.is_empty() {
        return vec![];
    }
    // CSS keeps a 2%-wide marker for tiny categories, then flex-shrinks
    // the full row proportionally. A normalized cumulative layout avoids
    // rounding gaps and the final segment reaches the right edge exactly.
    let weights: Vec<u64> = parts
        .iter()
        .map(|s| u64::from(s.percent_tenths.clamp(20, 1000)))
        .collect();
    let sum: u64 = weights.iter().sum();
    let (mut so_far, mut last) = (0u64, 0i32);
    weights
        .into_iter()
        .map(|w| {
            so_far += w;
            let right = (so_far * u64::from(width as u32) / sum) as i32;
            let result = right - last;
            last = right;
            result
        })
        .collect()
}
fn draw_breakdown(dc: HDC, l: &LayoutBreakdown, pose: shell::Pose) {
    let p = pose.palette;
    let d = |n| pose.p(n);
    let text = if p.high_contrast {
        p.text
    } else {
        p.by_theme(0x444746, 0xc4c7c5)
    };
    let hint = if p.high_contrast {
        p.text
    } else {
        p.by_theme(0x747775, 0x8e918f)
    };
    shell::label(
        dc,
        pose.rect(l.summary),
        "STORAGE BREAKDOWN",
        pose.dpi,
        11,
        600,
        hint,
        shell::SINGLE,
    );
    let bar = pose.rect(l.bar);
    let base = if p.high_contrast {
        p.surface
    } else {
        p.by_theme(0xf1f5f9, 0x1c1e23)
    };
    shell::box_fill(dc, bar, d(5), base, None);
    unsafe {
        let region = CreateRoundRectRgn(
            bar.x,
            bar.y,
            bar.right() + 1,
            bar.bottom() + 1,
            bar.h,
            bar.h,
        );
        let saved = SaveDC(dc);
        if !region.is_null() && saved != 0 && ExtSelectClipRgn(dc, region, RGN_AND) != ERROR {
            let mut x = bar.x;
            for (part, w) in l.parts.iter().zip(part_widths(&l.parts, bar.w)) {
                if w > 0 {
                    crate::motion_surface::fill(
                        dc,
                        Rect::new(x, bar.y, w, bar.h),
                        if p.high_contrast {
                            p.primary
                        } else {
                            category(part.category).1
                        },
                    );
                    x += w;
                }
            }
        }
        if saved != 0 {
            RestoreDC(dc, saved);
        }
        if !region.is_null() {
            DeleteObject(region);
        }
    }
    let width = (l.list.w - paint::px(pose.dpi, 16)) / 2;
    for (i, part) in l.parts.iter().enumerate() {
        let col = (i % 2) as i32;
        let r = pose.rect(Rect::new(
            l.list.x + col * (width + paint::px(pose.dpi, 16)),
            l.list.y + (i / 2) as i32 * l.line,
            width,
            l.line,
        ));
        let (name, ink) = category(part.category);
        let dot = Rect::new(r.x, r.y + (r.h - d(8)) / 2, d(8), d(8));
        shell::box_fill(
            dc,
            dot,
            d(4),
            if p.high_contrast { p.primary } else { ink },
            None,
        );
        let right = Rect::new(r.right() - d(57), r.y, d(57), r.h);
        let left = Rect::new(
            dot.right() + d(6),
            r.y,
            (right.x - dot.right() - d(10)).max(0),
            r.h,
        );
        shell::label(
            dc,
            left,
            &format!("{name} ({})", part.count),
            pose.dpi,
            12,
            400,
            text,
            shell::SINGLE,
        );
        shell::label(
            dc,
            right,
            &bytes_label(part.bytes),
            pose.dpi,
            12,
            500,
            secondary_or_text(p),
            shell::SINGLE | DT_RIGHT,
        );
    }
}
fn secondary_or_text(p: Palette) -> u32 {
    if p.high_contrast {
        p.text
    } else {
        p.by_theme(0x444746, 0xc4c7c5)
    }
}

fn bytes_label(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["B", "KB", "MB", "GB", "TB", "PB"];
    let mut value = bytes as f64;
    let mut tier = 0;
    while value >= 1024.0 && tier < UNITS.len() - 1 {
        value /= 1024.0;
        tier += 1;
    }
    if tier == 0 || value >= 100.0 {
        format!("{} {}", value.round() as u64, UNITS[tier])
    } else {
        format!("{value:.1} {}", UNITS[tier])
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn FileTimeToSystemTime(input: *const FILETIME, out: *mut SYSTEMTIME) -> i32;
    fn SystemTimeToTzSpecificLocalTime(
        zone: *const core::ffi::c_void,
        utc: *const SYSTEMTIME,
        out: *mut SYSTEMTIME,
    ) -> i32;
    fn GetDateFormatEx(
        locale: *const u16,
        flags: u32,
        date: *const SYSTEMTIME,
        format: *const u16,
        out: *mut u16,
        len: i32,
        calendar: *const u16,
    ) -> i32;
    fn GetTimeFormatEx(
        locale: *const u16,
        flags: u32,
        time: *const SYSTEMTIME,
        format: *const u16,
        out: *mut u16,
        len: i32,
    ) -> i32;
}
fn datetime(ms: u64) -> String {
    if ms == 0 || ms > 253402300799999 {
        return "—".into();
    }
    let Some(ticks) = ms
        .checked_mul(10_000)
        .and_then(|n| n.checked_add(116_444_736_000_000_000))
    else {
        return "—".into();
    };
    let f = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let fmt = theme::wide("d MMM yyyy");
    let (mut day, mut time) = ([0u16; 80], [0u16; 80]);
    unsafe {
        if FileTimeToSystemTime(&f, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0
        {
            return paint::date(ms);
        }
        let n = GetDateFormatEx(
            null(),
            0,
            &local,
            fmt.as_ptr(),
            day.as_mut_ptr(),
            day.len() as i32,
            null(),
        );
        let t = GetTimeFormatEx(
            null(),
            2,
            &local,
            null(),
            time.as_mut_ptr(),
            time.len() as i32,
        ); // TIME_NOSECONDS
        if n <= 1 || t <= 1 {
            return paint::date(ms);
        }
        format!(
            "{}, {}",
            String::from_utf16_lossy(&day[..n as usize - 1]),
            String::from_utf16_lossy(&time[..t as usize - 1])
        )
    }
}

/// Pinned Lucide MapPin's two-path contour, in its 24-unit coordinate space.
fn pin_icon(dc: HDC, slot: Rect, ink: u32, dpi: u32) {
    let w = paint::px(dpi, 14).min(slot.w).min(slot.h);
    let r = Rect::new(slot.x + (slot.w - w) / 2, slot.y + (slot.h - w) / 2, w, w);
    let draw = |mask: HDC| unsafe {
        let v = |f: f64| ((r.w as f64 * 4.0 / 24.0) * f).round() as i32;
        let brush = LOGBRUSH {
            lbStyle: BS_SOLID,
            lbColor: 0xffffff,
            lbHatch: 0,
        };
        let pen = ExtCreatePen(
            (PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND) as u32,
            v(2.0).max(1) as u32,
            &brush,
            0,
            null(),
        );
        if pen.is_null() {
            return false;
        }
        let old = SelectObject(mask, pen);
        let old_brush = SelectObject(mask, GetStockObject(NULL_BRUSH));
        BeginPath(mask);
        MoveToEx(mask, v(20.0), v(10.0), null_mut());
        let bezier = |seq: [(f64, f64); 3]| {
            let pts = seq.map(|(x, y)| POINT { x: v(x), y: v(y) });
            PolyBezierTo(mask, pts.as_ptr(), 3)
        };
        bezier([(20.0, 14.99), (14.46, 20.19), (12.60, 21.80)]);
        bezier([(12.24, 22.10), (11.76, 22.10), (11.40, 21.80)]);
        bezier([(9.54, 20.19), (4.0, 14.99), (4.0, 10.0)]);
        bezier([(4.0, 5.58), (7.58, 2.0), (12.0, 2.0)]);
        bezier([(16.42, 2.0), (20.0, 5.58), (20.0, 10.0)]);
        CloseFigure(mask);
        Ellipse(mask, v(9.0), v(7.0), v(15.0), v(13.0));
        let ok = EndPath(mask) != 0 && StrokePath(mask) != 0;
        SelectObject(mask, old_brush);
        SelectObject(mask, old);
        DeleteObject(pen);
        ok
    };
    let completed = std::cell::Cell::new(true);
    if !unsafe {
        crate::native_aa::icon_mask(dc, 0x5444_5049_4e01, r.x, r.y, r.w, r.h, ink, |mask| {
            completed.set(draw(mask))
        })
    } || !completed.get()
    {
        icons::draw(dc, Icon::FolderInput, slot.win(), 14, dpi, ink);
    }
}

pub(super) unsafe fn show(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    policy: Policy,
    backdrop: Option<Backdrop>,
    info: &FileInfo,
) {
    let dpi = dpi.clamp(72, 768);
    if let Some(blueprint) = shell::client(owner).and_then(|c| Info::new(c, dpi, language, info)) {
        unsafe {
            shell::run(owner, dpi, palette, policy, backdrop, &blueprint);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn item(value: serde_json::Value) -> TeleFile {
        TeleFile(value.as_object().unwrap().clone())
    }
    #[test]
    fn counts_recursive_same_trash_descendants_without_prefix_collisions() {
        let root = item(
            json!({"id":"1","name":"A","folderPath":"/","mime":"inode/directory","uploadedAt":1000}),
        );
        let set = [
            root.clone(),
            item(
                json!({"id":"2","name":"doc.txt","mime":"text/plain","folderPath":"/A/b","size":1024,"uploadedAt":5000,"lastOpenedAt":1500}),
            ),
            item(
                json!({"id":"3","name":"b","mime":"inode/directory","folderPath":"/A","lastOpenedAt":2000}),
            ),
            item(json!({"id":"4","name":"other","folderPath":"/AB","size":1024})),
            item(json!({"id":"5","name":"old","folderPath":"/A","size":4096,"trashed":true})),
        ];
        let info = FileInfo::from_catalog(&root, &set);
        assert_eq!(info.total_bytes, Some(1024));
        assert_eq!(info.modified_ms, Some(5000));
        let stats = info.folder.unwrap();
        assert_eq!((stats.files, stats.folders), (1, 1));
        assert_eq!(stats.breakdown[0].percent_tenths, 1000);
    }
    #[test]
    fn size_and_storage_bar_use_pinned_units_and_exact_extent() {
        assert_eq!(bytes_label(0), "0 B");
        assert_eq!(bytes_label(1024), "1.0 KB");
        assert_eq!(bytes_label(128 * 1024), "128 KB");
        let parts = [
            Breakdown {
                category: FileCategory::Images,
                count: 2,
                bytes: 1000,
                percent_tenths: 999,
            },
            Breakdown {
                category: FileCategory::Other,
                count: 1,
                bytes: 1,
                percent_tenths: 1,
            },
        ];
        let widths = part_widths(&parts, 300);
        assert_eq!(widths.iter().sum::<i32>(), 300);
        assert!(widths[1] > 1);
        assert_eq!(datetime(0), "—");
    }
}
