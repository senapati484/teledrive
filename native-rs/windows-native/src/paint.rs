//! GDI client chrome and bounded viewport painting. Geometry and hit tests share one layout.
use crate::{
    icons::{Icon, draw, draw_original_stroke},
    state::{DateRange, Language, Row, Scope, SizeRange, Snapshot, Theme},
    theme::{Palette, color, mix, wide},
};
use re_teledrive::native_session::Thumbnail;
use re_teledrive_catalog::{FileCategory, ViewSort};
use std::{
    cell::{Cell, RefCell},
    ptr::null_mut,
    rc::Rc,
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{
        DI_NOMIRROR, DI_NORMAL, DrawIconEx, SPI_GETFONTSMOOTHING, SystemParametersInfoW,
    },
};

const HEADER_BRAND: &str = "RE-TeleDrive";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn win(self) -> RECT {
        RECT {
            left: self.x,
            top: self.y,
            right: self.x + self.w,
            bottom: self.y + self.h,
        }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    pub fn inset(self, x: i32, y: i32) -> Self {
        Self::new(
            self.x + x,
            self.y + y,
            (self.w - 2 * x).max(0),
            (self.h - 2 * y).max(0),
        )
    }
    pub(crate) fn overlap(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let w = self.right().min(other.right()) - x;
        let h = self.bottom().min(other.bottom()) - y;
        (w > 0 && h > 0).then_some(Self::new(x, y, w, h))
    }
    pub fn from_win(r: RECT) -> Self {
        Self::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
    pub(crate) fn right(self) -> i32 {
        self.x + self.w
    }
    pub(crate) fn bottom(self) -> i32 {
        self.y + self.h
    }
}

pub const NAV: [Scope; 7] = [
    Scope::Drive,
    Scope::Recent,
    Scope::Starred,
    Scope::Archived,
    Scope::Trash,
    Scope::Backups,
    Scope::Settings,
];
pub const CATEGORIES: [Option<FileCategory>; 6] = [
    None,
    Some(FileCategory::Documents),
    Some(FileCategory::Zip),
    Some(FileCategory::Images),
    Some(FileCategory::Videos),
    Some(FileCategory::Audio),
];
const CATEGORY_CAPTIONS: [(&str, &str); CATEGORIES.len()] = [
    ("All", "Все"),
    ("Documents", "Документы"),
    ("ZIP", "ZIP"),
    ("Images", "Изображения"),
    ("Videos", "Видео"),
    ("Audio", "Аудио"),
];
const CHIP_COUNT: usize = CATEGORIES.len() + 2;

#[derive(Clone, Copy, PartialEq, Eq)]
struct ChipCaption {
    label: &'static str,
    selected: bool,
    icon: bool,
    side_pad: i32,
}
fn chip_captions(s: &Snapshot) -> [ChipCaption; CHIP_COUNT] {
    std::array::from_fn(|i| match i {
        i if i < CATEGORIES.len() => {
            let (en, ru) = CATEGORY_CAPTIONS[i];
            let selected = s.category == CATEGORIES[i];
            ChipCaption {
                label: t(s.language, en, ru),
                selected,
                icon: selected,
                side_pad: 14,
            }
        }
        i if i == CATEGORIES.len() => ChipCaption {
            label: date_filter_label(s.language, s.filters.date),
            selected: !matches!(s.filters.date, DateRange::All),
            icon: true,
            side_pad: 12,
        },
        _ => ChipCaption {
            label: size_filter_label(s.language, s.filters.size),
            selected: !matches!(s.filters.size, SizeRange::All),
            icon: true,
            side_pad: 12,
        },
    })
}
fn chip_natural_width(dpi: u32, spec: ChipCaption, measured: i32) -> i32 {
    // 1-DIP border each side, desktop 14/12-DIP padding, then the
    // conditional 14-DIP glyph and its 6-DIP gap. The native hit slot is
    // identical to this auto-width box: only the later press changes ink.
    let p = |n| px(dpi, n);
    measured + 2 * (p(1) + p(spec.side_pad)) + if spec.icon { p(14) + p(6) } else { 0 }
}
type ChipMetrics = (u32, [ChipCaption; CHIP_COUNT], [i32; CHIP_COUNT]);
thread_local! {
    static CHIP_METRICS: Cell<Option<ChipMetrics>> = const { Cell::new(None) };
}
fn measure_chip_widths(dpi: u32, s: &Snapshot) -> [i32; CHIP_COUNT] {
    let captions = chip_captions(s);
    CHIP_METRICS.with(|cache| {
        if let Some((old_dpi, old_captions, widths)) = cache.get()
            && old_dpi == dpi
            && old_captions == captions
        {
            return widths;
        }
        unsafe {
            // Same loaded face, size, weight and mapping as the renderer.
            // Two fonts for seven bounded labels, then cache the pixel
            // advances so normal hover/animation never creates measure DCs.
            let dc = CreateCompatibleDC(null_mut());
            let quality = font_quality();
            let regular = font_with_quality(dpi, 12, 500, quality);
            let selected = font_with_quality(dpi, 12, 600, quality);
            let mut exact = !dc.is_null() && !regular.is_null() && !selected.is_null();
            let widths = captions.map(|spec| {
                let font = if spec.selected { selected } else { regular };
                let measured = if dc.is_null() || font.is_null() {
                    0
                } else {
                    text_advance(dc, font, spec.label)
                };
                exact &= measured > 0;
                // Conservative 1-em per scalar only if GDI measurement fails;
                // never truncate pre-emptively just to stay on one row.
                let width = if measured > 0 {
                    measured + 1
                } else {
                    (spec.label.chars().count().min(64) as i32) * px(dpi, 12)
                };
                chip_natural_width(dpi, spec, width)
            });
            if !regular.is_null() {
                DeleteObject(regular);
            }
            if !selected.is_null() {
                DeleteObject(selected);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            if exact {
                cache.set(Some((dpi, captions, widths)));
            }
            widths
        }
    })
}

type ToolbarMetrics = (u32, Language, ViewSort, i32, i32);
thread_local! {
    static TOOLBAR_METRICS: Cell<Option<ToolbarMetrics>> = const { Cell::new(None) };
}
fn measure_toolbar_widths(dpi: u32, language: Language, sort: ViewSort) -> (i32, i32) {
    TOOLBAR_METRICS.with(|cache| {
        if let Some((d, l, v, folder, sort_width)) = cache.get()
            && d == dpi
            && l == language
            && v == sort
        // list and grid use the same text widths
        {
            return (folder, sort_width);
        }
        let measure = |name: &str, dc: HDC, font: HFONT| {
            let measured = if dc.is_null() || font.is_null() {
                0
            } else {
                unsafe { text_advance(dc, font, name) }
            };
            let width = if measured > 0 {
                measured + 1
            } else {
                px(dpi, 12) * name.chars().count().min(96) as i32
            };
            (
                width + 2 * (px(dpi, 12) + px(dpi, 1)) + px(dpi, 14) + px(dpi, 6),
                measured > 0,
            )
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            let font = font_with_quality(dpi, 12, 500, font_quality());
            let (folder, folder_exact) = measure(new_folder_label(language), dc, font);
            let (sort_width, sort_exact) = measure(&sort_trigger_label(language, sort), dc, font);
            if !font.is_null() {
                DeleteObject(font);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            if folder_exact && sort_exact {
                cache.set(Some((dpi, language, sort, folder, sort_width)));
            }
            (folder, sort_width)
        }
    })
}

pub const SORTS: [ViewSort; 7] = [
    ViewSort::NameAsc,
    ViewSort::NameDesc,
    ViewSort::DateDesc,
    ViewSort::DateAsc,
    ViewSort::SizeDesc,
    ViewSort::SizeAsc,
    ViewSort::Relevance,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hit {
    Nothing,
    Nav(usize),
    Brand,
    New,
    NewFolderDialog,
    Search,
    SearchClear,
    AccountAvatar,
    Settings,
    Theme,
    Refresh,
    ToggleView,
    Sort,
    Filters, // Legacy grouped fallback for unusually tiny clients.
    DateFilter,
    SizeFilter,
    Category(usize),
    Bread(usize),
    Cell(usize),
    Check(usize),
    CheckAll,
    RowMenu(usize),
    EmptyUpload,
    EmptyCreate,
    ScrollThumb,
    ScrollTrack,
    SetTheme(Theme),
    SetLanguage(Language),
    Logout,
    Auth,
    AuthQr,
}

#[derive(Clone, Copy)]
struct GridBand {
    first: usize,
    count: usize,
    heading: i32,
    rows_y: i32,
    row_h: i32,
    rows_end: i32,
    card_h: i32,
    folders: bool,
}
impl GridBand {
    fn new(
        first: usize,
        count: usize,
        heading: i32,
        cols: usize,
        head_h: i32,
        card_h: i32,
        gap: i32,
        folders: bool,
    ) -> Self {
        let rows_y = heading.saturating_add(head_h);
        let row_h = card_h + gap;
        let extent = (count.div_ceil(cols).min(i32::MAX as usize) as i32)
            .saturating_mul(row_h)
            .saturating_sub(gap);
        Self {
            first,
            count,
            heading,
            rows_y,
            row_h,
            rows_end: rows_y.saturating_add(extent),
            card_h,
            folders,
        }
    }
    fn covers(self, index: usize) -> bool {
        index >= self.first && index - self.first < self.count
    }
}

/// Device-pixel scrollbar geometry; paint, capture and hit tests share it.
#[derive(Clone, Copy, Debug)]
pub struct Scrollbar {
    pub track: Rect,
    pub thumb: Rect,
    max_scroll: i32,
}
impl Scrollbar {
    pub fn offset_at(self, pointer_y: i32, grip: i32) -> i32 {
        let travel = i64::from(self.track.h - self.thumb.h);
        if travel <= 0 {
            return 0;
        }
        let grip = grip.clamp(0, self.thumb.h - 1);
        let pixel =
            (i64::from(pointer_y) - i64::from(grip) - i64::from(self.track.y)).clamp(0, travel);
        ((pixel * i64::from(self.max_scroll) + travel / 2) / travel) as i32
    }
}

#[derive(Clone, Copy)]
struct HeaderTools {
    theme: Rect,
    settings: Rect,
    avatar: Rect,
    ready: bool,
}
impl HeaderTools {
    fn new(right: i32, height: i32, dpi: u32, ready: bool) -> Self {
        let p = |z| px(dpi, z);
        let gap = p(8);
        let left = right - p(16);
        let centered =
            |right, size| Rect::new(right - p(size), (height - p(size)) / 2, p(size), p(size));
        let avatar = centered(left, 36);
        let settings = if ready {
            centered(avatar.x - gap, 40)
        } else {
            centered(left, 40)
        };
        let theme = centered(settings.x - gap, 40);
        Self {
            theme,
            settings,
            avatar,
            ready,
        }
    }
}

#[derive(Clone, Copy)]
struct DriveTools {
    refresh: Rect,
    folder: Rect,
    toggle: Rect,
}
impl DriveTools {
    fn new(x: i32, y: i32, width: i32, dpi: u32, folder_width: Option<i32>) -> Self {
        let p = |z| px(dpi, z);
        let right = x + width;
        let gap = p(6);
        let centered = |left, width, height| Rect::new(left, y - p(height) / 2, width, p(height));
        let toggle = centered(right - p(36), p(36), 36);
        let max_folder = (toggle.x - p(10) - x - p(64)).max(0);
        let folder = if let Some(w) = folder_width {
            let w = w.min(max_folder);
            centered(toggle.x - p(10) - w, w, 34)
        } else {
            Rect::new(toggle.x, toggle.y, 0, 0)
        };
        let next = if folder.w > 0 { folder.x } else { toggle.x };
        let refresh_left = next - gap - p(36);
        let refresh = if refresh_left >= x + p(72) {
            centered(refresh_left, p(36), 36)
        } else {
            Rect::new(next, toggle.y, 0, 0)
        };
        Self {
            refresh,
            folder,
            toggle,
        }
    }
    fn first_x(self) -> i32 {
        if self.refresh.w > 0 {
            self.refresh.x
        } else if self.folder.w > 0 {
            self.folder.x
        } else {
            self.toggle.x
        }
    }
}

#[derive(Clone, Copy)]
struct DriveChips {
    categories: [Rect; CATEGORIES.len()],
    date: Rect,
    size: Rect,
    grouped: Rect,
    sort: Rect,
    compact_sort: bool,
    extra: i32,
}
impl DriveChips {
    fn new(
        x: i32,
        y: i32,
        width: i32,
        dpi: u32,
        natural: [i32; CHIP_COUNT],
        sort_natural: i32,
    ) -> Self {
        let p = |z| px(dpi, z);
        let gap = p(8);
        let height = p(30);
        let stride = height + gap;
        let first_chip = natural[0].min(p(70));
        let compact_sort = width < sort_natural + gap + first_chip;
        let sort_width = if compact_sort { p(40) } else { sort_natural }.min(width);
        let sort_height = p(32);
        let sort = Rect::new(
            x + width - sort_width,
            y + (height - sort_height) / 2,
            sort_width,
            sort_height,
        );
        let lane = (width - sort_width - gap).max(0);
        let compact_group = width < p(214);
        let empty = Rect::new(x, y, 0, height);
        let mut used = 0;
        let mut row = 0;
        let mut place = |wanted: i32| {
            let w = wanted.min(lane).max(0);
            if w == 0 {
                return empty;
            }
            let space = if used == 0 { 0 } else { gap };
            if used + space + w > lane && used > 0 {
                used = 0;
                row += 1;
            } else {
                used += space;
            }
            let r = Rect::new(x + used, y + row * stride, w, height);
            used += w;
            r
        };
        // Normal flex wrap, in the original DOM order. Widths stay natural;
        // they do not get distributed across the whole row or width-tweened.
        let categories = std::array::from_fn(|i| place(natural[i]));
        let (date, size, grouped) = if compact_group {
            (empty, empty, place(p(40)))
        } else {
            (
                place(natural[CATEGORIES.len()]),
                place(natural[CATEGORIES.len() + 1]),
                empty,
            )
        };
        Self {
            categories,
            date,
            size,
            grouped,
            sort,
            compact_sort,
            extra: row * stride,
        }
    }
}

const FILTER_PRESS_MIN: f32 = 0.95;

#[derive(Clone, Copy)]
struct FilterFace {
    cell: Rect,
    scale: f32,
}
impl FilterFace {
    fn scaled(self, px: i32) -> i32 {
        (px as f32 * self.scale).round() as i32
    }
    fn visual(self) -> Rect {
        let w = self.scaled(self.cell.w);
        let h = self.scaled(self.cell.h);
        Rect::new(
            self.cell.x + (self.cell.w - w) / 2,
            self.cell.y + (self.cell.h - h) / 2,
            w,
            h,
        )
    }
}

#[derive(Clone, Copy)]
pub struct Layout {
    pub dpi: u32,
    pub client: Rect,
    pub header: i32,
    pub nav: i32,
    pub sheet: Rect,
    pub list: Rect,
    pub search: Rect,
    pub scroll: i32,
    pub max_scroll: i32,
    pub row_h: i32,
    pub cols: usize,
    pub grid: bool,
    pub row_count: usize,
    pub settings: bool,
    bands: [Option<GridBand>; 2],
    chips: DriveChips,
    header_tools: HeaderTools,
    drive_tools: DriveTools,
    search_focus: u8,
    search_hover: bool,
    search_has_query: bool,
    category_blend: Option<[u8; CATEGORIES.len()]>,
    filter_press: Option<(Hit, f32)>,
    new_visible: bool,
    content_top: i32,
}
impl Layout {
    pub fn new(client: Rect, dpi: u32, s: &Snapshot, scroll: i32) -> Self {
        let p = |x: i32| px(dpi, x);
        let nav = if client.w >= p(1000) { p(256) } else { p(212) };
        let header = p(64);
        let sheet = Rect::new(
            nav,
            header,
            (client.w - nav - p(16)).max(40),
            (client.h - header - p(16)).max(40),
        );
        let list_x = sheet.x + p(26);
        let list_width = (sheet.w - p(52)).max(20);
        let widths = if s.ready && s.scope != Scope::Settings {
            measure_chip_widths(dpi, s)
        } else {
            [0; CHIP_COUNT]
        };
        let (folder_width, sort_width) = if s.ready {
            measure_toolbar_widths(dpi, s.language, s.sort)
        } else {
            (p(102), p(122))
        };
        let header_tools = HeaderTools::new(client.right(), header, dpi, s.ready);
        // A live storage has no banner/separator above the Drive content.
        // Keep the local-only profile notice as a distinct useful state.
        let content_top = sheet.y - if s.mode.is_telegram() { p(34) } else { 0 };
        let drive_tools = DriveTools::new(
            list_x,
            content_top + p(57),
            list_width,
            dpi,
            (s.ready && s.scope == Scope::Drive).then_some(folder_width),
        );
        let chips = DriveChips::new(
            list_x,
            content_top + p(88),
            list_width,
            dpi,
            widths,
            sort_width,
        );
        let body_top = content_top
            + p(if s.grid || s.rows.is_empty() {
                134
            } else {
                176
            })
            + chips.extra;
        let list = Rect::new(
            list_x,
            body_top,
            list_width,
            (sheet.bottom() - body_top - p(35)).max(0),
        );
        let row_h = p(48);
        let gap = p(14);
        let cols = if s.grid {
            ((list.w + gap) / (p(210) + gap)).clamp(1, 8) as usize
        } else {
            1
        };
        let mut bands = [None, None];
        let row_count = s.rows.len();
        let extent = if s.grid && row_count > 0 {
            // Relevance intentionally keeps global ordering. The catalog's
            // other modes/sorts explicitly place folders before file rows.
            let folders = if s.scope == Scope::Search && s.sort == ViewSort::Relevance {
                0
            } else {
                s.rows.partition_point(|r| r.is_dir)
            };
            let mut y = 0;
            if folders > 0 {
                let band = GridBand::new(0, folders, 0, cols, p(26), p(48), gap, true);
                y = band.rows_end;
                bands[0] = Some(band);
            }
            if folders < row_count {
                let heading = if folders > 0 {
                    y.saturating_add(p(24))
                } else {
                    0
                };
                let band = GridBand::new(
                    folders,
                    row_count - folders,
                    heading,
                    cols,
                    p(26),
                    p(208),
                    gap,
                    false,
                );
                y = band.rows_end;
                bands[usize::from(folders > 0)] = Some(band);
            }
            y
        } else {
            (row_count.min(i32::MAX as usize) as i32).saturating_mul(row_h)
        };
        let max_scroll = extent.saturating_sub(list.h).max(0);
        let search_left = nav + p(21);
        let search_right = (header_tools.theme.x - p(12)).max(search_left);
        let search_w = (search_right - search_left).min(p(672));
        let search_x = ((client.w - search_w) / 2).clamp(search_left, search_right - search_w);
        let search = Rect::new(search_x, (header - p(44)) / 2, search_w, p(44));
        Self {
            dpi,
            client,
            header,
            nav,
            sheet,
            list,
            search,
            scroll: scroll.clamp(0, max_scroll),
            max_scroll,
            row_h,
            cols,
            grid: s.grid,
            row_count: s.rows.len(),
            settings: s.scope == Scope::Settings,
            bands,
            chips,
            header_tools,
            drive_tools,
            search_focus: 0,
            search_hover: false,
            search_has_query: !s.query.is_empty(),
            category_blend: None,
            filter_press: None,
            new_visible: new_visible(s),
            content_top,
        }
    }
    pub fn scrollbar(self) -> Option<Scrollbar> {
        if self.settings || self.max_scroll <= 0 || self.list.h <= self.p(24) {
            return None;
        }
        // The track's physical hit column is larger than the resting thumb.
        // It is placed completely outside the item grid/table and the sheet edge.
        let track = Rect::new(
            self.list.right() + self.p(3),
            self.list.y,
            self.p(18),
            self.list.h,
        );
        let total = i64::from(self.max_scroll) + i64::from(track.h);
        let h = ((i64::from(track.h) * i64::from(track.h)) / total) as i32;
        let h = h.clamp(self.p(22), track.h - 1);
        let travel = i64::from(track.h - h);
        let y = track.y
            + ((travel * i64::from(self.scroll) + i64::from(self.max_scroll) / 2)
                / i64::from(self.max_scroll)) as i32;
        Some(Scrollbar {
            track,
            thumb: Rect::new(track.x, y, track.w, h),
            max_scroll: self.max_scroll,
        })
    }
    pub fn p(self, z: i32) -> i32 {
        px(self.dpi, z)
    }
    /// Drive outlet only: never composite the stationary sidebar or topbar.
    pub fn motion_body(&self) -> Rect {
        let left = self.sheet.x.min(self.client.right());
        Rect::new(
            left,
            self.client.y + self.header,
            (self.client.right() - left).max(0),
            (self.client.h - self.header).max(0),
        )
    }
    /// The HWND owns timing. Only chip colors take the interpolated strengths.
    pub fn with_category_blend(mut self, strengths: [u8; CATEGORIES.len()]) -> Self {
        self.category_blend = Some(strengths);
        self
    }
    /// Source-element scale from the HWND's Tailwind-curve press tween.
    /// Scale affects ink only; there is no resized target or moved popup.
    /// On reduced motion, callers should pass 1.0 (or omit this hook).
    pub fn with_filter_press(mut self, hit: Hit, scale: f32) -> Self {
        self.filter_press = (scale.is_finite() && self.filter_press_rect(hit).is_some())
            .then(|| (hit, scale.clamp(FILTER_PRESS_MIN, 1.0)))
            .filter(|(_, scale)| *scale < 1.0);
        self
    }
    pub fn filter_press_rect(self, hit: Hit) -> Option<Rect> {
        if self.settings
            || !matches!(
                hit,
                Hit::Category(_) | Hit::DateFilter | Hit::SizeFilter | Hit::Filters
            )
        {
            return None;
        }
        self.hover_rect(hit).filter(|r| r.w > 0 && r.h > 0)
    }
    fn filter_face(self, hit: Hit, high_contrast: bool) -> Option<FilterFace> {
        let cell = self.filter_press_rect(hit)?;
        let scale = self
            .filter_press
            .filter(|(target, _)| !high_contrast && *target == hit)
            .map_or(1.0, |(_, scale)| scale);
        Some(FilterFace { cell, scale })
    }
    pub fn category_band(self) -> Rect {
        let first = self.chips.categories[0];
        let (right, bottom) = self
            .chips
            .categories
            .iter()
            .fold((first.right(), first.bottom()), |(r, b), c| {
                (r.max(c.right()), b.max(c.bottom()))
            });
        Rect::new(first.x, first.y, right - first.x, bottom - first.y)
    }
    pub fn with_search_visual(mut self, focus: u8, hover: bool, has_query: bool) -> Self {
        self.search_focus = focus.min(100);
        self.search_hover = hover;
        self.search_has_query = has_query;
        self
    }
    pub fn edit(self) -> Rect {
        let left = self.search.x + self.p(48);
        let right = self.search_clear_rect().x - self.p(4);
        Rect::new(
            left,
            self.search.y + (self.search.h - self.p(25)) / 2,
            (right - left).max(0),
            self.p(25),
        )
    }
    fn search_clear_rect(self) -> Rect {
        let side = self.p(28);
        Rect::new(
            self.search.right() - self.p(16) - side,
            self.search.y + (self.search.h - side) / 2,
            side,
            side,
        )
    }
    fn compact_sidebar(self) -> bool {
        self.client.h < self.p(548)
    }
    fn storage(self) -> Rect {
        let bottom = (self.client.h - self.p(14)).max(0);
        let height = self
            .p(if self.compact_sidebar() { 59 } else { 96 })
            .min(bottom);
        Rect::new(self.p(12), bottom - height, self.nav - self.p(24), height)
    }
    fn nav_rect(self, i: usize) -> Rect {
        let start = self.header + self.p(77);
        let available = (self.storage().y - self.p(10) - start).max(0);
        let settings_gap = if available >= self.p(314) {
            self.p(8)
        } else {
            0
        };
        let gap = self.p(4);
        let stride = ((available + gap - settings_gap) / NAV.len() as i32).min(self.p(44));
        let top = start + stride * i as i32 + if i == NAV.len() - 1 { settings_gap } else { 0 };
        Rect::new(
            self.p(12),
            top,
            self.nav - self.p(24),
            (stride - gap).max(0),
        )
    }
    fn new_rect(self) -> Rect {
        Rect::new(self.p(16), self.header + self.p(8), self.p(142), self.p(56))
    }
    fn centered_icon(self, slot: Rect, size_dip: i32) -> Rect {
        let size = self.p(size_dip).min(slot.w).min(slot.h);
        Rect::new(
            slot.x + (slot.w - size) / 2,
            slot.y + (slot.h - size) / 2,
            size,
            size,
        )
    }
    /// Branding draws only into the existing linked header above the
    /// sidebar: neither glyph extends into a neighboring hit target.
    pub(crate) fn header_brand_rects(self) -> (Rect, Rect) {
        let x = self.client.x + self.p(20);
        let right = (self.client.x + self.nav).min(self.client.right()) - self.p(12);
        let h = self.header.min(self.client.h).max(0);
        let side = self.p(32).min(h).min((right - x).max(0));
        let icon = Rect::new(x, self.client.y + (h - side) / 2, side, side);
        let start = icon.right() + self.p(10);
        (
            icon,
            Rect::new(start, self.client.y, (right - start).max(0), h),
        )
    }
    fn category(self, i: usize) -> Rect {
        self.chips.categories[i]
    }
    fn compact_sort(self) -> bool {
        self.chips.compact_sort
    }
    fn sort(self) -> Rect {
        self.chips.sort
    }
    fn crumbs(self, s: &Snapshot) -> impl Iterator<Item = (usize, Rect)> {
        let n = s.breadcrumbs.len().min(3);
        let width = (self.drive_tools.first_x() - self.list.x - self.p(12)).max(self.p(40));
        let slot = if n > 0 { width / n as i32 } else { width };
        (0..n).map(move |i| {
            let index = if i == 0 {
                0
            } else {
                s.breadcrumbs.len() - n + i
            };
            (
                index,
                Rect::new(
                    self.list.x + i as i32 * slot,
                    self.content_top + self.p(38),
                    slot - self.p(5),
                    self.p(38),
                ),
            )
        })
    }
    fn settings_option(self, row: i32, col: i32) -> Rect {
        Rect::new(
            self.list.x + self.p(12 + col * 108),
            self.sheet.y + self.p(122 + row * 99),
            self.p(101),
            self.p(38),
        )
    }
    pub fn auth(self, qr: bool, matrix: bool) -> Rect {
        Rect::new(
            (self.client.w - self.p(248)) / 2,
            self.client.h / 2 + self.p((if qr { 72 } else { 24 }) + if matrix { 60 } else { 0 }),
            self.p(248),
            self.p(38),
        )
    }
    pub fn hover_rect(self, h: Hit) -> Option<Rect> {
        Some(match h {
            Hit::Nothing | Hit::Brand => return None,
            Hit::Search if self.header_tools.ready && !self.settings => self.search,
            Hit::SearchClear
                if self.header_tools.ready
                    && !self.settings
                    && self.search_has_query
                    && self.edit().w > 0 =>
            {
                self.search_clear_rect()
            }
            Hit::Search | Hit::SearchClear => return None,
            Hit::Nav(i) => self.nav_rect(i),
            Hit::New if self.new_visible => self.new_rect(),
            Hit::New => return None,
            Hit::Settings => self.header_tools.settings,
            Hit::Theme if self.header_tools.ready => self.header_tools.theme,
            Hit::AccountAvatar if self.header_tools.ready => self.header_tools.avatar,
            Hit::Theme | Hit::AccountAvatar => return None,
            Hit::Refresh if !self.settings && self.drive_tools.refresh.w > 0 => {
                self.drive_tools.refresh
            }
            Hit::NewFolderDialog if self.drive_tools.folder.w > 0 => self.drive_tools.folder,
            Hit::ToggleView if self.header_tools.ready && !self.settings => self.drive_tools.toggle,
            Hit::Refresh | Hit::NewFolderDialog | Hit::ToggleView => return None,
            Hit::Sort => self.sort(),
            Hit::Filters if self.chips.grouped.w > 0 => self.chips.grouped,
            Hit::DateFilter if self.chips.date.w > 0 => self.chips.date,
            Hit::SizeFilter if self.chips.size.w > 0 => self.chips.size,
            Hit::Filters | Hit::DateFilter | Hit::SizeFilter => return None,
            Hit::Category(i) => *self.chips.categories.get(i)?,
            Hit::Bread(_) => Rect::new(
                self.list.x,
                self.content_top + self.p(38),
                self.drive_tools.first_x() - self.list.x - self.p(12),
                self.p(38),
            ),
            Hit::Cell(i) | Hit::Check(i) if i < self.row_count => self.cell(i),
            Hit::Cell(_) | Hit::Check(_) => return None,
            Hit::RowMenu(i) => return self.row_menu_button(i),
            Hit::CheckAll => self.header_check(),
            Hit::EmptyUpload | Hit::EmptyCreate => self.list,
            Hit::ScrollThumb | Hit::ScrollTrack => return self.scrollbar().map(|bar| bar.track),
            _ => return Some(self.sheet),
        })
    }
    /// Row backgrounds change together on hover; popup anchors do not.
    pub fn hover_dirty_rect(self, h: Hit) -> Option<Rect> {
        match h {
            Hit::RowMenu(i) if i < self.row_count => self.cell(i).overlap(self.list),
            _ => self.hover_rect(h),
        }
    }
    fn grid_menu_button(self, row: Rect) -> Rect {
        let head_h = if row.h <= self.p(48) {
            row.h
        } else {
            self.p(40)
        };
        Rect::new(row.right() - self.p(37), row.y, self.p(33), head_h)
    }
    fn row_menu_button(self, i: usize) -> Option<Rect> {
        if i >= self.row_count {
            return None;
        }
        let row = self.cell(i);
        let menu = if self.grid {
            self.grid_menu_button(row)
        } else {
            table_cells(self, row).menu
        };
        menu.overlap(self.list)
    }
    // Keep smoke probes on unadorned pixels, outside the child EDIT and
    // virtualized content. Coordinates are in the same layout raster as paint.
    fn smoke_probes(self, p: Palette) -> [(i32, i32, u32); 3] {
        [
            (self.client.w - 2, self.client.h - 2, p.background),
            (
                self.sheet.right() - self.p(8),
                self.sheet.y + self.sheet.h / 2,
                p.surface,
            ),
            (self.client.w - 2, self.p(3), p.background),
        ]
    }
    pub fn smoke_hits(self, s: &Snapshot) -> bool {
        let edit = self.edit();
        let drive = self.nav_rect(0);
        let toggle = self.drive_tools.toggle;
        self.hit(edit.x + edit.w / 2, edit.y + edit.h / 2, s) == Hit::Search
            && self.hit(drive.x + drive.w / 2, drive.y + drive.h / 2, s) == Hit::Nav(0)
            && self.hit(toggle.x + toggle.w / 2, toggle.y + toggle.h / 2, s) == Hit::ToggleView
            && self.scroll <= self.max_scroll
            && edit.x >= self.search.x
            && edit.y >= self.search.y
            && edit.right() <= self.search.right()
            && edit.bottom() <= self.search.bottom()
    }
    fn table_header(self) -> Rect {
        Rect::new(
            self.list.x,
            self.list.y - self.p(42),
            self.list.w,
            self.p(42),
        )
    }
    fn header_check(self) -> Rect {
        let r = self.table_header();
        Rect::new(r.x, r.y, self.p(48), r.h)
    }
    fn empty_actions_visible(self) -> bool {
        self.list.h >= self.p(168)
    }
    fn empty_action(self, slot: i32, count: i32) -> Rect {
        let w = self.p(172).min((self.list.w - self.p(10)) / count.max(1));
        let h = self.p(38);
        let gap = self.p(10);
        let total = w * count + gap * (count - 1);
        let (_, bottom) = self.empty_metrics();
        Rect::new(
            self.list.x + (self.list.w - total) / 2 + slot * (w + gap),
            bottom - h,
            w,
            h,
        )
    }
    fn empty_metrics(self) -> (Rect, i32) {
        let size = self.p(if self.list.h < self.p(240) { 60 } else { 92 });
        let h = size + self.p(106);
        let y = self.list.y + ((self.list.h - h) / 2).max(0);
        let cover = Rect::new(self.list.x + (self.list.w - size) / 2, y, size, size);
        (cover, (y + h).min(self.list.bottom()))
    }
    pub fn visible(self, dirty: Rect) -> impl Iterator<Item = usize> {
        let mut spans = [0..0, 0..0];
        if self.list.h > 0 && dirty.bottom() > self.list.y && dirty.y < self.list.bottom() {
            let from = dirty.y.max(self.list.y) - self.list.y + self.scroll;
            let to = dirty.bottom().min(self.list.bottom()) - self.list.y + self.scroll;
            if self.grid {
                for (i, g) in self.bands.into_iter().flatten().enumerate() {
                    let first_y = from.max(g.rows_y);
                    let end_y = to.min(g.rows_end);
                    if end_y <= first_y {
                        continue;
                    }
                    let first = ((first_y - g.rows_y) / g.row_h) as usize * self.cols;
                    let limit =
                        (((end_y - 1 - g.rows_y) / g.row_h + 1) as usize * self.cols).min(g.count);
                    spans[i] = (g.first + first.min(limit))..(g.first + limit);
                }
            } else {
                spans[0] = ((from / self.row_h) as usize).min(self.row_count)
                    ..(((to - 1) / self.row_h + 1) as usize).min(self.row_count);
            }
        }
        spans.into_iter().flatten()
    }
    fn grid_cell_size(self) -> (i32, i32) {
        let gap = self.p(14);
        (
            (self.list.w - gap * (self.cols as i32 - 1)) / self.cols as i32,
            gap,
        )
    }
    pub fn cell(self, i: usize) -> Rect {
        if !self.grid {
            return Rect::new(
                self.list.x,
                self.list.y + (i.min(i32::MAX as usize) as i32).saturating_mul(self.row_h)
                    - self.scroll,
                self.list.w,
                self.row_h,
            );
        }
        let Some(g) = self.bands.into_iter().flatten().find(|g| g.covers(i)) else {
            return Rect::new(0, 0, 0, 0);
        };
        let (w, gap) = self.grid_cell_size();
        let n = i - g.first;
        Rect::new(
            self.list.x + (n % self.cols) as i32 * (w + gap),
            (self.list.y + g.rows_y)
                .saturating_add((n / self.cols).min(i32::MAX as usize) as i32 * g.row_h)
                - self.scroll,
            w,
            g.card_h,
        )
    }
    fn preview_well(self, cell: Rect) -> Rect {
        Rect::new(
            cell.x + self.p(12),
            cell.y + self.p(40),
            cell.w - self.p(24),
            cell.h - self.p(40) - self.p(33),
        )
    }

    /// Yield a small bounded batch; never read bytes or scan the whole catalog here.
    /// Only a visible image well (not a visible header/footer alone) warrants work.
    pub fn thumbnail_candidates<'a>(&self, s: &'a Snapshot) -> impl Iterator<Item = &'a Row> {
        let layout = *self;
        let enabled = layout.grid
            && !layout.settings
            && s.ready
            && s.catalog_loaded
            && matches!(s.mode, crate::state::Mode::Offline);
        layout
            .visible(layout.list)
            .filter(move |_| enabled)
            .filter_map(move |i| {
                let row = s.rows.get(i)?;
                if row.is_dir || !Thumbnail::may_decode(&row.name, &row.mime, row.size) {
                    return None;
                }
                let well = layout.preview_well(layout.cell(i)).inset(1, 1);
                (well.w >= layout.p(32)
                    && well.h >= layout.p(32)
                    && well.bottom() > layout.list.y
                    && well.y < layout.list.bottom())
                .then_some(row)
            })
            .take(12)
    }

    fn row_hit(self, x: i32, y: i32) -> Option<usize> {
        if !self.list.contains(x, y) {
            return None;
        }
        let y_local = y - self.list.y + self.scroll;
        if !self.grid {
            let i = (y_local / self.row_h) as usize;
            return (i < self.row_count).then_some(i);
        }
        for g in self.bands.into_iter().flatten() {
            if y_local >= g.rows_y && y_local < g.rows_end {
                let (w, gap) = self.grid_cell_size();
                let column = ((x - self.list.x) / (w + gap).max(1)) as usize;
                if column >= self.cols {
                    return None;
                }
                let n = ((y_local - g.rows_y) / g.row_h) as usize * self.cols + column;
                return (n < g.count && self.cell(g.first + n).contains(x, y))
                    .then_some(g.first + n);
            }
        }
        None
    }
    pub fn hit(self, x: i32, y: i32, s: &Snapshot) -> Hit {
        if !s.ready {
            if s.can_open_login_network_settings()
                && self
                    .hover_rect(Hit::Settings)
                    .is_some_and(|r| r.contains(x, y))
            {
                return Hit::Settings;
            }
            if !s.busy
                && matches!(
                    s.auth,
                    crate::state::Auth::Phone
                        | crate::state::Auth::Code
                        | crate::state::Auth::Password
                )
                && self.auth(false, s.qr.is_some()).contains(x, y)
            {
                return Hit::Auth;
            }
            if s.permits("login_qr") && !s.busy && self.auth(true, s.qr.is_some()).contains(x, y) {
                return Hit::AuthQr;
            }
            return Hit::Nothing;
        }
        if self
            .hover_rect(Hit::SearchClear)
            .is_some_and(|r| r.contains(x, y))
        {
            return Hit::SearchClear;
        }
        if self.search.contains(x, y) {
            return Hit::Search;
        }
        if Rect::new(0, 0, self.nav, self.header).contains(x, y) {
            return Hit::Brand;
        }
        for (r, hit) in [
            (self.header_tools.theme, Hit::Theme),
            (self.header_tools.settings, Hit::Settings),
            (self.header_tools.avatar, Hit::AccountAvatar),
        ] {
            if r.contains(x, y) {
                return hit;
            }
        }
        if (can_new(s) || s.can_request_native_write())
            && self
                .hover_rect(Hit::New)
                .is_some_and(|rect| rect.contains(x, y))
        {
            return Hit::New;
        }
        for i in 0..NAV.len() {
            if self.nav_rect(i).contains(x, y) {
                return Hit::Nav(i);
            }
        }
        if self.settings {
            for (col, v) in [Theme::Light, Theme::Dark, Theme::System]
                .into_iter()
                .enumerate()
            {
                if self.settings_option(0, col as i32).contains(x, y) {
                    return Hit::SetTheme(v);
                }
            }
            for (col, v) in [Language::English, Language::Russian]
                .into_iter()
                .enumerate()
            {
                if self.settings_option(1, col as i32).contains(x, y) {
                    return Hit::SetLanguage(v);
                }
            }
            if s.permits("logout") && self.settings_option(2, 0).contains(x, y) {
                return Hit::Logout;
            }
            return Hit::Nothing;
        }
        if self.drive_tools.folder.contains(x, y) && !s.busy && s.permits("create_folder") {
            return Hit::NewFolderDialog;
        }
        if self.drive_tools.refresh.contains(x, y) {
            return Hit::Refresh;
        }
        if self.drive_tools.toggle.contains(x, y) {
            return Hit::ToggleView;
        }
        for (i, r) in self.crumbs(s) {
            if r.contains(x, y) {
                return Hit::Bread(i);
            }
        }
        for i in 0..CATEGORIES.len() {
            if self.category(i).contains(x, y) {
                return Hit::Category(i);
            }
        }
        if self.sort().contains(x, y) {
            return Hit::Sort;
        }
        for (cell, hit) in [
            (self.chips.date, Hit::DateFilter),
            (self.chips.size, Hit::SizeFilter),
            (self.chips.grouped, Hit::Filters),
        ] {
            if cell.contains(x, y) {
                return hit;
            }
        }
        if !self.grid && self.row_count > 0 && self.header_check().contains(x, y) {
            return Hit::CheckAll;
        }
        if self.row_count == 0
            && s.catalog_loaded
            && self.list.contains(x, y)
            && self.empty_actions_visible()
        {
            let can_upload = s.scope == Scope::Drive && s.permits("upload");
            let can_create = s.scope == Scope::Drive && s.permits("create_folder");
            let count = i32::from(can_upload) + i32::from(can_create);
            if can_upload && self.empty_action(0, count).contains(x, y) {
                return Hit::EmptyUpload;
            }
            if can_create
                && self
                    .empty_action(i32::from(can_upload), count)
                    .contains(x, y)
            {
                return Hit::EmptyCreate;
            }
        }
        if let Some(bar) = self.scrollbar() {
            if bar.thumb.contains(x, y) {
                return Hit::ScrollThumb;
            }
            if bar.track.contains(x, y) {
                return Hit::ScrollTrack;
            }
        }
        if let Some(i) = self.row_hit(x, y) {
            let r = self.cell(i);
            if self
                .row_menu_button(i)
                .is_some_and(|more| more.contains(x, y))
            {
                return Hit::RowMenu(i);
            }
            if !self.grid && x < r.x + self.p(48) {
                return Hit::Check(i);
            }
            return Hit::Cell(i);
        }
        Hit::Nothing
    }
}

fn new_visible(s: &Snapshot) -> bool {
    // The pinned DriveSidebar always places New in the desktop Drive shell,
    // including Backups. Visibility is distinct from the current view's
    // permission to write; the backup namespace stays read-only.
    s.ready && s.scope != Scope::Settings
}
pub fn can_new(s: &Snapshot) -> bool {
    s.ready
        && !s.busy
        && s.mode.can_write()
        && s.scope == Scope::Drive
        && (s.permits("create_folder") || s.permits("upload"))
}

// The pinned untranslated Russian drive filter keys fall back to English.
pub fn date_filter_label(_language: Language, date: DateRange) -> &'static str {
    match date {
        DateRange::All => "Any time",
        DateRange::Week => "Last 7 days",
        DateRange::Month => "Last 30 days",
        DateRange::Year => "Last year",
    }
}
pub fn size_filter_label(_language: Language, size: SizeRange) -> &'static str {
    match size {
        SizeRange::All => "Any size",
        SizeRange::Small => "< 1 MB",
        SizeRange::Medium => "1 – 100 MB",
        SizeRange::Large => "> 100 MB",
    }
}
pub fn px(dpi: u32, z: i32) -> i32 {
    ((z as i64 * dpi.clamp(72, 768) as i64) + 48).div_euclid(96) as i32
}
pub fn t<'a>(lang: Language, en: &'a str, ru: &'a str) -> &'a str {
    lang.text(en, ru)
}
pub fn label(l: Language, scope: Scope) -> &'static str {
    let s = match scope {
        Scope::Drive => ("My Drive", "Мой диск"),
        Scope::Recent => ("Recent", "Недавние"),
        Scope::Starred => ("Starred", "Избранное"),
        Scope::Archived => ("Archived", "Архив"),
        Scope::Trash => ("Trash", "Корзина"),
        Scope::Backups => ("Backups", "Резервные копии"),
        Scope::Search => ("Search results", "Результаты поиска"),
        Scope::Settings => ("Settings", "Настройки"),
    };
    t(l, s.0, s.1)
}
pub fn sort_label(l: Language, sort: ViewSort) -> &'static str {
    let n = match sort {
        ViewSort::NameAsc => ("Name (A–Z)", "Имя (А–Я)"),
        ViewSort::NameDesc => ("Name (Z–A)", "Имя (Я–А)"),
        ViewSort::DateAsc => ("Earliest modified", "Сначала старые"),
        ViewSort::DateDesc => ("Last modified", "Сначала новые"),
        ViewSort::SizeAsc => ("Smallest", "Сначала маленькие"),
        ViewSort::SizeDesc => ("Largest", "Сначала большие"),
        ViewSort::Relevance => ("Relevance", "Релевантность"),
    };
    t(l, n.0, n.1)
}
pub fn new_folder_label(l: Language) -> &'static str {
    t(l, "New Folder", "Новая папка")
}
pub fn view_toggle_label(l: Language, grid: bool) -> &'static str {
    if grid {
        t(l, "Switch to list view", "Переключить на список")
    } else {
        t(l, "Switch to grid view", "Переключить на сетку")
    }
}
/// The desktop trigger uses the pinned locale's short label, not the long menu option.
pub fn sort_trigger_label(l: Language, sort: ViewSort) -> String {
    const PREFIX: [&str; 11] = [
        "Sort: {{sort}}",
        "Ordenar: {{sort}}",
        "Ordenar: {{sort}}",
        "排序：{{排序}}",
        "排序：{{排序}}",
        "क्रमबद्ध: {{sort}}",
        "Trier : {{sort}}",
        "Urutkan: {{sort}}",
        "並べ替え: {{並べ替え}}",
        "Sortieren: {{sort}}",
        "Сортировка: {{sort}}",
    ];
    const SHORT: [[&str; 6]; 11] = [
        [
            "Name (A-Z)",
            "Name (Z-A)",
            "Newest",
            "Oldest",
            "Largest",
            "Smallest",
        ],
        [
            "Nome (A-Z)",
            "Nome (Z-A)",
            "Mais recentes",
            "Mais antigos",
            "Maiores",
            "Menores",
        ],
        [
            "Nombre (A-Z)",
            "Nombre (Z-A)",
            "Más reciente",
            "Más antiguo",
            "Más grande",
            "Más pequeño",
        ],
        [
            "姓名（A-Z）",
            "姓名（Z-A）",
            "最新",
            "最古老的",
            "最大",
            "最小",
        ],
        [
            "姓名（A-Z）",
            "姓名（Z-A）",
            "最新",
            "最古老的",
            "最大",
            "最小",
        ],
        [
            "नाम (A-Z)",
            "नाम (Z-A)",
            "नवीनतम",
            "सबसे पुराना",
            "सबसे बड़ा",
            "सबसे छोटा",
        ],
        [
            "Nom (A-Z)",
            "Nom (Z-A)",
            "Plus récent",
            "Plus ancien",
            "Plus volumineux",
            "Plus léger",
        ],
        [
            "Nama (A-Z)",
            "Nama (Z-A)",
            "Terbaru",
            "Terlama",
            "Terbesar",
            "Terkecil",
        ],
        [
            "名前 (A ～ Z)",
            "名前 (Z-A)",
            "最新",
            "最古の",
            "最大",
            "最小",
        ],
        [
            "Name (A-Z)",
            "Name (Z-A)",
            "Neueste",
            "Älteste",
            "Größte",
            "Kleinste",
        ],
        [
            "Имя (А-Я)",
            "Имя (Я-А)",
            "Новые",
            "Старые",
            "Большие",
            "Маленькие",
        ],
    ];
    let lang = Language::ALL.iter().position(|x| *x == l).unwrap_or(0);
    let short = match sort {
        ViewSort::NameAsc => SHORT[lang][0],
        ViewSort::NameDesc => SHORT[lang][1],
        ViewSort::DateDesc => SHORT[lang][2],
        ViewSort::DateAsc => SHORT[lang][3],
        ViewSort::SizeDesc => SHORT[lang][4],
        ViewSort::SizeAsc => SHORT[lang][5],
        ViewSort::Relevance => sort_label(l, sort),
    };
    PREFIX[lang].replace("{{sort}}", short)
}
pub fn size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let (mut v, mut i) = (n as f64, 0);
    while v >= 1024. && i + 1 < units.len() {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}
