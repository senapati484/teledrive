//! Native rendering of the pinned upstream SettingsPage (GPL-3.0).
//! Geometry, painting and hit targets are shared; effects belong to the host.
use crate::{
    icons::Icon,
    paint::{Rect, px},
    settings_model::{
        Availability, LANGUAGES, SECTIONS, Section, SettingKind, SettingRow, link_for, rows,
    },
    state::{Auth, Language, Snapshot, Theme},
};
#[cfg(windows)]
use crate::{
    paint::font,
    theme::{Palette, wide},
};
#[cfg(windows)]
use windows_sys::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsHit {
    Back,
    ShowSections,
    Navigate(Section),
    SetTheme(Theme),
    SetLanguage(&'static str),
    SyncNow,
    SetSyncInterval(u32),
    ShowBackups,
    TelegramSignIn,
    CopyChannelId(i64),
    LogoutConfirm,
    OpenLink(&'static str),
    SetAutostart(bool),
    SetStartMinimized(bool),
    SetNotificationsEnabled(bool),
    SetNotificationsBackgroundOnly(bool),
    TestNotification,
}

/// Features are enabled only by the owning host when it can perform the indicated action.
/// A saved sync value does not itself imply an active background scheduler.
#[derive(Clone, Copy, Debug)]
pub struct StorageStats {
    pub total_bytes: u64,
    pub file_count: u64,
    pub folder_count: u64,
    pub trashed_count: u64,
}
#[derive(Clone, Copy, Debug)]
pub struct PanelCaps {
    pub preferences: bool,
    pub connect: bool,
    pub sign_out: bool,
    pub sync_now: bool,
    pub sync_interval_ms: Option<u32>,
    pub change_sync: bool,
    pub visit_source: bool,
    pub show_backups: bool,
    pub network: bool,
    pub compact_menu: bool,
    pub storage_stats: Option<StorageStats>,
    pub channel_id: Option<i64>,
    pub copy_channel: bool,
    pub auto_start: Option<bool>,
    pub start_minimized: Option<bool>,
    pub notifications_enabled: Option<bool>,
    pub notifications_background_only: Option<bool>,
    pub notification_test: bool,
}
impl Default for PanelCaps {
    fn default() -> Self {
        Self {
            preferences: false,
            connect: false,
            sign_out: false,
            sync_now: false,
            sync_interval_ms: None,
            change_sync: false,
            visit_source: false,
            show_backups: false,
            network: true,
            compact_menu: false,
            storage_stats: None,
            channel_id: None,
            copy_channel: false,
            auto_start: None,
            start_minimized: None,
            notifications_enabled: None,
            notifications_background_only: None,
            notification_test: false,
        }
    }
}
#[derive(Clone, Debug)]
pub struct SettingsTarget {
    pub hit: SettingsHit,
    pub rect: Rect,
    pub label: String,
}

#[derive(Clone, Copy)]
enum Tone {
    Background,
    Surface,
    Muted,
    Border,
    Text,
    Secondary,
    Primary,
    OnPrimary,
    Active,
    OnActive,
    Danger,
}
impl Tone {
    #[cfg(windows)]
    fn get(self, p: Palette) -> u32 {
        match self {
            Self::Background => p.background,
            Self::Surface => p.surface,
            Self::Muted => p.muted,
            Self::Border => p.border,
            Self::Text => p.text,
            Self::Secondary => p.secondary_text,
            Self::Primary => p.primary,
            Self::OnPrimary => p.primary_text,
            Self::Active => p.active,
            Self::OnActive => p.active_text,
            Self::Danger => p.danger,
        }
    }
}
#[derive(Clone, Copy)]
enum Type {
    Header,
    Title,
    Label,
    Body,
    Small,
}
enum Item {
    Surface(Rect, i32, Tone, Option<Tone>),
    Text(Rect, String, Type, Tone, bool, bool),
    Glyph(Rect, Icon, i32, Tone),
    Swatch(Rect, Theme),
}
impl Item {
    fn moved_y(&mut self, dy: i32) {
        let r = match self {
            Self::Surface(r, ..) | Self::Text(r, ..) | Self::Glyph(r, ..) | Self::Swatch(r, ..) => {
                r
            }
        };
        r.y = r.y.saturating_add(dy);
    }
}
#[derive(Default)]
struct Layer {
    items: Vec<Item>,
    targets: Vec<SettingsTarget>,
}
impl Layer {
    fn shape(&mut self, r: Rect, radius: i32, fill: Tone, stroke: Option<Tone>) {
        if r.w > 0 && r.h > 0 {
            self.items.push(Item::Surface(r, radius, fill, stroke));
        }
    }
    fn text(&mut self, r: Rect, s: impl Into<String>, ty: Type, tone: Tone) {
        self.items
            .push(Item::Text(r, s.into(), ty, tone, false, false));
    }
    fn wrap(&mut self, r: Rect, s: impl Into<String>, ty: Type, tone: Tone) {
        self.items
            .push(Item::Text(r, s.into(), ty, tone, true, false));
    }
    fn center(&mut self, r: Rect, s: impl Into<String>, ty: Type, tone: Tone) {
        self.items
            .push(Item::Text(r, s.into(), ty, tone, false, true));
    }
    fn glyph(&mut self, r: Rect, i: Icon, size: i32, tone: Tone) {
        self.items.push(Item::Glyph(r, i, size, tone));
    }
    fn target(&mut self, hit: Option<SettingsHit>, rect: Rect, label: impl Into<String>) {
        if let Some(hit) = hit {
            if rect.w > 0 && rect.h > 0 {
                self.targets.push(SettingsTarget {
                    hit,
                    rect,
                    label: label.into(),
                });
            }
        }
    }
}
fn right(r: Rect) -> i32 {
    r.x.saturating_add(r.w)
}
fn bottom(r: Rect) -> i32 {
    r.y.saturating_add(r.h)
}
fn intersection(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let (w, h) = (
        right(a).min(right(b)).saturating_sub(x),
        bottom(a).min(bottom(b)).saturating_sub(y),
    );
    (w > 0 && h > 0).then(|| Rect::new(x, y, w, h))
}
pub struct SettingsLayout {
    pub client: Rect,
    pub viewport: Rect,
    pub scroll: i32,
    pub max_scroll: i32,
    pub section: Section,
    pub dpi: u32,
    pub compact: bool,
    static_items: Vec<Item>,
    body_items: Vec<Item>,
    targets: Vec<SettingsTarget>,
}
impl SettingsLayout {
    pub fn new(
        client: Rect,
        dpi: u32,
        section: Section,
        scroll: i32,
        s: &Snapshot,
        c: PanelCaps,
    ) -> Self {
        let dpi = dpi.clamp(48, 768);
        let p = |v| px(dpi, v);
        let compact = client.w < p(650);
        let menu = compact && c.compact_menu;
        let aside = if compact {
            if menu { client.w } else { 0 }
        } else if client.w >= p(1000) {
            p(256)
        } else {
            p(212)
        };
        let margin = if compact { 0 } else { p(16) };
        let header = p(64).min(client.h.max(0));
        let below = client.y + header;
        let sheet = Rect::new(
            client.x + aside,
            below,
            (client.w - aside - margin).max(0),
            (client.h - header - margin).max(0),
        );
        let viewport = if menu {
            Rect::new(client.x, below, client.w.max(0), (client.h - header).max(0))
        } else {
            sheet.inset(p(1), p(1))
        };
        let section = if section == Section::Network && !c.network {
            Section::Account
        } else {
            section
        };
        let mut chrome = Layer::default();
        chrome.shape(client, 0, Tone::Background, None);
        let back = Rect::new(client.x + p(16), client.y + p(12), p(40), p(40));
        chrome.glyph(back, Icon::ArrowLeft, 20, Tone::Secondary);
        let back_to_menu = compact && !menu;
        let header_title = if back_to_menu {
            section_label(section, s.language)
        } else {
            settings_text(s.language, "page.title", "Settings", "Настройки")
        };
        let label = if back_to_menu {
            s.language.text("Settings sections", "Разделы настроек")
        } else {
            settings_text(
                s.language,
                "page.backToDrive",
                "Back to Drive",
                "Вернуться на диск",
            )
        };
        chrome.target(
            Some(if back_to_menu {
                SettingsHit::ShowSections
            } else {
                SettingsHit::Back
            }),
            back,
            label,
        );
        let logo = Rect::new(client.x + p(68), client.y + p(18), p(28), p(28));
        chrome.shape(logo, p(9), Tone::Primary, None);
        chrome.glyph(logo, Icon::Cloud, 17, Tone::OnPrimary);
        chrome.text(
            Rect::new(
                client.x + p(105),
                client.y + p(12),
                (client.w - p(116)).max(0),
                p(40),
            ),
            header_title,
            Type::Header,
            Tone::Text,
        );

        let sections: Vec<Section> = SECTIONS
            .iter()
            .copied()
            .filter(|a| *a != Section::Network || c.network)
            .collect();
        let mut body = Layer::default();
        let full_height;
        if menu {
            let y = below + p(8);
            for (i, tab) in sections.iter().copied().enumerate() {
                let r = Rect::new(
                    client.x + p(12),
                    y + p(48 * i as i32),
                    (client.w - p(24)).max(0),
                    p(44),
                );
                tab_item(&mut body, r, tab, section, s.language, true, p);
            }
            let y = y + p(48 * sections.len() as i32 + 18);
            logout_item(
                &mut body,
                Rect::new(client.x + p(12), y, (client.w - p(24)).max(0), p(40)),
                s,
                c,
                p,
            );
            full_height = bottom(Rect::new(0, y, 0, p(56))) - below;
        } else {
            if !compact {
                let y = below + p(8);
                let logout_top = (bottom(client) - p(55)).max(y);
                let available = (logout_top - y - p(14)).max(0);
                let row_h = (available / (sections.len().max(1) as i32))
                    .min(p(44))
                    .max(1);
                for (i, tab) in sections.iter().copied().enumerate() {
                    let r = Rect::new(
                        client.x + p(12),
                        y + row_h * i as i32,
                        (aside - p(24)).max(0),
                        (row_h - p(4)).max(0),
                    );
                    if r.h >= p(14) {
                        tab_item(&mut chrome, r, tab, section, s.language, false, p);
                    }
                }
                if logout_top + p(38) <= bottom(client) {
                    chrome.shape(
                        Rect::new(
                            client.x + p(12),
                            logout_top - p(7),
                            (aside - p(24)).max(0),
                            p(1),
                        ),
                        0,
                        Tone::Border,
                        None,
                    );
                    logout_item(
                        &mut chrome,
                        Rect::new(client.x + p(12), logout_top, (aside - p(24)).max(0), p(40)),
                        s,
                        c,
                        p,
                    );
                }
            }
            chrome.shape(
                sheet,
                p(if compact { 0 } else { 20 }),
                Tone::Surface,
                (!compact).then_some(Tone::Border),
            );
            let pad = p(if compact { 16 } else { 24 });
            let mut flow = Flow {
                items: &mut body,
                p,
                x: viewport.x + pad,
                w: (viewport.w - 2 * pad).max(0).min(p(896)),
                y: viewport.y + pad,
                s,
                c,
            };
            flow.section(section);
            full_height = (flow.y + pad - viewport.y).max(0);
        }
        let max_scroll = (full_height - viewport.h).max(0);
        let scroll = scroll.clamp(0, max_scroll);
        for i in &mut body.items {
            i.moved_y(-scroll);
        }
        let mut targets: Vec<_> = std::mem::take(&mut chrome.targets)
            .into_iter()
            .filter_map(|mut t| {
                t.rect = intersection(client, t.rect)?;
                Some(t)
            })
            .collect();
        targets.extend(body.targets.into_iter().filter_map(|mut t| {
            t.rect.y = t.rect.y.saturating_sub(scroll);
            t.rect = intersection(viewport, t.rect)?;
            Some(t)
        }));
        if !menu && max_scroll > 0 && viewport.h > p(50) {
            let h = viewport.h;
            let thumb = (i64::from(h) * i64::from(h) / i64::from(full_height.max(1))) as i32;
            let thumb = thumb.clamp(p(18).min(h), h);
            let off = (i64::from(h - thumb) * i64::from(scroll) / i64::from(max_scroll)) as i32;
            chrome.shape(
                Rect::new(right(viewport) - p(5), viewport.y + off, p(3), thumb),
                p(2),
                Tone::Border,
                None,
            );
        }
        Self {
            client,
            viewport,
            scroll,
            max_scroll,
            section,
            dpi,
            compact,
            static_items: chrome.items,
            body_items: body.items,
            targets,
        }
    }
    pub fn hit(&self, x: i32, y: i32) -> Option<SettingsHit> {
        self.targets
            .iter()
            .rev()
            .find(|t| t.rect.contains(x, y))
            .map(|t| t.hit)
    }
    /// Enabled, visible navigation order. Host may use it for keyboard/UIA focus as well.
    pub fn targets(&self) -> &[SettingsTarget] {
        &self.targets
    }
}
fn icon(section: Section) -> Icon {
    match section {
        Section::Account => Icon::Smartphone,
        Section::Backup => Icon::Shield,
        Section::Security => Icon::Lock,
        Section::General => Icon::SlidersHorizontal,
        Section::Network => Icon::Globe,
        Section::Appearance => Icon::Eye,
        Section::Language => Icon::Languages,
        Section::Storage => Icon::HardDrive,
        Section::About => Icon::Info,
    }
}
fn tab_item(
    l: &mut Layer,
    r: Rect,
    tab: Section,
    current: Section,
    lang: Language,
    mobile: bool,
    p: impl Fn(i32) -> i32,
) {
    let selected = tab == current && !mobile;
    if selected {
        l.shape(r, p(20), Tone::Active, None);
    }
    let glyph = Rect::new(r.x + p(14), r.y, p(20), r.h);
    l.glyph(
        glyph,
        icon(tab),
        18,
        if selected {
            Tone::Primary
        } else {
            Tone::Secondary
        },
    );
    let lead = p(47);
    l.text(
        Rect::new(
            r.x + lead,
            r.y,
            (r.w - lead - p(if mobile { 35 } else { 12 })).max(0),
            r.h,
        ),
        section_label(tab, lang),
        if selected { Type::Label } else { Type::Body },
        if selected {
            Tone::OnActive
        } else {
            Tone::Secondary
        },
    );
    if mobile {
        l.glyph(
            Rect::new(right(r) - p(27), r.y, p(20), r.h),
            Icon::ChevronRight,
            16,
            Tone::Secondary,
        );
    }
    l.target(
        Some(SettingsHit::Navigate(tab)),
        r,
        section_label(tab, lang),
    );
}
fn logout_item(l: &mut Layer, r: Rect, s: &Snapshot, c: PanelCaps, p: impl Fn(i32) -> i32) {
    let enabled = c.sign_out && s.mode.is_telegram() && s.permits("logout") && !s.busy;
    let t = settings_text(s.language, "logout.button", "Log Out", "Выйти");
    let tone = if enabled {
        Tone::Danger
    } else {
        Tone::Secondary
    };
    l.glyph(
        Rect::new(r.x + p(14), r.y, p(20), r.h),
        Icon::LogOut,
        16,
        tone,
    );
    l.text(
        Rect::new(r.x + p(47), r.y, (r.w - p(60)).max(0), r.h),
        t,
        Type::Label,
        tone,
    );
    l.target(enabled.then_some(SettingsHit::LogoutConfirm), r, t);
}

struct Flow<'a, P: Fn(i32) -> i32 + Copy> {
    items: &'a mut Layer,
    p: P,
    x: i32,
    w: i32,
    y: i32,
    s: &'a Snapshot,
    c: PanelCaps,
}
impl<P: Fn(i32) -> i32 + Copy> Flow<'_, P> {
    fn r(&self, x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect::new(self.x + x, self.y + y, w.max(0), h.max(0))
    }
    fn section(&mut self, section: Section) {
        let p = self.p;
        let lang = self.s.language;
        let title = section_label(section, lang);
        self.items
            .text(self.r(0, 0, self.w, p(28)), title, Type::Title, Tone::Text);
        self.items.wrap(
            self.r(0, p(32), self.w, p(38)),
            description(section, lang),
            Type::Body,
            Tone::Secondary,
        );
        self.y += p(if self.w < p(440) { 88 } else { 78 });
        match section {
            Section::Appearance => self.themes(),
            Section::Language => self.languages(),
            _ => {
                if section == Section::Account {
                    self.account_status();
                }
                if section == Section::About {
                    self.identity();
                }
                if section == Section::Storage {
                    self.usage();
                }
                let list = rows(section);
                let mut from = 0;
                while from < list.len() {
                    let mut end = from + 1;
                    while end < list.len() && list[end].group == list[from].group {
                        end += 1;
                    }
                    let visible: Vec<_> = list[from..end]
                        .iter()
                        .filter(|row| {
                            if row.availability == Availability::OtherPlatform {
                                return false;
                            }
                            !(matches!(section, Section::Storage) && row.key == "storage_usage"
                                || matches!(section, Section::About) && row.key == "app_version")
                        })
                        .collect();
                    if !visible.is_empty() {
                        self.group(section, list[from].group, &visible);
                    }
                    from = end;
                }
                match section {
                    Section::Backup=>self.notice(lang.text("The native build does not run device backups or remove any source files.","Нативная сборка не запускает резервное копирование устройства и не удаляет исходные файлы.")),
                    Section::Security=>self.notice(lang.text("This screen does not enable an app lock or shield the window unless the operating-system integration is available.","Этот экран не включает блокировку и не скрывает содержимое окна без работающей интеграции с Windows.")),
                    Section::Network=>self.notice(lang.text("The native Telegram connection does not use these proxy controls yet. No network settings are changed here.","Нативное подключение Telegram пока не использует эти настройки прокси. Сетевые параметры здесь не изменяются.")),
                    _=>{}
                }
            }
        }
    }
    fn notice(&mut self, s: &str) {
        let p = self.p;
        let h = p(if self.w < p(450) { 76 } else { 60 });
        self.items.shape(
            self.r(0, 0, self.w, h),
            p(16),
            Tone::Muted,
            Some(Tone::Border),
        );
        self.items.glyph(
            self.r(p(12), p(12), p(22), p(22)),
            Icon::Info,
            17,
            Tone::Primary,
        );
        self.items.wrap(
            self.r(p(42), p(12), self.w - p(56), h - p(23)),
            s,
            Type::Small,
            Tone::Secondary,
        );
        self.y += h + p(20);
    }
    fn account_status(&mut self) {
        let lang = self.s.language;
        let logged = self.s.mode.is_telegram() && self.s.auth == Auth::Ready;
        let pending = self.s.mode.is_telegram()
            && matches!(self.s.auth, Auth::Starting | Auth::Code | Auth::Password);
        let (label, desc) = if logged {
            (
                lang.text("Active session", "Активная сессия"),
                lang.text(
                    "Connected through the native Telegram client.",
                    "Подключено через нативный клиент Telegram.",
                ),
            )
        } else if pending {
            (
                lang.text("Connecting…", "Подключение…"),
                lang.text(
                    "Telegram has not confirmed the session yet.",
                    "Telegram ещё не подтвердил сессию.",
                ),
            )
        } else {
            (
                lang.text("Not connected", "Не подключено"),
                lang.text(
                    "No signed-in Telegram account is active in this window.",
                    "В этом окне нет активного аккаунта Telegram.",
                ),
            )
        };
        self.hero(Icon::Smartphone, label, desc);
    }
    fn identity(&mut self) {
        let lang = self.s.language;
        let version = env!("CARGO_PKG_VERSION");
        self.hero(
            Icon::Cloud,
            "RE-TeleDrive",
            &format!(
                "{} · v{version}",
                lang.text("Native Windows client", "Нативный клиент Windows")
            ),
        );
    }
    fn usage(&mut self) {
        let lang = self.s.language;
        if !self.s.catalog_loaded {
            self.hero(
                Icon::HardDrive,
                lang.text("Storage usage", "Использование хранилища"),
                lang.text("The catalog is not ready yet.", "Каталог ещё не загружен."),
            );
            return;
        }
        let total = self
            .c
            .storage_stats
            .map(|stats| stats.total_bytes)
            .unwrap_or(self.s.usage_bytes);
        self.hero(
            Icon::HardDrive,
            &format_usage(total, lang),
            lang.text(
                "Total size recorded by the current catalog",
                "Общий размер, указанный в текущем каталоге",
            ),
        );
        if let Some(stats) = self.c.storage_stats {
            let p = self.p;
            let h = p(65);
            let gap = p(10);
            let w = grid_columns(self.w, 3, gap);
            for (i, (label, n)) in [
                (lang.text("Files", "Файлы"), stats.file_count),
                (lang.text("Folders", "Папки"), stats.folder_count),
                (lang.text("Trash", "Корзина"), stats.trashed_count),
            ]
            .into_iter()
            .enumerate()
            {
                let x = i as i32 * (w + gap);
                self.items
                    .shape(self.r(x, 0, w, h), p(12), Tone::Muted, Some(Tone::Border));
                self.items.center(
                    self.r(x + p(5), p(8), w - p(10), p(20)),
                    n.to_string(),
                    Type::Header,
                    Tone::Text,
                );
                self.items.center(
                    self.r(x + p(5), p(32), w - p(10), p(20)),
                    label,
                    Type::Small,
                    Tone::Secondary,
                );
            }
            self.y += h + p(20);
        }
    }
    fn hero(&mut self, i: Icon, title: &str, caption: &str) {
        let p = self.p;
        let h = p(82);
        self.items.shape(
            self.r(0, 0, self.w, h),
            p(16),
            Tone::Surface,
            Some(Tone::Border),
        );
        self.items.shape(
            self.r(p(20), p(17), p(44), p(44)),
            p(12),
            Tone::Active,
            None,
        );
        self.items
            .glyph(self.r(p(20), p(17), p(44), p(44)), i, 22, Tone::OnActive);
        self.items.text(
            self.r(p(80), p(14), self.w - p(96), p(25)),
            title,
            Type::Header,
            Tone::Text,
        );
        self.items.wrap(
            self.r(p(80), p(42), self.w - p(96), p(34)),
            caption,
            Type::Small,
            Tone::Secondary,
        );
        self.y += h + p(20);
    }
    fn begin_card(&mut self, title: &str, detail: &str, h: i32) {
        let p = self.p;
        self.items.shape(
            self.r(0, 0, self.w, h),
            p(16),
            Tone::Surface,
            Some(Tone::Border),
        );
        self.items.text(
            self.r(p(24), p(13), self.w - p(48), p(24)),
            title,
            Type::Label,
            Tone::Text,
        );
        if !detail.is_empty() {
            self.items.wrap(
                self.r(p(24), p(40), self.w - p(48), p(42)),
                detail,
                Type::Small,
                Tone::Secondary,
            );
        }
    }
    fn choice_caps(&self) -> bool {
        self.c.preferences && self.s.permits("set_setting") && !self.s.busy
    }
    fn themes(&mut self) {
        let p = self.p;
        let lang = self.s.language;
        let title = settings_text(
            lang,
            "appearance.themeMode.title",
            "Theme mode",
            "Режим оформления",
        );
        let detail = settings_text(
            lang,
            "appearance.themeMode.description",
            "Choose how TeleDrive looks on this device.",
            "Выберите оформление TeleDrive на этом устройстве.",
        );
        let n = if self.w >= p(630) { 3 } else { 1 };
        let tiles = [
            (
                Theme::Light,
                Icon::Sun,
                "Light",
                "Светлая",
                "A bright workspace.",
                "Светлое рабочее пространство.",
            ),
            (
                Theme::Dark,
                Icon::Moon,
                "Dark",
                "Тёмная",
                "A darker workspace for low light.",
                "Тёмное оформление для слабого освещения.",
            ),
            (
                Theme::System,
                Icon::Laptop,
                "System",
                "Системная",
                "Match your Windows preference.",
                "Как в настройках Windows.",
            ),
        ];
        let columns = grid_columns(self.w - p(48), n, p(14));
        let tile_h = p(152);
        let total = p(87) + tiles.len().div_ceil(n) as i32 * (tile_h + p(13)) + p(11);
        self.begin_card(title, detail, total);
        let allow = self.choice_caps();
        for (i, (theme, ic, en, ru, eden, edru)) in tiles.into_iter().enumerate() {
            let x = p(24) + i.rem_euclid(n) as i32 * (columns + p(14));
            let y = p(80) + (i / n) as i32 * (tile_h + p(13));
            let r = self.r(x, y, columns, tile_h);
            let chosen = self.s.theme == theme;
            self.items.shape(
                r,
                p(12),
                if chosen { Tone::Active } else { Tone::Muted },
                Some(if chosen { Tone::Primary } else { Tone::Border }),
            );
            self.items
                .items
                .push(Item::Swatch(r.inset(p(12), p(12)).with_h(p(61)), theme));
            let key = match theme {
                Theme::Light => "light",
                Theme::Dark => "dark",
                Theme::System => "system",
            };
            let label = settings_text(lang, &format!("appearance.themes.{key}.label"), en, ru);
            self.items.glyph(
                self.r(x + p(12), y + p(80), p(20), p(24)),
                ic,
                17,
                if chosen {
                    Tone::OnActive
                } else {
                    Tone::Secondary
                },
            );
            self.items.text(
                self.r(x + p(39), y + p(80), columns - p(76), p(24)),
                label,
                Type::Label,
                if chosen { Tone::OnActive } else { Tone::Text },
            );
            check_radio(
                self.items,
                self.r(x + columns - p(30), y + p(84), p(16), p(16)),
                chosen,
                p,
            );
            self.items.wrap(
                self.r(x + p(12), y + p(110), columns - p(24), p(35)),
                settings_text(
                    lang,
                    &format!("appearance.themes.{key}.description"),
                    eden,
                    edru,
                ),
                Type::Small,
                if chosen {
                    Tone::OnActive
                } else {
                    Tone::Secondary
                },
            );
            self.items
                .target(allow.then_some(SettingsHit::SetTheme(theme)), r, label);
        }
        self.y += total + p(22);
        self.notice(lang.text("System follows the Windows light or dark theme. High Contrast takes priority when enabled.","Системный режим следует теме Windows. Если включена высокая контрастность, она имеет приоритет."));
    }
    fn languages(&mut self) {
        let p = self.p;
        let lang = self.s.language;
        let title = settings_text(
            lang,
            "language.activeLanguage",
            "Active Language",
            "Текущий язык",
        );
        let detail = settings_text(
            lang,
            "language.cardDescription",
            "Select the language used in menus and settings.",
            "Выберите язык меню и настроек.",
        );
        let all = LANGUAGES;
        let n = if self.w >= p(620) {
            3
        } else if self.w >= p(390) {
            2
        } else {
            1
        };
        let gap = p(13);
        let columns = grid_columns(self.w - p(48), n, gap);
        let tile_h = p(52);
        let h = p(86) + (all.len().div_ceil(n) as i32) * (tile_h + gap) + p(10);
        self.begin_card(title, detail, h);
        let allow = self.choice_caps();
        for (i, choice) in all.iter().enumerate() {
            let label = Language::from_wire(choice.value).endonym();
            let x = p(24) + (i % n) as i32 * (columns + gap);
            let y = p(80) + (i / n) as i32 * (tile_h + gap);
            let r = self.r(x, y, columns, tile_h);
            let chosen = choice.value == lang.as_str();
            let enabled = allow && choice.supported;
            self.items.shape(
                r,
                p(12),
                if chosen { Tone::Active } else { Tone::Muted },
                Some(if chosen { Tone::Primary } else { Tone::Border }),
            );
            self.items.glyph(
                self.r(x + p(10), y, p(23), tile_h),
                Icon::Languages,
                15,
                if chosen {
                    Tone::OnActive
                } else {
                    Tone::Secondary
                },
            );
            self.items.text(
                self.r(x + p(40), y, columns - p(70), tile_h),
                label,
                Type::Small,
                if chosen {
                    Tone::OnActive
                } else if enabled {
                    Tone::Text
                } else {
                    Tone::Secondary
                },
            );
            if choice.supported {
                check_radio(
                    self.items,
                    self.r(x + columns - p(27), y + p(18), p(16), p(16)),
                    chosen,
                    p,
                );
            }
            self.items.target(
                enabled.then_some(SettingsHit::SetLanguage(choice.value)),
                r,
                label,
            );
        }
        self.y += h + p(20);
        self.notice(lang.text(
            "Your language choice is saved for future sessions.",
            "Выбранный язык сохраняется между запусками.",
        ));
    }
    fn confirmed_channel(&self) -> Option<i64> {
        self.c.channel_id.filter(|id| {
            *id != 0
                && self.s.mode.is_telegram()
                && self.s.auth == Auth::Ready
                && self.s.catalog_loaded
        })
    }
    fn platform_toggle(&self, key: &str) -> Option<(bool, Option<SettingsHit>)> {
        let ready = self.s.ready && !self.s.busy;
        let (current, make, dependent): (bool, fn(bool) -> SettingsHit, bool) = match key {
            "launch_at_login" => (self.c.auto_start?, SettingsHit::SetAutostart, true),
            "start_minimized_tray" => (
                self.c.start_minimized?,
                SettingsHit::SetStartMinimized,
                true,
            ),
            "notifications_enabled" => (
                self.c.notifications_enabled?,
                SettingsHit::SetNotificationsEnabled,
                true,
            ),
            "notifications_background" => (
                self.c.notifications_background_only?,
                SettingsHit::SetNotificationsBackgroundOnly,
                self.c.notifications_enabled == Some(true),
            ),
            _ => return None,
        };
        Some((current, (ready && dependent).then(|| make(!current))))
    }
    fn paint_toggle(&mut self, dest: Rect, title: &str, current: bool, hit: Option<SettingsHit>) {
        let p = self.p;
        let lang = self.s.language;
        let track_w = p(42).min(dest.w);
        let track_h = p(23).min(dest.h);
        let track = Rect::new(
            right(dest) - track_w,
            dest.y + (dest.h - track_h) / 2,
            track_w,
            track_h,
        );
        let available = hit.is_some();
        self.items.shape(
            track,
            p(12),
            if current && available {
                Tone::Primary
            } else {
                Tone::Muted
            },
            Some(Tone::Border),
        );
        let pad = p(3).min(track_h / 2);
        let dial = (track_h - 2 * pad).min(track_w - 2 * pad).max(0);
        let left = if current {
            right(track) - pad - dial
        } else {
            track.x + pad
        };
        self.items.shape(
            Rect::new(left, track.y + pad, dial, dial),
            dial / 2,
            if current && available {
                Tone::OnPrimary
            } else if available {
                Tone::Secondary
            } else {
                Tone::Surface
            },
            (!available).then_some(Tone::Border),
        );
        let label = if current {
            lang.text("On", "Вкл.")
        } else {
            lang.text("Off", "Выкл.")
        };
        self.items.center(
            Rect::new(dest.x, dest.y, (dest.w - track_w - p(8)).max(0), dest.h),
            label,
            Type::Small,
            if available {
                Tone::Text
            } else {
                Tone::Secondary
            },
        );
        self.items.target(hit, dest, format!("{title}: {label}"));
    }
    fn action(&self, key: &str) -> Option<SettingsHit> {
        if self.s.busy {
            return None;
        }
        match key {
            "notification_test" if self.c.notification_test && self.s.ready => {
                Some(SettingsHit::TestNotification)
            }
            "copy_channel" if self.c.copy_channel => {
                self.confirmed_channel().map(SettingsHit::CopyChannelId)
            }
            "sync_now"
                if self.c.sync_now && self.s.mode.is_telegram() && self.s.permits("sync") =>
            {
                Some(SettingsHit::SyncNow)
            }
            "telegram_signin"
                if self.c.connect
                    && self.s.mode.is_telegram()
                    && matches!(self.s.auth, Auth::Phone | Auth::Unavailable) =>
            {
                Some(SettingsHit::TelegramSignIn)
            }
            "telegram_logout"
                if self.c.sign_out && self.s.mode.is_telegram() && self.s.permits("logout") =>
            {
                Some(SettingsHit::LogoutConfirm)
            }
            "view_backups" | "backup_view" | "show_backups"
                if self.c.show_backups && self.s.catalog_loaded =>
            {
                Some(SettingsHit::ShowBackups)
            }
            _ if self.c.visit_source && link_for(key).is_some() => {
                Some(SettingsHit::OpenLink(link_for(key)?))
            }
            _ => None,
        }
    }
    fn group(&mut self, section: Section, key: &str, list: &[&SettingRow]) {
        let p = self.p;
        let lang = self.s.language;
        let total = p(56) + list.iter().map(|x| self.row_h(x)).sum::<i32>() + p(10);
        self.begin_card(group_heading(section, key, lang), "", total);
        let mut y = p(51);
        for (index, row) in list.iter().enumerate() {
            let h = self.row_h(row);
            if index > 0 {
                self.items.shape(
                    self.r(p(20), y, self.w - p(40), p(1)),
                    0,
                    Tone::Border,
                    None,
                );
            }
            let title = row.title.get(lang);
            let current = if row.key == "active_channel" {
                self.confirmed_channel().map(|id| {
                    format!(
                        "{}: {id}",
                        lang.text("Telegram channel ID", "ID канала Telegram")
                    )
                })
            } else if row.key == "account_status" {
                Some(
                    match self.s.mode {
                        crate::state::Mode::Offline => {
                            lang.text("Offline profile", "Офлайн-профиль")
                        }
                        crate::state::Mode::TelegramReadOnly => {
                            lang.text("Telegram · Read-only", "Telegram · Только чтение")
                        }
                        crate::state::Mode::TelegramWritable => {
                            lang.text("Telegram · Writable", "Telegram · Запись разрешена")
                        }
                    }
                    .to_string(),
                )
            } else {
                None
            };
            let desc = current
                .as_deref()
                .unwrap_or_else(|| row.description.get(lang));
            let choice = matches!(&row.kind, SettingKind::Choice(_));
            let info = matches!(&row.kind, SettingKind::Information);
            let right_w = p(if self.w < p(400) { 95 } else { 132 });
            let right_pad = if choice || info { 0 } else { right_w + p(10) };
            self.items.text(
                self.r(p(24), y + p(9), self.w - p(48) - right_pad, p(22)),
                title,
                Type::Label,
                Tone::Text,
            );
            self.items.wrap(
                self.r(
                    p(24),
                    y + p(32),
                    self.w - p(48) - right_pad,
                    p(if self.w < p(420) { 53 } else { 40 }),
                ),
                desc,
                Type::Small,
                Tone::Secondary,
            );
            match &row.kind {
                SettingKind::Choice(choices) => {
                    let n = (self.w / p(125).max(1)).clamp(1, 5) as usize;
                    let gap = p(8);
                    let w = grid_columns(self.w - p(48), n, gap);
                    let run = self.c.change_sync
                        && self.c.sync_interval_ms.is_some()
                        && self.s.mode.is_telegram()
                        && self.s.permits("sync")
                        && !self.s.busy
                        && row.key == "syncIntervalMs";
                    for (i, ch) in choices.iter().enumerate() {
                        let dest = self.r(
                            p(24) + (i % n) as i32 * (w + gap),
                            y + p(if self.w < p(420) { 91 } else { 76 }) + (i / n) as i32 * p(43),
                            w,
                            p(34),
                        );
                        let value = ch.value.parse::<u32>().ok();
                        let selected = run && ch.supported && value == self.c.sync_interval_ms;
                        let hit = if run && ch.supported {
                            value.and_then(|v| {
                                matches!(v, 0 | 15000 | 30000 | 60000 | 300000)
                                    .then_some(SettingsHit::SetSyncInterval(v))
                            })
                        } else {
                            None
                        };
                        self.items.shape(
                            dest,
                            p(9),
                            if selected { Tone::Active } else { Tone::Muted },
                            Some(if selected {
                                Tone::Primary
                            } else {
                                Tone::Border
                            }),
                        );
                        self.items.center(
                            dest.inset(p(6), 0),
                            ch.title.get(lang),
                            Type::Small,
                            if selected {
                                Tone::OnActive
                            } else if hit.is_some() {
                                Tone::Text
                            } else {
                                Tone::Secondary
                            },
                        );
                        self.items.target(hit, dest, ch.title.get(lang));
                    }
                    if !run {
                        self.items.text(
                            self.r(p(24), y + h - p(24), self.w - p(48), p(20)),
                            lang.text("Not available in this build", "Недоступно в этой сборке"),
                            Type::Small,
                            Tone::Secondary,
                        );
                    }
                }
                SettingKind::Action | SettingKind::Toggle => {
                    let dest = self.r(self.w - p(24) - right_w, y + p(16), right_w, p(30));
                    if let Some((current, next)) = self.platform_toggle(row.key) {
                        self.paint_toggle(dest, title, current, next);
                        y += h;
                        continue;
                    }
                    let hit = self.action(row.key);
                    let label = match hit {
                        Some(SettingsHit::TelegramSignIn) => lang.text("Connect", "Подключить"),
                        Some(SettingsHit::SyncNow) => lang.text("Sync now", "Синхр."),
                        Some(SettingsHit::ShowBackups) => lang.text("View backups", "Показать"),
                        Some(SettingsHit::LogoutConfirm) => lang.text("Log Out", "Выйти"),
                        Some(SettingsHit::CopyChannelId(_)) => lang.text("Copy", "Копировать"),
                        Some(SettingsHit::TestNotification) => lang.text("Send test", "Проверить"),
                        Some(SettingsHit::OpenLink(_)) => lang.text("Open", "Открыть"),
                        _ => lang.text("Unavailable", "Недоступно"),
                    };
                    self.items.shape(
                        dest,
                        p(15),
                        if hit.is_some() {
                            Tone::Active
                        } else {
                            Tone::Muted
                        },
                        Some(Tone::Border),
                    );
                    self.items.center(
                        dest.inset(p(3), 0),
                        label,
                        Type::Small,
                        if hit.is_some() {
                            Tone::OnActive
                        } else {
                            Tone::Secondary
                        },
                    );
                    self.items.target(hit, dest, title);
                }
                SettingKind::Information => {}
            }
            y += h;
        }
        self.y += total + p(20);
    }
    fn row_h(&self, row: &SettingRow) -> i32 {
        let p = self.p;
        if let SettingKind::Choice(choices) = &row.kind {
            let n = (self.w / p(125).max(1)).clamp(1, 5) as usize;
            p(if self.w < p(420) { 91 } else { 76 })
                + choices.len().div_ceil(n) as i32 * p(43)
                + p(28)
        } else {
            p(if self.w < p(420) { 92 } else { 75 })
        }
    }
}
trait RectHeight {
    fn with_h(self, h: i32) -> Self;
}
impl RectHeight for Rect {
    fn with_h(self, h: i32) -> Self {
        Rect::new(self.x, self.y, self.w, h)
    }
}
fn grid_columns(width: i32, n: usize, gap: i32) -> i32 {
    (width - gap * (n.saturating_sub(1) as i32)).max(0) / (n.max(1) as i32)
}
fn check_radio(l: &mut Layer, r: Rect, yes: bool, p: impl Fn(i32) -> i32) {
    l.shape(
        r,
        p(8),
        if yes { Tone::Primary } else { Tone::Surface },
        Some(if yes { Tone::Primary } else { Tone::Border }),
    );
    if yes {
        l.glyph(r, Icon::Check, 10, Tone::OnPrimary);
    }
}
fn format_usage(n: u64, lang: Language) -> String {
    let suffix = if lang == Language::Russian {
        ["Б", "КиБ", "МиБ", "ГиБ", "ТиБ", "ПиБ", "ЭиБ"]
    } else {
        ["B", "KiB", "MiB", "GiB", "TiB", "PiB", "EiB"]
    };
    if n < 1024 {
        return format!("{n} {}", suffix[0]);
    }
    let mut size = n as f64;
    let mut i = 0;
    while size >= 1024.0 && i + 1 < suffix.len() {
        size /= 1024.0;
        i += 1;
    }
    format!("{size:.1} {}", suffix[i])
}
fn settings_text(l: Language, key: &str, en: &'static str, ru: &'static str) -> &'static str {
    l.settings_key(key).unwrap_or_else(|| l.text(en, ru))
}
fn section_label(s: Section, l: Language) -> &'static str {
    l.settings_key(&format!("nav.{}", s.key()))
        .unwrap_or_else(|| s.label(l))
}
fn description(s: Section, l: Language) -> &'static str {
    if let Some(t) = l.settings_key(&format!("{}.description", s.key())) {
        if !t.contains('<') && !t.contains("{{") {
            return t;
        }
    }
    match s {
        Section::Account => l.text(
            "Manage your connected Telegram credentials and cloud storage channel.",
            "Управление аккаунтом Telegram и каналом облачного хранилища.",
        ),
        Section::Backup => l.text(
            "Choose folders on this computer to mirror to your private Telegram storage channel.",
            "Выберите папки для копирования в личный канал Telegram.",
        ),
        Section::Security => l.text(
            "Protect TeleDrive on this device when you step away.",
            "Настройки защиты TeleDrive на этом устройстве.",
        ),
        Section::General => l.text(
            "Manage how TeleDrive starts and when Windows sends notifications.",
            "Настройки запуска и уведомлений TeleDrive в Windows.",
        ),
        Section::Network => l.text(
            "Manage network connections and proxy settings for Telegram.",
            "Настройки подключения и прокси для Telegram.",
        ),
        Section::Appearance => l.text(
            "Customize the appearance of TeleDrive on this device.",
            "Измените внешний вид TeleDrive на этом устройстве.",
        ),
        Section::Language => l.text(
            "Choose the language used across the TeleDrive interface, menus, and notifications.",
            "Выберите язык интерфейса TeleDrive, меню и уведомлений.",
        ),
        Section::Storage => l.text(
            "View storage usage and manage how your data is synchronized.",
            "Просмотр использования хранилища и настройка синхронизации.",
        ),
        Section::About => l.text(
            "Version, project information, and resources.",
            "Версия, сведения о проекте и ссылки.",
        ),
    }
}
fn group_heading(s: Section, key: &str, l: Language) -> &'static str {
    match (s, key) {
        (Section::Account, "session") => l.text("Signed-In Accounts", "Подключённые аккаунты"),
        (Section::Account, "channel") => {
            l.text("Active Storage Channel", "Активный канал хранилища")
        }
        (Section::Backup, "sources") => l.text("Source folders", "Исходные папки"),
        (Section::Backup, "schedule") => {
            l.text("Backup cadence", "Расписание резервного копирования")
        }
        (Section::Backup, "operations") => {
            l.text("Backup status and actions", "Состояние и действия")
        }
        (Section::Backup, "maintenance") => l.text("Maintenance", "Обслуживание"),
        (Section::Security, "authentication") => l.text("Unlock Method", "Способ разблокировки"),
        (Section::Security, "locking") => l.text("Locking Cadence", "Настройки блокировки"),
        (Section::General, "startup") => {
            l.text("Startup & System Tray", "Запуск и область уведомлений")
        }
        (Section::General, "notifications") => {
            l.text("System Notifications", "Системные уведомления")
        }
        (Section::Network, "transport") => l.text("Connection", "Подключение"),
        (Section::Network, "proxy") => l.text("Proxy profiles", "Профили прокси"),
        (Section::Storage, "usage") => l.text("Storage overview", "Обзор хранилища"),
        (Section::Storage, "sync") => {
            l.text("Multi-Device Sync Frequency", "Частота синхронизации")
        }
        (Section::Storage, "channel") => {
            l.text("Telegram Storage Channel", "Канал хранилища Telegram")
        }
        (Section::About, "identity") => l.text("About this build", "О сборке"),
        (Section::About, "resources") => l.text("Project resources", "Ресурсы проекта"),
        (Section::About, "updates") => l.text("Updates", "Обновления"),
        _ => s.label(l),
    }
}

