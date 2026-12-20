//! GDI client chrome and bounded viewport painting. Geometry and hit tests share one layout.
use crate::{
    state::{Language, Row, Scope, Snapshot, Theme},
    theme::{Palette, color, wide},
};
use re_teledrive_catalog::{FileCategory, ViewSort};
use std::ptr::null_mut;
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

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
    pub fn from_win(r: RECT) -> Self {
        Self::new(r.left, r.top, r.right - r.left, r.bottom - r.top)
    }
    fn right(self) -> i32 {
        self.x + self.w
    }
    fn bottom(self) -> i32 {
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
pub const CATEGORIES: [Option<FileCategory>; 5] = [
    None,
    Some(FileCategory::Documents),
    Some(FileCategory::Images),
    Some(FileCategory::Videos),
    Some(FileCategory::Audio),
];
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
    Search,
    Settings,
    Theme,
    Refresh,
    List,
    Grid,
    Sort,
    Filters,
    Category(usize),
    Bread(usize),
    Cell(usize),
    Check(usize),
    RowMenu(usize),
    SelectionAct,
    Clear,
    SetTheme(Theme),
    SetLanguage(Language),
    Logout,
    Auth,
    AuthQr,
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
    pub selected: bool,
    pub settings: bool,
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
        let toolbar = if s.selected.is_empty() { 0 } else { p(47) };
        let body_top = sheet.y + p(if s.grid { 115 } else { 148 }) + toolbar;
        let list = Rect::new(
            sheet.x + p(26),
            body_top,
            (sheet.w - p(52)).max(20),
            (sheet.bottom() - body_top - p(35)).max(0),
        );
        let row_h = p(if s.grid { 62 } else { 48 });
        let cols = if s.grid {
            ((list.w + p(12)) / (p(185))).clamp(1, 8) as usize
        } else {
            1
        };
        let rows = s.rows.len().div_ceil(cols);
        let max_scroll = (rows.min(i32::MAX as usize) as i32)
            .saturating_mul(row_h)
            .saturating_sub(list.h)
            .max(0);
        let search_w = (client.w - nav - p(184)).clamp(p(120), p(672));
        let search = Rect::new(
            (nav + p(21)).max((client.w - search_w) / 2),
            p(10),
            search_w,
            p(45),
        );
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
            selected: !s.selected.is_empty(),
            settings: s.scope == Scope::Settings,
        }
    }
    pub fn p(self, z: i32) -> i32 {
        px(self.dpi, z)
    }
    pub fn edit(self) -> Rect {
        Rect::new(
            self.search.x + self.p(42),
            self.search.y + self.p(11),
            self.search.w - self.p(56),
            self.p(25),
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
        let start = self.header + self.p(69);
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
        Rect::new(self.p(16), self.header + self.p(8), self.p(100), self.p(48))
    }
    fn tool(self, i: i32) -> Rect {
        let size = self.p(40);
        let gap = self.p(5);
        Rect::new(
            self.list.right() - 3 * size - 2 * gap + i * (size + gap),
            self.sheet.y + self.p(37),
            size,
            size,
        )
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
    fn category(self, i: usize) -> Rect {
        let a = [0, 42, 132, 196, 260];
        let widths = [37, 84, 58, 58, 55];
        Rect::new(
            self.list.x + self.p(a[i]),
            self.sheet.y + self.p(88),
            self.p(widths[i]),
            self.p(32),
        )
    }
    fn sort(self) -> Rect {
        Rect::new(
            self.list.right() - self.p(120),
            self.sheet.y + self.p(88),
            self.p(120),
            self.p(32),
        )
    }
    fn crumbs(self, s: &Snapshot) -> impl Iterator<Item = (usize, Rect)> {
        let n = s.breadcrumbs.len().min(3);
        let width = (self.tool(0).x - self.list.x - self.p(12)).max(self.p(40));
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
                    self.sheet.y + self.p(38),
                    slot - self.p(5),
                    self.p(38),
                ),
            )
        })
    }
    fn selection(self, i: u8) -> Rect {
        Rect::new(
            self.list.x + self.p(if i == 0 { 0 } else { 40 }),
            self.sheet.y + self.p(126),
            self.p(if i == 0 { 38 } else { 156 }),
            self.p(37),
        )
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
    fn filter_rect(self) -> Rect {
        Rect::new(
            self.sort().x - self.p(40),
            self.sort().y,
            self.p(34),
            self.sort().h,
        )
    }
    pub fn hover_rect(self, h: Hit) -> Option<Rect> {
        Some(match h {
            Hit::Nothing | Hit::Brand | Hit::Search => return None,
            Hit::Nav(i) => self.nav_rect(i),
            Hit::New => self.new_rect(),
            Hit::Settings => Rect::new(self.client.w - self.p(51), 0, self.p(51), self.header),
            Hit::Theme => Rect::new(self.client.w - self.p(97), 0, self.p(46), self.header),
            Hit::Refresh => self.tool(0),
            Hit::List => self.tool(1),
            Hit::Grid => self.tool(2),
            Hit::Sort => self.sort(),
            Hit::Filters => self.filter_rect(),
            Hit::Category(i) => self.category(i),
            Hit::Bread(_) => Rect::new(
                self.list.x,
                self.sheet.y + self.p(38),
                self.tool(0).x - self.list.x - self.p(12),
                self.p(38),
            ),
            Hit::Cell(i) | Hit::Check(i) | Hit::RowMenu(i) => self.cell(i),
            Hit::SelectionAct => self.selection(1),
            Hit::Clear => self.selection(0),
            _ => return Some(self.sheet),
        })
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
        let list = self.tool(1);
        self.hit(edit.x + edit.w / 2, edit.y + edit.h / 2, s) == Hit::Search
            && self.hit(drive.x + drive.w / 2, drive.y + drive.h / 2, s) == Hit::Nav(0)
            && self.hit(list.x + list.w / 2, list.y + list.h / 2, s) == Hit::List
            && self.scroll <= self.max_scroll
            && edit.x >= self.search.x
            && edit.y >= self.search.y
            && edit.right() <= self.search.right()
            && edit.bottom() <= self.search.bottom()
    }
    pub fn visible(self, dirty: Rect) -> std::ops::Range<usize> {
        if self.list.h == 0 || dirty.bottom() <= self.list.y || dirty.y >= self.list.bottom() {
            return 0..0;
        }
        let upper = (dirty.y.max(self.list.y) - self.list.y + self.scroll).max(0);
        let lower = dirty.bottom().min(self.list.bottom()) - self.list.y + self.scroll;
        let first = (upper / self.row_h) as usize * self.cols;
        let limit = ((lower / self.row_h + 1) as usize * self.cols).min(self.row_count);
        first.min(limit)..limit
    }
    pub fn cell(self, i: usize) -> Rect {
        let gap = self.p(12);
        let w = (self.list.w - gap * (self.cols as i32 - 1)) / self.cols as i32;
        let h = if self.grid {
            self.row_h - self.p(8)
        } else {
            self.row_h
        };
        Rect::new(
            self.list.x + (i % self.cols) as i32 * (w + gap),
            self.list.y + (i / self.cols).min(i32::MAX as usize) as i32 * self.row_h - self.scroll,
            w,
            h,
        )
    }
    pub fn hit(self, x: i32, y: i32, s: &Snapshot) -> Hit {
        if !s.ready {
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
        if self.search.contains(x, y) {
            return Hit::Search;
        }
        if Rect::new(0, 0, self.nav, self.header).contains(x, y) {
            return Hit::Brand;
        }
        if Rect::new(self.client.w - self.p(51), 0, self.p(51), self.header).contains(x, y) {
            return Hit::Settings;
        }
        if Rect::new(self.client.w - self.p(97), 0, self.p(46), self.header).contains(x, y) {
            return Hit::Theme;
        }
        if self.new_rect().contains(x, y) && can_new(s) {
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
        for (i, h) in [Hit::Refresh, Hit::List, Hit::Grid].into_iter().enumerate() {
            if self.tool(i as i32).contains(x, y) {
                return h;
            }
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
        if self.filter_rect().contains(x, y) {
            return Hit::Filters;
        }
        if self.selected {
            if self.selection(0).contains(x, y) {
                return Hit::Clear;
            }
            if self.selection(1).contains(x, y) {
                return Hit::SelectionAct;
            }
        }
        if self.list.contains(x, y) {
            let i = ((y - self.list.y + self.scroll) / self.row_h) as usize * self.cols
                + ((x - self.list.x) * self.cols as i32 / self.list.w.max(1)) as usize;
            // Check adjacent cells as gutter widths may shift column boundaries slightly.
            for j in i.saturating_sub(1)..=i.saturating_add(1).min(self.row_count.saturating_sub(1))
            {
                if self.row_count == 0 {
                    break;
                }
                let r = self.cell(j);
                if r.contains(x, y) {
                    if x < r.x + self.p(32) {
                        return Hit::Check(j);
                    }
                    if x >= r.right() - self.p(36) {
                        return Hit::RowMenu(j);
                    }
                    return Hit::Cell(j);
                }
            }
        }
        Hit::Nothing
    }
}

pub fn can_new(s: &Snapshot) -> bool {
    s.scope == Scope::Drive && (s.capabilities.create_folder || s.capabilities.upload)
}
pub fn px(dpi: u32, z: i32) -> i32 {
    ((z as i64 * dpi.clamp(72, 768) as i64) + 48).div_euclid(96) as i32
}
pub fn t<'a>(lang: Language, en: &'a str, ru: &'a str) -> &'a str {
    if lang == Language::Russian { ru } else { en }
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
fn empty(l: Language, s: Scope) -> (&'static str, &'static str) {
    let a = match s {
        Scope::Drive => (
            "Your drive is empty",
            "Upload files or create folders to get started.",
            "Ваш диск пуст",
            "Загрузите файлы или создайте папку.",
        ),
        Scope::Starred => (
            "No starred files",
            "Add a star to files you want to find later.",
            "Нет помеченных файлов",
            "Отметьте файлы, чтобы легко найти их позже.",
        ),
        Scope::Archived => (
            "No archived files",
            "Archived files will appear here.",
            "Архив пуст",
            "Архивные файлы появятся здесь.",
        ),
        Scope::Trash => (
            "Trash is empty",
            "Items moved to the trash will show up here.",
            "Корзина пуста",
            "Удалённые файлы появятся здесь.",
        ),
        Scope::Backups => (
            "No backups yet",
            "Backups will appear here.",
            "Резервных копий пока нет",
            "Они появятся здесь после резервного копирования.",
        ),
        Scope::Search => (
            "No search results",
            "Try a different search or filter.",
            "Ничего не найдено",
            "Измените запрос или фильтр.",
        ),
        _ => (
            "No recent files",
            "Files you've recently viewed or uploaded will appear here.",
            "Недавних файлов нет",
            "Открытые или загруженные файлы появятся здесь.",
        ),
    };
    (t(l, a.0, a.2), t(l, a.1, a.3))
}

struct Fonts {
    regular: HFONT,
    small: HFONT,
    title: HFONT,
}
impl Fonts {
    fn new(dpi: u32) -> Self {
        Self {
            regular: font(dpi, 14, 400),
            small: font(dpi, 12, 400),
            title: font(dpi, 24, 500),
        }
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        unsafe {
            for v in [self.regular, self.small, self.title] {
                if !v.is_null() {
                    DeleteObject(v);
                }
            }
        }
    }
}
pub fn font(dpi: u32, n: i32, weight: i32) -> HFONT {
    unsafe {
        CreateFontW(
            -px(dpi, n),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            CLEARTYPE_QUALITY as u32,
            DEFAULT_PITCH as u32,
            wide("Segoe UI").as_ptr(),
        )
    }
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
    unsafe {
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

/// Explicit outline shapes use device pixels, not an arbitrary font's glyph box.
unsafe fn paint_toolbar_icon(dc: HDC, l: Layout, slot: Rect, kind: Hit, c: u32) {
    unsafe {
        let b = l.centered_icon(slot, 22);
        if b.w < 4 || b.h < 4 {
            return;
        }
        let pen = CreatePen(PS_SOLID, l.p(2).max(1), c);
        if pen.is_null() {
            return;
        }
        let old = SelectObject(dc, pen);
        if old.is_null() || old as isize == -1 {
            DeleteObject(pen);
            return;
        }
        let to = |x: i32, y: i32| {
            (
                b.x + (x * (b.w - 1) + 11) / 22,
                b.y + (y * (b.h - 1) + 11) / 22,
            )
        };
        let stroke = |coords: &[(i32, i32)]| {
            if let Some((&first, tail)) = coords.split_first() {
                let (x, y) = to(first.0, first.1);
                MoveToEx(dc, x, y, null_mut());
                for &(x, y) in tail {
                    let (x, y) = to(x, y);
                    LineTo(dc, x, y);
                }
            }
        };
        match kind {
            Hit::Refresh => {
                stroke(&[
                    (19, 8),
                    (17, 4),
                    (14, 2),
                    (8, 2),
                    (4, 5),
                    (2, 9),
                    (2, 13),
                    (4, 17),
                    (8, 20),
                    (14, 20),
                    (18, 17),
                    (20, 13),
                ]);
                stroke(&[(20, 2), (20, 8), (14, 8)]);
            }
            Hit::List => {
                for y in [4, 11, 18] {
                    stroke(&[(2, y), (4, y)]);
                    stroke(&[(7, y), (21, y)]);
                }
            }
            Hit::Grid => {
                stroke(&[(2, 2), (20, 2), (20, 20), (2, 20), (2, 2)]);
                for i in [8, 14] {
                    stroke(&[(2, i), (20, i)]);
                    stroke(&[(i, 2), (i, 20)]);
                }
            }
            _ => {}
        }
        SelectObject(dc, old);
        DeleteObject(pen);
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
        let kind = if matches!(s.mode, crate::state::Mode::Offline) {
            t(l10n, "Local storage", "Локальное хранилище")
        } else {
            t(l10n, "Telegram Cloud Storage", "Хранилище Telegram")
        };
        if l.compact_sidebar() {
            let bytes_w = l.p(60).min(w / 2);
            text(
                dc,
                Rect::new(x, card.y + l.p(6), w - bytes_w - l.p(6), l.p(19)),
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
                Rect::new(x, card.y + l.p(8), w, l.p(22)),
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
        let f = Fonts::new(l.dpi);
        let lang = s.language;
        fill(dc, dirty, p.background);
        if !s.ready {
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
            glyph(dc, l, r.x + l.p(28), r.y + l.p(23), p.primary, "logo");
            text(
                dc,
                Rect::new(r.x + l.p(70), r.y + l.p(17), w - l.p(85), l.p(51)),
                "TeleDrive",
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
        glyph(dc, l, l.p(24), l.p(12), p.primary, "logo");
        text(
            dc,
            Rect::new(l.p(70), 0, l.nav - l.p(75), l.header),
            "TeleDrive",
            f.title,
            p.text,
            false,
        );
        round(dc, l.search, l.p(24), p.secondary);
        text(
            dc,
            Rect::new(l.search.x + l.p(6), l.search.y, l.p(30), l.search.h),
            "⌕",
            f.title,
            p.secondary_text,
            true,
        );
        button(
            dc,
            l,
            Rect::new(l.client.w - l.p(96), l.p(12), l.p(35), l.p(40)),
            if p.dark { "☀" } else { "◐" },
            f.regular,
            p,
            false,
            h == Hit::Theme,
        );
        button(
            dc,
            l,
            Rect::new(l.client.w - l.p(47), l.p(12), l.p(35), l.p(40)),
            "⚙",
            f.regular,
            p,
            false,
            h == Hit::Settings,
        );
        if can_new(s) {
            let r = l.new_rect();
            round(dc, r, l.p(16), p.border);
            round(
                dc,
                r.inset(1, 1),
                l.p(16),
                if h == Hit::New { p.muted } else { p.surface },
            );
            text(
                dc,
                r,
                t(lang, "＋  New", "＋  Создать"),
                f.regular,
                p.text,
                true,
            );
        }
        for (i, scope) in NAV.into_iter().enumerate() {
            let r = l.nav_rect(i);
            let active = s.scope == scope;
            if active || h == Hit::Nav(i) {
                round(dc, r, l.p(22), if active { p.active } else { p.muted });
            }
            let c = if active { p.active_text } else { p.text };
            text(
                dc,
                Rect::new(r.x + l.p(10), r.y, l.p(27), r.h),
                ["▱", "◷", "☆", "▤", "♲", "◇", "⚙"][i],
                f.regular,
                c,
                true,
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
        round(dc, l.sheet, l.p(18), p.surface);
        let flag = if matches!(s.mode, crate::state::Mode::Offline) {
            t(
                lang,
                "Local catalog · offline. Changes stay in this profile.",
                "Локальный каталог · офлайн. Изменения остаются в этом профиле.",
            )
        } else {
            t(lang, "Telegram Cloud Storage", "Хранилище Telegram")
        };
        text(
            dc,
            Rect::new(l.list.x, l.sheet.y + l.p(7), l.list.w, l.p(24)),
            flag,
            f.small,
            p.secondary_text,
            false,
        );
        fill(
            dc,
            Rect::new(l.list.x, l.sheet.y + l.p(34), l.list.w, 1),
            p.border,
        );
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
                        l.sheet.y + l.p(40),
                        l.tool(0).x - l.list.x - l.p(12),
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
            for (i, (hit, active)) in [
                (Hit::Refresh, false),
                (Hit::List, !s.grid),
                (Hit::Grid, s.grid),
            ]
            .into_iter()
            .enumerate()
            {
                let slot = l.tool(i as i32);
                if active || h == hit {
                    round(dc, slot, l.p(13), if active { p.active } else { p.muted });
                }
                paint_toolbar_icon(
                    dc,
                    l,
                    slot,
                    hit,
                    if active { p.active_text } else { p.text },
                );
            }
            for (i, (en, ru)) in [
                ("All", "Все"),
                ("Documents", "Документы"),
                ("Images", "Фото"),
                ("Videos", "Видео"),
                ("Audio", "Аудио"),
            ]
            .into_iter()
            .enumerate()
            {
                let r = l.category(i);
                round(dc, r, l.p(9), p.border);
                let sel = s.category == CATEGORIES[i];
                round(
                    dc,
                    r.inset(1, 1),
                    l.p(9),
                    if sel {
                        p.active
                    } else if h == Hit::Category(i) {
                        p.muted
                    } else {
                        p.surface
                    },
                );
                text(
                    dc,
                    r,
                    t(lang, en, ru),
                    f.small,
                    if sel { p.active_text } else { p.text },
                    true,
                );
            }
            button(
                dc,
                l,
                l.filter_rect(),
                "≛",
                f.regular,
                p,
                !(matches!(s.filters.date, crate::state::DateRange::All)
                    && matches!(s.filters.size, crate::state::SizeRange::All)),
                h == Hit::Filters,
            );
            let sort = l.sort();
            round(dc, sort, l.p(9), p.border);
            round(
                dc,
                sort.inset(1, 1),
                l.p(9),
                if h == Hit::Sort { p.muted } else { p.surface },
            );
            text(dc, sort, sort_label(lang, s.sort), f.small, p.text, true);
            if l.selected {
                let bar = Rect::new(l.list.x, l.sheet.y + l.p(124), l.list.w, l.p(40));
                round(dc, bar, l.p(9), p.active);
                button(
                    dc,
                    l,
                    l.selection(0),
                    "×",
                    f.regular,
                    p,
                    false,
                    h == Hit::Clear,
                );
                let n = format!("{} {}  ▾", s.selected.len(), t(lang, "selected", "выбрано"));
                text(dc, l.selection(1), &n, f.regular, p.active_text, false);
            }
            if !l.grid {
                let columns = columns(l, l.list);
                for ((en, ru), x) in [
                    ("Name", "Имя"),
                    ("Type", "Тип"),
                    ("File size", "Размер"),
                    ("Last modified", "Изменён"),
                ]
                .into_iter()
                .zip(columns)
                {
                    text(
                        dc,
                        Rect::new(
                            x,
                            l.list.y - l.p(27),
                            (l.list.right() - x).min(l.p(120)),
                            l.p(26),
                        ),
                        t(lang, en, ru),
                        f.small,
                        p.secondary_text,
                        false,
                    );
                }
                fill(dc, Rect::new(l.list.x, l.list.y, l.list.w, 1), p.border);
            }
            let saved = SaveDC(dc);
            IntersectClipRect(dc, l.list.x, l.list.y, l.list.right(), l.list.bottom());
            if s.rows.is_empty() {
                let (head, sub) = if !s.catalog_loaded {
                    (
                        t(lang, "Catalog not available", "Каталог недоступен"),
                        t(
                            lang,
                            "Refresh to try loading the catalog again.",
                            "Обновите, чтобы попробовать загрузить каталог снова.",
                        ),
                    )
                } else {
                    empty(lang, s.scope)
                };
                let mid = l.list.y + l.p(49);
                glyph(
                    dc,
                    l,
                    l.list.x + l.list.w / 2 - l.p(8),
                    mid,
                    p.primary,
                    "folder",
                );
                text(
                    dc,
                    Rect::new(l.list.x, mid + l.p(20), l.list.w, l.p(36)),
                    head,
                    f.title,
                    p.text,
                    true,
                );
                text(
                    dc,
                    Rect::new(l.list.x, mid + l.p(55), l.list.w, l.p(30)),
                    sub,
                    f.regular,
                    p.secondary_text,
                    true,
                );
            } else {
                for i in l.visible(dirty) {
                    let row = &s.rows[i];
                    let r = l.cell(i);
                    let active = s.selected.contains(&row.id);
                    let hot = matches!(h,Hit::Cell(n)|Hit::Check(n)|Hit::RowMenu(n) if n==i);
                    if l.grid || active || hot {
                        round(
                            dc,
                            r,
                            l.p(if l.grid { 12 } else { 5 }),
                            if active { p.active } else { p.muted },
                        );
                    }
                    let icon = if row.is_dir { "folder" } else { "file" };
                    let g = if row.is_dir {
                        p.secondary_text
                    } else {
                        p.primary
                    };
                    glyph(dc, l, r.x + l.p(36), r.y + (r.h - l.p(17)) / 2, g, icon);
                    let c = if active { p.active_text } else { p.text };
                    let x = if l.grid {
                        r.x + l.p(57)
                    } else {
                        columns(l, r)[0]
                    };
                    let width = if l.grid {
                        r.right() - l.p(37) - x
                    } else {
                        columns(l, r)[1] - x - l.p(10)
                    };
                    text(
                        dc,
                        Rect::new(x, r.y, width, r.h),
                        &row.name,
                        f.regular,
                        c,
                        false,
                    );
                    if row.starred && width > l.p(80) {
                        text(
                            dc,
                            Rect::new(x + width - l.p(14), r.y, l.p(13), r.h),
                            "☆",
                            f.small,
                            p.primary,
                            true,
                        );
                    }
                    if active || hot {
                        text(
                            dc,
                            Rect::new(r.x + l.p(5), r.y, l.p(22), r.h),
                            if active { "☑" } else { "☐" },
                            f.regular,
                            c,
                            true,
                        );
                    }
                    text(
                        dc,
                        Rect::new(r.right() - l.p(33), r.y, l.p(30), r.h),
                        "⋮",
                        f.regular,
                        c,
                        true,
                    );
                    if !l.grid {
                        let cc = columns(l, r);
                        text(
                            dc,
                            Rect::new(cc[1], r.y, cc[2] - cc[1] - l.p(4), r.h),
                            kind(lang, row),
                            f.small,
                            p.secondary_text,
                            false,
                        );
                        text(
                            dc,
                            Rect::new(cc[2], r.y, cc[3] - cc[2] - l.p(4), r.h),
                            &if row.is_dir {
                                "—".into()
                            } else {
                                size(row.size)
                            },
                            f.small,
                            p.secondary_text,
                            false,
                        );
                        text(
                            dc,
                            Rect::new(cc[3], r.y, (r.right() - cc[3] - l.p(35)).max(0), r.h),
                            &date(row.modified),
                            f.small,
                            p.secondary_text,
                            false,
                        );
                        fill(dc, Rect::new(r.x, r.bottom() - 1, r.w, 1), p.border);
                    }
                }
            }
            if saved > 0 {
                RestoreDC(dc, saved);
            }
            if l.max_scroll > 0 && l.list.h > 0 {
                let total = l.max_scroll + l.list.h;
                let thumb = (l.list.h as i64 * l.list.h as i64 / total as i64) as i32;
                let thumb = thumb.max(l.p(20)).min(l.list.h);
                let y = l.list.y
                    + ((l.list.h - thumb) as i64 * l.scroll as i64 / l.max_scroll as i64) as i32;
                round(
                    dc,
                    Rect::new(l.list.right() + l.p(9), y, l.p(5), thumb),
                    l.p(5),
                    p.border,
                );
            }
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

fn columns(l: Layout, r: Rect) -> [i32; 4] {
    [
        r.x + l.p(59),
        r.x + r.w * 42 / 100,
        r.x + r.w * 60 / 100,
        r.x + r.w * 75 / 100,
    ]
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
    fn toolbar_uses_one_hit_cell_and_balanced_glyph_margins() {
        let mut s = Snapshot::starting(crate::state::Mode::Offline);
        s.ready = true;
        for dpi in [96, 120, 144] {
            for width in [752, 940, 1200] {
                let l = Layout::new(Rect::new(0, 0, px(dpi, width), px(dpi, 505)), dpi, &s, 0);
                for (i, hit) in [Hit::Refresh, Hit::List, Hit::Grid].into_iter().enumerate() {
                    let slot = l.tool(i as i32);
                    let ink = l.centered_icon(slot, 22);
                    assert_eq!((slot.w, slot.h), (px(dpi, 40), px(dpi, 40)));
                    assert!(ink.w >= px(dpi, 22));
                    assert!((ink.x - slot.x - (slot.right() - ink.right())).abs() <= 1);
                    assert!((ink.y - slot.y - (slot.bottom() - ink.bottom())).abs() <= 1);
                    assert_eq!(l.hit(slot.x + slot.w / 2, slot.y + slot.h / 2, &s), hit);
                    assert_eq!(l.hover_rect(hit), Some(slot));
                    if i > 0 {
                        let prev = l.tool(i as i32 - 1);
                        assert_eq!(slot.x - prev.right(), px(dpi, 5));
                        assert_eq!(l.hit(prev.right(), slot.y + slot.h / 2, &s), Hit::Nothing);
                    }
                }
                assert_eq!(l.tool(2).right(), l.list.right());
            }
        }
    }
    #[test]
    fn file_labels() {
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(date(1709164800000), "2024-02-29");
    }
}