pub fn date(ms: u64) -> String {
    if ms == 0 || ms > 253402300799999 {
        return "—".into();
    }
    let z = (ms / 86400000) as i64 + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1
    }
    format!("{y:04}-{m:02}-{d:02}")
}
fn kind(l: Language, v: &Row) -> &'static str {
    let n = if v.is_dir {
        ("Folder", "Папка")
    } else if v.mime.starts_with("image/") {
        ("Image", "Изображение")
    } else if v.mime.starts_with("audio/") {
        ("Audio", "Аудио")
    } else if v.mime.starts_with("video/") {
        ("Video", "Видео")
    } else {
        match v.mime.as_str() {
            "application/pdf" => ("PDF Document", "Документ PDF"),
            "text/plain" => ("Text Document", "Текстовый документ"),
            "text/csv" => ("Spreadsheet", "Таблица"),
            "application/zip" => ("Archive", "Архив"),
            _ => ("File", "Файл"),
        }
    };
    t(l, n.0, n.1)
}
fn empty(s: &Snapshot) -> (&'static str, String, Icon) {
    let l = s.language;
    let (title, subtitle, icon) = match s.scope {
        Scope::Drive if s.path() != "/" => (
            "This folder is empty",
            "Upload files or create folders in this directory.",
            Icon::Folder,
        ),
        Scope::Drive => (
            "Your drive is empty",
            "Upload files or create folders to get started.",
            Icon::FolderOpen,
        ),
        Scope::Starred => (
            "No starred files",
            "Add stars to files you want to find easily later.",
            Icon::Star,
        ),
        Scope::Recent => (
            "No recent files",
            "Files you've recently viewed or uploaded will appear here.",
            Icon::FileCheck,
        ),
        Scope::Trash => (
            "Trash is empty",
            "Items moved to the trash will show up here.",
            Icon::Trash2,
        ),
        Scope::Archived => (
            "No archived files",
            "Archive files you want to keep but don't need in your main drive.",
            Icon::Archive,
        ),
        Scope::Backups => (
            "No backups yet",
            "Mirrored files will appear here after a backup.",
            Icon::Shield,
        ),
        _ => (
            "No search results",
            "We couldn't find any items matching \"{{query}}\".",
            Icon::FolderOpen,
        ),
    };
    let (title_ru, sub_ru) = match s.scope {
        Scope::Drive if s.path() != "/" => (
            "Эта папка пуста",
            "Загрузите файлы или создайте подпапки в этом каталоге.",
        ),
        Scope::Drive => (
            "Ваш диск пуст",
            "Загрузите файлы или создайте папки, чтобы начать работу.",
        ),
        Scope::Starred => (
            "Нет избранных файлов",
            "Отмечайте файлы звездочкой, чтобы быстро находить их позже.",
        ),
        Scope::Recent => (
            "Нет недавних файлов",
            "Файлы, которые вы недавно просматривали или загружали, появятся здесь.",
        ),
        Scope::Trash => (
            "Корзина пуста",
            "Файлы, перемещенные в корзину, будут отображаться здесь.",
        ),
        Scope::Archived => (
            "Нет архивных файлов",
            "Архивируйте файлы, которые вы хотите сохранить, но убрать из основного списка.",
        ),
        Scope::Backups => (
            "Резервных копий пока нет",
            "Здесь появятся файлы после резервного копирования.",
        ),
        _ => (
            "Ничего не найдено",
            "По запросу «{{query}}» ничего не найдено.",
        ),
    };
    (
        t(l, title, title_ru),
        t(l, subtitle, sub_ru).replace("{{query}}", &s.query),
        icon,
    )
}