#[cfg(windows)]
struct Fonts([HFONT; 5]);
#[cfg(windows)]
impl Fonts {
    fn new(dpi: u32) -> Self {
        Self([
            font(dpi, 18, 600),
            font(dpi, 20, 600),
            font(dpi, 14, 600),
            font(dpi, 14, 400),
            font(dpi, 12, 400),
        ])
    }
    fn get(&self, t: Type) -> HFONT {
        self.0[t as usize]
    }
}
#[cfg(windows)]
impl Drop for Fonts {
    fn drop(&mut self) {
        for f in self.0 {
            if !f.is_null() {
                unsafe { DeleteObject(f) };
            }
        }
    }
}
/// Paint the already-computed layout in a valid native WM_PAINT device context.
/// The optional target is a host-managed, visible keyboard focus ring.
#[cfg(windows)]
pub unsafe fn draw(
    dc: HDC,
    l: &SettingsLayout,
    _s: &Snapshot,
    palette: Palette,
    focused: Option<SettingsHit>,
) {
    if dc.is_null() {
        return;
    }
    let fonts = Fonts::new(l.dpi);
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return;
    }
    unsafe {
        let client = l.client;
        if client.w <= 0
            || client.h <= 0
            || IntersectClipRect(dc, client.x, client.y, right(client), bottom(client)) <= 1
        {
            RestoreDC(dc, saved);
            return;
        }
        SetBkMode(dc, TRANSPARENT as i32);
        draw_items(dc, &l.static_items, l.dpi, palette, &fonts);
        let clip = SaveDC(dc);
        if clip != 0 {
            let v = l.viewport;
            if v.w > 0 && v.h > 0 && IntersectClipRect(dc, v.x, v.y, right(v), bottom(v)) > 1 {
                draw_items(dc, &l.body_items, l.dpi, palette, &fonts);
            }
            RestoreDC(dc, clip);
        }
        if let Some(t) = l.targets.iter().find(|t| Some(t.hit) == focused) {
            let r = t.rect.inset(px(l.dpi, 2), px(l.dpi, 2));
            let r = r.win();
            DrawFocusRect(dc, &r);
        }
        RestoreDC(dc, saved);
    }
}
#[cfg(windows)]
unsafe fn draw_items(dc: HDC, items: &[Item], dpi: u32, p: Palette, f: &Fonts) {
    for i in items {
        unsafe {
            match i {
                Item::Surface(r, round, fill, stroke) => {
                    shape(dc, *r, *round, fill.get(p), stroke.map(|s| s.get(p)))
                }
                Item::Text(r, label, ty, tone, wrap, center) => {
                    if r.w <= 0 || r.h <= 0 {
                        continue;
                    }
                    let old = SelectObject(dc, f.get(*ty));
                    SetTextColor(dc, tone.get(p));
                    let mut rect = r.win();
                    let mut b = wide(label);
                    let fmt = DT_NOPREFIX
                        | if *wrap {
                            DT_WORDBREAK | DT_EDITCONTROL
                        } else {
                            DT_SINGLELINE | DT_END_ELLIPSIS | DT_VCENTER
                        }
                        | if *center { DT_CENTER } else { 0 };
                    DrawTextW(dc, b.as_mut_ptr(), (b.len() - 1) as i32, &mut rect, fmt);
                    if !old.is_null() {
                        SelectObject(dc, old);
                    }
                }
                Item::Glyph(r, ico, n, c) => {
                    crate::icons::draw(dc, *ico, r.win(), *n, dpi, c.get(p))
                }
                Item::Swatch(r, t) => swatch(dc, *r, *t, dpi),
            }
        }
    }
}
#[cfg(windows)]
unsafe fn shape(dc: HDC, r: Rect, radius: i32, background: u32, stroke: Option<u32>) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    unsafe {
        if radius == 0 && stroke.is_none() {
            // Clear every pixel of an opaque client/card fill, including the
            // final row and column. GDI Rectangle has different edge rules.
            let brush = CreateSolidBrush(background);
            if !brush.is_null() {
                FillRect(dc, &r.win(), brush);
                DeleteObject(brush);
            }
            return;
        }
        let b = SelectObject(dc, GetStockObject(DC_BRUSH));
        let pen = SelectObject(
            dc,
            GetStockObject(if stroke.is_some() { DC_PEN } else { NULL_PEN }),
        );
        SetDCBrushColor(dc, background);
        if let Some(c) = stroke {
            SetDCPenColor(dc, c);
        }
        if radius == 0 {
            Rectangle(dc, r.x, r.y, right(r), bottom(r));
        } else {
            let d = (radius * 2).min(r.w).min(r.h);
            RoundRect(dc, r.x, r.y, right(r), bottom(r), d, d);
        }
        if !pen.is_null() {
            SelectObject(dc, pen);
        }
        if !b.is_null() {
            SelectObject(dc, b);
        }
    }
}
#[cfg(windows)]
unsafe fn swatch(dc: HDC, r: Rect, t: Theme, dpi: u32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let px = |n| px(dpi, n);
    let one = |r: Rect, dark: bool| unsafe {
        let p = Palette::standard(dark);
        shape(dc, r, px(7), p.surface, Some(p.border));
        let inner = r.inset(px(5), px(5));
        let side = inner.w / 4;
        shape(
            dc,
            Rect::new(inner.x, inner.y, side, inner.h),
            px(3),
            p.muted,
            None,
        );
        shape(
            dc,
            Rect::new(
                inner.x + px(3),
                inner.y + px(5),
                (side - px(6)).max(0),
                px(5),
            ),
            px(2),
            p.primary,
            None,
        );
        shape(
            dc,
            Rect::new(
                inner.x + px(3),
                inner.y + px(15),
                (side - px(6)).max(0) / 2,
                px(3),
            ),
            px(1),
            p.border,
            None,
        );
        let x = inner.x + side + px(5);
        let w = (right(inner) - x).max(0);
        shape(
            dc,
            Rect::new(x, inner.y, w, inner.h),
            px(4),
            p.background,
            None,
        );
        shape(
            dc,
            Rect::new(x + px(5), inner.y + px(6), w / 3, px(4)),
            px(2),
            p.border,
            None,
        );
        let w = (w - px(14)).max(0) / 2;
        for i in 0..2 {
            shape(
                dc,
                Rect::new(
                    x + px(5) + i * (w + px(4)),
                    bottom(inner) - px(18),
                    w,
                    px(13),
                ),
                px(3),
                p.secondary,
                None,
            );
        }
    };
    if t == Theme::System {
        let w = r.w / 2;
        one(Rect::new(r.x, r.y, w, r.h), false);
        one(Rect::new(r.x + w, r.y, r.w - w, r.h), true);
    } else {
        one(r, t == Theme::Dark);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Mode;
    fn snapshot() -> Snapshot {
        let mut s = Snapshot::starting(Mode::Offline);
        s.ready = true;
        s.busy = false;
        s.catalog_loaded = true;
        s.auth = Auth::Ready;
        s.capabilities.settings = true;
        s
    }
    #[test]
    fn settings_caps_prevent_inert_controls_becoming_clickable() {
        let s = snapshot();
        let client = Rect::new(0, 0, 1090, 710);
        let plain =
            SettingsLayout::new(client, 96, Section::Appearance, 0, &s, PanelCaps::default());
        assert!(
            !plain
                .targets()
                .iter()
                .any(|t| matches!(t.hit, SettingsHit::SetTheme(_)))
        );
        let live = SettingsLayout::new(
            client,
            96,
            Section::Appearance,
            0,
            &s,
            PanelCaps {
                preferences: true,
                ..Default::default()
            },
        );
        for t in live
            .targets()
            .iter()
            .filter(|t| matches!(t.hit, SettingsHit::SetTheme(_)))
        {
            assert_eq!(
                live.hit(t.rect.x + t.rect.w / 2, t.rect.y + t.rect.h / 2),
                Some(t.hit)
            );
        }
        assert_eq!(
            live.targets()
                .iter()
                .filter(|t| matches!(t.hit, SettingsHit::SetTheme(_)))
                .count(),
            3
        );
        let prefs = SettingsLayout::new(
            client,
            96,
            Section::Language,
            0,
            &s,
            PanelCaps {
                preferences: true,
                ..Default::default()
            },
        );
        assert!(
            prefs
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::SetLanguage("ru"))
        );
        assert_eq!(
            prefs
                .targets()
                .iter()
                .filter(|t| matches!(t.hit, SettingsHit::SetLanguage(_)))
                .count(),
            11
        );
    }
    #[test]
    fn small_scrolled_layout_keeps_invalid_clicks_disabled() {
        let s = snapshot();
        let c = PanelCaps {
            network: false,
            preferences: true,
            ..Default::default()
        };
        let client = Rect::new(12, 7, 490, 320);
        let distant = SettingsLayout::new(client, 96, Section::Appearance, i32::MAX, &s, c);
        assert_eq!(distant.max_scroll, distant.scroll);
        assert!(distant.max_scroll > 0 && distant.compact);
        for t in distant.targets() {
            assert!(intersection(client, t.rect) == Some(t.rect));
        }
        assert_eq!(distant.hit(0, 0), None);
        let menu = SettingsLayout::new(
            client,
            96,
            Section::Network,
            0,
            &s,
            PanelCaps {
                compact_menu: true,
                ..c
            },
        );
        assert_eq!(menu.section, Section::Account);
        assert!(
            !menu
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::Navigate(Section::Network))
        );
    }
    #[test]
    fn writable_preferences_never_imply_a_live_backup_or_logout() {
        let s = snapshot();
        let layout = SettingsLayout::new(
            Rect::new(0, 0, 1000, 700),
            96,
            Section::Account,
            0,
            &s,
            PanelCaps {
                sign_out: true,
                connect: true,
                sync_now: true,
                change_sync: true,
                sync_interval_ms: Some(15000),
                ..Default::default()
            },
        );
        assert!(!layout.targets().iter().any(|t| matches!(
            t.hit,
            SettingsHit::TelegramSignIn
                | SettingsHit::LogoutConfirm
                | SettingsHit::SetSyncInterval(_)
                | SettingsHit::SyncNow
        )));
    }
    #[test]
    fn platform_settings_show_real_values_and_only_enable_background_with_notifier() {
        let s = snapshot();
        let rect = Rect::new(0, 0, 1100, 900);
        let c = PanelCaps {
            auto_start: Some(false),
            start_minimized: Some(true),
            notifications_enabled: Some(false),
            notifications_background_only: Some(false),
            notification_test: true,
            ..Default::default()
        };
        let l = SettingsLayout::new(rect, 96, Section::General, 0, &s, c);
        assert!(
            l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::SetAutostart(true))
        );
        assert!(
            l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::SetStartMinimized(false))
        );
        assert!(
            l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::SetNotificationsEnabled(true))
        );
        assert!(
            l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::TestNotification)
        );
        assert!(
            !l.targets()
                .iter()
                .any(|t| matches!(t.hit, SettingsHit::SetNotificationsBackgroundOnly(_)))
        );
        let l = SettingsLayout::new(
            rect,
            96,
            Section::General,
            0,
            &s,
            PanelCaps {
                notifications_enabled: Some(true),
                auto_start: None,
                ..c
            },
        );
        assert!(
            l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::SetNotificationsBackgroundOnly(true))
        );
        assert!(
            !l.targets()
                .iter()
                .any(|t| matches!(t.hit, SettingsHit::SetAutostart(_)))
        );
    }
    #[cfg(windows)]
    #[test]
    fn gdi_draws_all_sections_without_painting_outside_the_settings_client() {
        use std::{mem::size_of, ptr::null_mut};
        const W: i32 = 880;
        const H: i32 = 590;
        const SENTINEL: u32 = 0x00ff00ff;
        let s = snapshot();
        let palette = Palette::standard(false);
        let client = Rect::new(7, 9, W - 14, H - 18);
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = W;
            info.bmiHeader.biHeight = -H;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            assert!(!bitmap.is_null() && !pixels.is_null());
            let old = SelectObject(dc, bitmap);
            let pen = GetCurrentObject(dc, OBJ_PEN as u32);
            let mode = GetGraphicsMode(dc);
            for &section in SECTIONS {
                let primer = CreateSolidBrush(SENTINEL);
                assert!(!primer.is_null());
                assert_ne!(FillRect(dc, &Rect::new(0, 0, W, H).win(), primer), 0);
                DeleteObject(primer);
                assert_eq!(GetPixel(dc, W - 1, H - 1), SENTINEL, "test surface seed");
                let l = SettingsLayout::new(client, 120, section, 48, &s, PanelCaps::default());
                draw(dc, &l, &s, palette, Some(SettingsHit::Back));
                assert_eq!(GetPixel(dc, 0, 0), SENTINEL, "{section:?}");
                assert_eq!(GetPixel(dc, W - 1, H - 1), SENTINEL, "{section:?}");
                assert_ne!(
                    GetPixel(dc, right(client) - 1, bottom(client) - 1),
                    SENTINEL,
                    "{section:?}"
                );
                assert_ne!(
                    GetPixel(dc, client.x + 1, client.y + 1),
                    SENTINEL,
                    "{section:?}"
                );
                assert_eq!(GetCurrentObject(dc, OBJ_PEN as u32), pen);
                assert_eq!(GetGraphicsMode(dc), mode);
            }
            SelectObject(dc, old);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }
}