struct Fonts {
    regular: HFONT,
    small: HFONT,
    title: HFONT,
    compact_brand: HFONT,
    headline: HFONT,
    label: HFONT,
    chip: HFONT,
    button: HFONT,
    row: HFONT,
}
thread_local! {
    static DRIVE_FONTS: RefCell<Option<(u32, u32, Rc<Fonts>)>> = const { RefCell::new(None) };
    static HEADER_HICON: RefCell<Option<(i32, Option<crate::app_icon::Icon>)>> = const { RefCell::new(None) };
}
impl Fonts {
    #[cfg(test)]
    fn new(dpi: u32) -> Self {
        Self::with_quality(dpi, font_quality())
    }

    fn with_quality(dpi: u32, quality: u32) -> Self {
        Self {
            regular: font_with_quality(dpi, 14, 400, quality),
            small: font_with_quality(dpi, 12, 400, quality),
            title: font_with_quality(dpi, 24, 600, quality),
            compact_brand: font_with_quality(dpi, 21, 600, quality),
            headline: font_with_quality(dpi, 18, 600, quality),
            label: font_with_quality(dpi, 12, 600, quality),
            chip: font_with_quality(dpi, 12, 500, quality),
            button: font_with_quality(dpi, 14, 600, quality),
            row: font_with_quality(dpi, 14, 500, quality),
        }
    }

    fn cached(dpi: u32, quality: u32) -> Rc<Self> {
        if let Some(existing) = DRIVE_FONTS.with(|slot| {
            slot.borrow()
                .as_ref()
                .filter(|(d, q, _)| *d == dpi && *q == quality)
                .map(|(_, _, fonts)| Rc::clone(fonts))
        }) {
            return existing;
        }
        let fonts = Rc::new(Self::with_quality(dpi, quality));
        if [
            fonts.regular,
            fonts.small,
            fonts.title,
            fonts.compact_brand,
            fonts.headline,
            fonts.label,
            fonts.chip,
            fonts.button,
            fonts.row,
        ]
        .into_iter()
        .all(|font| !font.is_null())
        {
            // Keep only one physical DPI/AA bank; any in-flight drawing
            // retains its own lease until all selected fonts are restored.
            DRIVE_FONTS.with(|slot| slot.replace(Some((dpi, quality, Rc::clone(&fonts)))));
        }
        fonts
    }

    fn header_brand(&self, l: Layout) -> HFONT {
        if l.nav >= l.p(256) {
            self.title
        } else {
            self.compact_brand
        }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for v in [
                self.regular,
                self.small,
                self.title,
                self.compact_brand,
                self.headline,
                self.label,
                self.chip,
                self.button,
                self.row,
            ] {
                if !v.is_null() {
                    DeleteObject(v);
                }
            }
        }
    }
}
pub(crate) fn font_quality() -> u32 {
    // A real user preference to disable smoothing takes precedence. When it
    // remains on, explicitly use grayscale: no RGB-fringe subpixel hinting
    // survives our composited GDI frame/animation/resize scale.
    let mut smoothing = 0i32;
    let available = unsafe {
        SystemParametersInfoW(
            SPI_GETFONTSMOOTHING,
            0,
            (&mut smoothing as *mut i32).cast(),
            0,
        )
    };
    if available != 0 && smoothing == 0 {
        NONANTIALIASED_QUALITY as u32
    } else {
        ANTIALIASED_QUALITY as u32
    }
}
pub fn font(dpi: u32, n: i32, weight: i32) -> HFONT {
    font_with_quality(dpi, n, weight, font_quality())
}
pub(crate) fn font_with_quality(dpi: u32, n: i32, weight: i32, quality: u32) -> HFONT {
    font_px(px(dpi, n), weight, quality)
}
fn font_px(height: i32, weight: i32, quality: u32) -> HFONT {
    crate::native_typeface::font_px(height, weight, quality)
}
unsafe fn fill(dc: HDC, r: Rect, c: u32) {
    unsafe {
        let brush = CreateSolidBrush(c);
        if !brush.is_null() {
            FillRect(dc, &r.win(), brush);
            DeleteObject(brush);
        }
    }
}
unsafe fn round(dc: HDC, r: Rect, radius: i32, c: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        if crate::native_aa::rounded_box(dc, r.win(), radius / 2, c, None) {
            return;
        }
        let b = GetStockObject(DC_BRUSH);
        let p = GetStockObject(NULL_PEN);
        let oldb = SelectObject(dc, b);
        let oldp = SelectObject(dc, p);
        SetDCBrushColor(dc, c);
        RoundRect(dc, r.x, r.y, r.right(), r.bottom(), radius, radius);
        SelectObject(dc, oldp);
        SelectObject(dc, oldb);
    }
}
unsafe fn text(dc: HDC, r: Rect, s: &str, f: HFONT, c: u32, center: bool) {
    unsafe {
        if r.w <= 0 || r.h <= 0 {
            return;
        }
        let f = if f.is_null() {
            GetStockObject(DEFAULT_GUI_FONT)
        } else {
            f
        };
        let prev = SelectObject(dc, f);
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, c);
        let mut rect = r.win();
        let data = wide(s);
        DrawTextW(
            dc,
            data.as_ptr(),
            (data.len() - 1) as i32,
            &mut rect,
            DT_SINGLELINE
                | DT_VCENTER
                | DT_END_ELLIPSIS
                | DT_NOPREFIX
                | if center { DT_CENTER } else { DT_LEFT },
        );
        SelectObject(dc, prev);
    }
}
unsafe fn draw_header_brand(dc: HDC, l: Layout, dirty: Rect, f: &Fonts, p: Palette) {
    let (icon, label) = l.header_brand_rects();
    if icon.overlap(dirty).is_some() {
        HEADER_HICON.with(|cell| {
            let mut cache = cell.borrow_mut();
            if cache.as_ref().is_none_or(|(px, _)| *px != icon.w) {
                // This is a thread-owned HICON from the same PE group as the
                // app icon. Keep one physical size; the old one is destroyed
                // on DPI changes, never on an ordinary frame or theme change.
                *cache = Some((icon.w, crate::app_icon::Icon::load_exact(icon.w)));
            }
            if let Some((_, Some(source))) = cache.as_ref() {
                // Explicit physical size, no default cursor metric, mirroring,
                // recoloring, backing tile or resampling to a second size.
                unsafe {
                    DrawIconEx(
                        dc,
                        icon.x,
                        icon.y,
                        source.handle(),
                        icon.w,
                        icon.h,
                        0,
                        null_mut(),
                        DI_NORMAL | DI_NOMIRROR,
                    );
                }
            }
        });
    }
    if label.overlap(dirty).is_some() {
        unsafe { text(dc, label, HEADER_BRAND, f.header_brand(l), p.text, false) };
    }
}

/// Packaged Windows smoke: compare the real cropped painter output with a
/// fresh independent PE HICON draw and the full unclipped product label. No
/// visible desktop, user profile/catalog or screenshot data are read.
pub(crate) fn verify_header_brand(dpi: u32) -> bool {
    use crate::motion_surface::Surface;

    let Some(device) = BgraDib::new(1, 1) else {
        return false;
    };
    let mut snapshot = Snapshot::starting(crate::state::Mode::Offline);
    snapshot.ready = true;
    snapshot.catalog_loaded = true;
    let fonts = Fonts::cached(dpi, font_quality());
    for width in [752, 1140] {
        let client = Rect::new(0, 0, px(dpi, width), px(dpi, 486));
        let layout = Layout::new(client, dpi, &snapshot, 0);
        let (icon, label) = layout.header_brand_rects();
        let Some(reference) = crate::app_icon::Icon::load_exact(icon.w) else {
            return false;
        };
        // Include the gutters as well as the icon, label and spacing.
        let area = Rect::new(0, 0, layout.nav, layout.header);
        unsafe {
            let Some(painted) = Surface::new(device.dc, area) else {
                return false;
            };
            let Some(expected) = Surface::new(device.dc, area) else {
                return false;
            };
            let font = fonts.header_brand(layout);
            let advance = text_advance(expected.dc, font, "RE-TeleDrive");
            if advance <= 0 || advance >= label.w {
                eprintln!(
                    "Header brand at {dpi} DPI, {width} DIP: text needs {advance}px, slot {}px.",
                    label.w
                );
                return false;
            }
            for palette in [Palette::standard(false), Palette::standard(true)] {
                if !render(
                    painted.dc,
                    layout,
                    area,
                    &snapshot,
                    Hit::Nothing,
                    palette,
                    "",
                    "",
                    false,
                    false,
                )
                .drawn
                {
                    return false;
                }
                fill(expected.dc, area, palette.background);
                if DrawIconEx(
                    expected.dc,
                    icon.x,
                    icon.y,
                    reference.handle(),
                    icon.w,
                    icon.h,
                    0,
                    null_mut(),
                    DI_NORMAL | DI_NOMIRROR,
                ) == 0
                {
                    return false;
                }
                text(
                    expected.dc,
                    label,
                    "RE-TeleDrive",
                    font,
                    palette.text,
                    false,
                );
                let mut icon_ink = false;
                let mut label_ink = false;
                for y in area.y..area.bottom() {
                    for x in area.x..area.right() {
                        let pixel = GetPixel(painted.dc, x, y);
                        let target = GetPixel(expected.dc, x, y);
                        if pixel == u32::MAX || pixel != target {
                            eprintln!(
                                "Header brand at {dpi} DPI, {width} DIP, dark={}: pixel ({x}, {y}) {pixel:#x} != expected {target:#x}.",
                                palette.dark
                            );
                            return false;
                        }
                        if pixel != palette.background {
                            icon_ink |= icon.contains(x, y);
                            label_ink |= label.contains(x, y);
                        }
                    }
                }
                if !icon_ink
                    || !label_ink
                    || GetPixel(painted.dc, icon.x, icon.y) != palette.background
                {
                    return false;
                }
            }
        }
    }
    true
}

unsafe fn line(dc: HDC, c: u32, pts: &[(i32, i32)]) {
    unsafe {
        if pts.len() < 2 {
            return;
        }
        let prev = SelectObject(dc, GetStockObject(DC_PEN));
        SetDCPenColor(dc, c);
        MoveToEx(dc, pts[0].0, pts[0].1, null_mut());
        for &(x, y) in &pts[1..] {
            LineTo(dc, x, y);
        }
        SelectObject(dc, prev);
    }
}
unsafe fn glyph(dc: HDC, l: Layout, x: i32, y: i32, c: u32, name: &str) {
    unsafe {
        let points = |p: &[(i32, i32)]| {
            p.iter()
                .map(|(i, j)| (x + l.p(*i), y + l.p(*j)))
                .collect::<Vec<_>>()
        };
        match name {
            "logo" => {
                for (cc, q) in [
                    (0x1e8e3e, &[(2, 25), (13, 4), (19, 4), (8, 25)][..]),
                    (0xf9ab00, &[(13, 4), (19, 4), (31, 25), (24, 25)][..]),
                    (0x4285f4, &[(2, 25), (31, 25), (27, 31), (6, 31)][..]),
                ] {
                    let q = points(q);
                    let win = q
                        .into_iter()
                        .map(|(x, y)| windows_sys::Win32::Foundation::POINT { x, y })
                        .collect::<Vec<_>>();
                    let b = SelectObject(dc, GetStockObject(DC_BRUSH));
                    let p = SelectObject(dc, GetStockObject(NULL_PEN));
                    SetDCBrushColor(dc, color(cc));
                    Polygon(dc, win.as_ptr(), win.len() as i32);
                    SelectObject(dc, p);
                    SelectObject(dc, b);
                }
            }
            "folder" => line(
                dc,
                c,
                &points(&[(1, 13), (1, 4), (7, 4), (9, 6), (16, 6), (16, 14), (1, 14)]),
            ),
            "file" => {
                line(
                    dc,
                    c,
                    &points(&[(3, 15), (3, 1), (10, 1), (14, 5), (14, 15), (3, 15)]),
                );
                line(dc, c, &points(&[(10, 1), (10, 5), (14, 5)]));
            }
            _ => {}
        }
    }
}
unsafe fn button(
    dc: HDC,
    l: Layout,
    r: Rect,
    txt: &str,
    f: HFONT,
    p: Palette,
    selected: bool,
    hot: bool,
) {
    unsafe {
        if selected || hot {
            round(dc, r, l.p(15), if selected { p.active } else { p.muted });
        }
        text(
            dc,
            r.inset(l.p(4), 0),
            txt,
            f,
            if selected { p.active_text } else { p.text },
            true,
        );
    }
}

unsafe fn icon_button(
    dc: HDC,
    l: Layout,
    slot: Rect,
    icon: Icon,
    size: i32,
    p: Palette,
    active: bool,
    hot: bool,
) {
    let ink = l.centered_icon(slot, size);
    unsafe {
        if active || hot {
            round(dc, slot, l.p(13), if active { p.active } else { p.muted });
        }
    }
    draw(
        dc,
        icon,
        ink.win(),
        size,
        l.dpi,
        if active { p.active_text } else { p.text },
    );
}

fn file_symbol(row: &Row, p: Palette) -> (Icon, u32) {
    if row.is_dir {
        return (Icon::FolderGlyph, p.secondary_text);
    }
    let m = row.mime.as_str();
    let ext = row.name.rsplit_once('.').map_or("", |(_, s)| s);
    let eq = |names: &[&str]| names.iter().any(|v| ext.eq_ignore_ascii_case(v));
    if m.starts_with("image/") {
        (Icon::FileImage, p.by_theme(0xea4335, 0xf28b82))
    } else if m.starts_with("video/") {
        (Icon::FileVideo, p.by_theme(0xea4335, 0xf28b82))
    } else if m.starts_with("audio/") {
        (Icon::FileAudio, p.by_theme(0xa142f4, 0xd7aefb))
    } else if m == "application/pdf" || eq(&["pdf"]) {
        (Icon::FileText, p.by_theme(0xea4335, 0xf28b82))
    } else if m.contains("spreadsheet") || eq(&["xlsx", "xls", "ods", "csv", "tsv"]) {
        (Icon::FileSpreadsheet, p.by_theme(0x1e8e3e, 0x81c995))
    } else if m.contains("presentation") || eq(&["ppt", "pptx", "odp"]) {
        (Icon::FileText, p.by_theme(0xf9ab00, 0xfdd663))
    } else if m.contains("zip") || eq(&["zip", "rar", "7z", "tar", "gz", "bz2", "xz"]) {
        (Icon::FileArchive, p.by_theme(0xf29900, 0xfdd663))
    } else if eq(&[
        "rs", "js", "jsx", "ts", "tsx", "css", "html", "json", "xml", "py", "c", "cpp", "java",
        "kt", "go", "sh", "sql",
    ]) {
        (Icon::FileCode, p.by_theme(0x1a73e8, 0x8ab4f8))
    } else if m.starts_with("text/")
        || m.contains("document")
        || eq(&["txt", "doc", "docx", "rtf", "md", "odt"])
    {
        (Icon::FileText, p.by_theme(0x1a73e8, 0x8ab4f8))
    } else {
        (Icon::File, p.by_theme(0x5f6368, 0x9aa0a6))
    }
}

unsafe fn checkbox(dc: HDC, l: Layout, slot: Rect, checked: bool, mixed: bool, p: Palette) {
    let mark = l.centered_icon(slot, 16);
    unsafe {
        round(
            dc,
            mark,
            l.p(4),
            if checked || mixed {
                p.check_fill()
            } else {
                p.border
            },
        );
        if !checked && !mixed {
            round(dc, mark.inset(1, 1), l.p(3), p.surface);
        }
        if mixed && !checked {
            fill(
                dc,
                Rect::new(mark.x + l.p(4), mark.y + mark.h / 2, l.p(8), l.p(2)),
                p.check_ink(),
            );
        }
    }
    if checked {
        draw(dc, Icon::Check, mark.win(), 12, l.dpi, p.check_ink());
    }
}

struct TableCells {
    check: Rect,
    name: Rect,
    kind: Option<Rect>,
    size: Option<Rect>,
    modified: Option<Rect>,
    menu: Rect,
}
fn table_cells(l: Layout, row: Rect) -> TableCells {
    let mut edge = row.right();
    let mut take = |width: i32| {
        edge -= width;
        Rect::new(edge, row.y, width, row.h)
    };
    let menu = take(l.p(48));
    let modified = (l.client.w >= l.p(1024) && row.w >= l.p(580)).then(|| take(l.p(133)));
    let size = (l.client.w >= l.p(768) && row.w >= l.p(430)).then(|| take(l.p(88)));
    let kind = (l.client.w >= l.p(640) && row.w >= l.p(365)).then(|| take(l.p(117)));
    let check = Rect::new(row.x, row.y, l.p(48), row.h);
    let name = Rect::new(check.right(), row.y, (edge - check.right()).max(0), row.h);
    TableCells {
        check,
        name,
        kind,
        size,
        modified,
        menu,
    }
}

unsafe fn render_table_header(dc: HDC, l: Layout, s: &Snapshot, f: &Fonts, p: Palette) {
    unsafe {
        let r = l.table_header();
        let c = table_cells(l, r);
        round(dc, r, l.p(14), p.table_header());
        fill(
            dc,
            Rect::new(r.x, r.y + r.h / 2, r.w, r.h - r.h / 2),
            p.table_header(),
        );
        fill(dc, Rect::new(r.x, r.bottom() - 1, r.w, 1), p.sheet_border());
        checkbox(
            dc,
            l,
            c.check,
            s.selected.len() == s.rows.len(),
            !s.selected.is_empty(),
            p,
        );
        for (cell, en, ru) in [
            (Some(c.name), "Name", "Имя"),
            (c.kind, "Type", "Тип"),
            (c.size, "File size", "Размер"),
            (c.modified, "Last modified", "Изменён"),
        ] {
            if let Some(cell) = cell {
                text(
                    dc,
                    cell.inset(l.p(7), 0),
                    t(s.language, en, ru),
                    f.label,
                    p.secondary_text,
                    false,
                );
            }
        }
    }
}

unsafe fn render_table_row(
    dc: HDC,
    l: Layout,
    r: Rect,
    item: &Row,
    selected: bool,
    hot: bool,
    lang: Language,
    f: &Fonts,
    p: Palette,
) {
    unsafe {
        let c = table_cells(l, r);
        if selected || hot {
            fill(
                dc,
                r.inset(1, 0),
                if selected { p.selected_row() } else { p.muted },
            );
        }
        fill(
            dc,
            Rect::new(r.x + 1, r.bottom() - 1, r.w - 2, 1),
            p.sheet_border(),
        );
        checkbox(dc, l, c.check, selected, false, p);
        let mark = Rect::new(
            c.name.x + l.p(5),
            r.y + (r.h - l.p(30)) / 2,
            l.p(30),
            l.p(30),
        );
        let (symbol, ink) = file_symbol(item, p);
        // Bare file-type glyph: it can be blue, red, green, etc., but must not
        // tint the surrounding pixels in visible rows across any Drive view.
        let ink = if selected && p.high_contrast {
            p.active_text
        } else {
            ink
        };
        draw(dc, symbol, mark.win(), 18, l.dpi, ink);
        let x = mark.right() + l.p(10);
        let reserve = if item.starred { l.p(23) } else { l.p(5) };
        text(
            dc,
            Rect::new(x, r.y, c.name.right() - x - reserve, r.h),
            &item.name,
            f.row,
            if selected { p.active_text } else { p.text },
            false,
        );
        if item.starred {
            let badge = Rect::new(c.name.right() - reserve, r.y, reserve, r.h);
            draw(
                dc,
                Icon::Star,
                badge.win(),
                15,
                l.dpi,
                p.by_theme(0xf9ab00, 0xfdd663),
            );
        }
        if let Some(cell) = c.kind {
            text(
                dc,
                cell.inset(l.p(7), 0),
                kind(lang, item),
                f.small,
                p.muted_label(),
                false,
            );
        }
        if let Some(cell) = c.size {
            text(
                dc,
                cell.inset(l.p(7), 0),
                &if item.is_dir {
                    "—".into()
                } else {
                    size(item.size)
                },
                f.small,
                p.muted_label(),
                false,
            );
        }
        if let Some(cell) = c.modified {
            text(
                dc,
                cell.inset(l.p(7), 0),
                &date(item.modified),
                f.small,
                p.muted_label(),
                false,
            );
        }
        if selected || hot {
            draw(
                dc,
                Icon::MoreHorizontal,
                c.menu.win(),
                18,
                l.dpi,
                p.secondary_text,
            );
        }
    }
}

// Only wide table-scroll paints use these opaque exact-pixel row interiors.
// Cold full frames and the grid/thumbnail renderer remain untouched.
const TABLE_TILE_COUNT: usize = 24;
const TABLE_TILE_BYTES: usize = 12 * 1024 * 1024;
const TABLE_TILE_FILL_PER_FRAME: usize = 3;

struct TableTile {
    index: usize,
    selected: bool,
    hot: bool,
    name: String,
    mime: String,
    directory: bool,
    starred: bool,
    size: u64,
    modified: u64,
    bytes: usize,
    pixels: crate::motion_surface::Surface,
}
impl TableTile {
    fn matches(&self, item: &Row, selected: bool, hot: bool) -> bool {
        self.selected == selected
            && self.hot == hot
            && self.name == item.name
            && self.mime == item.mime
            && self.directory == item.is_dir
            && self.starred == item.starred
            && self.size == item.size
            && self.modified == item.modified
    }
}
struct TableTiles {
    rows: Vec<TableTile>,
    path: String,
    scope: Scope,
    language: Language,
    width: i32,
    client_width: i32,
    row_height: i32,
    dpi: u32,
    palette: [u32; 14],
    fonts: Rc<Fonts>,
}
fn table_palette_key(p: Palette) -> [u32; 14] {
    [
        p.background,
        p.surface,
        p.text,
        p.secondary_text,
        p.secondary,
        p.muted,
        p.active,
        p.active_text,
        p.primary,
        p.primary_text,
        p.border,
        p.danger,
        u32::from(p.dark),
        u32::from(p.high_contrast),
    ]
}
impl TableTiles {
    fn matches(&self, l: Layout, s: &Snapshot, f: &Rc<Fonts>, p: Palette) -> bool {
        !l.grid
            && s.ready
            && s.catalog_loaded
            && !s.rows.is_empty()
            && self.path == s.path()
            && self.scope == s.scope
            && self.language == s.language
            && self.width == l.list.w
            && self.client_width == l.client.w
            && self.row_height == l.row_h
            && self.dpi == l.dpi
            && self.palette == table_palette_key(p)
            && Rc::ptr_eq(&self.fonts, f)
    }
}
thread_local! {
    static TABLE_TILES: RefCell<Option<TableTiles>> = const { RefCell::new(None) };
    static TABLE_TILE_CACHE_ENABLED: Cell<bool> = const { Cell::new(true) };
}
pub(crate) fn set_table_tile_cache_enabled(enabled: bool) {
    TABLE_TILE_CACHE_ENABLED.with(|option| option.set(enabled));
    if !enabled {
        retire_table_row_surfaces();
    }
}
pub(crate) fn retire_table_row_surfaces() {
    let _ = TABLE_TILES.try_with(|state| {
        if let Ok(mut entry) = state.try_borrow_mut() {
            entry.take();
        }
    });
}

fn row_tile_clip(l: Layout, row: Rect, dirty: Rect) -> Option<(Rect, Rect)> {
    let body = row.inset(1, 0);
    let clip = body.overlap(l.list)?.overlap(dirty)?;
    // At the rounded table perimeter the base is not uniformly p.surface.
    // Never cover those pixels or the one-pixel side strokes with a tile.
    let padding = l.p(10);
    (clip.y >= l.table_header().y + padding && clip.bottom() <= l.list.bottom() - padding)
        .then_some((body, clip))
}

unsafe fn copy_row_tile(
    target: HDC,
    tile: &crate::motion_surface::Surface,
    body: Rect,
    clip: Rect,
) -> bool {
    unsafe {
        BitBlt(
            target,
            clip.x,
            clip.y,
            clip.w,
            clip.h,
            tile.dc,
            clip.x - body.x,
            clip.y - body.y,
            SRCCOPY,
        ) != 0
    }
}

unsafe fn paint_cached_table_rows(
    dc: HDC,
    l: Layout,
    dirty: Rect,
    s: &Snapshot,
    h: Hit,
    f: &Rc<Fonts>,
    p: Palette,
) -> bool {
    // Only reuse solid pixel tiles inside our own ordinary compatible
    // memory frame. The final renderer still publishes one complete frame.
    if l.list.w < l.p(340)
        || l.row_h <= 0
        || s.path().len() > 4096
        || f.row.is_null()
        || f.small.is_null()
        || unsafe {
            GetObjectType(dc) != OBJ_MEMDC as u32
                || GetGraphicsMode(dc) != GM_COMPATIBLE
                || GetMapMode(dc) != MM_TEXT
                || GetDeviceCaps(dc, BITSPIXEL as i32) != 32
                || GetDeviceCaps(dc, PLANES as i32) != 1
        }
    {
        return false;
    }
    let Some(byte_count) = usize::try_from(l.list.w - 2)
        .ok()
        .and_then(|w| w.checked_mul(l.row_h as usize))
        .and_then(|pixels| pixels.checked_mul(4))
        .filter(|&bytes| bytes <= TABLE_TILE_BYTES / 4)
    else {
        return false;
    };
    TABLE_TILES
        .try_with(|slot| {
            let Ok(mut cache) = slot.try_borrow_mut() else {
                return false;
            };
            if !cache.as_ref().is_some_and(|old| old.matches(l, s, f, p)) {
                *cache = Some(TableTiles {
                    rows: Vec::new(),
                    path: s.path().to_owned(),
                    scope: s.scope,
                    language: s.language,
                    width: l.list.w,
                    client_width: l.client.w,
                    row_height: l.row_h,
                    dpi: l.dpi,
                    palette: table_palette_key(p),
                    fonts: Rc::clone(f),
                });
            }
            let tiles = &mut cache.as_mut().expect("installed table tile bank").rows;
            let first = ((l.scroll / l.row_h) as usize).saturating_sub(3);
            let last = ((l.scroll.saturating_add(l.list.h) / l.row_h) as usize).saturating_add(4);
            tiles.retain(|r| (first..=last).contains(&r.index));
            let mut budget = TABLE_TILE_FILL_PER_FRAME;
            for i in l.visible(dirty) {
                let item = &s.rows[i];
                let selected = s.selected.contains(&item.id);
                let hot =
                    !selected && matches!(h,Hit::Cell(n)|Hit::Check(n)|Hit::RowMenu(n) if n==i);
                let row = l.cell(i);
                if let Some((body, clip)) = row_tile_clip(l, row, dirty) {
                    if let Some(ix) = tiles.iter().position(|r| r.index == i) {
                        let found = &tiles[ix];
                        if found.matches(item, selected, hot)
                            && unsafe { copy_row_tile(dc, &found.pixels, body, clip) }
                        {
                            continue;
                        }
                        // New snapshot fields, hover/selection or a device
                        // rejected the old source. Never publish a stale tile.
                        tiles.swap_remove(ix);
                    }
                    if budget > 0 && item.name.len() <= 4096 && item.mime.len() <= 256 {
                        budget -= 1;
                        let extent = Rect::new(0, 0, body.w, body.h);
                        if let Some(tile) =
                            unsafe { crate::motion_surface::Surface::new(dc, extent) }
                            && unsafe { crate::motion_surface::fill(tile.dc, extent, p.surface) }
                        {
                            unsafe {
                                render_table_row(
                                    tile.dc,
                                    l,
                                    Rect::new(-1, 0, row.w, row.h),
                                    item,
                                    selected,
                                    hot,
                                    s.language,
                                    f,
                                    p,
                                );
                            }
                            if unsafe { copy_row_tile(dc, &tile, body, clip) } {
                                if tiles.len() >= TABLE_TILE_COUNT
                                    || tiles.iter().map(|r| r.bytes).sum::<usize>()
                                        > TABLE_TILE_BYTES - byte_count
                                {
                                    // Keep current visible rows rather than a
                                    // history of every file scrolled past.
                                    let pivot = (l.scroll / l.row_h) as usize;
                                    if let Some(ix) = tiles
                                        .iter()
                                        .enumerate()
                                        .max_by_key(|(_, r)| r.index.abs_diff(pivot))
                                        .map(|(ix, _)| ix)
                                    {
                                        tiles.swap_remove(ix);
                                    }
                                }
                                if tiles.len() < TABLE_TILE_COUNT
                                    && tiles.iter().map(|r| r.bytes).sum::<usize>()
                                        <= TABLE_TILE_BYTES - byte_count
                                {
                                    tiles.push(TableTile {
                                        index: i,
                                        selected,
                                        hot,
                                        name: item.name.clone(),
                                        mime: item.mime.clone(),
                                        directory: item.is_dir,
                                        starred: item.starred,
                                        size: item.size,
                                        modified: item.modified,
                                        bytes: byte_count,
                                        pixels: tile,
                                    });
                                }
                                continue;
                            }
                        }
                    }
                }
                unsafe { render_table_row(dc, l, row, item, selected, hot, s.language, f, p) };
            }
            true
        })
        .unwrap_or(false)
}

/// Source-side center crop matches object-cover without ever making GDI stretch
/// to an oversized temporary destination for an extreme-aspect-ratio image.
fn thumbnail_crop(width: u32, height: u32, dest: Rect) -> Option<Rect> {
    if !(1..=128).contains(&width) || !(1..=128).contains(&height) || dest.w <= 0 || dest.h <= 0 {
        return None;
    }
    let (source_w, source_h) = (i64::from(width), i64::from(height));
    let (dest_w, dest_h) = (i64::from(dest.w), i64::from(dest.h));
    let mut crop = Rect::new(0, 0, width as i32, height as i32);
    let rounded = |n, d| (n + d / 2) / d;
    if source_w * dest_h > source_h * dest_w {
        crop.w = rounded(source_h * dest_w, dest_h).clamp(1, source_w) as i32;
        crop.x = (width as i32 - crop.w) / 2;
    } else if source_w * dest_h < source_h * dest_w {
        crop.h = rounded(source_w * dest_h, dest_w).clamp(1, source_h) as i32;
        crop.y = (height as i32 - crop.h) / 2;
    }
    Some(crop)
}

struct BgraDib {
    dc: HDC,
    bitmap: HBITMAP,
    previous_bitmap: HGDIOBJ,
    bits: *mut u8,
}
impl BgraDib {
    /// The DIB allocates one bounded source surface; no decoding/conversion in paint.
    fn new(width: u32, height: u32) -> Option<Self> {
        if !(1..=128).contains(&width) || !(1..=128).contains(&height) {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // Top-down, same order as the source.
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
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let previous_bitmap = SelectObject(dc, bitmap);
            if previous_bitmap.is_null() || previous_bitmap as usize == usize::MAX {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                previous_bitmap,
                bits: bits.cast(),
            })
        }
    }
}
impl Drop for BgraDib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous_bitmap);
            DeleteDC(self.dc);
            DeleteObject(self.bitmap);
        }
    }
}

/// Draw real cached pixels over the already-painted theme well via its rounded clip.
/// Returns false on malformed dimensions / an unavailable native surface so the
/// ordinary file icon remains truthful. The source has no paths, I/O or handles.
fn draw_thumbnail(dc: HDC, dest: Rect, diameter: i32, thumb: &Thumbnail) -> bool {
    let Some(crop) = thumbnail_crop(thumb.width, thumb.height, dest) else {
        return false;
    };
    let expected = thumb.width as usize * thumb.height as usize * 4;
    if thumb.bgra.len() != expected {
        return false;
    }
    if dc.is_null() {
        return false;
    }
    if unsafe { RectVisible(dc, &dest.win()) } == 0 {
        return true; // This partial paint touches none of the thumbnail.
    }
    let Some(src) = BgraDib::new(thumb.width, thumb.height) else {
        return false;
    };
    unsafe {
        // 32-bit rows already meet the DIB's four-byte stride. Its newly
        // allocated pointer is disjoint from the worker-owned byte vector.
        std::ptr::copy_nonoverlapping(thumb.bgra.as_ptr(), src.bits, expected);
        let saved = SaveDC(dc);
        if saved == 0 {
            return false;
        }
        let diameter = diameter.max(1).min(dest.w).min(dest.h);
        let region = CreateRoundRectRgn(
            dest.x,
            dest.y,
            dest.right(),
            dest.bottom(),
            diameter,
            diameter,
        );
        let clip = if region.is_null() {
            ERROR
        } else {
            let kind = ExtSelectClipRgn(dc, region, RGN_AND);
            DeleteObject(region);
            kind
        };
        let blended = clip == NULLREGION
            || (clip != ERROR
                && GdiAlphaBlend(
                    dc,
                    dest.x,
                    dest.y,
                    dest.w,
                    dest.h,
                    src.dc,
                    crop.x,
                    crop.y,
                    crop.w,
                    crop.h,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: 255,
                        AlphaFormat: AC_SRC_ALPHA as u8,
                    },
                ) != 0);
        RestoreDC(dc, saved);
        blended
    }
}

unsafe fn render_grid_item(
    dc: HDC,
    l: Layout,
    r: Rect,
    item: &Row,
    thumb: Option<&Thumbnail>,
    selected: bool,
    hot: bool,
    f: &Fonts,
    p: Palette,
) {
    unsafe {
        let (symbol, ink) = file_symbol(item, p);
        let folder_tile = item.is_dir && r.h <= l.p(48);
        let ink = if selected && p.high_contrast {
            p.active_text
        } else {
            ink
        };
        let radius = l.p(if folder_tile { 12 } else { 16 });
        let back = if folder_tile {
            if selected {
                p.active
            } else if hot {
                p.table_header()
            } else {
                p.muted
            }
        } else if selected {
            p.selected_card()
        } else if hot {
            p.table_header()
        } else {
            p.file_card()
        };
        round(
            dc,
            r,
            radius,
            if selected {
                p.selection_outline()
            } else if !folder_tile || hot {
                p.sheet_border()
            } else {
                back
            },
        );
        round(
            dc,
            r.inset(
                if selected && !folder_tile { l.p(2) } else { 1 },
                if selected && !folder_tile { l.p(2) } else { 1 },
            ),
            radius,
            back,
        );
        let head_h = if folder_tile { r.h } else { l.p(40) };
        let g = Rect::new(r.x + l.p(11), r.y, l.p(26), head_h);
        draw(
            dc,
            symbol,
            g.win(),
            if folder_tile { 20 } else { 16 },
            l.dpi,
            ink,
        );
        text(
            dc,
            Rect::new(
                g.right() + l.p(6),
                r.y,
                r.right() - g.right() - l.p(43),
                head_h,
            ),
            &item.name,
            if folder_tile { f.row } else { f.label },
            if selected && folder_tile {
                p.active_text
            } else {
                p.text
            },
            false,
        );
        if selected || hot {
            draw(
                dc,
                Icon::MoreHorizontal,
                l.grid_menu_button(r).win(),
                18,
                l.dpi,
                p.secondary_text,
            );
        }
        if folder_tile {
            return;
        }
        let well = l.preview_well(r);
        round(dc, well, l.p(10), p.sheet_border());
        round(dc, well.inset(1, 1), l.p(9), p.preview_well());
        if !thumb.is_some_and(|bits| draw_thumbnail(dc, well.inset(1, 1), l.p(9), bits)) {
            // Same inert document fallback as upstream; no file read in WM_PAINT.
            let dw = l.p(64);
            let dh = l.p(80);
            let doc = Rect::new(
                well.x + (well.w - dw) / 2,
                well.y + (well.h - dh) / 2,
                dw,
                dh,
            );
            round(dc, doc, l.p(7), p.sheet_border());
            round(dc, doc.inset(1, 1), l.p(6), p.file_card());
            for (y, w) in [(10, 48), (15, 38), (20, 31), (62, 48), (67, 34)] {
                round(
                    dc,
                    Rect::new(doc.x + l.p(8), doc.y + l.p(y), l.p(w), l.p(2)),
                    l.p(2),
                    p.sheet_border(),
                );
            }
            draw(
                dc,
                symbol,
                Rect::new(doc.x, doc.y + l.p(23), doc.w, l.p(38)).win(),
                28,
                l.dpi,
                ink,
            );
        }
        if item.starred {
            draw(
                dc,
                Icon::Star,
                Rect::new(well.right() - l.p(27), well.y + l.p(4), l.p(22), l.p(22)).win(),
                16,
                l.dpi,
                p.by_theme(0xf9ab00, 0xfdd663),
            );
        }
        text(
            dc,
            Rect::new(well.x, well.bottom(), well.w / 2, l.p(32)),
            &if item.is_dir {
                "—".into()
            } else {
                size(item.size)
            },
            f.small,
            p.muted_label(),
            false,
        );
        text(
            dc,
            Rect::new(well.x + well.w / 2, well.bottom(), well.w / 2, l.p(32)),
            &date(item.modified),
            f.small,
            p.muted_label(),
            true,
        );
    }
}

unsafe fn render_empty(dc: HDC, l: Layout, s: &Snapshot, h: Hit, f: &Fonts, p: Palette) {
    unsafe {
        let (tile, _) = l.empty_metrics();
        if l.list.h < l.p(102) {
            return;
        }
        let (title, sub, icon) = if !s.catalog_loaded {
            (
                t(s.language, "Catalog not available", "Каталог недоступен"),
                t(
                    s.language,
                    "Refresh to try loading the catalog again.",
                    "Обновите, чтобы попробовать загрузить каталог снова.",
                )
                .to_owned(),
                Icon::RefreshCw,
            )
        } else {
            empty(s)
        };
        // Leave the folder/refresh outline on the real sheet, not a blue
        // halo plus a nested dark badge.
        draw(
            dc,
            icon,
            tile.win(),
            if tile.w < l.p(72) { 32 } else { 48 },
            l.dpi,
            p.primary,
        );
        text(
            dc,
            Rect::new(l.list.x, tile.bottom() + l.p(9), l.list.w, l.p(25)),
            title,
            f.headline,
            p.text,
            true,
        );
        text(
            dc,
            Rect::new(
                l.list.x + l.p(10),
                tile.bottom() + l.p(35),
                l.list.w - l.p(20),
                l.p(23),
            ),
            &sub,
            f.regular,
            p.muted_label(),
            true,
        );
        if !s.catalog_loaded || !l.empty_actions_visible() || s.scope != Scope::Drive {
            return;
        }
        let show_up = s.permits("upload");
        let show_new = s.permits("create_folder");
        let n = i32::from(show_up) + i32::from(show_new);
        for (on, i, id, ic, en, ru, primary) in [
            (
                show_up,
                0,
                Hit::EmptyUpload,
                Icon::Upload,
                "Upload Files",
                "Загрузить файлы",
                true,
            ),
            (
                show_new,
                i32::from(show_up),
                Hit::EmptyCreate,
                Icon::FolderPlus,
                "New Folder",
                "Новая папка",
                false,
            ),
        ] {
            if !on {
                continue;
            }
            let r = l.empty_action(i, n);
            let edge = if primary { p.primary } else { p.border };
            round(dc, r, l.p(28), edge);
            if !primary {
                round(
                    dc,
                    r.inset(1, 1),
                    l.p(27),
                    if h == id { p.muted } else { p.surface },
                );
            } else if h == id {
                round(dc, r, l.p(28), crate::theme::mix(edge, p.text, 12));
            }
            let fg = if primary { p.primary_text } else { p.text };
            draw(
                dc,
                ic,
                Rect::new(r.x + l.p(12), r.y, l.p(19), r.h).win(),
                16,
                l.dpi,
                fg,
            );
            text(
                dc,
                Rect::new(r.x + l.p(36), r.y, r.w - l.p(43), r.h),
                t(s.language, en, ru),
                f.label,
                fg,
                false,
            );
        }
    }
}

unsafe fn storage_card(dc: HDC, l: Layout, s: &Snapshot, f: &Fonts, p: Palette) {
    unsafe {
        let card = l.storage();
        if card.h < l.p(40) {
            return;
        }
        round(dc, card, l.p(12), p.border);
        round(dc, card.inset(1, 1), l.p(12), p.storage_panel());
        let l10n = s.language;
        let x = card.x + l.p(12);
        let w = card.w - l.p(24);
        let bytes = size(s.usage_bytes);
        draw(
            dc,
            Icon::Cloud,
            Rect::new(x, card.y + l.p(5), l.p(19), l.p(24)).win(),
            if l.compact_sidebar() { 15 } else { 18 },
            l.dpi,
            p.primary,
        );
        let kind = if matches!(s.mode, crate::state::Mode::Offline) {
            t(l10n, "Local storage", "Локальное хранилище")
        } else {
            t(l10n, "Telegram Cloud Storage", "Хранилище Telegram")
        };
        if l.compact_sidebar() {
            let bytes_w = l.p(60).min(w / 2);
            text(
                dc,
                Rect::new(x + l.p(22), card.y + l.p(6), w - bytes_w - l.p(28), l.p(19)),
                t(l10n, "Storage", "Хранилище"),
                f.small,
                p.secondary_text,
                false,
            );
            text(
                dc,
                Rect::new(x + w - bytes_w, card.y + l.p(6), bytes_w, l.p(19)),
                &bytes,
                f.small,
                p.text,
                true,
            );
            round(
                dc,
                Rect::new(x, card.y + l.p(29), w, l.p(3)),
                l.p(3),
                p.muted,
            );
            text(
                dc,
                Rect::new(x, card.y + l.p(35), w, l.p(18)),
                kind,
                f.small,
                p.primary,
                false,
            );
        } else {
            text(
                dc,
                Rect::new(x + l.p(24), card.y + l.p(8), w - l.p(24), l.p(22)),
                t(l10n, "Storage", "Хранилище"),
                f.regular,
                p.secondary_text,
                false,
            );
            round(
                dc,
                Rect::new(x, card.y + l.p(35), w, l.p(4)),
                l.p(4),
                p.muted,
            );
            text(
                dc,
                Rect::new(x, card.y + l.p(48), w, l.p(18)),
                &bytes,
                f.small,
                p.text,
                false,
            );
            text(
                dc,
                Rect::new(x, card.y + l.p(68), w, l.p(18)),
                kind,
                f.small,
                p.primary,
                false,
            );
        }
    }
}

/// Reference colors from pinned FileBrowser.tsx, scoped strictly to entire
/// filter chips. The toolbar/list/grid icon policy remains neutral.
fn chip_colors(p: Palette, hovered: bool, strength: u8) -> (u32, u32, u32) {
    let (rest, edge, text, selected_bg, selected_text) = if p.high_contrast {
        (
            if hovered { p.muted } else { p.surface },
            p.border,
            p.text,
            p.active,
            p.active_text,
        )
    } else if p.dark {
        (
            color(if hovered { 0x1f2124 } else { 0x161719 }),
            mix(color(0x161719), color(0xffffff), 4),
            color(if hovered { 0xe3e3e3 } else { 0xc4c7c5 }),
            color(0x004a77),
            color(0xc2e7ff),
        )
    } else {
        (
            color(if hovered { 0xf0f4f9 } else { 0xffffff }),
            mix(color(0xffffff), color(0xcbd5e1), 70),
            color(if hovered { 0x1f1f1f } else { 0x444746 }),
            color(0xc2e7ff),
            color(0x001d35),
        )
    };
    let w = u32::from(strength);
    (
        mix(rest, selected_bg, w),
        mix(edge, selected_bg, w),
        mix(text, selected_text, w),
    )
}

unsafe fn text_advance(dc: HDC, f: HFONT, value: &str) -> i32 {
    unsafe {
        let old = SelectObject(
            dc,
            if f.is_null() {
                GetStockObject(DEFAULT_GUI_FONT)
            } else {
                f
            },
        );
        let data = wide(value);
        let mut size = windows_sys::Win32::Foundation::SIZE::default();
        let valid = GetTextExtentPoint32W(dc, data.as_ptr(), data.len() as i32 - 1, &mut size);
        if !old.is_null() {
            SelectObject(dc, old);
        }
        if valid != 0 { size.cx.max(0) } else { 0 }
    }
}

unsafe fn chip(
    dc: HDC,
    l: Layout,
    hit: Hit,
    label: &str,
    icon: Option<Icon>,
    fonts: &Fonts,
    selected: bool,
    p: Palette,
    hovered: bool,
    strength: u8,
) {
    let Some(face) = l.filter_face(hit, p.high_contrast) else {
        return;
    };
    let cell = face.visual();
    let scaled = |dip| face.scaled(l.p(dip));
    let glyph_dpi = ((l.dpi as f32) * face.scale).round() as u32;
    unsafe {
        let (bg, edge, ink) = chip_colors(p, hovered, strength);
        round(dc, cell, scaled(24), edge);
        round(dc, cell.inset(1, 1), scaled(22), bg);
        if let Some(icon) = icon
            && (face.cell.w < l.p(38) || label.is_empty())
        {
            draw_original_stroke(dc, icon, cell.win(), 14, glyph_dpi, ink);
            return;
        }

        // Re-rasterize only this chip’s text and glyph, never the entire window
        // or filter row. At 96 DPI the font rounds to adjacent pixel sizes.
        let height = scaled(12);
        let temporary = if height < l.p(12) && height > 0 {
            font_px(height, if selected { 600 } else { 500 }, font_quality())
        } else {
            null_mut()
        };
        let font = if !temporary.is_null() {
            temporary
        } else if selected {
            fonts.label
        } else {
            fonts.chip
        };
        if let Some(icon) = icon {
            let g = scaled(14);
            let space = scaled(6);
            let pad = scaled(5);
            let caption =
                (text_advance(dc, font, label) + 1).min((cell.w - 2 * pad - g - space).max(0));
            let start = cell.x + (cell.w - g - space - caption) / 2;
            draw_original_stroke(
                dc,
                icon,
                Rect::new(start, cell.y, g, cell.h).win(),
                14,
                glyph_dpi,
                ink,
            );
            text(
                dc,
                Rect::new(start + g + space, cell.y, caption, cell.h),
                label,
                font,
                ink,
                false,
            );
        } else {
            text(dc, cell.inset(scaled(5), 0), label, font, ink, true);
        }
        if !temporary.is_null() {
            DeleteObject(temporary);
        }
    }
}

unsafe fn create_plus(dc: HDC, l: Layout, cell: Rect, p: Palette, bg: u32, enabled: bool) {
    let box_size = l.p(28);
    let left = cell.x + l.p(20);
    let top = cell.y + (cell.h - box_size) / 2;
    // Reference NewActionButton.tsx's 24-unit multicolor plus. Work in
    // half-units so the 10.5..13.5 junction and 1.5 radius keep proportions.
    let point = |z| (z * box_size + 24) / 48;
    let region = |x0, y0, x1, y1| {
        Rect::new(
            left + point(x0),
            top + point(y0),
            point(x1) - point(x0),
            point(y1) - point(y0),
        )
    };
    let ink = |rgb| {
        if p.high_contrast {
            if enabled { p.text } else { p.secondary_text }
        } else if enabled {
            color(rgb)
        } else {
            mix(bg, color(rgb), 49)
        }
    };
    unsafe {
        let radius = point(6).max(2);
        round(dc, region(21, 8, 27, 24), radius, ink(0x4285f4));
        round(dc, region(24, 21, 40, 27), radius, ink(0xea4335));
        round(dc, region(21, 24, 27, 40), radius, ink(0x34a853));
        round(dc, region(8, 21, 24, 27), radius, ink(0xfbbc05));
        fill(dc, region(21, 21, 27, 27), ink(0x4285f4));
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchPaint {
    pub fill: u32,
    pub border: u32,
    pub ink: u32,
}
/// The shell and the Win32 EDIT brush must share the exact same blended fill.
pub fn search_palette(p: Palette, focus: u8, hover: bool) -> SearchPaint {
    let f = u32::from(focus.min(100));
    if p.high_contrast {
        return SearchPaint {
            fill: p.surface,
            border: if f > 0 { p.active } else { p.border },
            ink: p.text,
        };
    }
    let (idle, idle_border, focused, focused_border, ink) = if p.dark {
        (
            if hover { p.muted } else { p.secondary },
            mix(p.secondary, color(0xffffff), 8),
            color(0x111318),
            mix(color(0x111318), color(0xffffff), 14),
            color(0xc4c7c5),
        )
    } else {
        (
            color(if hover { 0xe1e8f5 } else { 0xedf2fc }),
            mix(color(0xedf2fc), color(0xe2e8f0), 70),
            color(0xffffff),
            mix(color(0xffffff), color(0xcbd5e1), 80),
            color(0x444746),
        )
    };
    SearchPaint {
        fill: mix(idle, focused, f),
        border: mix(idle_border, focused_border, f),
        ink,
    }
}

unsafe fn search_bar(dc: HDC, l: Layout, p: Palette, h: Hit) {
    if l.search.w <= 0 {
        return;
    }
    unsafe {
        let tone = search_palette(p, l.search_focus, l.search_hover);
        if l.search_focus > 0 && !p.high_contrast {
            let ring = if p.dark {
                mix(p.background, color(0x8ab4f8), 20)
            } else {
                mix(p.background, color(0x0b57d0), 15)
            };
            round(
                dc,
                l.search.inset(-1, -1),
                l.search.h + 2,
                mix(p.background, ring, u32::from(l.search_focus)),
            );
        }
        round(dc, l.search, l.search.h, tone.border);
        let fill = l.search.inset(1, 1);
        round(dc, fill, fill.h, tone.fill);
        draw_original_stroke(
            dc,
            Icon::Search,
            Rect::new(l.search.x + l.p(16), l.search.y, l.p(20), l.search.h).win(),
            20,
            l.dpi,
            tone.ink,
        );
        if let Some(clear) = l.hover_rect(Hit::SearchClear) {
            if h == Hit::SearchClear {
                round(
                    dc,
                    clear,
                    clear.h,
                    if p.high_contrast {
                        p.muted
                    } else if p.dark {
                        color(0x1f2124)
                    } else {
                        mix(tone.fill, color(0x000000), 5)
                    },
                );
            }
            let ink = if h == Hit::SearchClear && !p.high_contrast {
                p.text
            } else {
                tone.ink
            };
            draw_original_stroke(dc, Icon::X, clear.win(), 16, l.dpi, ink);
        }
    }
}

unsafe fn ghost_control(
    dc: HDC,
    l: Layout,
    cell: Rect,
    icon: Icon,
    size: i32,
    p: Palette,
    hot: bool,
) {
    if cell.w <= 0 {
        return;
    }
    let (fill, ink) = if p.high_contrast {
        (p.muted, p.text)
    } else {
        (
            color(if p.dark { 0x1f2124 } else { 0xe9eef6 }),
            color(if p.dark { 0xc4c7c5 } else { 0x444746 }),
        )
    };
    unsafe {
        if hot {
            round(dc, cell, cell.h, fill);
        }
    }
    draw_original_stroke(dc, icon, cell.win(), size, l.dpi, ink);
}

unsafe fn labelled_outline(
    dc: HDC,
    l: Layout,
    cell: Rect,
    icon: Icon,
    label: &str,
    font: HFONT,
    colors: (u32, u32, u32, u32),
    full_round: bool,
) {
    if cell.w <= 0 {
        return;
    }
    let (bg, edge, text_color, icon_color) = colors;
    let diameter = if full_round { cell.h } else { l.p(24) };
    unsafe {
        round(dc, cell, diameter, edge);
        round(dc, cell.inset(1, 1), (diameter - 2).max(1), bg);
        if label.is_empty() {
            draw_original_stroke(dc, icon, cell.win(), 14, l.dpi, icon_color);
            return;
        }
        let left = cell.x + l.p(12) + l.p(1);
        let glyph = Rect::new(left, cell.y, l.p(14), cell.h);
        draw_original_stroke(dc, icon, glyph.win(), 14, l.dpi, icon_color);
        let x = glyph.right() + l.p(6);
        text(
            dc,
            Rect::new(
                x,
                cell.y,
                (cell.right() - l.p(12) - l.p(1) - x).max(0),
                cell.h,
            ),
            label,
            font,
            text_color,
            false,
        );
    }
}

/// One coverage mask for the complete circle. The same physical edge is used
/// for both a real photo and the initials disc; there is no inset photo/rim.
fn avatar_coverage(x: i32, y: i32, side: i32) -> u16 {
    let radius = side as f32 * 0.5;
    let mut samples = 0;
    for dy in [0.125, 0.375, 0.625, 0.875] {
        for dx in [0.125, 0.375, 0.625, 0.875] {
            let dx = x as f32 + dx - radius;
            let dy = y as f32 + dy - radius;
            samples += u16::from(dx * dx + dy * dy <= radius * radius);
        }
    }
    samples
}

fn avatar_pixel(
    x: i32,
    y: i32,
    side: i32,
    p: Palette,
    photo: Option<&re_teledrive::native_avatar::AvatarRaster>,
) -> [u8; 4] {
    let coverage = avatar_coverage(x, y, side);
    if coverage == 0 {
        return [0; 4];
    }
    let rgb = if photo.is_some() {
        // Transparent photo pixels reveal a neutral disc, never the blue
        // initials treatment beneath them.
        p.muted
    } else {
        let percent = (50.0 + 50.0 * (x - y) as f32 / side as f32)
            .clamp(0.0, 100.0)
            .round() as u32;
        mix(color(0x0b57d0), color(0x1a73e8), percent)
    };
    let [blue, green, red, alpha] =
        photo.map_or([0; 4], |photo| portrait_sample(x, y, side, photo));
    let composite = |sample: u16, shift: u32| {
        let neutral = ((rgb >> shift) & 255) as u16;
        // Already-premultiplied photo over an opaque fill; multiply by the
        // circle coverage once so that both RGB and alpha have the same edge.
        let filled = sample + (neutral * (255 - alpha) + 127) / 255;
        ((filled * coverage + 8) / 16) as u8
    };
    [
        composite(blue, 16),
        composite(green, 8),
        composite(red, 0),
        ((255 * coverage + 8) / 16) as u8,
    ]
}

fn avatar_initials(display_name: &str) -> String {
    display_name
        .split_whitespace()
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()))
        .take(2)
        .filter_map(|c| c.to_uppercase().next())
        .collect()
}

fn portrait_sample(
    x: i32,
    y: i32,
    side: i32,
    photo: &re_teledrive::native_avatar::AvatarRaster,
) -> [u16; 4] {
    let axis = photo.side() as usize;
    if side < 1 || axis < 1 {
        return [0; 4];
    }
    let pos = |n: i32| {
        ((n as f32 + 0.5) * axis as f32 / side as f32 - 0.5)
            .clamp(0.0, axis.saturating_sub(1) as f32)
    };
    let (px, py) = (pos(x), pos(y));
    let (ix, iy) = (px as usize, py as usize);
    let (jx, jy) = ((ix + 1).min(axis - 1), (iy + 1).min(axis - 1));
    let (fx, fy) = (px.fract(), py.fract());
    let raw = photo.premultiplied_bgra();
    let pixel = |col, row, ch| {
        raw.get(4 * (row * axis + col) + ch)
            .copied()
            .unwrap_or_default() as f32
    };
    std::array::from_fn(|ch| {
        let top = pixel(ix, iy, ch) * (1.0 - fx) + pixel(jx, iy, ch) * fx;
        let bottom = pixel(ix, jy, ch) * (1.0 - fx) + pixel(jx, jy, ch) * fx;
        (top * (1.0 - fy) + bottom * fy).round() as u16
    })
}

unsafe fn draw_avatar_disc(
    dc: HDC,
    r: Rect,
    p: Palette,
    hot: bool,
    photo: Option<&re_teledrive::native_avatar::AvatarRaster>,
) -> bool {
    let Some(layer) = BgraDib::new(r.w as u32, r.h as u32) else {
        return false;
    };
    let bytes = unsafe { std::slice::from_raw_parts_mut(layer.bits, (r.w * r.h * 4) as usize) };
    for (i, pixel) in bytes.chunks_exact_mut(4).enumerate() {
        let i = i as i32;
        pixel.copy_from_slice(&avatar_pixel(i % r.w, i / r.w, r.w, p, photo));
    }
    (unsafe {
        GdiAlphaBlend(
            dc,
            r.x,
            r.y,
            r.w,
            r.h,
            layer.dc,
            0,
            0,
            r.w,
            r.h,
            BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: if hot { 230 } else { 255 },
                AlphaFormat: AC_SRC_ALPHA as u8,
            },
        )
    }) != 0
}

unsafe fn account_avatar(dc: HDC, l: Layout, f: &Fonts, p: Palette, hot: bool, s: &Snapshot) {
    let r = l.header_tools.avatar;
    if unsafe { RectVisible(dc, &r.win()) } == 0 {
        return;
    }
    let account = s
        .account
        .as_ref()
        .filter(|_| s.ready && s.mode.is_telegram());
    let portrait = account
        .and_then(|account| account.0.portrait())
        .filter(|_| !p.high_contrast);
    unsafe {
        let drawn = !p.high_contrast && draw_avatar_disc(dc, r, p, hot, portrait);
        if !drawn {
            round(
                dc,
                r,
                r.h,
                if p.high_contrast {
                    p.active
                } else {
                    color(0x0b57d0)
                },
            );
        }
        if !drawn || portrait.is_none() {
            let ink = if p.high_contrast {
                p.active_text
            } else {
                color(0xffffff)
            };
            let initials = account
                .map(|it| avatar_initials(it.0.display_name()))
                .unwrap_or_default();
            if initials.is_empty() {
                draw(dc, Icon::Users, r.win(), 17, l.dpi, ink);
            } else {
                text(dc, r, &initials, f.label, ink, true);
            }
        }
    }
}

// Both full and scroll-only frames use the same viewport drawing; the
// containing dirty rect must not include stationary headers or the footer.
fn only_drive_viewport(l: Layout, dirty: Rect, s: &Snapshot) -> bool {
    l.scrollbar().is_some_and(|bar| {
        let viewport = Rect::new(l.list.x, l.list.y, bar.track.right() - l.list.x, l.list.h);
        s.ready
            && s.catalog_loaded
            && !s.rows.is_empty()
            && l.client.overlap(dirty) == Some(dirty)
            && viewport.overlap(dirty) == Some(dirty)
    })
}

unsafe fn paint_drive_viewport(
    dc: HDC,
    l: Layout,
    dirty: Rect,
    s: &Snapshot,
    h: Hit,
    f: &Rc<Fonts>,
    p: Palette,
    tile_rows: bool,
) {
    unsafe {
        let lang = s.language;
        if !l.grid && !s.rows.is_empty() {
            let header = l.table_header();
            let panel = Rect::new(header.x, header.y, header.w, l.list.bottom() - header.y);
            round(dc, panel, l.p(15), p.sheet_border());
            round(dc, panel.inset(1, 1), l.p(14), p.surface);
            render_table_header(dc, l, s, f, p);
        }
        let saved = SaveDC(dc);
        if saved > 0 {
            IntersectClipRect(dc, l.list.x, l.list.y, l.list.right(), l.list.bottom());
        }
        if s.rows.is_empty() {
            render_empty(dc, l, s, h, f, p);
        } else {
            for g in l.bands.into_iter().flatten() {
                let r = Rect::new(l.list.x, l.list.y + g.heading - l.scroll, l.list.w, l.p(22));
                text(
                    dc,
                    r,
                    if g.folders {
                        t(lang, "Folders", "Папки")
                    } else {
                        t(lang, "Files", "Файлы")
                    },
                    f.label,
                    p.secondary_text,
                    false,
                );
            }
            let cached = tile_rows
                && !l.grid
                && saved > 0
                && paint_cached_table_rows(dc, l, dirty, s, h, f, p);
            for i in l.visible(dirty).filter(|_| !cached) {
                let row = &s.rows[i];
                let active = s.selected.contains(&row.id);
                let hot = matches!(h,Hit::Cell(n)|Hit::Check(n)|Hit::RowMenu(n) if n==i);
                let r = l.cell(i);
                if l.grid {
                    let thumb = (!row.is_dir && matches!(s.mode, crate::state::Mode::Offline))
                        .then(|| s.thumbnail(&row.id))
                        .flatten();
                    render_grid_item(dc, l, r, row, thumb, active, hot, f, p);
                } else {
                    render_table_row(dc, l, r, row, active, hot, lang, f, p);
                }
            }
        }
        if saved > 0 {
            RestoreDC(dc, saved);
        }
        if let Some(bar) = l.scrollbar() {
            let hovering = matches!(h, Hit::ScrollThumb | Hit::ScrollTrack);
            if hovering {
                let rail = bar.track.inset((bar.track.w - l.p(8)) / 2, 0);
                round(dc, rail, rail.w, p.table_header());
            }
            let width = l.p(if hovering { 8 } else { 5 });
            let fill = Rect::new(
                bar.thumb.x + (bar.thumb.w - width) / 2,
                bar.thumb.y,
                width,
                bar.thumb.h,
            );
            round(
                dc,
                fill,
                width,
                if hovering { p.muted_label() } else { p.border },
            );
        }
    }
}

unsafe fn paint_body(
    dc: HDC,
    l: Layout,
    dirty: Rect,
    s: &Snapshot,
    h: Hit,
    p: Palette,
    detail: &str,
    auth: &str,
    qr: bool,
) {
    unsafe {
        let f = Fonts::cached(l.dpi, font_quality());
        let lang = s.language;
        if l.grid || !s.ready || !s.catalog_loaded || s.rows.is_empty() {
            retire_table_row_surfaces();
        } else {
            let _ = TABLE_TILES.try_with(|slot| {
                if let Ok(mut cached) = slot.try_borrow_mut()
                    && cached.as_ref().is_some_and(|old| !old.matches(l, s, &f, p))
                {
                    cached.take();
                }
            });
        }
        if only_drive_viewport(l, dirty, s) {
            // This region is inside the panel, away from its rounded
            // perimeter. Continue to paint the exact body/card border and
            // the scrollbar, not any background chrome or labels.
            fill(dc, dirty, p.surface);
            paint_drive_viewport(
                dc,
                l,
                dirty,
                s,
                h,
                &f,
                p,
                TABLE_TILE_CACHE_ENABLED.with(Cell::get),
            );
            return;
        }
        fill(dc, dirty, p.background);
        if !s.ready {
            if s.can_open_login_network_settings() {
                icon_button(
                    dc,
                    l,
                    l.header_tools.settings,
                    Icon::Settings,
                    20,
                    p,
                    false,
                    h == Hit::Settings,
                );
            }
            let matrix =
                s.qr.as_ref().map(|q| &q.matrix).filter(|q| {
                    (21..=177).contains(&q.len()) && q.iter().all(|v| v.len() == q.len())
                });
            let w = l.p(390);
            let r = Rect::new(
                (l.client.w - w) / 2,
                l.client.h / 2 - l.p(if matrix.is_some() { 210 } else { 118 }),
                w,
                l.p(if matrix.is_some() { 424 } else { 272 }),
            );
            round(dc, r, l.p(19), p.surface);
            let app_icon = Rect::new(r.x + l.p(28), r.y + l.p(23), l.p(36), l.p(36));
            crate::app_icon::draw_app_icon(dc, app_icon.win());
            text(
                dc,
                Rect::new(r.x + l.p(70), r.y + l.p(17), w - l.p(85), l.p(51)),
                HEADER_BRAND,
                f.title,
                p.text,
                false,
            );
            text(
                dc,
                Rect::new(r.x + l.p(25), r.y + l.p(85), w - l.p(50), l.p(30)),
                auth,
                f.regular,
                p.secondary_text,
                true,
            );
            if let Some(q) = matrix {
                let n = q.len() as i32;
                let step = (l.p(167) / (n + 8)).max(1);
                let full = (n + 8) * step;
                let start = Rect::new((l.client.w - full) / 2, r.y + l.p(120), full, full);
                fill(dc, start, color(0xffffff));
                let black = CreateSolidBrush(color(0x000000));
                if !black.is_null() {
                    for (y, row) in q.iter().enumerate() {
                        let mut x = 0;
                        while x < row.len() {
                            if !row[x] {
                                x += 1;
                                continue;
                            }
                            let first = x;
                            while x < row.len() && row[x] {
                                x += 1;
                            }
                            let area = Rect::new(
                                start.x + (first as i32 + 4) * step,
                                start.y + (y as i32 + 4) * step,
                                (x - first) as i32 * step,
                                step,
                            );
                            FillRect(dc, &area.win(), black);
                        }
                    }
                    DeleteObject(black);
                }
            }
            let b = l.auth(false, matrix.is_some());
            if !auth.is_empty() && !s.busy {
                round(dc, b, l.p(17), p.primary);
                text(
                    dc,
                    b,
                    t(lang, "Continue", "Продолжить"),
                    f.regular,
                    p.primary_text,
                    true,
                );
            }
            if qr && !s.busy {
                button(
                    dc,
                    l,
                    l.auth(true, matrix.is_some()),
                    if matrix.is_some() {
                        t(lang, "Check / refresh", "Проверить / обновить")
                    } else {
                        t(lang, "QR Code", "QR-код")
                    },
                    f.regular,
                    p,
                    false,
                    h == Hit::AuthQr,
                );
            }
            let status = if detail.is_empty() { &s.status } else { detail };
            text(
                dc,
                Rect::new(r.x + l.p(18), r.bottom() + l.p(8), w - l.p(36), l.p(24)),
                status,
                f.small,
                if detail.is_empty() {
                    p.secondary_text
                } else {
                    p.danger
                },
                true,
            );
            return;
        }
        draw_header_brand(dc, l, dirty, &f, p);
        search_bar(dc, l, p, h);
        ghost_control(
            dc,
            l,
            l.header_tools.theme,
            if p.dark { Icon::Sun } else { Icon::Moon },
            20,
            p,
            h == Hit::Theme,
        );
        ghost_control(
            dc,
            l,
            l.header_tools.settings,
            Icon::Settings,
            20,
            p,
            h == Hit::Settings,
        );
        account_avatar(dc, l, &f, p, h == Hit::AccountAvatar, s);
        if l.new_visible {
            let enabled = can_new(s) || s.can_request_native_write();
            let r = l.new_rect();
            let (edge, bg, ink) = if p.high_contrast {
                (
                    p.border,
                    if enabled && h == Hit::New {
                        p.muted
                    } else {
                        p.surface
                    },
                    if enabled { p.text } else { p.secondary_text },
                )
            } else if p.dark {
                let surface = color(0x141518);
                (
                    mix(surface, color(0xffffff), 6),
                    if enabled && h == Hit::New {
                        color(0x1f2124)
                    } else {
                        surface
                    },
                    if enabled { p.text } else { color(0x8e918f) },
                )
            } else {
                (
                    p.border,
                    color(if enabled && h == Hit::New {
                        0xf8fafd
                    } else {
                        0xffffff
                    }),
                    if enabled { p.text } else { color(0x747775) },
                )
            };
            round(dc, r, l.p(44), edge);
            round(dc, r.inset(1, 1), l.p(42), bg);
            create_plus(dc, l, r, p, bg, enabled);
            text(
                dc,
                Rect::new(r.x + l.p(62), r.y, r.w - l.p(72), r.h),
                t(lang, "New", "Создать"),
                f.button,
                ink,
                false,
            );
        }
        for (i, scope) in NAV.into_iter().enumerate() {
            let r = l.nav_rect(i);
            let active = s.scope == scope;
            if active || h == Hit::Nav(i) {
                round(dc, r, l.p(22), if active { p.active } else { p.muted });
            }
            let c = if active { p.active_text } else { p.text };
            if i == NAV.len() - 1 && r.h >= l.p(18) {
                fill(
                    dc,
                    Rect::new(r.x + l.p(4), r.y - l.p(3), r.w - l.p(8), 1),
                    p.sheet_border(),
                );
            }
            draw(
                dc,
                [
                    Icon::HardDrive,
                    Icon::Clock,
                    Icon::Star,
                    Icon::Archive,
                    Icon::Trash2,
                    Icon::Shield,
                    Icon::Settings,
                ][i],
                Rect::new(r.x + l.p(11), r.y, l.p(27), r.h).win(),
                20,
                l.dpi,
                if active {
                    p.active_text
                } else {
                    p.secondary_text
                },
            );
            text(
                dc,
                Rect::new(r.x + l.p(46), r.y, r.w - l.p(51), r.h),
                label(lang, scope),
                f.regular,
                c,
                false,
            );
        }
        storage_card(dc, l, s, &f, p);
        round(dc, l.sheet, l.p(20), p.sheet_border());
        round(dc, l.sheet.inset(1, 1), l.p(19), p.surface);
        if s.mode == crate::state::Mode::Offline {
            text(
                dc,
                Rect::new(l.list.x, l.sheet.y + l.p(7), l.list.w, l.p(24)),
                t(
                    lang,
                    "Local catalog · offline. Changes stay in this profile.",
                    "Локальный каталог · офлайн. Изменения остаются в этом профиле.",
                ),
                f.small,
                p.secondary_text,
                false,
            );
            fill(
                dc,
                Rect::new(l.list.x, l.sheet.y + l.p(34), l.list.w, 1),
                p.border,
            );
        }
        if l.settings {
            text(
                dc,
                Rect::new(l.list.x, l.sheet.y + l.p(39), l.list.w, l.p(42)),
                label(lang, s.scope),
                f.title,
                p.text,
                false,
            );
            text(
                dc,
                Rect::new(l.list.x + l.p(12), l.sheet.y + l.p(86), l.list.w, l.p(29)),
                t(lang, "Appearance", "Внешний вид"),
                f.regular,
                p.text,
                false,
            );
            for (col, (v, en, ru)) in [
                (Theme::Light, "Light", "Светлая"),
                (Theme::Dark, "Dark", "Тёмная"),
                (Theme::System, "System", "Системная"),
            ]
            .into_iter()
            .enumerate()
            {
                let hit = Hit::SetTheme(v);
                button(
                    dc,
                    l,
                    l.settings_option(0, col as i32),
                    t(lang, en, ru),
                    f.regular,
                    p,
                    s.theme == v,
                    h == hit,
                );
            }
            text(
                dc,
                Rect::new(l.list.x + l.p(12), l.sheet.y + l.p(186), l.list.w, l.p(28)),
                t(lang, "Language", "Язык"),
                f.regular,
                p.text,
                false,
            );
            for (col, (v, txt)) in [
                (Language::English, "English"),
                (Language::Russian, "Русский"),
            ]
            .into_iter()
            .enumerate()
            {
                button(
                    dc,
                    l,
                    l.settings_option(1, col as i32),
                    txt,
                    f.regular,
                    p,
                    s.language == v,
                    h == Hit::SetLanguage(v),
                );
            }
            text(
                dc,
                Rect::new(l.list.x + l.p(12), l.sheet.y + l.p(287), l.list.w, l.p(26)),
                "RE-TeleDrive · GPL-3.0",
                f.small,
                p.secondary_text,
                false,
            );
            if s.permits("logout") {
                button(
                    dc,
                    l,
                    l.settings_option(2, 0),
                    t(lang, "Log Out", "Выйти"),
                    f.regular,
                    p,
                    false,
                    h == Hit::Logout,
                );
            }
        } else {
            if s.breadcrumbs.is_empty() {
                text(
                    dc,
                    Rect::new(
                        l.list.x,
                        l.content_top + l.p(40),
                        l.drive_tools.first_x() - l.list.x - l.p(12),
                        l.p(35),
                    ),
                    label(lang, s.scope),
                    f.title,
                    p.text,
                    false,
                );
            } else {
                for (i, r) in l.crumbs(s) {
                    let c = &s.breadcrumbs[i];
                    if h == Hit::Bread(i) {
                        round(dc, r, l.p(11), p.muted);
                    }
                    text(
                        dc,
                        r.inset(l.p(4), 0),
                        &c.name,
                        if i == 0 { f.title } else { f.regular },
                        p.text,
                        false,
                    );
                }
            }
            ghost_control(
                dc,
                l,
                l.drive_tools.refresh,
                Icon::RefreshCw,
                18,
                p,
                h == Hit::Refresh,
            );
            let folder_enabled = !s.busy && s.permits("create_folder");
            let folder_hot = folder_enabled && h == Hit::NewFolderDialog;
            let folder_colors = if p.high_contrast {
                let ink = if folder_enabled {
                    p.text
                } else {
                    p.secondary_text
                };
                (
                    if folder_hot { p.muted } else { p.surface },
                    p.border,
                    ink,
                    ink,
                )
            } else {
                let bg = if p.dark {
                    color(if folder_hot { 0x1f2124 } else { 0x161719 })
                } else {
                    color(if folder_hot { 0xf0f4f9 } else { 0xffffff })
                };
                let edge = if p.dark {
                    mix(bg, color(0xffffff), 10)
                } else {
                    mix(bg, color(0xcbd5e1), 80)
                };
                (
                    bg,
                    edge,
                    if folder_enabled {
                        p.text
                    } else {
                        p.secondary_text
                    },
                    if folder_enabled {
                        color(if p.dark { 0xa8c7fa } else { 0x0b57d0 })
                    } else {
                        p.secondary_text
                    },
                )
            };
            let folder_label = if l.drive_tools.folder.w >= l.p(60) {
                new_folder_label(lang)
            } else {
                ""
            };
            labelled_outline(
                dc,
                l,
                l.drive_tools.folder,
                Icon::FolderPlus,
                folder_label,
                f.chip,
                folder_colors,
                true,
            );
            ghost_control(
                dc,
                l,
                l.drive_tools.toggle,
                if s.grid { Icon::List } else { Icon::Grid },
                18,
                p,
                h == Hit::ToggleView,
            );
            for (i, (en, ru)) in CATEGORY_CAPTIONS.into_iter().enumerate() {
                let sel = s.category == CATEGORIES[i];
                let strength = if p.high_contrast {
                    if sel { 100 } else { 0 }
                } else {
                    l.category_blend.map_or(if sel { 100 } else { 0 }, |w| w[i])
                };
                chip(
                    dc,
                    l,
                    Hit::Category(i),
                    t(lang, en, ru),
                    sel.then_some(Icon::Check),
                    &f,
                    sel,
                    p,
                    h == Hit::Category(i),
                    strength,
                );
            }
            let date_set = !matches!(s.filters.date, DateRange::All);
            let size_set = !matches!(s.filters.size, SizeRange::All);
            for (hit, icon, label, selected) in [
                (
                    Hit::DateFilter,
                    Icon::Calendar,
                    date_filter_label(lang, s.filters.date),
                    date_set,
                ),
                (
                    Hit::SizeFilter,
                    Icon::HardDrive,
                    size_filter_label(lang, s.filters.size),
                    size_set,
                ),
                (
                    Hit::Filters,
                    Icon::SlidersHorizontal,
                    "",
                    date_set || size_set,
                ),
            ] {
                chip(
                    dc,
                    l,
                    hit,
                    label,
                    Some(icon),
                    &f,
                    selected,
                    p,
                    h == hit,
                    if selected { 100 } else { 0 },
                );
            }
            let sort = l.sort();
            let sort_caption = if l.compact_sort() {
                String::new()
            } else {
                sort_trigger_label(lang, s.sort)
            };
            let (fill, border, ink) = if p.high_contrast {
                (
                    if h == Hit::Sort { p.muted } else { p.surface },
                    p.border,
                    p.text,
                )
            } else if p.dark {
                (
                    if h == Hit::Sort {
                        color(0x1f2124)
                    } else {
                        p.surface
                    },
                    mix(p.surface, color(0xffffff), 4),
                    color(0xc4c7c5),
                )
            } else {
                (
                    if h == Hit::Sort {
                        color(0xf0f4f9)
                    } else {
                        p.surface
                    },
                    mix(p.surface, color(0xcbd5e1), 70),
                    color(0x444746),
                )
            };
            labelled_outline(
                dc,
                l,
                sort,
                Icon::ArrowUpDown,
                &sort_caption,
                f.chip,
                (fill, border, ink, ink),
                false,
            );
            paint_drive_viewport(dc, l, dirty, s, h, &f, p, false);
        }
        let foot = Rect::new(l.list.x, l.sheet.bottom() - l.p(31), l.list.w, l.p(24));
        let status = if !detail.is_empty() {
            detail
        } else if s.busy {
            t(lang, "Working…", "Выполняется…")
        } else {
            &s.status
        };
        text(
            dc,
            foot,
            status,
            f.small,
            if detail.is_empty() {
                p.secondary_text
            } else {
                p.danger
            },
            false,
        );
    }
}

#[derive(Clone, Copy, Default)]
pub struct PaintResult {
    pub drawn: bool,
    pub explicitly_cleared: bool,
}

/// Dirty-region back buffer. On a full smoke paint seed sample pixels before
/// the actual drawing, then observe their final colors inside the same GDI
/// bitmap that is blitted to the HWND. Screen visibility cannot skew the read.
pub unsafe fn render(
    dc: HDC,
    l: Layout,
    dirty: Rect,
    s: &Snapshot,
    h: Hit,
    p: Palette,
    detail: &str,
    auth: &str,
    qr: bool,
    probe: bool,
) -> PaintResult {
    unsafe {
        if dirty.w <= 0 || dirty.h <= 0 {
            return PaintResult::default();
        }
        let memory = if i64::from(dirty.w) * i64::from(dirty.h) <= 16_777_216 {
            CreateCompatibleDC(dc)
        } else {
            null_mut()
        };
        if !memory.is_null() {
            let bitmap = CreateCompatibleBitmap(dc, dirty.w, dirty.h);
            if !bitmap.is_null() {
                let old = SelectObject(memory, bitmap);
                if !old.is_null() && old as isize != -1 {
                    let translated = SetViewportOrgEx(memory, -dirty.x, -dirty.y, null_mut()) != 0;
                    if translated {
                        let samples = (probe && dirty == l.client).then(|| l.smoke_probes(p));
                        let seeded = samples.as_ref().is_some_and(|samples| {
                            let marker = GetNearestColor(memory, color(0xff17ba));
                            marker != u32::MAX
                                && samples.iter().all(|&(x, y, expected)| {
                                    dirty.contains(x, y)
                                        && marker != GetNearestColor(memory, expected)
                                        && SetPixelV(memory, x, y, marker) != 0
                                        && GetPixel(memory, x, y) == marker
                                })
                        });
                        paint_body(memory, l, dirty, s, h, p, detail, auth, qr);
                        let explicitly_cleared = seeded
                            && samples.as_ref().is_some_and(|samples| {
                                samples.iter().all(|&(x, y, expected)| {
                                    let near = GetNearestColor(memory, expected);
                                    near != u32::MAX && GetPixel(memory, x, y) == near
                                })
                            });
                        let drawn = BitBlt(
                            dc, dirty.x, dirty.y, dirty.w, dirty.h, memory, dirty.x, dirty.y,
                            SRCCOPY,
                        ) != 0;
                        SelectObject(memory, old);
                        DeleteObject(bitmap);
                        DeleteDC(memory);
                        if drawn {
                            return PaintResult {
                                drawn,
                                explicitly_cleared,
                            };
                        }
                        paint_body(dc, l, dirty, s, h, p, detail, auth, qr);
                        return PaintResult {
                            drawn: true,
                            explicitly_cleared: false,
                        };
                    }
                    SelectObject(memory, old);
                }
                DeleteObject(bitmap);
            }
            DeleteDC(memory);
        }
        paint_body(dc, l, dirty, s, h, p, detail, auth, qr);
        PaintResult {
            drawn: true,
            explicitly_cleared: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drive_font_cache_retains_only_a_matching_dpi_and_smoothing_bank() {
        let gray = ANTIALIASED_QUALITY as u32;
        let no_aa = NONANTIALIASED_QUALITY as u32;
        let small = Fonts::cached(96, gray);
        let again = Fonts::cached(96, gray);
        assert!(Rc::ptr_eq(&small, &again));
        let high_dpi = Fonts::cached(144, gray);
        assert!(!Rc::ptr_eq(&high_dpi, &small));
        assert!(!Rc::ptr_eq(&Fonts::cached(144, no_aa), &high_dpi));
        assert!(!Rc::ptr_eq(&Fonts::cached(96, gray), &small));
        let target = crate::motion_surface::tests::Pixels::new(80, 24);
        let area = Rect::new(0, 0, 80, 24);
        unsafe {
            let before = GetCurrentObject(target.dc, OBJ_FONT as u32);
            text(
                target.dc,
                area,
                "Файлы",
                small.regular,
                color(0xFFFFFF),
                false,
            );
            assert_eq!(GetCurrentObject(target.dc, OBJ_FONT as u32), before);
        }
    }

    #[test]
    fn scroll_only_damage_matches_the_full_native_viewport() {
        use crate::motion_surface::tests::{OLD, Pixels};
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.busy = false;
        s.rows = (0..180)
            .map(|i| Row {
                id: format!("row-{i}"),
                name: format!("Файл {i}.txt"),
                path: "/".into(),
                is_dir: i < 7,
                size: 18,
                modified: 0,
                mime: "text/plain".into(),
                starred: false,
                archived: false,
                trashed: false,
            })
            .collect();
        s.selected = vec!["row-9".into()];
        for dpi in [96, 144] {
            let client = Rect::new(0, 0, px(dpi, 820), px(dpi, 565));
            for (grid, p) in [
                (false, Palette::standard(false)),
                (true, Palette::standard(true)),
            ] {
                s.grid = grid;
                let layout = Layout::new(client, dpi, &s, px(dpi, 133));
                let right = layout.scrollbar().unwrap().track.right();
                let view = Rect::new(
                    layout.list.x,
                    layout.list.y,
                    right - layout.list.x,
                    layout.list.h,
                );
                assert!(only_drive_viewport(layout, view, &s));
                assert!(!only_drive_viewport(layout, view.inset(0, -1), &s));
                let full = Pixels::new(client.w, client.h);
                let dirty = Pixels::new(client.w, client.h);
                unsafe {
                    assert!(
                        render(
                            full.dc,
                            layout,
                            client,
                            &s,
                            Hit::ScrollThumb,
                            p,
                            "",
                            "",
                            false,
                            false
                        )
                        .drawn
                    );
                    assert!(
                        render(
                            dirty.dc,
                            layout,
                            view,
                            &s,
                            Hit::ScrollThumb,
                            p,
                            "",
                            "",
                            false,
                            false
                        )
                        .drawn
                    );
                }
                for x in (view.x..right).step_by(31).chain([right - 1]) {
                    for y in (view.y..view.bottom())
                        .step_by(19)
                        .chain([view.bottom() - 1])
                    {
                        assert_eq!(
                            dirty.pixel(x, y),
                            full.pixel(x, y),
                            "dirty viewport at {dpi}/{grid}: {x},{y}"
                        );
                    }
                }
                assert_eq!(dirty.pixel(view.x, view.y - 1), OLD);
                assert_eq!(dirty.pixel(view.x, view.bottom()), OLD);
            }
        }
    }

    #[test]
    fn table_tile_crop_keeps_native_side_strokes_and_rounded_perimeter() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144, 192] {
            let client = Rect::new(0, 0, px(dpi, 1140), px(dpi, 615));
            let l = Layout::new(client, dpi, &s, 0);
            let first = Rect::new(l.list.x, l.list.y - l.p(9), l.list.w, l.row_h);
            let (body, clipped) = row_tile_clip(l, first, l.list).unwrap();
            assert_eq!(body.x, first.x + 1);
            assert_eq!(body.right(), first.right() - 1);
            assert_eq!(clipped.x, body.x);
            assert_eq!(clipped.y, l.list.y);
            assert_eq!(clipped.bottom(), first.bottom());
            assert_eq!(clipped.y - body.y, l.p(9));
            let lower = Rect::new(l.list.x, l.list.bottom() - l.p(11), l.list.w, l.row_h);
            assert_eq!(row_tile_clip(l, lower, l.list), None);
            let flat_only = Rect::new(lower.x, lower.y, lower.w, l.p(11) - l.p(10));
            let (_, clipped) = row_tile_clip(l, lower, flat_only).unwrap();
            assert_eq!(clipped.bottom(), l.list.bottom() - l.p(10));
        }
    }

    #[test]
    fn warm_table_row_tiles_match_the_original_translated_viewport_every_rgb_pixel() {
        use crate::motion_surface::Surface;

        // Read the staging DIB in one batch, not one slow GetPixel per pixel.
        struct Capture {
            dc: HDC,
            old: HGDIOBJ,
            bitmap: HBITMAP,
            bits: *mut u8,
            bytes: usize,
        }
        impl Capture {
            unsafe fn new(clip: Rect) -> Self {
                let info = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: clip.w,
                        biHeight: -clip.h,
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                unsafe {
                    let dc = CreateCompatibleDC(null_mut());
                    assert!(!dc.is_null());
                    let mut raw = null_mut();
                    let map = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut raw, null_mut(), 0);
                    assert!(!map.is_null() && !raw.is_null());
                    let old = SelectObject(dc, map);
                    assert!(!old.is_null() && old as isize != -1);
                    assert_ne!(SetViewportOrgEx(dc, -clip.x, -clip.y, null_mut()), 0);
                    Self {
                        dc,
                        old,
                        bitmap: map,
                        bits: raw.cast(),
                        bytes: clip.w as usize * clip.h as usize * 4,
                    }
                }
            }
            fn pixels(&self) -> &[u8] {
                assert_ne!(unsafe { GdiFlush() }, 0);
                unsafe { std::slice::from_raw_parts(self.bits, self.bytes) }
            }
        }
        impl Drop for Capture {
            fn drop(&mut self) {
                unsafe {
                    SelectObject(self.dc, self.old);
                    DeleteObject(self.bitmap);
                    DeleteDC(self.dc);
                }
            }
        }

        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.busy = false;
        s.catalog_loaded = true;
        s.language = Language::Russian;
        s.rows = (0..48)
            .map(|i| Row {
                id: format!("row-{i}"),
                name: format!(
                    "Файл [#{i}] — very.long.fully.visible.or.ellipsized letter ü and Ж.txt"
                ),
                path: "/".into(),
                is_dir: i % 5 == 0,
                size: 1234 + i * 50_000,
                modified: 1_706_745_600_000 + i * 86_400_000,
                mime: if i % 3 == 0 {
                    "image/png"
                } else {
                    "text/plain"
                }
                .into(),
                starred: i % 2 == 0,
                archived: false,
                trashed: false,
            })
            .collect();
        for (dpi, dark) in [(96, false), (144, true)] {
            retire_table_row_surfaces();
            s.rows[0].name = "Первый файл (исходный).txt".into();
            s.rows[0].mime = "text/plain".into();
            s.selected = vec!["row-2".into()];
            let mut first_tile = None;
            let p = Palette::standard(dark);
            for trial in 0..4 {
                if trial == 2 {
                    s.selected = vec!["row-0".into(), "row-4".into()];
                    s.rows[0].name = "Первый файл (обновлён).png".into();
                    s.rows[0].mime = "image/png".into();
                    s.rows[0].is_dir = false;
                    s.rows[0].starred = false;
                    s.rows[0].size += 21;
                    s.rows[0].modified += 86_400_000;
                }
                let client = Rect::new(0, 0, px(dpi, 1140), px(dpi, 615));
                let l = Layout::new(client, dpi, &s, px(dpi, 12 + trial * 6));
                let dirty = Rect::new(
                    l.list.x + i32::from(trial == 3),
                    l.list.y,
                    l.scrollbar().unwrap().track.right() - l.list.x - i32::from(trial == 3),
                    l.list.h,
                );
                let hot = if trial < 2 {
                    Hit::RowMenu(2)
                } else {
                    Hit::Cell(1)
                };
                let f = Fonts::cached(dpi, ANTIALIASED_QUALITY as u32);
                unsafe {
                    let direct = Capture::new(dirty);
                    let fast = Capture::new(dirty);
                    for (capture, cache) in [(&direct, false), (&fast, true)] {
                        let source = Surface::new(capture.dc, dirty).unwrap();
                        assert!(crate::motion_surface::fill(source.dc, dirty, p.surface));
                        if trial == 3 {
                            assert!(
                                ExcludeClipRect(
                                    source.dc,
                                    dirty.x + 2,
                                    dirty.y + 1,
                                    dirty.x + 11,
                                    dirty.y + 7,
                                ) > NULLREGION as i32,
                            );
                        }
                        paint_drive_viewport(source.dc, l, dirty, &s, hot, &f, p, cache);
                        assert!(source.copy_to(capture.dc, dirty));
                    }
                    // Unused high byte in BI_RGB is not a visual alpha channel.
                    for (ix, (expected, actual)) in direct
                        .pixels()
                        .chunks_exact(4)
                        .zip(fast.pixels().chunks_exact(4))
                        .enumerate()
                    {
                        assert_eq!(
                            &actual[..3],
                            &expected[..3],
                            "cached 32-bit GDI row differs at dpi={dpi}, trial={trial}, x={}, y={}",
                            dirty.x + (ix % dirty.w as usize) as i32,
                            dirty.y + (ix / dirty.w as usize) as i32,
                        );
                    }
                }
                TABLE_TILES.with(|slot| {
                    let borrow = slot.borrow();
                    let list = &borrow.as_ref().expect("real row cache used").rows;
                    assert!(list.len() <= TABLE_TILE_COUNT);
                    assert!(list.iter().map(|r| r.bytes).sum::<usize>() <= TABLE_TILE_BYTES);
                    let zero = list
                        .iter()
                        .find(|r| r.index == 0)
                        .expect("clipped first row cached");
                    if trial == 0 {
                        first_tile = Some(zero.pixels.dc);
                    } else if trial == 1 {
                        assert_eq!(
                            Some(zero.pixels.dc),
                            first_tile,
                            "repeated row rerasterized"
                        );
                    } else {
                        assert!(
                            zero.matches(&s.rows[0], true, false),
                            "stale row survived snapshot"
                        );
                    }
                });
            }
            retire_table_row_surfaces();
            TABLE_TILES.with(|slot| assert!(slot.borrow().is_none()));
        }
    }

    #[test]
    fn dpi_scaling_follows_96_dip() {
        assert_eq!([px(96, 64), px(144, 64), px(192, 64)], [64, 96, 128]);
    }
    #[test]
    fn resize_geometry_keeps_edit_and_hits_in_sync_at_three_dpis() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144] {
            for grid in [false, true] {
                s.grid = grid;
                for (w, h) in [(1230, 810), (795, 555), (1500, 900), (795, 555)] {
                    let l = Layout::new(Rect::new(0, 0, px(dpi, w), px(dpi, h)), dpi, &s, i32::MAX);
                    assert!(l.smoke_hits(&s));
                    assert_eq!(l.scroll, 0);
                    assert!(l.sheet.right() <= l.client.w);
                    assert!(l.sheet.bottom() <= l.client.h);
                    assert!(
                        l.smoke_probes(Palette::standard(false))
                            .iter()
                            .all(|&(x, y, _)| l.client.contains(x, y))
                    );
                }
            }
        }
    }
    #[test]
    fn header_brand_stays_in_its_sidebar_lane_at_all_common_frame_sizes() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144, 192] {
            for w in [740, 999, 1000, 1600] {
                let l = Layout::new(Rect::new(0, 0, px(dpi, w), px(dpi, 486)), dpi, &s, 0);
                let (icon, label) = l.header_brand_rects();
                assert_eq!(HEADER_BRAND, "RE-TeleDrive");
                assert_eq!(icon.w, l.p(32));
                assert_eq!(icon.h, icon.w);
                assert_eq!(icon.y, (l.header - icon.h) / 2);
                assert_eq!(label.x - icon.right(), l.p(10));
                assert_eq!(l.nav - label.right(), l.p(12));
                assert!(label.w >= l.p(135));
                assert!(label.right() < l.search.x);
                assert!(label.bottom() <= l.new_rect().y);
                for r in [icon, label] {
                    for (x, y) in [
                        (r.x, r.y),
                        (r.x + r.w / 2, r.y + r.h / 2),
                        (r.right() - 1, r.bottom() - 1),
                    ] {
                        assert_eq!(
                            l.hit(x, y, &s),
                            Hit::Brand,
                            "the existing Drive link must cover both icons and title: {dpi} dpi, width {w}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn sidebar_preserves_settings_then_storage_when_space_is_short() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        for dpi in [96, 120, 144] {
            for h in [420, 460, 485, 505, 548, 610, 815] {
                let l = Layout::new(Rect::new(0, 0, px(dpi, 752), px(dpi, h)), dpi, &s, 0);
                let card = l.storage();
                assert!(card.bottom() < l.client.h);
                assert!(l.nav_rect(0).y >= l.new_rect().bottom());
                for i in 0..NAV.len() {
                    let r = l.nav_rect(i);
                    assert!(r.h >= px(dpi, 22));
                    assert!(r.bottom() + px(dpi, 10) <= card.y);
                    assert_eq!(l.hit(r.x + r.w / 2, r.y + r.h / 2, &s), Hit::Nav(i));
                    if i > 0 {
                        assert!(r.y > l.nav_rect(i - 1).bottom());
                    }
                }
                assert_eq!(
                    l.hit(card.x + card.w / 2, card.y + card.h / 2, &s),
                    Hit::Nothing
                );
            }
        }
    }

    #[test]
    fn native_drive_toolbar_has_one_view_toggle_and_separate_real_actions() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.busy = false;
        s.capabilities.create_folder = true;
        s.language = Language::Russian;
        for dpi in [96, 120, 144] {
            for width in [752, 940, 1200] {
                for grid in [false, true] {
                    s.grid = grid;
                    let l = Layout::new(Rect::new(0, 0, px(dpi, width), px(dpi, 505)), dpi, &s, 0);
                    let toolbar = [Hit::Refresh, Hit::NewFolderDialog, Hit::ToggleView].map(|h| {
                        let r = l.hover_rect(h).unwrap();
                        assert_eq!(l.hit(r.x + r.w / 2, r.y + r.h / 2, &s), h);
                        r
                    });
                    assert_eq!(toolbar[0].w, px(dpi, 36));
                    assert_eq!(toolbar[1].h, px(dpi, 34));
                    assert_eq!(toolbar[2].w, px(dpi, 36));
                    assert_eq!(toolbar[2].h, px(dpi, 36));
                    assert_eq!(toolbar[1].x - toolbar[0].right(), px(dpi, 6));
                    assert_eq!(toolbar[2].x - toolbar[1].right(), px(dpi, 10));
                    assert_eq!(toolbar[2].right(), l.list.right());
                    assert_ne!(
                        view_toggle_label(s.language, grid),
                        view_toggle_label(s.language, !grid)
                    );
                    assert_eq!(
                        sort_trigger_label(s.language, s.sort),
                        "Сортировка: Имя (А-Я)"
                    );
                    assert!(!l.compact_sort());
                    assert_eq!(l.sort().h, px(dpi, 32));
                    for h in [Hit::Theme, Hit::Settings, Hit::AccountAvatar] {
                        let target = l.hover_rect(h).unwrap();
                        assert_eq!(
                            l.hit(target.x + target.w / 2, target.y + target.h / 2, &s),
                            h
                        );
                        assert!(l.search.right() <= target.x);
                    }
                    assert_eq!(l.hover_rect(Hit::AccountAvatar).unwrap().w, px(dpi, 36));
                }
            }
        }
        s.scope = Scope::Archived;
        let archived = Layout::new(Rect::new(0, 0, 800, 540), 96, &s, 0);
        assert_eq!(archived.hover_rect(Hit::NewFolderDialog), None);
    }

    #[test]
    fn search_brush_tokens_and_clear_hit_are_shared_without_covering_the_edit() {
        let dark = Palette::standard(true);
        assert_eq!(search_palette(dark, 100, false).fill, color(0x111318));
        assert_eq!(search_palette(dark, 0, true).fill, dark.muted);
        assert_eq!(search_palette(dark, 0, false).fill, dark.secondary);
        assert_eq!(search_palette(dark, 100, true).ink, color(0xc4c7c5));
        assert_ne!(
            search_palette(dark, 50, false).fill,
            search_palette(dark, 0, false).fill
        );
        assert_ne!(
            search_palette(dark, 50, false).fill,
            search_palette(dark, 100, false).fill
        );
        let light = Palette::standard(false);
        assert_eq!(search_palette(light, 0, false).fill, color(0xedf2fc));
        assert_eq!(search_palette(light, 0, true).fill, color(0xe1e8f5));
        assert_eq!(search_palette(light, 100, false).fill, color(0xffffff));
        assert_eq!(search_palette(light, 100, true).ink, color(0x444746));

        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        for dpi in [96, 120, 144] {
            let l = Layout::new(Rect::new(0, 0, px(dpi, 752), px(dpi, 505)), dpi, &s, 0);
            assert!(l.hover_rect(Hit::SearchClear).is_none());
            assert_eq!(l.search.h, px(dpi, 44));
            let typed = l.with_search_visual(100, true, true);
            assert_eq!(typed.edit(), l.edit());
            assert_eq!(typed.edit().x - l.search.x, px(dpi, 48));
            let r = typed.hover_rect(Hit::SearchClear).unwrap();
            assert_eq!((r.w, r.h), (px(dpi, 28), px(dpi, 28)));
            assert!(r.x > typed.edit().right());
            assert_eq!(
                typed.hit(r.x + r.w / 2, r.y + r.h / 2, &s),
                Hit::SearchClear
            );
        }
    }

    #[test]
    fn telegram_storage_banner_no_longer_reserves_space_above_drive_tabs() {
        for (w, h) in [(774, 493), (1080, 680)] {
            for dpi in [96, 120, 144] {
                let client = Rect::new(0, 0, px(dpi, w), px(dpi, h));
                let mut local = Snapshot::starting(crate::state::Mode::Offline);
                local.ready = true;
                local.catalog_loaded = true;
                let mut live = local.clone();
                live.mode = crate::state::Mode::TelegramReadOnly;
                let ordinary = Layout::new(client, dpi, &local, 0);
                let compact = Layout::new(client, dpi, &live, 0);
                let gap = px(dpi, 34);
                assert_eq!(ordinary.sheet, compact.sheet);
                assert_eq!(ordinary.list.y - compact.list.y, gap);
                assert_eq!(
                    ordinary.drive_tools.toggle.y - compact.drive_tools.toggle.y,
                    gap
                );
                let first = compact.hover_rect(Hit::Category(0)).unwrap();
                assert!(first.y > compact.sheet.y);
                assert!(compact.list.y >= first.bottom());
                assert_eq!(
                    compact.hit(first.x + first.w / 2, first.y + first.h / 2, &live),
                    Hit::Category(0),
                );
            }
        }
    }

    #[test]
    fn avatar_fallback_uses_plain_initials_and_keeps_empty_state_neutral() {
        assert_eq!(avatar_initials("Анна Петрова"), "АП");
        assert_eq!(avatar_initials("  -  alice   Bob"), "AB");
        assert!(avatar_initials("…").is_empty());
    }

    #[test]
    fn avatar_fallback_keeps_the_gradient_inside_one_circle() {
        let p = Palette::standard(true);
        assert_eq!(avatar_pixel(0, 0, 36, p, None), [0; 4]);
        let from = avatar_pixel(9, 26, 36, p, None);
        let to = avatar_pixel(26, 9, 36, p, None);
        assert_eq!(from[3], 255);
        assert_eq!(to[3], 255);
        assert!(to[0] > from[0] && to[1] > from[1] && to[2] > from[2]);
        let edge = avatar_pixel(0, 14, 36, p, None)[3];
        assert!(edge > 0 && edge < 255);
        assert_eq!(avatar_pixel(18, 0, 36, p, None)[3], 255);
    }

    #[test]
    fn photo_avatar_has_no_colored_rim_on_real_gdi_at_96_and_144_dpi() {
        // Exact 2x2 solid orange PNGs: opaque, clear, and 50% alpha. No
        // captured account or photo files are used.
        const OPAQUE: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xb8, 0xe1, 0xa5, 0xf1, 0x1f, 0x84, 0x19, 0x60, 0x0c, 0x00, 0x51, 0xb0,
            0x09, 0x25, 0x23, 0xf5, 0x4c, 0x6f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
            0xae, 0x42, 0x60, 0x82,
        ];
        const CLEAR: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xb8, 0xe1, 0xa5, 0xc1, 0x00, 0xc2, 0x0c, 0x30, 0x06, 0x00, 0x33, 0xce,
            0x05, 0x29, 0xac, 0xe4, 0x2b, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
            0xae, 0x42, 0x60, 0x82,
        ];
        const HALF: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9c, 0x63, 0xb8, 0xe1, 0xa5, 0xd1, 0x00, 0xc2, 0x0c, 0x30, 0x06, 0x00, 0x42, 0xce,
            0x07, 0x29, 0xe3, 0xa7, 0x4a, 0x40, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44,
            0xae, 0x42, 0x60, 0x82,
        ];
        let decode =
            |png| re_teledrive::native_avatar::decode_avatar(png).expect("decode fixture PNG");
        let (opaque, clear, half) = (decode(OPAQUE), decode(CLEAR), decode(HALF));
        let target = BgraDib::new(96, 96).expect("allocate actual offscreen GDI bitmap");
        let colors_near = |actual: u32, expected: u32| {
            for shift in [0, 8, 16] {
                let a = (actual >> shift) as u8;
                let b = (expected >> shift) as u8;
                assert!(
                    a.abs_diff(b) <= 2,
                    "unexpected GDI color {actual:06x}, wanted {expected:06x}"
                );
            }
        };
        for p in [Palette::standard(false), Palette::standard(true)] {
            for dpi in [96, 144] {
                let side = px(dpi, 36);
                let r = Rect::new(9, 11, side, side);
                let sample = |x, y| unsafe { GetPixel(target.dc, r.x + x, r.y + y) };
                let half_fill = |channel: u32, shift: u32| {
                    let photo = (channel * 128 + 127) / 255;
                    let neutral = (((p.muted >> shift) & 255u32) * 127 + 127) / 255;
                    (photo + neutral) << shift
                };
                let translucent_result = half_fill(216, 0) | half_fill(74, 8) | half_fill(40, 16);
                let variants = [
                    (&opaque, color(0xd84a28)),
                    (&clear, p.muted),
                    (&half, translucent_result),
                ];
                for (photo, expected_center) in variants {
                    unsafe {
                        fill(target.dc, Rect::new(0, 0, 96, 96), p.background);
                        assert!(draw_avatar_disc(target.dc, r, p, false, Some(photo)));
                        assert_ne!(GdiFlush(), 0);
                    }
                    for (x, y) in [
                        (side / 2, side / 2),
                        (side / 2, 0),
                        (0, side / 2),
                        (side / 2, side - 1),
                        (side - 1, side / 2),
                    ] {
                        colors_near(sample(x, y), expected_center);
                    }
                    for (x, y) in [
                        (0, 0),
                        (side - 1, 0),
                        (0, side - 1),
                        (side - 1, side - 1),
                        (-1, side / 2),
                    ] {
                        assert_eq!(
                            sample(x, y),
                            p.background,
                            "the disc touch must not change the corner or outside pixel"
                        );
                    }
                    let (edge_x, edge_y, covered) = (0..side)
                        .flat_map(|x| (0..side).map(move |y| (x, y)))
                        .find_map(|(x, y)| {
                            let n = u32::from(avatar_coverage(x, y, side));
                            (n >= 4 && n <= 12).then_some((x, y, n))
                        })
                        .expect("a partially covered diagonal");
                    let expected_channel = |shift: u32| {
                        let tint = (expected_center >> shift) & 255;
                        let header = (p.background >> shift) & 255;
                        ((tint * covered + header * (16 - covered) + 8) / 16) << shift
                    };
                    let expected_edge =
                        expected_channel(0) | expected_channel(8) | expected_channel(16);
                    colors_near(sample(edge_x, edge_y), expected_edge);
                }
            }
        }
    }
    #[test]
    fn filter_and_sort_hits_follow_the_real_chips_at_each_width_and_dpi() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144, 192] {
            for width in [560, 700, 740, 752, 940, 1200, 1600] {
                let l = Layout::new(Rect::new(0, 0, px(dpi, width), px(dpi, 505)), dpi, &s, 0);
                let mut hits = (0..CATEGORIES.len()).map(Hit::Category).collect::<Vec<_>>();
                hits.extend([Hit::DateFilter, Hit::SizeFilter, Hit::Sort]);
                let mut rects: Vec<Rect> = Vec::new();
                for h in hits {
                    let r = l
                        .hover_rect(h)
                        .expect("all filter triggers at supported widths");
                    assert!(r.w >= l.p(29));
                    assert!(r.x >= l.list.x && r.right() <= l.list.right());
                    assert!(r.bottom() < l.list.y);
                    assert_eq!(l.hit(r.x + r.w / 2, r.y + r.h / 2, &s), h);
                    assert_eq!(l.hit(r.right(), r.y + r.h / 2, &s), Hit::Nothing);
                    for other in &rects {
                        assert!(
                            r.x >= other.right()
                                || r.right() <= other.x
                                || r.y >= other.bottom()
                                || r.bottom() <= other.y
                        );
                    }
                    rects.push(r);
                }
                let date = l.hover_rect(Hit::DateFilter).unwrap();
                let size = l.hover_rect(Hit::SizeFilter).unwrap();
                let sort = l.hover_rect(Hit::Sort).unwrap();
                let last = l.category(CATEGORIES.len() - 1);
                assert_eq!(sort.right(), l.list.right());
                assert!((sort.y + sort.h / 2 - l.category(0).y - l.category(0).h / 2).abs() <= 1);
                assert_eq!(l.hover_rect(Hit::Filters), None);
                let mut previous = l.category(0);
                for next in (1..CATEGORIES.len())
                    .map(|i| l.category(i))
                    .chain([date, size])
                {
                    if next.y == previous.y {
                        assert_eq!(next.x - previous.right(), l.p(8));
                    } else {
                        assert_eq!(next.y - previous.bottom(), l.p(8));
                        assert_eq!(next.x, l.list.x);
                    }
                    assert!(next.right() + l.p(8) <= sort.x);
                    previous = next;
                }
                if width >= 1200 {
                    assert_eq!(date.y, last.y);
                    assert_eq!(size.y, date.y);
                }
                assert!(l.list.y >= size.bottom());
                assert_eq!(
                    l.with_category_blend(std::array::from_fn(|i| match i {
                        0 => 26,
                        1 => 74,
                        _ => 0,
                    }))
                    .category_band(),
                    l.category_band()
                );
            }
        }
    }

    #[test]
    fn layout_reflows_immediately_when_the_check_or_range_caption_changes() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144] {
            let client = Rect::new(0, 0, px(dpi, 1340), px(dpi, 560));
            for lang in Language::ALL {
                s.category = None;
                s.filters.date = DateRange::All;
                s.filters.size = SizeRange::All;
                s.language = lang;
                let a = Layout::new(client, dpi, &s, 0);
                for selected in [FileCategory::Images, FileCategory::Zip] {
                    s.category = Some(selected);
                    let b = Layout::new(client, dpi, &s, 0);
                    let index = CATEGORIES
                        .iter()
                        .position(|c| *c == Some(selected))
                        .unwrap();
                    assert!(a.category(0).w >= b.category(0).w + px(dpi, 14));
                    assert!(
                        b.category(index).w >= a.category(index).w + px(dpi, 14),
                        "selected {selected:?} at {dpi} DPI for {lang:?} did not add its checkmark width",
                    );
                    assert!(a.category(1).x > b.category(1).x);
                    assert_eq!(b.category(1).x, b.category(0).right() + px(dpi, 8));
                }
                s.category = None;
                let back = Layout::new(client, dpi, &s, 0);
                assert_eq!(a.chips.categories, back.chips.categories);
                s.filters.date = DateRange::Month;
                s.filters.size = SizeRange::Medium;
                let c = Layout::new(client, dpi, &s, 0);
                assert!(c.chips.date.w > a.chips.date.w);
                assert!(c.chips.size.w > a.chips.size.w);
                // A wider date caption moves Size right if the pair fits,
                // but can instead move it onto the next flex row. Google Sans
                // can legitimately cross that boundary in a longer locale.
                // Prove the exact gap and row in both states, not only x.
                let gap = px(dpi, 8);
                for layout in [a, c] {
                    let date = layout.chips.date;
                    let size = layout.chips.size;
                    let after_date = date.right() + gap;
                    let lane_end = layout.chips.sort.x - gap;
                    let expected = if after_date + size.w <= lane_end {
                        (after_date, date.y)
                    } else {
                        (layout.list.x, date.bottom() + gap)
                    };
                    assert_eq!(
                        (size.x, size.y),
                        expected,
                        "adjacent range chips: {lang:?} at {dpi} DPI"
                    );
                }

                let captions = chip_captions(&s);
                assert_eq!(captions[CATEGORIES.len()].label, "Last 30 days");
                assert_eq!(captions[CATEGORIES.len() + 1].label, "1 – 100 MB");
                let fonts = Fonts::new(dpi);
                unsafe {
                    let dc = CreateCompatibleDC(null_mut());
                    assert!(!dc.is_null());
                    for (i, (r, spec)) in c
                        .chips
                        .categories
                        .into_iter()
                        .chain([c.chips.date, c.chips.size])
                        .zip(captions)
                        .enumerate()
                    {
                        let size = text_advance(
                            dc,
                            if spec.selected {
                                fonts.label
                            } else {
                                fonts.chip
                            },
                            spec.label,
                        );
                        assert!(size > 0, "missing GDI advance for {lang:?}/{i}");
                        assert_eq!(r.w, chip_natural_width(dpi, spec, size + 1));
                        let hit = if i < CATEGORIES.len() {
                            Hit::Category(i)
                        } else if i == CATEGORIES.len() {
                            Hit::DateFilter
                        } else {
                            Hit::SizeFilter
                        };
                        assert_eq!(c.hit(r.x + r.w / 2, r.y + r.h / 2, &s), hit);
                    }
                    DeleteDC(dc);
                }
            }
        }
    }

    #[test]
    fn zip_is_next_to_documents_and_keeps_its_real_hit_when_compact() {
        assert_eq!(
            (CATEGORIES[1], CATEGORIES[2]),
            (Some(FileCategory::Documents), Some(FileCategory::Zip))
        );
        for dpi in [96, 144, 192] {
            for width in [756, 920] {
                let mut state = Snapshot::starting(crate::state::Mode::Offline);
                state.ready = true;
                state.category = Some(FileCategory::Zip);
                let dims = Layout::new(
                    Rect::new(0, 0, px(dpi, width), px(dpi, 526)),
                    dpi,
                    &state,
                    0,
                );
                let zip = dims.filter_press_rect(Hit::Category(2)).unwrap();
                let docs = dims.filter_press_rect(Hit::Category(1)).unwrap();
                assert!(!zip.overlap(docs).is_some());
                assert_eq!(
                    dims.hit(zip.x + zip.w / 2, zip.y + zip.h / 2, &state),
                    Hit::Category(2)
                );
                assert!(dims.list.y > zip.bottom());
            }
        }
    }

    #[test]
    fn localized_filter_press_shrinks_around_center_without_moving_hits_or_anchors() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        for dpi in [96, 120, 144] {
            for width in [752, 1200] {
                let l = Layout::new(Rect::new(0, 0, px(dpi, width), px(dpi, 530)), dpi, &s, 0);
                let hits = [
                    Hit::Category(0),
                    Hit::Category(2),
                    Hit::DateFilter,
                    Hit::SizeFilter,
                ];
                for h in hits {
                    let rest = l.filter_press_rect(h).unwrap();
                    let halfway = l.with_filter_press(h, 0.975);
                    let down = l.with_filter_press(h, 0.95);
                    let intermediate = halfway.filter_face(h, false).unwrap().visual();
                    let visual = down.filter_face(h, false).unwrap().visual();
                    assert_eq!(visual.w, (rest.w as f32 * 0.95).round() as i32);
                    assert_eq!(visual.h, (rest.h as f32 * 0.95).round() as i32);
                    assert!(visual.w < intermediate.w && intermediate.w < rest.w);
                    assert!(visual.h <= intermediate.h && intermediate.h <= rest.h);
                    assert!((visual.x + visual.right() - rest.x - rest.right()).abs() <= 1);
                    assert!((visual.y + visual.bottom() - rest.y - rest.bottom()).abs() <= 1);
                    assert_eq!(down.hover_rect(h), Some(rest));
                    assert_eq!(down.filter_press_rect(h), Some(rest));
                    // Pointer stays inside even at a pixel outside the smaller face.
                    assert_eq!(down.hit(rest.right() - 1, rest.y + rest.h / 2, &s), h);
                    assert_eq!(down.filter_face(h, true).unwrap().visual(), rest);
                    for other in hits.into_iter().filter(|other| *other != h) {
                        assert_eq!(
                            down.filter_face(other, false).unwrap().visual(),
                            l.hover_rect(other).unwrap()
                        );
                    }
                    for invalid in [f32::NAN, f32::INFINITY, 1.5] {
                        assert_eq!(
                            l.with_filter_press(h, invalid)
                                .filter_face(h, false)
                                .unwrap()
                                .visual(),
                            rest
                        );
                    }
                    assert_eq!(
                        l.with_filter_press(Hit::Sort, 0.95)
                            .filter_face(h, false)
                            .unwrap()
                            .visual(),
                        rest
                    );
                    assert_eq!(
                        l.with_filter_press(h, 0.2)
                            .filter_face(h, false)
                            .unwrap()
                            .visual(),
                        visual
                    );
                }
                assert_eq!(l.filter_press_rect(Hit::Category(CATEGORIES.len())), None);
                assert_eq!(l.filter_press_rect(Hit::Sort), None);
                assert_eq!(l.filter_press_rect(Hit::New), None);
            }
        }
    }

    #[test]
    fn create_remains_visible_without_permitting_writes_in_read_only_scopes() {
        use crate::state::{Crumb, Mode};
        let mut s = Snapshot::starting(Mode::Offline);
        s.ready = true;
        s.busy = false;
        s.catalog_loaded = true;
        s.capabilities.create_folder = true;
        s.capabilities.upload = true;
        for dpi in [96, 120, 144, 192] {
            for (width, height) in [(752, 505), (1140, 732)] {
                let client = Rect::new(0, 0, px(dpi, width), px(dpi, height));
                let mut first_face = None;
                for scope in NAV.into_iter().chain([Scope::Search]) {
                    s.scope = scope;
                    let l = Layout::new(client, dpi, &s, 0);
                    let Some(face) = l.hover_rect(Hit::New) else {
                        assert_eq!(scope, Scope::Settings, "Create lost from {scope:?}");
                        assert!(!can_new(&s));
                        continue;
                    };
                    assert_ne!(scope, Scope::Settings);
                    assert_eq!(*first_face.get_or_insert(face), face);
                    assert_eq!((face.w, face.h), (px(dpi, 142), px(dpi, 56)));
                    assert!(face.bottom() < l.nav_rect(0).y);
                    assert!(face.right() < l.sheet.x);
                    let want = if scope == Scope::Drive {
                        Hit::New
                    } else {
                        Hit::Nothing
                    };
                    for point in [
                        (face.x + face.w / 2, face.y + face.h / 2),
                        (face.x, face.y),
                        (face.right() - 1, face.bottom() - 1),
                    ] {
                        assert_eq!(l.hit(point.0, point.1, &s), want, "{scope:?} at {dpi}");
                    }
                }
            }
        }
        let client = Rect::new(0, 0, 810, 540);
        s.scope = Scope::Backups;
        s.breadcrumbs = vec![Crumb {
            name: "Device".into(),
            path: "/TeleDrive Backups/Device".into(),
        }];
        assert!(!s.permits("create_folder") && !s.permits("upload"));
        let laid = Layout::new(client, 96, &s, 0);
        assert_eq!(laid.hover_rect(Hit::New), Some(laid.new_rect()));
        assert_eq!(laid.hit(60, 90, &s), Hit::Nothing);
        assert!(!can_new(&s));
        s.scope = Scope::Drive;
        s.breadcrumbs = vec![Crumb {
            name: "Folder".into(),
            path: "/Folder".into(),
        }];
        assert!(can_new(&s));
        s.busy = true;
        assert!(!can_new(&s));
        s.busy = false;
        s.catalog_loaded = false;
        assert!(!can_new(&s));
        s.catalog_loaded = true;
        s.mode = Mode::TelegramReadOnly;
        assert!(!can_new(&s));
        s.ready = false;
        assert_eq!(Layout::new(client, 96, &s, 0).hover_rect(Hit::New), None);
    }

    #[test]
    fn backup_create_is_actually_painted_but_ignores_a_stale_hover() {
        use crate::{motion_surface::tests::Pixels, state::Mode};
        let mut s = Snapshot::starting(Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.busy = false;
        // Pretend the account can write wherever the catalog permits,
        // so this test exercises the Backups scope guard, not missing grants.
        s.capabilities.create_folder = true;
        s.capabilities.upload = true;
        s.language = Language::Russian;
        for dpi in [96, 144] {
            let client = Rect::new(0, 0, px(dpi, 800), px(dpi, 530));
            let target = Pixels::new(client.w, client.h);
            for dark in [false, true] {
                let palette = Palette::standard(dark);
                let base = if dark {
                    color(0x141518)
                } else {
                    color(0xffffff)
                };
                for (scope, hover, expected_ink) in [
                    (Scope::Drive, Hit::Nothing, color(0x4285f4)),
                    (Scope::Backups, Hit::Nothing, mix(base, color(0x4285f4), 49)),
                    (Scope::Backups, Hit::New, mix(base, color(0x4285f4), 49)),
                ] {
                    s.scope = scope;
                    let l = Layout::new(client, dpi, &s, 0);
                    let face = l.hover_rect(Hit::New).unwrap();
                    assert!(
                        unsafe {
                            render(
                                target.dc, l, client, &s, hover, palette, "", "", false, false,
                            )
                        }
                        .drawn
                    );
                    // Lower center of the pill is away from the label/plus.
                    assert_eq!(
                        target.pixel(face.x + face.w / 2, face.bottom() - l.p(6)),
                        base
                    );
                    // The blue center of the pinned multicolor glyph is
                    // visibly painted but muted when it cannot open a menu.
                    assert_eq!(
                        target.pixel(face.x + l.p(20) + l.p(28) / 2, face.y + face.h / 2),
                        expected_ink,
                    );
                }
            }
        }
    }

    #[test]
    fn drive_outlet_motion_excludes_fixed_sidebar_create_search_and_gear() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        for dpi in [96, 120, 144, 192] {
            let l = Layout::new(Rect::new(0, 0, px(dpi, 800), px(dpi, 530)), dpi, &s, 0);
            let m = l.motion_body();
            assert_eq!(m.x, l.sheet.x);
            assert_eq!(m.right(), l.client.right());
            assert_eq!(m.y, l.header);
            assert_eq!(m.bottom(), l.client.bottom());
            for fixed in [
                l.new_rect(),
                l.nav_rect(0),
                l.storage(),
                l.search,
                l.hover_rect(Hit::Settings).unwrap(),
            ] {
                assert!(fixed.right() <= m.x || fixed.bottom() <= m.y);
            }
        }
    }

    #[test]
    fn row_popup_anchors_at_the_actual_visible_menu_button() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for is_dir in [true, false] {
            s.rows = vec![Row {
                id: "row".into(),
                name: "name".into(),
                path: "/".into(),
                is_dir,
                size: 0,
                modified: 0,
                mime: String::new(),
                starred: false,
                archived: false,
                trashed: false,
            }];
            for dpi in [96, 120, 144, 192] {
                for grid in [false, true] {
                    s.grid = grid;
                    let l = Layout::new(Rect::new(0, 0, px(dpi, 800), px(dpi, 700)), dpi, &s, 0);
                    let row = l.cell(0);
                    let r = l.hover_rect(Hit::RowMenu(0)).unwrap();
                    assert!(r.x > row.x + l.p(50));
                    assert!(r.w < row.w && r.right() <= row.right());
                    assert_eq!(l.hover_dirty_rect(Hit::RowMenu(0)), Some(row));
                    assert_eq!(l.hover_rect(Hit::RowMenu(1)), None);
                    assert_eq!(l.hit(r.x + r.w / 2, r.y + r.h / 2, &s), Hit::RowMenu(0));
                }
            }
        }
    }

    #[test]
    fn full_chip_palette_matches_reference_and_high_contrast_uses_system_colors() {
        let dark = Palette::standard(true);
        assert_eq!(
            chip_colors(dark, false, 100),
            (color(0x004a77), color(0x004a77), color(0xc2e7ff))
        );
        let light = Palette::standard(false);
        assert_eq!(
            chip_colors(light, false, 100),
            (color(0xc2e7ff), color(0xc2e7ff), color(0x001d35))
        );
        assert_ne!(chip_colors(dark, false, 40), chip_colors(dark, false, 100));
        assert_ne!(chip_colors(dark, false, 40), chip_colors(dark, false, 0));
        let mut hc = dark;
        hc.high_contrast = true;
        assert_eq!(
            chip_colors(hc, false, 100),
            (hc.active, hc.active, hc.active_text)
        );
    }
    #[test]
    fn passive_icon_and_selection_colors_are_neutral_but_accent_is_not() {
        fn gray(c: u32) -> bool {
            let r = c & 0xff;
            let g = c >> 8 & 0xff;
            let b = c >> 16 & 0xff;
            r == g && g == b
        }
        for dark in [false, true] {
            let mut p = Palette::standard(dark);
            for fill in [
                p.active,
                p.active_text,
                p.muted,
                p.secondary,
                p.preview_well(),
                p.selected_row(),
                p.selected_card(),
                p.selection_outline(),
                p.check_fill(),
                p.check_ink(),
            ] {
                assert!(
                    gray(fill),
                    "colored icon backplate or selection role: {fill:#x}"
                );
            }
            assert_eq!(p.primary, color(if dark { 0xa8c7fa } else { 0x0b57d0 }));
            assert!(!gray(p.primary));
            assert_ne!(p.active, p.muted);
            assert!(((p.check_fill() & 255) as i32 - (p.check_ink() & 255) as i32).abs() > 155);
            p.high_contrast = true;
            p.active = color(0xffee00);
            p.active_text = color(0x000033);
            for affordance in [
                p.selected_row(),
                p.selected_card(),
                p.selection_outline(),
                p.check_fill(),
            ] {
                assert_eq!(affordance, p.active);
            }
            assert_eq!(p.check_ink(), p.active_text);
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_toolbar_sidebar_and_file_wells_do_not_paint_blue_backplates() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.rows.push(Row {
            id: "file".into(),
            name: "Document.rs".into(),
            path: "/".into(),
            is_dir: false,
            size: 100,
            modified: 0,
            mime: "text/plain".into(),
            starred: false,
            archived: false,
            trashed: false,
        });
        let client = Rect::new(0, 0, 740, 486);
        let target = BgraDib::new(96, 96).expect("allocate an offscreen GDI sample window");
        let sample = |layout: Layout, s: &Snapshot, p, h, x: i32, y: i32| unsafe {
            assert_ne!(SetViewportOrgEx(target.dc, 48 - x, 48 - y, null_mut()), 0);
            let dirty = Rect::new(x - 48, y - 48, 96, 96);
            let result = render(target.dc, layout, dirty, s, h, p, "", "", false, false);
            assert!(result.drawn);
            assert_ne!(GdiFlush(), 0);
            GetPixel(target.dc, x, y)
        };
        for p in [Palette::standard(false), Palette::standard(true)] {
            for (i, scope) in NAV.into_iter().enumerate() {
                s.scope = scope;
                let l = Layout::new(client, 96, &s, 0);
                let nav = l.nav_rect(i);
                assert_eq!(
                    sample(l, &s, p, Hit::Nothing, nav.right() - 14, nav.y + nav.h / 2),
                    p.active
                );
            }
            // All Drive contents share this chrome: folders, Search, Trash,
            // backups and non-Drive scopes do not have separate accent paths.
            s.scope = Scope::Search;
            s.grid = false;
            let l = Layout::new(client, 96, &s, 0);
            let toggle = l.hover_rect(Hit::ToggleView).unwrap();
            assert_eq!(
                sample(
                    l,
                    &s,
                    p,
                    Hit::Nothing,
                    toggle.x + 6,
                    toggle.y + toggle.h / 2
                ),
                p.surface
            );
            let refresh = l.hover_rect(Hit::Refresh).unwrap();
            assert_eq!(
                sample(
                    l,
                    &s,
                    p,
                    Hit::Refresh,
                    refresh.x + 6,
                    refresh.y + refresh.h / 2
                ),
                color(if p.dark { 0x1f2124 } else { 0xe9eef6 })
            );
            let row = l.cell(0);
            let mark = table_cells(l, row).name.x + l.p(5);
            assert_eq!(
                sample(l, &s, p, Hit::Nothing, mark + 3, row.y + row.h / 2),
                p.surface
            );
            s.grid = true;
            let l = Layout::new(client, 96, &s, 0);
            let grid = l.hover_rect(Hit::ToggleView).unwrap();
            assert_eq!(grid, toggle);
            assert_eq!(
                sample(l, &s, p, Hit::Nothing, grid.x + 6, grid.y + grid.h / 2),
                p.surface
            );
            let well = l.preview_well(l.cell(0));
            assert_eq!(
                sample(l, &s, p, Hit::Nothing, well.x + 12, well.y + 12),
                p.preview_well()
            );
        }
    }

    #[test]
    fn native_filter_press_repaints_only_the_centered_chip_face() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.filters.date = DateRange::Week;
        s.filters.size = SizeRange::Medium;
        let dpi = 144;
        let l = Layout::new(Rect::new(0, 0, px(dpi, 1200), px(dpi, 560)), dpi, &s, 0);
        let p = Palette::standard(true);
        let probe = BgraDib::new(96, 96).expect("allocate a Windows GDI probe raster");
        let sample = |layout: Layout, palette: Palette, x: i32, y: i32| unsafe {
            assert_ne!(SetViewportOrgEx(probe.dc, 48 - x, 48 - y, null_mut()), 0);
            let dirty = Rect::new(x - 48, y - 48, 96, 96);
            assert!(
                render(
                    probe.dc,
                    layout,
                    dirty,
                    &s,
                    Hit::Nothing,
                    palette,
                    "",
                    "",
                    false,
                    false
                )
                .drawn
            );
            assert_ne!(GdiFlush(), 0);
            GetPixel(probe.dc, x, y)
        };
        let all = [Hit::Category(0), Hit::DateFilter, Hit::SizeFilter];
        for hit in all {
            let box0 = l.filter_press_rect(hit).unwrap();
            let mid = l.with_filter_press(hit, 0.975);
            let low = l.with_filter_press(hit, 0.95);
            let y = box0.y + box0.h / 2;
            let x = box0.right() - 1;
            assert_ne!(sample(l, p, x, y), p.surface);
            assert_eq!(sample(mid, p, x, y), p.surface);
            assert_eq!(sample(low, p, x, y), p.surface);
            let mut contrast = p;
            contrast.high_contrast = true;
            assert_eq!(sample(l, contrast, x, y), sample(low, contrast, x, y));
            for other in all.into_iter().filter(|other| *other != hit) {
                let r = l.filter_press_rect(other).unwrap();
                let (ox, oy) = (r.right() - 2, r.y + r.h / 2);
                assert_eq!(sample(l, p, ox, oy), sample(low, p, ox, oy));
            }
        }
    }

    #[test]
    fn scrollbar_uses_one_physical_track_and_maps_capture_at_three_dpis() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.rows = (0..80)
            .map(|n| Row {
                id: n.to_string(),
                name: format!("Row {n}"),
                path: "/".into(),
                is_dir: false,
                size: 100,
                modified: 0,
                mime: "text/plain".into(),
                starred: false,
                archived: false,
                trashed: false,
            })
            .collect();
        for dpi in [96, 120, 144] {
            for grid in [false, true] {
                s.grid = grid;
                for (w, h) in [(740, 486), (1090, 719), (1920, 1080)] {
                    let dims = Rect::new(0, 0, px(dpi, w), px(dpi, h));
                    let first = Layout::new(dims, dpi, &s, 0);
                    let end = Layout::new(dims, dpi, &s, i32::MAX);
                    let bar = first.scrollbar().expect("scrollable visible file region");
                    assert!(bar.track.x > first.list.right());
                    assert!(bar.track.right() < first.sheet.right());
                    assert_eq!(bar.thumb.y, bar.track.y);
                    let end_bar = end.scrollbar().unwrap();
                    assert_eq!(end_bar.thumb.bottom(), end_bar.track.bottom());
                    let grip = bar.thumb.h / 2;
                    let x = bar.track.x + bar.track.w / 2;
                    assert_eq!(first.hit(x, bar.thumb.y + grip, &s), Hit::ScrollThumb);
                    assert_eq!(first.hit(x, bar.track.bottom() - 1, &s), Hit::ScrollTrack);
                    assert_eq!(first.hover_rect(Hit::ScrollTrack), Some(bar.track));
                    assert_eq!(first.hover_rect(Hit::ScrollThumb), Some(bar.track));
                    assert_eq!(bar.offset_at(i32::MIN, grip), 0);
                    assert_eq!(bar.offset_at(i32::MAX, grip), first.max_scroll);
                    assert_eq!(bar.offset_at(bar.thumb.y + grip, grip), 0);
                    assert_eq!(
                        end_bar.offset_at(end_bar.thumb.y + grip, grip),
                        end.max_scroll
                    );
                    let half = first.max_scroll / 2;
                    let middle = Layout::new(dims, dpi, &s, half).scrollbar().unwrap();
                    let per_pixel = (first.max_scroll / (bar.track.h - bar.thumb.h)) + 1;
                    assert!(
                        (middle.offset_at(middle.thumb.y + grip, grip) - half).abs() <= per_pixel
                    );
                }
            }
        }
        s.rows.clear();
        let empty = Layout::new(Rect::new(0, 0, 800, 520), 96, &s, 0);
        assert!(empty.scrollbar().is_none());
    }

    #[cfg(windows)]
    #[test]
    fn empty_icon_paints_no_blue_or_dark_tile_under_its_outline() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        let mut l = Layout::new(Rect::new(0, 0, 800, 520), 96, &s, 0);
        l.list = Rect::new(0, 0, 125, 165);
        let (mark, _) = l.empty_metrics();
        for p in [Palette::standard(false), Palette::standard(true)] {
            let target = BgraDib::new(128, 128).expect("allocate an actual offscreen surface");
            unsafe {
                fill(target.dc, Rect::new(0, 0, 128, 128), p.surface);
                render_empty(target.dc, l, &s, Hit::Nothing, &Fonts::new(96), p);
                assert!(GdiFlush() != 0);
            }
            let pixel = |x, y| unsafe { GetPixel(target.dc, x, y) };
            for (x, y) in [
                (mark.x - 2, mark.y + mark.h / 2),
                (mark.x + 4, mark.y + mark.h / 2),
                (mark.x + 5, mark.y + 5),
                (mark.x + mark.w / 2, mark.bottom() - 5),
            ] {
                assert_eq!(pixel(x, y), p.surface, "no backplate at {x},{y}");
            }
            // A bare background alone doesn't make the regression test pass.
            assert!(
                (mark.y + 12..mark.bottom() - 12).any(|y| {
                    (mark.x + 12..mark.right() - 12).any(|x| pixel(x, y) != p.surface)
                })
            );
        }
    }

    #[test]
    fn thumbnail_candidates_are_offline_and_limited_to_on_screen_grid_wells() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.grid = true;
        s.rows = (0..90)
            .map(|n| Row {
                id: n.to_string(),
                name: format!("Test {n}.JPG"),
                path: "/".into(),
                is_dir: n < 4,
                size: if n % 6 == 0 { 9 * 1024 * 1024 } else { 100 },
                modified: 0,
                mime: match n % 4 {
                    0 => "application/octet-stream",
                    1 => "image/png",
                    2 => "image/jpeg",
                    _ => "text/plain",
                }
                .into(),
                starred: false,
                archived: false,
                trashed: false,
            })
            .collect();
        for dpi in [96, 120, 144] {
            let dims = Rect::new(0, 0, px(dpi, 2110), px(dpi, 1120));
            let l = Layout::new(dims, dpi, &s, 0);
            let visible = l.thumbnail_candidates(&s).collect::<Vec<_>>();
            assert_eq!(visible.len(), 12);
            for v in &visible {
                let idx = v.id.parse::<usize>().unwrap();
                assert!(!v.is_dir);
                assert_ne!(v.mime, "text/plain");
                assert!(v.size <= 8 * 1024 * 1024);
                let well = l.preview_well(l.cell(idx)).inset(1, 1);
                assert!(well.y < l.list.bottom());
                assert!(well.bottom() > l.list.y);
            }
            let bottom = Layout::new(dims, dpi, &s, i32::MAX);
            assert!(bottom.thumbnail_candidates(&s).count() > 0);
            assert!(
                !bottom
                    .thumbnail_candidates(&s)
                    .any(|v| visible.iter().any(|first| first.id == v.id))
            );
            // An onscreen heading at the bottom is not itself image content.
            let first = l.cell(4);
            let mut header_only = l;
            header_only.list.h = first.y - l.list.y + l.p(39);
            assert!(header_only.visible(header_only.list).any(|i| i == 4));
            assert_eq!(header_only.thumbnail_candidates(&s).count(), 0);
            let mut remote = s.clone();
            remote.mode = crate::state::Mode::TelegramReadOnly;
            assert_eq!(l.thumbnail_candidates(&remote).count(), 0);
            remote.mode = crate::state::Mode::Offline;
            remote.grid = false;
            let list = Layout::new(dims, dpi, &remote, 0);
            assert_eq!(list.thumbnail_candidates(&remote).count(), 0);
        }
    }

    #[test]
    fn thumbnail_source_crop_matches_centered_cover_without_oversized_reads() {
        assert_eq!(
            thumbnail_crop(128, 64, Rect::new(200, 150, 50, 50)),
            Some(Rect::new(32, 0, 64, 64))
        );
        assert_eq!(
            thumbnail_crop(45, 120, Rect::new(19, 78, 300, 200)),
            Some(Rect::new(0, 45, 45, 30))
        );
        assert_eq!(
            thumbnail_crop(1, 128, Rect::new(0, 0, i32::MAX, 1)),
            Some(Rect::new(0, 63, 1, 1))
        );
        assert!(thumbnail_crop(129, 1, Rect::new(0, 0, 10, 10)).is_none());
        assert!(thumbnail_crop(1, 1, Rect::new(0, 0, 10, 0)).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn thumbnail_gdi_blends_synthetic_bgra_over_both_themes_without_spilling() {
        for p in [Palette::standard(false), Palette::standard(true)] {
            let target = BgraDib::new(50, 30).expect("allocate a real offscreen GDI surface");
            let well = Rect::new(7, 9, 36, 12);
            let original = p.preview_well();
            unsafe { fill(target.dc, Rect::new(0, 0, 50, 30), original) };
            let mut thumb = Thumbnail {
                width: 3,
                height: 1,
                bgra: vec![255, 0, 0, 255, 0, 0, 0, 0, 0, 0, 128, 128],
            };
            assert!(draw_thumbnail(target.dc, well, 8, &thumb));
            assert!(unsafe { GdiFlush() } != 0);
            let pixel = |x, y| unsafe { GetPixel(target.dc, x, y) };
            assert_eq!(pixel(well.x - 1, well.y + 6), original);
            assert_eq!(pixel(well.x, well.y), original); // Rounded clip.
            assert_eq!(pixel(well.x + 5, well.y + 6), color(0x0000ff));
            assert_eq!(pixel(well.x + 16, well.y + 6), original);
            let mixed = pixel(well.x + 28, well.y + 6);
            let expected_red = 128 + ((original & 255) * 127 + 127) / 255;
            assert!(((mixed & 255) as i32 - expected_red as i32).abs() <= 1);
            assert!(
                (((mixed >> 8) & 255) as i32 - (((original >> 8) & 255) / 2) as i32).abs() <= 1
            );
            assert!(
                (((mixed >> 16) & 255) as i32 - (((original >> 16) & 255) / 2) as i32).abs() <= 1
            );
            // A bad cache entry must not draw, so the caller can retain its fallback.
            thumb.bgra.pop();
            assert!(!draw_thumbnail(target.dc, well, 8, &thumb));
        }
    }

    #[test]
    fn grid_sections_keep_compact_folders_and_full_document_tiles() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        s.grid = true;
        s.rows = (0..27)
            .map(|n| Row {
                id: n.to_string(),
                name: format!("Item {n}"),
                path: "/".into(),
                is_dir: n < 4,
                size: 100,
                modified: 0,
                mime: "text/plain".into(),
                starred: false,
                archived: false,
                trashed: false,
            })
            .collect();
        for dpi in [96, 120, 144] {
            let dims = Rect::new(0, 0, px(dpi, 962), px(dpi, 560));
            let l = Layout::new(dims, dpi, &s, 0);
            assert_eq!(l.bands[0].unwrap().count, 4);
            assert_eq!(l.bands[1].unwrap().first, 4);
            assert_eq!(l.cell(0).h, px(dpi, 48));
            assert_eq!(l.cell(4).h, px(dpi, 208));
            assert!(l.cell(4).y >= l.cell(3).bottom() + px(dpi, 50));
            let first = l.cell(0);
            assert_eq!(
                l.hit(first.x + first.w / 2, first.y + first.h / 2, &s),
                Hit::Cell(0)
            );
            let gutter_x = first.right();
            assert_eq!(l.hit(gutter_x, first.y + first.h / 2, &s), Hit::Nothing);
            let bottom = Layout::new(dims, dpi, &s, i32::MAX);
            assert!(bottom.scroll > 0);
            let item = bottom.cell(26);
            assert!(bottom.visible(bottom.list).any(|i| i == 26));
            assert_eq!(
                bottom.hit(item.x + item.w / 2, item.y + item.h / 2, &s),
                Hit::Cell(26)
            );
        }
    }

    #[test]
    fn empty_calls_to_action_and_select_all_are_real_hit_regions() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        s.catalog_loaded = true;
        for dpi in [96, 120, 144] {
            let dims = Rect::new(0, 0, px(dpi, 970), px(dpi, 525));
            s.rows.clear();
            s.capabilities.create_folder = true;
            s.capabilities.upload = false;
            let l = Layout::new(dims, dpi, &s, 0);
            assert_eq!(l.motion_body().y, l.header);
            let b = l.empty_action(0, 1);
            assert!(l.list.contains(b.x + b.w / 2, b.y + b.h / 2));
            assert_eq!(l.hit(b.x + b.w / 2, b.y + b.h / 2, &s), Hit::EmptyCreate);
            s.capabilities.create_folder = false;
            assert_eq!(l.hit(b.x + b.w / 2, b.y + b.h / 2, &s), Hit::Nothing);
            s.rows.push(Row {
                id: "one".into(),
                name: "File".into(),
                path: "/".into(),
                is_dir: false,
                size: 16,
                modified: 0,
                mime: "text/plain".into(),
                starred: false,
                archived: false,
                trashed: false,
            });
            let l = Layout::new(dims, dpi, &s, 0);
            let b = l.header_check();
            assert_eq!(l.hit(b.x + b.w / 2, b.y + b.h / 2, &s), Hit::CheckAll);
        }
    }
    #[test]
    fn file_labels() {
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(date(1709164800000), "2024-02-29");
    }
}
