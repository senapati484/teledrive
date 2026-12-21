//! Native rendering of the pinned upstream SettingsPage (GPL-3.0).
//! Geometry, painting and hit targets are shared; effects belong to the host.
use crate::{
    desktop_platform::NotificationAvailability,
    icons::Icon,
    paint::{Rect, px},
    settings_model::{
        Availability, BACKUP_INTERVALS, LANGUAGES, SECTIONS, Section, SettingKind, SettingRow,
        link_for, rows,
    },
    state::{Auth, Language, Mode, Snapshot, Theme},
};
#[cfg(windows)]
use crate::{
    motion::Frame,
    motion_surface::{Surface, fill},
    paint::{font_quality, font_with_quality},
    theme::{Palette, wide},
    widget_motion::{
        DeviceRect, MAX_PANEL_PIXELS, PanelContour, SettingsBodyRaster, composite_settings_body,
        settings_raster_bounds,
    },
};
use std::{
    borrow::Cow,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(windows)]
use std::{cell::RefCell, rc::Rc};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingsHit {
    LockMethod(Option<crate::app_lock::Method>),
    LockMinutes(i32),
    SetShield(bool),
    LockMinimized(bool),
    LockNow,
    Back,
    ShowSections,
    Navigate(Section),
    SetTheme(Theme),
    SetLanguage(&'static str),
    SyncNow,
    RecalculateStorage,
    SetSyncInterval(u32),
    ShowBackups,
    TelegramSignIn,
    OpenTelegram,
    SwitchAccount,
    SwitchChannel,
    ListChannels,
    PageChannels(usize),
    ChooseChannel(i64),
    ScanRecovery,
    SelectRecovery(usize),
    SelectRecoveryGroup(usize),
    SelectAllRecovery,
    ToggleRecoveryTrash,
    CancelRecovery,
    PageRecovery(usize),
    RestoreMissing,
    CopyChannelId(i64),
    LogoutConfirm,
    OpenLink(&'static str),
    CheckUpdates,
    SetAutostart(bool),
    SetStartMinimized(bool),
    SetNotificationsEnabled(bool),
    SetNotificationsBackgroundOnly(bool),
    TestNotification,
    BackupAddRoot,
    BackupEditFolders,
    BackupEnterPath,
    BackupExclusions,
    BackupRemoveExclusion(usize),
    BackupRepair,
    BackupMirror(Option<i64>),
    BackupCleanup(bool),
    BackupOnChange,
    BackupRemoveRoot(u64),
    BackupSetSchedule(u32),
    BackupRunNow,
    BackupCancel,
    BackupOpenFolder,
    EditProxy,
    SaveFailedProxy,
    UseDirectProxy,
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
    pub lock_method: Option<crate::app_lock::Method>,
    pub lock_minutes: i32,
    pub lock_minimized: bool,
    pub shield: bool,
    pub preferences: bool,
    pub connect: bool,
    pub open_telegram: bool,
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
    pub notification_status: Option<NotificationAvailability>,
}
impl Default for PanelCaps {
    fn default() -> Self {
        Self {
            lock_method: None,
            lock_minutes: 5,
            lock_minimized: false,
            shield: true,
            preferences: false,
            connect: false,
            open_telegram: false,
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
            notification_status: None,
        }
    }
}
/// Native shell projection of the local adapter. Absence means status is
/// unavailable, not an empty or completed backup. Paths are display-only.
#[derive(Clone, Debug, Default)]
pub struct BackupPanelStatus {
    pub on_change: bool,
    pub exclusions: Vec<String>,
    pub sources: Vec<BackupSourceStatus>,
    pub schedule_minutes: u32,
    pub output: PathBuf,
    pub output_exists: bool,
    pub last_run: Option<BackupCompletedRun>,
    pub next_due_unix_ms: Option<u64>,
    pub running: bool,
    pub cancelling: bool,
    pub can_edit: bool,
    pub can_run: bool,
    pub can_cancel: bool,
    pub can_open_folder: bool,
}
#[derive(Clone, Debug)]
pub struct BackupSourceStatus {
    pub id: u64,
    pub path: PathBuf,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupCompletion {
    Success,
    Partial,
    Failed,
    Cancelled,
}
#[derive(Clone, Debug)]
pub struct BackupCompletedRun {
    pub status: BackupCompletion,
    pub copied: u64,
    pub skipped: u64,
    pub failed: u64,
    pub missing_roots: u64,
    pub completed_unix_ms: u64,
    pub warning: Option<String>,
}
/// Display projection supplied by the native transport owner. No I/O or
/// validation is performed by the painter and no credentials enter the panel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProxyRouteStatus {
    Direct,
    /// Inherited launch environment, with no local override. Never show
    /// environment variable values in the Settings view.
    Environment,
    Custom {
        protocol: &'static str,
        host: String,
        port: u16,
    },
}
#[derive(Clone, Debug, Default)]
pub struct ProxyPanelStatus {
    /// Actual runtime route, or None when it has not been established.
    pub active: Option<ProxyRouteStatus>,
    /// Authoritative saved route, or None when loading/reading failed.
    pub saved: Option<ProxyRouteStatus>,
    /// Explicit host capability; deliberately independent of login success.
    pub can_edit: bool,
    /// A previous connection test failed and the actor holds that exact candidate.
    pub failed_test: bool,
    /// The host is performing network settings work; neither action is enabled.
    pub busy: bool,
    /// Localized, sanitized outcome supplied by the host. No raw transport
    /// errors, credentials, or connection strings belong here.
    pub feedback: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SettingsTarget {
    pub hit: SettingsHit,
    pub rect: Rect,
    pub label: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tone {
    Background,
    Surface,
    Muted,
    Border,
    Text,
    Secondary,
    Primary,
    OnPrimary,
    AccentInk,
    NeutralWell,
    Selected,
    SelectedInk,
    SelectedAccent,
    SelectionOutline,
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
            Self::AccentInk => {
                if p.high_contrast {
                    p.text
                } else {
                    p.primary
                }
            }
            Self::NeutralWell => p.muted,
            // Shared neutral selection in both themes; these are the OS
            // Highlight/HighlightText colors in Windows High Contrast.
            Self::Selected => p.active,
            Self::SelectedInk => p.active_text,
            Self::SelectedAccent => {
                if p.high_contrast {
                    p.active_text
                } else {
                    p.primary
                }
            }
            Self::SelectionOutline => {
                if p.high_contrast {
                    p.active_text
                } else {
                    p.by_theme(0x777777, 0x898989)
                }
            }
            Self::Danger => p.danger,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Header,
    Title,
    Label,
    Body,
    Small,
}
#[derive(Clone, PartialEq, Eq)]
enum Item {
    Surface(Rect, i32, Tone, Option<Tone>),
    Text(Rect, String, Type, Tone, bool, bool),
    Glyph(Rect, Icon, i32, Tone),
    AppIcon(Rect),
    Swatch(Rect, Theme),
}
impl Item {
    #[cfg(windows)]
    fn bounds(&self) -> Rect {
        match self {
            Self::Surface(r, ..)
            | Self::Text(r, ..)
            | Self::Glyph(r, ..)
            | Self::AppIcon(r)
            | Self::Swatch(r, ..) => *r,
        }
    }

    fn moved_y(&mut self, dy: i32) {
        let r = match self {
            Self::Surface(r, ..)
            | Self::Text(r, ..)
            | Self::Glyph(r, ..)
            | Self::AppIcon(r)
            | Self::Swatch(r, ..) => r,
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
    fn app_icon(&mut self, slot: Rect, size: i32) {
        let side = size.min(slot.w).min(slot.h);
        if side > 0 {
            self.items.push(Item::AppIcon(Rect::new(
                slot.x + (slot.w - side) / 2,
                slot.y + (slot.h - side) / 2,
                side,
                side,
            )));
        }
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
/// The same physical viewport geometry is used for painting and dragging.
/// `grip` is the pointer's vertical offset within the thumb in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingsScrollbar {
    pub track: Rect,
    pub thumb: Rect,
    max_scroll: i32,
}
impl SettingsScrollbar {
    fn new(viewport: Rect, scroll: i32, max_scroll: i32, dpi: u32) -> Option<Self> {
        if max_scroll <= 0 {
            return None;
        }
        let p = |n| px(dpi, n);
        let inset = p(8);
        let track = Rect::new(
            right(viewport).saturating_sub(p(13)),
            viewport.y.saturating_add(inset),
            p(11),
            viewport.h.saturating_sub(inset * 2),
        );
        if track.h <= p(24) || viewport.w <= p(24) {
            return None;
        }
        let total = i64::from(viewport.h) + i64::from(max_scroll);
        let ratio = (i64::from(track.h) * i64::from(viewport.h) / total) as i32;
        let thumb_h = ratio.clamp(p(24), track.h - 1);
        let travel = track.h - thumb_h;
        let span = i64::from(max_scroll);
        let top =
            ((i64::from(travel) * i64::from(scroll.clamp(0, max_scroll)) + span / 2) / span) as i32;
        let thumb = Rect::new(track.x, track.y.saturating_add(top), track.w, thumb_h);
        Some(Self {
            track,
            thumb,
            max_scroll,
        })
    }

    pub fn offset_at(self, pointer_y: i32, grip: i32) -> i32 {
        let travel = i64::from(self.track.h) - i64::from(self.thumb.h);
        if travel <= 0 || self.thumb.h <= 0 {
            return 0;
        }
        let grip = i64::from(grip.clamp(0, self.thumb.h - 1));
        let offset = (i64::from(pointer_y) - grip - i64::from(self.track.y)).clamp(0, travel);
        ((offset * i64::from(self.max_scroll) + travel / 2) / travel) as i32
    }
}

/// Host action feedback may also report successful actions; Backup's
/// separate field is an actual runtime error and stays in its own section.
#[derive(Clone, Copy, Default)]
pub struct PanelFeedback<'a> {
    pub host: &'a str,
    pub backup_error: Option<&'a str>,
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
    static_target_count: usize,
    scrollbar: Option<SettingsScrollbar>,
    motion_content: Option<Rect>,
    sheet_contour: Option<(Rect, i32)>,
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
        Self::new_with_backup(client, dpi, section, scroll, s, c, None)
    }

    pub fn new_with_backup(
        client: Rect,
        dpi: u32,
        section: Section,
        scroll: i32,
        s: &Snapshot,
        c: PanelCaps,
        backup: Option<&BackupPanelStatus>,
    ) -> Self {
        Self::new_with_status(client, dpi, section, scroll, s, c, backup, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_status(
        client: Rect,
        dpi: u32,
        section: Section,
        scroll: i32,
        s: &Snapshot,
        c: PanelCaps,
        backup: Option<&BackupPanelStatus>,
        proxy: Option<&ProxyPanelStatus>,
    ) -> Self {
        Self::new_with_feedback(
            client,
            dpi,
            section,
            scroll,
            s,
            c,
            backup,
            proxy,
            PanelFeedback::default(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn new_with_feedback(
        client: Rect,
        dpi: u32,
        section: Section,
        scroll: i32,
        s: &Snapshot,
        c: PanelCaps,
        backup: Option<&BackupPanelStatus>,
        proxy: Option<&ProxyPanelStatus>,
        feedback: PanelFeedback<'_>,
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
        let logo = Rect::new(client.x + p(66), client.y, p(32), header);
        chrome.app_icon(logo, p(32));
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
        let mut motion_content = None;
        let mut sheet_contour = None;
        if menu {
            let x = client.x + p(12);
            let w = (client.w - p(24)).max(0);
            let mut y = below + p(8);
            y += feedback_card(&mut body, (x, y, w), feedback.host, Tone::Secondary, p);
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
            if !compact && sheet.w > 0 && sheet.h > 0 {
                sheet_contour = Some((sheet, p(20)));
            }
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
            let top = flow.y;
            flow.section(section, backup, proxy, feedback);
            let box_height = flow.y.saturating_sub(top);
            if flow.w > 0 && box_height > 0 {
                motion_content = Some(Rect::new(flow.x, top, flow.w, box_height));
            }
            full_height = (flow.y + pad - viewport.y).max(0);
        }
        let max_scroll = (full_height - viewport.h).max(0);
        let scroll = scroll.clamp(0, max_scroll);
        if let Some(content) = &mut motion_content {
            content.y = content.y.saturating_sub(scroll);
        }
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
        let static_target_count = targets.len();
        targets.extend(body.targets.into_iter().filter_map(|mut t| {
            t.rect.y = t.rect.y.saturating_sub(scroll);
            t.rect = intersection(viewport, t.rect)?;
            Some(t)
        }));
        let scrollbar = SettingsScrollbar::new(viewport, scroll, max_scroll, dpi);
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
            static_target_count,
            scrollbar,
            motion_content,
            sheet_contour,
        }
    }

    /// The original keyed max-w-4xl wrapper, in client pixels. Its full
    /// un-clipped box supplies the transform origin even when scrolled;
    /// the compact section-picker has no such wrapper mounted.
    pub fn motion_content(&self) -> Option<Rect> {
        self.motion_content
    }

    /// The exact outer desktop sheet and radius used by the fixed painter.
    /// The compact sheet has no rounded desktop contour.
    pub fn sheet_contour(&self) -> Option<(Rect, i32)> {
        self.sheet_contour
    }

    pub fn scrollbar(&self) -> Option<SettingsScrollbar> {
        self.scrollbar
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
        l.shape(r, p(20), Tone::Selected, None);
    }
    let glyph = Rect::new(r.x + p(14), r.y, p(20), r.h);
    l.glyph(
        glyph,
        icon(tab),
        18,
        if selected {
            Tone::SelectedAccent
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
            Tone::SelectedInk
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

const MAX_VISIBLE_BACKUP_SOURCES: usize = 5;

fn backup_schedule_minutes(key: &str) -> Option<u32> {
    match key {
        "off" => Some(0),
        "6h" => Some(360),
        "12h" => Some(720),
        "24h" => Some(1440),
        _ => None,
    }
}
fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(u128::from(u64::MAX)) as u64
}
fn duration_label(ms: u64, l: Language, round_up: bool) -> String {
    let min = if round_up {
        ms.div_ceil(60_000)
    } else {
        ms / 60_000
    };
    if min >= 60 {
        format!(
            "{} {} {} {}",
            min / 60,
            l.text("h", "ч"),
            min % 60,
            l.text("min", "мин")
        )
    } else if min > 0 {
        format!("{min} {}", l.text("min", "мин"))
    } else {
        l.text("less than a minute", "менее минуты").to_owned()
    }
}
fn completion_label(s: BackupCompletion, l: Language) -> &'static str {
    match s {
        BackupCompletion::Success => l.text("Completed", "Завершено"),
        BackupCompletion::Partial => l.text("Partially completed", "Завершено частично"),
        BackupCompletion::Failed => l.text("Failed", "Ошибка"),
        BackupCompletion::Cancelled => l.text("Cancelled", "Отменено"),
    }
}

/// A real item in the document, not an opaque overlay on the card. Count
/// conservatively estimated visual lines so ordinary localized diagnostics
/// can wrap without cutting off the rest of the message or subsequent rows.
fn feedback_card(
    layer: &mut Layer,
    (x, y, w): (i32, i32, i32),
    message: &str,
    tone: Tone,
    p: impl Fn(i32) -> i32,
) -> i32 {
    let message = message.trim();
    if message.is_empty() || w <= p(24) {
        return 0;
    }
    let with_icon = w >= p(96);
    let left = p(if with_icon { 42 } else { 12 });
    let text_w = (w - left - p(14)).max(1);
    let columns = (text_w / p(9).max(1)).max(1) as usize;
    let lines = message
        .lines()
        .map(|line| {
            let mut rows: usize = 1;
            let mut filled: usize = 0;
            for word in line.split_whitespace() {
                let letters = word.chars().count();
                let needed = letters.saturating_add(usize::from(filled > 0));
                if filled > 0 && filled.saturating_add(needed) > columns {
                    rows = rows.saturating_add(1);
                    filled = 0;
                }
                filled = filled.saturating_add(letters.saturating_add(usize::from(filled > 0)));
                if filled > columns {
                    rows = rows.saturating_add((filled - 1) / columns);
                    filled = (filled - 1) % columns + 1;
                }
            }
            rows
        })
        .fold(0_usize, usize::saturating_add);
    let rows = lines.clamp(1, 128) as i32;
    let height = p(24 + rows * 18).max(p(48));
    layer.shape(
        Rect::new(x, y, w, height),
        p(16),
        Tone::NeutralWell,
        Some(Tone::Border),
    );
    if with_icon {
        layer.glyph(
            Rect::new(x + p(12), y + p(12), p(22), p(22)),
            Icon::Info,
            17,
            tone,
        );
    }
    layer.wrap(
        Rect::new(x + left, y + p(12), text_w, height - p(24)),
        message,
        Type::Small,
        tone,
    );
    height + p(16)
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
    fn section(
        &mut self,
        section: Section,
        backup: Option<&BackupPanelStatus>,
        proxy: Option<&ProxyPanelStatus>,
        feedback: PanelFeedback<'_>,
    ) {
        let p = self.p;
        let lang = self.s.language;
        let title = section_label(section, lang);
        self.items
            .text(self.r(0, 0, self.w, p(28)), title, Type::Title, Tone::Text);
        self.items.wrap(
            self.r(0, p(32), self.w, p(38)),
            app_copy(description(section, lang)),
            Type::Body,
            Tone::Secondary,
        );
        self.y += p(if self.w < p(440) { 88 } else { 78 });
        let backup_error = feedback
            .backup_error
            .filter(|_| section == Section::Backup)
            .map(str::trim);
        if let Some(message) = backup_error {
            self.y += feedback_card(
                self.items,
                (self.x, self.y, self.w),
                message,
                Tone::Danger,
                p,
            );
        }
        if Some(feedback.host.trim()) != backup_error {
            self.y += feedback_card(
                self.items,
                (self.x, self.y, self.w),
                feedback.host,
                Tone::Secondary,
                p,
            );
        }
        match section {
            Section::Appearance => self.themes(),
            Section::Language => self.languages(),
            Section::Backup => self.backup_view(backup),
            Section::Network => self.proxy_view(proxy),
            _ => {
                if matches!(section, Section::Account | Section::Storage)
                    && self.s.mode.is_telegram()
                    && self.s.auth == Auth::Ready
                {
                    self.channel_picker();
                }
                if section == Section::Account {
                    self.account_status();
                    self.open_telegram_row();
                }
                if section == Section::About {
                    self.identity();
                }
                if section == Section::Storage {
                    self.usage();
                    if let Some(message) = self.s.storage_notice {
                        self.notice(message);
                    }
                    self.recovery_results();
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
                            if section == Section::Security {
                                return match row.key {
                                    "change_passcode" => matches!(
                                        self.c.lock_method,
                                        Some(
                                            crate::app_lock::Method::Password
                                                | crate::app_lock::Method::Pin
                                        )
                                    ),
                                    "locking" | "auto_lock" | "lock_on_minimize" | "lock_now" => {
                                        self.c.lock_method.is_some()
                                    }
                                    _ => true,
                                };
                            }
                            if row.group == "channel"
                                || row.group == "sync"
                                || row.key.starts_with("storage_")
                            {
                                return self.s.mode.is_telegram()
                                    && self.s.auth == Auth::Ready
                                    && row.key != "storage_usage";
                            }
                            if row.key == "telegram_signin" {
                                return self.c.connect;
                            }
                            if row.key == "telegram_logout" {
                                return self.c.sign_out;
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
                if section == Section::Security {
                    self.notice(lang.text(
                        "The lock protects this profile window. It does not encrypt files on disk.",
                        "Блокировка защищает окно этого профиля, но не шифрует файлы на диске.",
                    ));
                }
            }
        }
    }
    fn channel_picker(&mut self) {
        if let Some(message) = self.s.channel_notice {
            self.notice(message);
        }
        let Some(channels) = self.s.channel_choices.as_deref().filter(|c| !c.is_empty()) else {
            return;
        };
        let p = self.p;
        let lang = self.s.language;
        let editable = self.s.permits("refresh") && !self.s.busy && !self.s.backup.running;
        let start = self.s.channel_start.min(channels.len() - 1);
        let end = start.saturating_add(5).min(channels.len());
        let page = &channels[start..end];
        let h = p(108) + i32::try_from(page.len()).unwrap_or_default() * p(42);
        let title = format!(
            "{} · {}–{} / {}",
            lang.text("Private channels", "Закрытые каналы"),
            start + 1,
            end,
            channels.len()
        );
        self.begin_card(&title, "", h);
        let mut y = p(48);
        for (id, name) in page {
            let r = self.r(p(20), y, self.w - p(40), p(36));
            let current = self.c.channel_id == Some(*id);
            let mark = if current { "✓ " } else { "" };
            let label = format!("{mark}{id} · {name}");
            self.items.shape(
                r,
                p(9),
                if current {
                    Tone::Selected
                } else {
                    Tone::NeutralWell
                },
                Some(Tone::Border),
            );
            self.items
                .text(r.inset(p(10), 0), &label, Type::Small, Tone::Text);
            self.items.target(
                (editable && !current).then_some(SettingsHit::ChooseChannel(*id)),
                r,
                label,
            );
            y += p(42);
        }
        let half = (self.w - p(60)) / 2;
        self.action_button(
            self.r(p(24), y, half, p(34)),
            lang.text("Previous", "Назад"),
            (!self.s.busy && start > 0)
                .then_some(SettingsHit::PageChannels(start.saturating_sub(5))),
            false,
        );
        self.action_button(
            self.r(p(36) + half, y, half, p(34)),
            lang.text("Next", "Далее"),
            (!self.s.busy && end < channels.len()).then_some(SettingsHit::PageChannels(end)),
            false,
        );
        self.y += h + p(20);
    }

    fn recovery_results(&mut self) {
        let Some(view) = self.s.recovery.as_ref() else {
            return;
        };
        let p = self.p;
        let l = self.s.language;
        let visible = view.visible();
        let count = visible.len();
        let start = view.start.min(count);
        let end = start.saturating_add(10).min(count);
        let has_trash = view.ordinary_count() < view.entries.len();
        let active = !self.s.busy && self.s.capabilities.restore;
        let mut groups = 0;
        let mut cursor = start;
        while let Some(range) = view.group(cursor).filter(|_| cursor < end) {
            groups += 1;
            cursor = range.end;
        }
        let rows = i32::try_from(end - start).unwrap_or_default();
        let h = p(190)
            + rows * p(40)
            + groups * p(44)
            + if has_trash { p(44) } else { 0 }
            + if count > 10 { p(44) } else { 0 };
        let title = format!(
            "{}: {} / {} · {}",
            l.text("Selected", "Выбрано"),
            view.selected.len(),
            count,
            format_usage(view.selected_bytes(), l)
        );
        let detail = if count == 0 {
            settings_text(
                l,
                "storage.recovery.empty",
                "No recoverable files.",
                "Файлы для восстановления не найдены.",
            )
            .to_owned()
        } else {
            format!(
                "{} {}–{} · {}",
                l.text("Files", "Файлы"),
                start + 1,
                end,
                l.text(
                    "Click a heading to select its entire group.",
                    "Нажмите заголовок для выбора всей группы."
                )
            )
        };
        self.begin_card(&title, &detail, h);
        let mut y = p(86);
        let half = (self.w - p(60)) / 2;
        self.action_button(
            self.r(p(24), y, half, p(34)),
            if count > 0 && view.selected.len() == count {
                settings_text(
                    l,
                    "storage.recovery.selectNone",
                    "Deselect all",
                    "Снять выбор",
                )
            } else {
                settings_text(l, "storage.recovery.selectAll", "Select all", "Выбрать все")
            },
            (active && count > 0).then_some(SettingsHit::SelectAllRecovery),
            false,
        );
        self.action_button(
            self.r(p(36) + half, y, half, p(34)),
            settings_text(l, "storage.recovery.cancel", "Cancel", "Отмена"),
            (!self.s.busy).then_some(SettingsHit::CancelRecovery),
            false,
        );
        y += p(44);
        if has_trash {
            self.action_button(
                self.r(p(24), y, self.w - p(48), p(34)),
                if view.show_trashed {
                    l.text("Hide deleted", "Скрыть удалённые")
                } else {
                    l.text("Show previously deleted", "Показать удалённые")
                },
                active.then_some(SettingsHit::ToggleRecoveryTrash),
                false,
            );
            y += p(44);
        }
        let mut next_group = start;
        for (i, entry) in visible.iter().enumerate().take(end).skip(start) {
            if i == next_group
                && let Some(range) = view.group(i)
            {
                next_group = range.end;
                let selected = view.selected.range(range.clone()).count();
                let source = if entry.trashed {
                    l.text("Previously deleted", "Ранее удалённые").to_owned()
                } else {
                    match entry.snapshot {
                        None => l.text("Channel history", "История канала").to_owned(),
                        Some(0) => settings_text(
                            l,
                            "storage.recovery.epochUnknown",
                            "Unknown date",
                            "Дата неизвестна",
                        )
                        .to_owned(),
                        Some(ms) => format!(
                            "{} {:02}:{:02}:{:02} UTC",
                            crate::paint::date(ms),
                            ms / 3_600_000 % 24,
                            ms / 60_000 % 60,
                            ms / 1000 % 60
                        ),
                    }
                };
                let rect = self.r(p(20), y, self.w - p(40), p(36));
                let text = format!("{selected}/{}  ·  {source}", range.len());
                self.items
                    .shape(rect, p(8), Tone::NeutralWell, Some(Tone::Border));
                self.items
                    .text(rect.inset(p(8), 0), &text, Type::Small, Tone::Text);
                self.items.target(
                    active.then_some(SettingsHit::SelectRecoveryGroup(i)),
                    rect,
                    text,
                );
                y += p(44);
            }
            let rect = self.r(p(20), y, self.w - p(40), p(36));
            let mark = if view.selected.contains(&i) {
                "☑"
            } else {
                "☐"
            };
            let text = format!("{mark}  {} · {}", format_usage(entry.bytes, l), entry.path);
            self.items.text(rect, text.clone(), Type::Small, Tone::Text);
            self.items
                .target(active.then_some(SettingsHit::SelectRecovery(i)), rect, text);
            y += p(40);
        }
        if count > 10 {
            self.action_button(
                self.r(p(24), y, half, p(34)),
                l.text("Previous", "Назад"),
                (!self.s.busy && view.start > 0)
                    .then_some(SettingsHit::PageRecovery(view.start.saturating_sub(10))),
                false,
            );
            self.action_button(
                self.r(p(36) + half, y, half, p(34)),
                l.text("Next", "Далее"),
                (!self.s.busy && end < count).then_some(SettingsHit::PageRecovery(end)),
                false,
            );
            y += p(44);
        }
        self.action_button(
            self.r(p(24), y, self.w - p(48), p(36)),
            l.text("Restore selected", "Восстановить выбранные"),
            (active && !view.selected.is_empty()).then_some(SettingsHit::RestoreMissing),
            true,
        );
        self.y += h + p(20);
    }
    fn proxy_view(&mut self, proxy: Option<&ProxyPanelStatus>) {
        let p = self.p;
        let lang = self.s.language;
        let live = self.s.mode.is_telegram();
        let active = proxy.and_then(|state| if live { state.active.as_ref() } else { None });
        let saved = proxy.and_then(|state| state.saved.as_ref());
        let busy = live && proxy.is_some_and(|state| state.busy);
        let editable = live && proxy.is_some_and(|state| state.can_edit && !state.busy);
        let stacked = self.w < p(435);
        let retry = editable && proxy.is_some_and(|state| state.failed_test);
        let h = p(if stacked { 295 } else { 248 }) + if retry { p(47) } else { 0 };
        let setup = rows(Section::Network);
        let label_for = |key, fallback| {
            setup
                .iter()
                .find(|row| row.key == key)
                .map(|row| row.title.get(lang))
                .unwrap_or(fallback)
        };
        self.begin_card(label_for("network_mode", "Telegram"), "", h);
        let current = match active {
            Some(route) => proxy_route_label(route, lang),
            None if live => lang
                .text("No route reported", "Маршрут не указан")
                .to_owned(),
            None => lang.text("Offline mode", "Режим без сети").to_owned(),
        };
        let (saved_heading, saved_label) = match saved {
            Some(route)
                if live && *route != ProxyRouteStatus::Environment && active != Some(route) =>
            {
                (
                    lang.text("Saved for next launch", "Сохранено для следующего запуска"),
                    proxy_route_label(route, lang),
                )
            }
            Some(route) => (
                lang.text("Saved Telegram route", "Сохранённый маршрут Telegram"),
                proxy_route_label(route, lang),
            ),
            None => (
                lang.text("Saved Telegram route", "Сохранённый маршрут Telegram"),
                lang.text("No saved route", "Нет сохранённого маршрута")
                    .to_owned(),
            ),
        };
        self.proxy_status_line(
            p(46),
            lang.text("Current session route", "Маршрут текущего сеанса"),
            current,
        );
        self.proxy_status_line(p(102), saved_heading, saved_label);
        if let Some(link) = setup.iter().find(|row| row.key == "proxy_link") {
            self.items.wrap(
                self.r(p(24), p(153), self.w - p(48), p(40)),
                link.description.get(lang),
                Type::Small,
                Tone::Secondary,
            );
        }

        let gap = p(10);
        let pad = p(24);
        let width = (self.w - 2 * pad).max(0);
        let button_w = if stacked {
            width
        } else {
            (width - gap).max(0) / 2
        };
        let first = self.r(pad, p(197), button_w, p(36));
        let second = if stacked {
            self.r(pad, p(244), button_w, p(36))
        } else {
            self.r(pad + button_w + gap, p(197), button_w, p(36))
        };
        self.action_button(
            first,
            label_for("proxy_manual", "Proxy"),
            editable.then_some(SettingsHit::EditProxy),
            true,
        );
        self.action_button(
            second,
            label_for("proxy_use_direct", lang.text("Use Direct", "Напрямую")),
            (editable && saved != Some(&ProxyRouteStatus::Direct))
                .then_some(SettingsHit::UseDirectProxy),
            false,
        );
        if retry {
            self.action_button(
                self.r(pad, h - p(51), width, p(36)),
                label_for("proxy_failed_override", "Save anyway"),
                Some(SettingsHit::SaveFailedProxy),
                false,
            );
        }
        self.y += h + p(20);
        if let Some(feedback) = proxy.and_then(|state| state.feedback.as_deref()) {
            let feedback: String = feedback
                .chars()
                .filter(|c| !c.is_control())
                .take(230)
                .collect();
            if !feedback.trim().is_empty() {
                self.notice(feedback.trim());
            }
        }
        self.notice(if busy {
            lang.text("A proxy change or test is in progress.", "Выполняется проверка или изменение прокси.")
        } else if !live {
            lang.text(
                "Proxy changes are available only in Telegram mode. Offline mode runs no proxy tests.",
                "Прокси можно изменить только в режиме Telegram. В режиме без сети проверка не запускается.",
            )
        } else if !editable {
            lang.text(
                "The native transport has not enabled changes for this session.",
                "Проверьте файл настроек маршрута этого профиля.",
            )
        } else {
            lang.text(
                "A failed test keeps the previous settings unless you confirm Save anyway. Reopen the profile to apply changes.",
                "Если проверка не прошла, подтвердите «Сохранить всё равно» или исправьте настройки. Для применения откройте профиль заново.",
            )
        });
    }

    fn proxy_status_line(&mut self, y: i32, heading: &str, value: String) {
        let p = self.p;
        let w = self.w - p(48);
        self.items.text(
            self.r(p(24), y, w, p(20)),
            heading,
            Type::Small,
            Tone::Secondary,
        );
        self.items.text(
            self.r(p(24), y + p(21), w, p(24)),
            value,
            Type::Label,
            Tone::Text,
        );
    }

    fn backup_view(&mut self, backup: Option<&BackupPanelStatus>) {
        let lang = self.s.language;
        if let Some(backup) = backup {
            self.backup_sources(backup);
            self.backup_destination(backup);
            self.mirror_options(backup);
            self.backup_schedule(backup);
            self.backup_activity(backup);
            let p = self.p;
            let editable = self.backup_editable(backup);
            let count = backup.exclusions.len();
            let rows = i32::try_from(count).unwrap_or(20).clamp(1, 20);
            let buttons = p(50) + rows * p(40);
            let height = buttons + p(98);
            self.begin_card(
                &format!(
                    "{} · {count}/20",
                    lang.text("Exclusions and repair", "Исключения и проверка")
                ),
                "",
                height,
            );
            if count == 0 {
                self.items.text(
                    self.r(p(24), p(50), self.w - p(48), p(30)),
                    lang.text("No custom exclusions", "Нет своих исключений"),
                    Type::Small,
                    Tone::Secondary,
                );
            }
            let mut y = p(50);
            for (i, pattern) in backup.exclusions.iter().take(20).enumerate() {
                self.items.text(
                    self.r(p(24), y, self.w - p(144), p(30)),
                    pattern,
                    Type::Body,
                    Tone::Text,
                );
                self.action_button(
                    self.r(self.w - p(110), y, p(86), p(30)),
                    lang.text("Remove", "Убрать"),
                    editable.then_some(SettingsHit::BackupRemoveExclusion(i)),
                    false,
                );
                y += p(40);
            }
            self.action_button(
                self.r(p(24), buttons, self.w - p(48), p(32)),
                lang.text("Add exclusion", "Добавить исключение"),
                (editable && count < 20).then_some(SettingsHit::BackupExclusions),
                false,
            );
            self.action_button(
                self.r(p(24), buttons + p(43), self.w - p(48), p(32)),
                lang.text("Verify and repair copies", "Проверить и восстановить копии"),
                (editable && backup.can_run && !backup.sources.is_empty())
                    .then_some(SettingsHit::BackupRepair),
                false,
            );
            self.y += height + p(20);
        } else {
            self.notice(lang.text(
                "Open a writable profile to manage local backups.",
                "Откройте профиль с правом записи для управления локальными копиями.",
            ));
        }
        if let Some(row) = rows(Section::Backup)
            .iter()
            .find(|row| row.key == "backup_view")
        {
            self.group(Section::Backup, "catalog", &[row]);
        }
    }

    fn action_button(
        &mut self,
        r: Rect,
        label: &'static str,
        hit: Option<SettingsHit>,
        primary: bool,
    ) {
        let p = self.p;
        let (tone, ink) = action_tones(hit.is_some(), primary);
        self.items.shape(r, p(15), tone, Some(Tone::Border));
        self.items.center(r.inset(p(6), 0), label, Type::Small, ink);
        self.items.target(hit, r, label);
    }

    fn backup_editable(&self, backup: &BackupPanelStatus) -> bool {
        self.s.ready && !self.s.busy && backup.can_edit && !backup.running && !backup.cancelling
    }

    fn backup_sources(&mut self, backup: &BackupPanelStatus) {
        let p = self.p;
        let lang = self.s.language;
        let editable = self.backup_editable(backup);
        let add = settings_text(lang, "backup.folders.add", "Add folder", "Добавить папку");
        let row_h = p(44);
        let rows_h = row_h * backup.sources.len().max(1).min(MAX_VISIBLE_BACKUP_SOURCES) as i32;
        let body = p(86);
        let stacked = self.w < p(420);
        let h = body + rows_h + p(if stacked { 107 } else { 65 });
        self.begin_card(
            settings_text(
                lang,
                "backup.folders.title",
                "Source folders",
                "Исходные папки",
            ),
            lang.text(
                "Pick folders to copy. Removing a source does not delete any files.",
                "Выберите папки для копирования. Удаление из списка не удаляет файлы.",
            ),
            h,
        );
        if backup.sources.is_empty() {
            self.items.text(
                self.r(p(24), body, self.w - p(48), row_h),
                lang.text("No source folders selected.", "Исходные папки не выбраны."),
                Type::Body,
                Tone::Secondary,
            );
        }
        for (idx, source) in backup
            .sources
            .iter()
            .take(MAX_VISIBLE_BACKUP_SOURCES)
            .enumerate()
        {
            let y = body + idx as i32 * row_h;
            let end_w = p(86).min((self.w / 3).max(0));
            let text = source.path.to_string_lossy();
            self.items.shape(
                self.r(p(20), y, self.w - p(40), p(1)),
                0,
                Tone::Border,
                None,
            );
            self.items.glyph(
                self.r(p(24), y, p(23), row_h),
                Icon::Folder,
                16,
                Tone::Secondary,
            );
            self.items.text(
                self.r(p(55), y, self.w - end_w - p(88), row_h),
                text.as_ref(),
                Type::Body,
                Tone::Text,
            );
            let r = self.r(self.w - end_w - p(24), y + p(8), end_w, p(28));
            let remove = lang.text("Remove", "Убрать");
            if editable {
                let (fill, ink) = action_tones(true, false);
                self.items.shape(r, p(14), fill, Some(Tone::Border));
                self.items
                    .center(r.inset(p(3), 0), remove, Type::Small, ink);
                self.items.target(
                    Some(SettingsHit::BackupRemoveRoot(source.id)),
                    r,
                    format!("{remove}: {}", text.chars().take(160).collect::<String>()),
                );
            } else {
                self.action_button(r, remove, None, false);
            }
        }
        let at_limit = backup.sources.len() >= MAX_VISIBLE_BACKUP_SOURCES;
        self.action_button(
            self.r(
                p(24),
                body + rows_h + p(14),
                if stacked { self.w - p(48) } else { p(150) },
                p(32),
            ),
            add,
            (editable && !at_limit).then_some(SettingsHit::BackupAddRoot),
            false,
        );
        let second = if stacked {
            self.r(p(24), body + rows_h + p(56), self.w - p(48), p(32))
        } else {
            self.r(p(182), body + rows_h + p(14), self.w - p(206), p(32))
        };
        if at_limit {
            self.items.text(
                second,
                lang.text("Source folder limit reached.", "Достигнут лимит папок."),
                Type::Small,
                Tone::Secondary,
            );
        } else {
            self.action_button(
                second,
                lang.text("Enter path manually", "Ввести путь вручную"),
                editable.then_some(SettingsHit::BackupEnterPath),
                false,
            );
        }
        self.y += h + p(20);
    }

    fn mirror_options(&mut self, backup: &BackupPanelStatus) {
        let Some(view) = self.s.backup.view.as_deref() else {
            return;
        };
        if !self.s.mode.is_telegram() {
            return;
        }
        let p = self.p;
        let l = self.s.language;
        let can_edit = self.backup_editable(backup);
        let current = self
            .confirmed_channel()
            .filter(|_| self.s.capabilities.restore);
        let bound = view.mirror_channel;
        let title = bound.map_or_else(
            || {
                l.text("Telegram backup · Off", "Копия в Telegram · Выкл.")
                    .to_owned()
            },
            |id| format!("Telegram · {id}"),
        );
        let message = if bound.is_some() && bound != current {
            l.text(
                "Return to the selected writable channel to resume.",
                "Для продолжения откройте выбранный канал с правом записи.",
            )
        } else if current.is_none() {
            l.text(
                "Connect a writable private drive to enable uploads.",
                "Подключите личный диск с правом записи.",
            )
        } else {
            l.text(
                "Mirror selected folders after local backup.",
                "Отправлять выбранные папки после локального копирования.",
            )
        };
        let h = if bound.is_some() { p(188) } else { p(142) };
        self.begin_card(&title, message, h);
        let target = if bound.is_some() {
            Some(SettingsHit::BackupMirror(None))
        } else {
            current.map(|id| SettingsHit::BackupMirror(Some(id)))
        };
        self.action_button(
            self.r(p(24), p(88), self.w - p(48), p(33)),
            if bound.is_some() {
                l.text("Keep local copies only", "Только локальные копии")
            } else {
                l.text("Enable Telegram backup", "Копировать в Telegram")
            },
            target.filter(|_| can_edit),
            false,
        );
        if bound.is_some() {
            let label = if view.cleanup {
                l.text("Delete originals: On", "Удалять оригиналы: Вкл.")
            } else {
                l.text("Delete originals: Off", "Удалять оригиналы: Выкл.")
            };
            self.action_button(
                self.r(p(24), p(132), self.w - p(48), p(33)),
                label,
                (can_edit && (view.cleanup || (bound == current && !view.sources.is_empty())))
                    .then_some(SettingsHit::BackupCleanup(!view.cleanup)),
                view.cleanup,
            );
        }
        self.y += h + p(20);
    }
    fn backup_destination(&mut self, backup: &BackupPanelStatus) {
        let p = self.p;
        let lang = self.s.language;
        let h = p(143);
        self.begin_card(
            lang.text("Local backup folder", "Локальная папка копий"),
            lang.text(
                "Local snapshots are kept inside this profile.",
                "Локальные копии сохраняются внутри этого профиля.",
            ),
            h,
        );
        let destination = if backup.output.as_os_str().is_empty() {
            std::borrow::Cow::Borrowed(lang.text(
                "Choose a source folder first.",
                "Сначала выберите исходную папку.",
            ))
        } else {
            backup.output.to_string_lossy()
        };
        self.items.glyph(
            self.r(p(24), p(83), p(22), p(36)),
            Icon::HardDrive,
            16,
            Tone::AccentInk,
        );
        let width = p(144).min((self.w / 3).max(0));
        self.items.text(
            self.r(p(55), p(83), self.w - width - p(91), p(36)),
            destination.as_ref(),
            Type::Body,
            Tone::Text,
        );
        let open = self.s.ready
            && backup.can_open_folder
            && backup.output_exists
            && !backup.output.as_os_str().is_empty();
        self.action_button(
            self.r(self.w - width - p(24), p(87), width, p(29)),
            lang.text("Open folder", "Открыть папку"),
            open.then_some(SettingsHit::BackupOpenFolder),
            false,
        );
        self.y += h + p(20);
    }

    fn backup_schedule(&mut self, backup: &BackupPanelStatus) {
        let p = self.p;
        let lang = self.s.language;
        let runnable = self.backup_editable(backup);
        let avail = (self.w - p(48)).max(0);
        let columns = (avail / p(128).max(1)).clamp(1, 5) as usize;
        let gap = p(8);
        let width = grid_columns(avail, columns, gap);
        let mut choices_y = p(79);
        let chip_h = p(35);
        let rows_h = BACKUP_INTERVALS.len().div_ceil(columns) as i32 * (chip_h + gap);
        let h = choices_y + rows_h + p(73);
        self.begin_card(
            settings_text(
                lang,
                "backup.cadence.title",
                "Backup cadence",
                "Расписание копирования",
            ),
            lang.text(
                "Runs while the app is open, using the selected destinations.",
                "Копирование в выбранные места, пока открыто приложение.",
            ),
            h,
        );
        for (i, choice) in BACKUP_INTERVALS.iter().enumerate() {
            choices_y = p(79) + (i / columns) as i32 * (chip_h + gap);
            let r = self.r(
                p(24) + (i % columns) as i32 * (width + gap),
                choices_y,
                width,
                chip_h,
            );
            let label = choice.title.get(lang);
            let minutes = backup_schedule_minutes(choice.value);
            let watch = choice.value == "on-change";
            let current = if backup.on_change {
                watch
            } else {
                minutes == Some(backup.schedule_minutes)
            };
            let hit = if runnable && watch {
                Some(SettingsHit::BackupOnChange)
            } else if runnable && choice.supported {
                minutes.map(SettingsHit::BackupSetSchedule)
            } else {
                None
            };
            self.items.shape(
                r,
                p(10),
                if current {
                    Tone::Selected
                } else {
                    Tone::NeutralWell
                },
                Some(if current {
                    Tone::SelectionOutline
                } else {
                    Tone::Border
                }),
            );
            self.items.center(
                r.inset(p(4), 0),
                label,
                Type::Small,
                if current {
                    Tone::SelectedInk
                } else if hit.is_some() {
                    Tone::Text
                } else {
                    Tone::Secondary
                },
            );
            self.items.target(hit, r, label);
        }
        let base = p(80) + rows_h;
        let next = if backup.on_change {
            lang.text(
                "Check for changes every 30 seconds.",
                "Проверять изменения каждые 30 секунд.",
            )
            .to_owned()
        } else if backup.schedule_minutes == 0 {
            lang.text(
                "Automatic backup is off.",
                "Автоматическое копирование выключено.",
            )
            .to_owned()
        } else if let Some(due) = backup.next_due_unix_ms {
            let time = unix_now_ms();
            if due <= time {
                lang.text(
                    "A scheduled backup is due when the app can run it.",
                    "Запланированная копия ожидает запуска.",
                )
                .to_owned()
            } else {
                format!(
                    "{} {}",
                    lang.text("Next run in", "Следующий запуск через"),
                    duration_label(due - time, lang, true)
                )
            }
        } else {
            lang.text(
                "No next run has been reported.",
                "Время следующего запуска не сообщено.",
            )
            .to_owned()
        };
        self.items.text(
            self.r(p(24), base, self.w - p(48), p(24)),
            next,
            Type::Small,
            Tone::Text,
        );
        self.items.wrap(
            self.r(p(24), base + p(27), self.w - p(48), p(36)),
            lang.text(
                "Automatic runs require the app to stay open, including in the tray.",
                "Для запуска по расписанию приложение должно быть открыто или свёрнуто в трей.",
            ),
            Type::Small,
            Tone::Secondary,
        );
        self.y += h + p(20);
    }

    fn backup_activity(&mut self, backup: &BackupPanelStatus) {
        let p = self.p;
        let lang = self.s.language;
        let active = backup.running || backup.cancelling;
        let run = self.s.ready
            && !self.s.busy
            && !active
            && backup.can_run
            && !backup.sources.is_empty()
            && !backup.output.as_os_str().is_empty();
        let cancel = self.s.ready && backup.running && !backup.cancelling && backup.can_cancel;
        let result = backup.last_run.as_ref();
        let has_warning = result
            .and_then(|r| r.warning.as_ref())
            .is_some_and(|s| !s.trim().is_empty());
        let missing = result.is_some_and(|last| last.missing_roots > 0);
        let h = p(143
            + if result.is_some() { 79 } else { 0 }
            + if has_warning { 53 } else { 0 }
            + if missing { 52 } else { 0 });
        self.begin_card(lang.text("Backup activity", "Резервное копирование"), "", h);
        let status = if backup.cancelling {
            lang.text("Cancellation requested…", "Запрошена остановка…")
        } else if active {
            lang.text("Backing up…", "Идёт копирование…")
        } else if result.is_some() {
            lang.text(
                "No local backup is running.",
                "Локальное копирование не запущено.",
            )
        } else {
            lang.text(
                "No local backup runs have been recorded.",
                "Записей о локальном копировании пока нет.",
            )
        };
        self.items.text(
            self.r(p(24), p(44), self.w - p(48), p(24)),
            status,
            Type::Body,
            Tone::Text,
        );
        if let Some(last) = result {
            let past = unix_now_ms().saturating_sub(last.completed_unix_ms);
            let report = format!(
                "{} · {} · {} {}",
                lang.text("Last run", "Последний запуск"),
                completion_label(last.status, lang),
                duration_label(past, lang, false),
                lang.text("ago", "назад"),
            );
            self.items.text(
                self.r(p(24), p(74), self.w - p(48), p(22)),
                report,
                Type::Small,
                Tone::Secondary,
            );
            let gap = p(9);
            let columns = grid_columns(self.w - p(48), 3, gap);
            for (i, (count, caption)) in [
                (last.copied, lang.text("Copied", "Скопировано")),
                (last.skipped, lang.text("Unchanged", "Без изменений")),
                (last.failed, lang.text("Failed", "Ошибки")),
            ]
            .into_iter()
            .enumerate()
            {
                let x = p(24) + i as i32 * (columns + gap);
                self.items
                    .shape(self.r(x, p(102), columns, p(53)), p(9), Tone::Muted, None);
                self.items.center(
                    self.r(x + p(4), p(108), columns - p(8), p(19)),
                    count.to_string(),
                    Type::Label,
                    Tone::Text,
                );
                self.items.center(
                    self.r(x + p(4), p(128), columns - p(8), p(18)),
                    caption,
                    Type::Small,
                    Tone::Secondary,
                );
            }
            if missing {
                self.items.text(
                    self.r(p(24), p(157), self.w - p(48), p(21)),
                    format!(
                        "{}: {}",
                        lang.text("Missing folders", "Не найдено папок"),
                        last.missing_roots
                    ),
                    Type::Small,
                    Tone::Secondary,
                );
                self.action_button(
                    self.r(p(24), p(181), self.w - p(48), p(32)),
                    settings_text(
                        lang,
                        "backup.editFolders",
                        "Edit folders",
                        "Изменить список папок",
                    ),
                    Some(SettingsHit::BackupEditFolders),
                    false,
                );
            }
            if let Some(warning) = last.warning.as_ref().filter(|s| !s.trim().is_empty()) {
                let safe: String = warning
                    .chars()
                    .filter(|c| !c.is_control())
                    .take(240)
                    .collect();
                self.items.wrap(
                    self.r(
                        p(24),
                        p(if missing { 222 } else { 181 }),
                        self.w - p(48),
                        p(36),
                    ),
                    safe,
                    Type::Small,
                    Tone::Danger,
                );
            }
        }
        let w = p(144).min((self.w - p(60)) / 2);
        self.action_button(
            self.r(p(24), h - p(56), w, p(34)),
            settings_text(lang, "backup.runNow", "Run now", "Запустить сейчас"),
            run.then_some(SettingsHit::BackupRunNow),
            true,
        );
        if active {
            self.action_button(
                self.r(p(35) + w, h - p(56), w, p(34)),
                settings_text(lang, "backup.cancel", "Cancel", "Отменить"),
                cancel.then_some(SettingsHit::BackupCancel),
                false,
            );
        }
        self.y += h + p(20);
    }
    fn notice(&mut self, s: &str) {
        let p = self.p;
        let h = p(if self.w < p(450) { 76 } else { 60 });
        self.items.shape(
            self.r(0, 0, self.w, h),
            p(16),
            Tone::NeutralWell,
            Some(Tone::Border),
        );
        self.items.glyph(
            self.r(p(12), p(12), p(22), p(22)),
            Icon::Info,
            17,
            Tone::AccentInk,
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
        if logged
            && self.s.ready
            && let Some(account) = &self.s.account
        {
            let active = settings_text(
                lang,
                "account.activeSession",
                "Active session",
                "Активная сессия",
            );
            let caption = account
                .0
                .username()
                .map(|handle| format!("@{handle} · {active}"));
            self.hero(
                Some(Icon::Smartphone),
                account.0.display_name(),
                caption.as_deref().unwrap_or(active),
            );
            return;
        }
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
        self.hero(Some(Icon::Smartphone), label, desc);
    }
    fn open_telegram_row(&mut self) {
        // Native welcome-flow extension, not the upstream sign-in action.
        // The owning window must opt in and revalidate before opening the
        // separate Telegram profile; the painter never signs anyone in.
        let p = self.p;
        if !self.c.open_telegram
            || self.s.mode != Mode::Offline
            || self.s.auth != Auth::Ready
            || !self.s.ready
            || !self.s.catalog_loaded
            || self.s.busy
            || self.w < p(172)
        {
            return;
        }
        let lang = self.s.language;
        let title = lang.text("Connect Telegram", "Подключить Telegram");
        let detail = lang.text(
            "Separate profile. Write access is checked automatically. Local files stay here.",
            "Права на запись проверяются автоматически. Локальные файлы останутся здесь.",
        );
        let h = p(if self.w < p(360) { 110 } else { 90 });
        let row = self.r(0, 0, self.w, h);
        self.items
            .shape(row, p(16), Tone::Surface, Some(Tone::Border));
        self.items.glyph(
            self.r(p(16), p(12), p(30), p(30)),
            Icon::Send,
            20,
            Tone::AccentInk,
        );
        self.items.text(
            self.r(p(54), p(11), self.w - p(97), p(25)),
            title,
            Type::Label,
            Tone::Text,
        );
        self.items.wrap(
            self.r(p(54), p(41), self.w - p(97), h - p(50)),
            detail,
            Type::Small,
            Tone::Secondary,
        );
        self.items.glyph(
            self.r(self.w - p(35), (h - p(24)) / 2, p(22), p(24)),
            Icon::ChevronRight,
            16,
            Tone::Secondary,
        );
        self.items
            .target(Some(SettingsHit::OpenTelegram), row, title);
        self.y += h + p(20);
    }
    fn identity(&mut self) {
        let lang = self.s.language;
        let version = env!("CARGO_PKG_VERSION");
        let build = option_env!("GITHUB_RUN_NUMBER").and_then(|n| n.parse::<u64>().ok());
        let suffix = build.map_or_else(String::new, |n| format!(" · #{n}"));
        self.hero(
            None,
            "RE-TeleDrive",
            &format!(
                "{} · v{version}{suffix}",
                lang.text("Native Windows client", "Нативный клиент Windows")
            ),
        );
        if let Some(result) = self.s.latest_build {
            self.notice(&build_status(lang, build, result));
        }
    }
    fn usage(&mut self) {
        let lang = self.s.language;
        if !self.s.catalog_loaded {
            self.hero(
                Some(Icon::HardDrive),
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
            Some(Icon::HardDrive),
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
    /// A functional glyph identifies a feature; None identifies the app.
    fn hero(&mut self, i: Option<Icon>, title: &str, caption: &str) {
        let p = self.p;
        let h = p(82);
        self.items.shape(
            self.r(0, 0, self.w, h),
            p(16),
            Tone::Surface,
            Some(Tone::Border),
        );
        let symbol = self.r(p(20), p(17), p(44), p(44));
        if let Some(icon) = i {
            self.items.glyph(symbol, icon, 26, Tone::AccentInk);
        } else {
            self.items.app_icon(symbol, p(32));
        }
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
            "Choose how RE-TeleDrive looks on this device.",
            "Выберите оформление RE-TeleDrive на этом устройстве.",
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
        self.begin_card(title, &app_copy(detail), total);
        let allow = self.choice_caps();
        for (i, (theme, ic, en, ru, eden, edru)) in tiles.into_iter().enumerate() {
            let x = p(24) + i.rem_euclid(n) as i32 * (columns + p(14));
            let y = p(80) + (i / n) as i32 * (tile_h + p(13));
            let r = self.r(x, y, columns, tile_h);
            let chosen = self.s.theme == theme;
            self.items.shape(
                r,
                p(12),
                if chosen {
                    Tone::Selected
                } else {
                    Tone::NeutralWell
                },
                Some(if chosen {
                    Tone::SelectionOutline
                } else {
                    Tone::Border
                }),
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
                    Tone::SelectedAccent
                } else {
                    Tone::Secondary
                },
            );
            self.items.text(
                self.r(x + p(39), y + p(80), columns - p(76), p(24)),
                label,
                Type::Label,
                if chosen {
                    Tone::SelectedInk
                } else {
                    Tone::Text
                },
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
                    Tone::SelectedInk
                } else {
                    Tone::Secondary
                },
            );
            self.items
                .target(allow.then_some(SettingsHit::SetTheme(theme)), r, label);
        }
        // The theme card is the last item. Flow's normal viewport padding
        // is enough; do not reserve space for the removed appearance notice.
        self.y += total;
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
        self.begin_card(title, &app_copy(detail), h);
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
                if chosen {
                    Tone::Selected
                } else {
                    Tone::NeutralWell
                },
                Some(if chosen {
                    Tone::SelectionOutline
                } else {
                    Tone::Border
                }),
            );
            self.items.glyph(
                self.r(x + p(10), y, p(23), tile_h),
                Icon::Languages,
                15,
                if chosen {
                    Tone::SelectedAccent
                } else {
                    Tone::Secondary
                },
            );
            self.items.text(
                self.r(x + p(40), y, columns - p(70), tile_h),
                label,
                Type::Small,
                if chosen {
                    Tone::SelectedInk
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
        if key == "app_lock" {
            let on = self.c.lock_method.is_some();
            return Some((
                on,
                ready.then_some(SettingsHit::LockMethod(
                    (!on).then_some(crate::app_lock::Method::Device),
                )),
            ));
        }
        let (current, make, dependent): (bool, fn(bool) -> SettingsHit, bool) = match key {
            "privacy_shield" => (self.c.shield, SettingsHit::SetShield, true),
            "lock_on_minimize" => (
                self.c.lock_minimized,
                SettingsHit::LockMinimized,
                self.c.lock_method.is_some(),
            ),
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
            "check_updates" if self.c.visit_source => Some(SettingsHit::CheckUpdates),
            "storage_recovery"
                if self.s.mode.is_telegram()
                    && self.s.catalog_loaded
                    && self.s.capabilities.restore =>
            {
                Some(SettingsHit::ScanRecovery)
            }
            "list_channels" if self.s.mode.is_telegram() && self.s.permits("refresh") => {
                Some(SettingsHit::ListChannels)
            }
            "change_channel"
                if self.s.mode.is_telegram()
                    && self.s.permits("refresh")
                    && !self.s.backup.running =>
            {
                Some(SettingsHit::SwitchChannel)
            }
            "telegram_account_switch" if self.s.ready && !self.s.backup.running => {
                Some(SettingsHit::SwitchAccount)
            }
            "lock_now" if self.c.lock_method.is_some() => Some(SettingsHit::LockNow),
            "change_passcode" => self
                .c
                .lock_method
                .map(|method| SettingsHit::LockMethod(Some(method))),
            "notification_test" if self.c.notifications_enabled.is_some() && self.s.ready => {
                Some(SettingsHit::TestNotification)
            }
            "copy_channel" if self.c.copy_channel => {
                self.confirmed_channel().map(SettingsHit::CopyChannelId)
            }
            "storage_recalculate"
                if self.c.sync_now
                    && self.s.mode.is_telegram()
                    && self.s.permits("sync")
                    && !self.s.backup.running =>
            {
                Some(SettingsHit::RecalculateStorage)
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
            let upstream_resource =
                matches!(row.key, "project_demo" | "project_beta" | "project_website");
            let present = |text| {
                if upstream_resource {
                    Cow::Borrowed(text)
                } else {
                    app_copy(text)
                }
            };
            let title = present(row.title.get(lang));
            let current = if row.key == "notification_permission" {
                self.c.notification_status.map(|status| {
                    match status {
                    NotificationAvailability::Available => lang.text(
                        "Windows is accepting notifications. Check app permissions in Settings.",
                        "Windows принимает уведомления. Проверьте разрешения в параметрах системы.",
                    ),
                    NotificationAvailability::Suppressed => lang.text(
                        "Windows is currently suppressing notifications.",
                        "Windows сейчас скрывает уведомления.",
                    ),
                    NotificationAvailability::Unavailable => lang.text(
                        "Could not read the notification status. Check Windows Settings.",
                        "Не удалось узнать статус. Проверьте параметры Windows.",
                    ),
                }.to_owned()
                })
            } else if row.key == "active_channel" {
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
                .map(Cow::Borrowed)
                .unwrap_or_else(|| present(row.description.get(lang)));
            let choice = matches!(&row.kind, SettingKind::Choice(_));
            let info = matches!(&row.kind, SettingKind::Information);
            let right_w = p(if self.w < p(400) { 95 } else { 132 });
            let right_pad = if choice || info { 0 } else { right_w + p(10) };
            self.items.text(
                self.r(p(24), y + p(9), self.w - p(48) - right_pad, p(22)),
                title.as_ref(),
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
                        let selected = ch.supported
                            && value == self.c.sync_interval_ms
                            && row.key == "syncIntervalMs";
                        let hit = if run && ch.supported {
                            value.and_then(|v| {
                                matches!(v, 0 | 15000 | 30000 | 60000 | 300000)
                                    .then_some(SettingsHit::SetSyncInterval(v))
                            })
                        } else {
                            None
                        };
                        let (selected, hit) = match row.key {
                            "unlock_method" => {
                                use crate::app_lock::Method;
                                let method = match ch.value {
                                    "pin" => Method::Pin,
                                    "alphanumeric" => Method::Password,
                                    "device_biometric" => Method::Device,
                                    _ => continue,
                                };
                                (
                                    self.c.lock_method == Some(method),
                                    (self.s.ready
                                        && !self.s.busy
                                        && self.c.lock_method != Some(method))
                                    .then_some(SettingsHit::LockMethod(Some(method))),
                                )
                            }
                            "auto_lock" => {
                                let Ok(minutes) = ch.value.parse::<i32>() else {
                                    continue;
                                };
                                (
                                    self.c.lock_minutes == minutes,
                                    (self.s.ready && !self.s.busy)
                                        .then_some(SettingsHit::LockMinutes(minutes)),
                                )
                            }
                            _ => (selected, hit),
                        };
                        self.items.shape(
                            dest,
                            p(9),
                            if selected {
                                Tone::Selected
                            } else {
                                Tone::NeutralWell
                            },
                            Some(if selected {
                                Tone::SelectionOutline
                            } else {
                                Tone::Border
                            }),
                        );
                        self.items.center(
                            dest.inset(p(6), 0),
                            ch.title.get(lang),
                            Type::Small,
                            if selected {
                                Tone::SelectedInk
                            } else if hit.is_some() {
                                Tone::Text
                            } else {
                                Tone::Secondary
                            },
                        );
                        self.items.target(hit, dest, ch.title.get(lang));
                    }
                }
                SettingKind::Action | SettingKind::Toggle => {
                    let dest = self.r(self.w - p(24) - right_w, y + p(16), right_w, p(30));
                    if let Some((current, next)) = self.platform_toggle(row.key) {
                        self.paint_toggle(dest, title.as_ref(), current, next);
                        y += h;
                        continue;
                    }
                    let hit = self.action(row.key);
                    let label = match hit {
                        Some(SettingsHit::ScanRecovery) => lang.text("Scan", "Найти"),
                        Some(SettingsHit::ListChannels) => lang.text("Show list", "Показать"),
                        Some(SettingsHit::SwitchAccount | SettingsHit::SwitchChannel) => {
                            lang.text("Switch", "Выбрать")
                        }
                        Some(SettingsHit::LockNow) => lang.text("Lock", "Заблокировать"),
                        Some(SettingsHit::LockMethod(_)) => lang.text("Change", "Изменить"),
                        Some(SettingsHit::TelegramSignIn) => lang.text("Connect", "Подключить"),
                        Some(SettingsHit::RecalculateStorage) => {
                            lang.text("Recalculate", "Пересчитать")
                        }
                        Some(SettingsHit::SyncNow) => lang.text("Sync now", "Синхр."),
                        Some(SettingsHit::ShowBackups) => lang.text("View backups", "Показать"),
                        Some(SettingsHit::LogoutConfirm) => lang.text("Log Out", "Выйти"),
                        Some(SettingsHit::CopyChannelId(_)) => lang.text("Copy", "Копировать"),
                        Some(SettingsHit::TestNotification) => lang.text("Send test", "Проверить"),
                        Some(SettingsHit::CheckUpdates) => lang.text("Check", "Проверить"),
                        Some(SettingsHit::OpenLink(_)) => lang.text("Open", "Открыть"),
                        _ if self.s.busy => lang.text("Busy", "Занято"),
                        _ if self.s.backup.running
                            && matches!(
                                row.key,
                                "storage_recalculate"
                                    | "change_channel"
                                    | "telegram_account_switch"
                            ) =>
                        {
                            lang.text("Backup running", "Идёт копирование")
                        }
                        _ if row.key == "storage_recovery" => {
                            lang.text("Write access required", "Нужна запись")
                        }
                        _ if row.key == "copy_channel" => lang.text("No channel", "Нет канала"),
                        _ if !self.s.ready => lang.text("Sign in first", "Нужен вход"),
                        _ if row.kind == SettingKind::Toggle => {
                            lang.text("Check Windows", "См. Windows")
                        }
                        _ => lang.text("Check access", "Проверьте доступ"),
                    };
                    let (fill, ink) = action_tones(hit.is_some(), false);
                    self.items.shape(dest, p(15), fill, Some(Tone::Border));
                    self.items
                        .center(dest.inset(p(3), 0), label, Type::Small, ink);
                    self.items.target(hit, dest, title.as_ref());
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
fn build_status(
    lang: Language,
    current: Option<u64>,
    result: Result<u64, std::io::ErrorKind>,
) -> String {
    let Ok(latest) = result else {
        return lang
            .text(
                "GitHub check failed. Retry or open the Windows builds below.",
                "Не удалось проверить GitHub. Повторите попытку или откройте список сборок ниже.",
            )
            .into();
    };
    let message = match current {
        None => lang.text("Latest successful build", "Последняя успешная сборка"),
        Some(n) if n < latest => lang.text("New build available", "Доступна новая сборка"),
        Some(_) => lang.text(
            "No newer build. Latest successful build",
            "Новых сборок нет. Последняя успешная сборка",
        ),
    };
    format!("{message}: #{latest}")
}

fn grid_columns(width: i32, n: usize, gap: i32) -> i32 {
    (width - gap * (n.saturating_sub(1) as i32)).max(0) / (n.max(1) as i32)
}
fn proxy_route_label(route: &ProxyRouteStatus, l: Language) -> String {
    match route {
        ProxyRouteStatus::Direct => l.text("Direct", "Напрямую").to_owned(),
        ProxyRouteStatus::Environment => l
            .text("From the app environment", "Из окружения приложения")
            .to_owned(),
        ProxyRouteStatus::Custom {
            protocol,
            host,
            port,
        } => {
            // Host only passes a validated host name or address, not a URL,
            // and the UI bounds/strips controls just like other status text.
            let host: String = host.chars().filter(|c| !c.is_control()).take(253).collect();
            let host = host.trim_matches(['[', ']']);
            if host.contains(':') {
                format!("{protocol} · [{host}]:{port}")
            } else {
                format!("{protocol} · {host}:{port}")
            }
        }
    }
}

fn action_tones(enabled: bool, primary: bool) -> (Tone, Tone) {
    match (enabled, primary) {
        (true, true) => (Tone::Primary, Tone::OnPrimary),
        (true, false) => (Tone::Surface, Tone::AccentInk),
        (false, _) => (Tone::Muted, Tone::Secondary),
    }
}

fn check_radio(l: &mut Layer, r: Rect, yes: bool, p: impl Fn(i32) -> i32) {
    l.shape(
        r,
        p(8),
        if yes { Tone::Selected } else { Tone::Surface },
        Some(if yes {
            Tone::SelectionOutline
        } else {
            Tone::Border
        }),
    );
    if yes {
        l.glyph(r, Icon::Check, 10, Tone::SelectedAccent);
    }
}
pub(crate) fn format_usage(n: u64, lang: Language) -> String {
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

/// Some known upstream locale strings describe this application. Rebrand only
/// that presentation copy, never locale keys, URLs, channel names or metadata.
fn app_copy(text: &str) -> Cow<'_, str> {
    const OLD: &str = "TeleDrive";
    let mut replaced = None;
    let mut cursor = 0;
    for (index, _) in text.match_indices(OLD) {
        let before = &text[..index];
        let suffix = &text[index + OLD.len()..];
        if before.ends_with("RE-")
            || before
                .as_bytes()
                .last()
                .is_some_and(u8::is_ascii_alphanumeric)
            || suffix
                .as_bytes()
                .first()
                .is_some_and(u8::is_ascii_alphanumeric)
            || suffix.starts_with(" Storage")
            || suffix.starts_with(" Backups")
        {
            continue;
        }
        let output = replaced.get_or_insert_with(|| String::with_capacity(text.len() + 3));
        output.push_str(&text[cursor..index]);
        output.push_str("RE-TeleDrive");
        cursor = index + OLD.len();
    }
    if let Some(mut output) = replaced {
        output.push_str(&text[cursor..]);
        Cow::Owned(output)
    } else {
        Cow::Borrowed(text)
    }
}
fn section_label(s: Section, l: Language) -> &'static str {
    l.settings_key(&format!("nav.{}", s.key()))
        .unwrap_or_else(|| s.label(l))
}
fn description(s: Section, l: Language) -> &'static str {
    if s == Section::Backup {
        return l.text("Keep local copies and optionally mirror them to your private Telegram channel.",
                      "Создавайте локальные копии и при желании отправляйте их в свой закрытый канал Telegram.");
    }
    if s == Section::Network {
        // Upstream's translated descriptions advertise MTProto, HTTP and
        // automatic fallback; the native client must not promise those.
        return l.text(
            "Choose a direct connection, SOCKS5, HTTP(S) or MTProto.",
            "Выберите прямое подключение, SOCKS5, HTTP(S) или MTProto.",
        );
    }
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
        Section::Backup => unreachable!("local backup description handled above"),
        Section::Security => l.text(
            "Protect RE-TeleDrive on this device when you step away.",
            "Настройки защиты RE-TeleDrive на этом устройстве.",
        ),
        Section::General => l.text(
            "Manage how RE-TeleDrive starts and when Windows sends notifications.",
            "Настройки запуска и уведомлений RE-TeleDrive в Windows.",
        ),
        Section::Network => unreachable!("native proxy description handled above"),
        Section::Appearance => l.text(
            "Customize the appearance of RE-TeleDrive on this device.",
            "Измените внешний вид RE-TeleDrive на этом устройстве.",
        ),
        Section::Language => l.text(
            "Choose the language used across the RE-TeleDrive interface, menus, and notifications.",
            "Выберите язык интерфейса RE-TeleDrive, меню и уведомлений.",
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
        (Section::Backup, "catalog") => l.text("Catalog backups", "Копии в каталоге"),
        (Section::Security, "authentication") => l.text("Unlock Method", "Способ разблокировки"),
        (Section::Security, "locking") => l.text("Locking Cadence", "Настройки блокировки"),
        (Section::General, "startup") => {
            l.text("Startup & System Tray", "Запуск и область уведомлений")
        }
        (Section::General, "notifications") => {
            l.text("System Notifications", "Системные уведомления")
        }
        (Section::Network, "transport") => l.text("Connection", "Подключение"),
        (Section::Network, "proxy") => l.text("Proxy settings", "Настройки прокси"),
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
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct FontKey {
    dpi: u32,
    quality: u32,
}

#[cfg(windows)]
struct Fonts([HFONT; 5]);
#[cfg(windows)]
impl Fonts {
    fn new(key: FontKey) -> Self {
        let create = |size, weight| font_with_quality(key.dpi, size, weight, key.quality);
        Self([
            create(18, 600),
            create(20, 600),
            create(14, 600),
            create(14, 400),
            create(12, 400),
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

#[cfg(windows)]
const FONT_BANK_LIMIT: usize = 2;
#[cfg(windows)]
thread_local! {
    static FONT_BANKS: RefCell<Vec<(FontKey, Rc<Fonts>)>> =
        const { RefCell::new(Vec::new()) };
}

#[cfg(windows)]
fn panel_fonts(key: FontKey) -> Rc<Fonts> {
    if let Some(cached) = FONT_BANKS
        .try_with(|banks| {
            let mut banks = banks.try_borrow_mut().ok()?;
            let index = banks.iter().position(|(k, _)| *k == key)?;
            let entry = banks.remove(index);
            let fonts = Rc::clone(&entry.1);
            banks.push(entry);
            Some(fonts)
        })
        .ok()
        .flatten()
    {
        return cached;
    }

    // Do not hold the cache borrow across GDI, or keep a partial bank after
    // transient resource exhaustion. In-use banks have an independent lease.
    let fonts = Rc::new(Fonts::new(key));
    if fonts.0.iter().all(|f| !f.is_null()) {
        let retired = FONT_BANKS
            .try_with(|banks| {
                let mut banks = banks.try_borrow_mut().ok()?;
                let old = if banks.len() == FONT_BANK_LIMIT {
                    Some(banks.remove(0))
                } else {
                    None
                };
                banks.push((key, Rc::clone(&fonts)));
                old
            })
            .ok()
            .flatten();
        drop(retired);
    }
    fonts
}

/// One UI-thread font lease for a complete Settings frame, including both
/// passes of an entrance animation and a possible static fallback.
#[cfg(windows)]
pub(crate) struct SettingsPainter<'a> {
    layout: &'a SettingsLayout,
    fonts: Rc<Fonts>,
    font_key: FontKey,
    palette: Palette,
    focused: Option<SettingsHit>,
}
#[cfg(windows)]
impl<'a> SettingsPainter<'a> {
    pub(crate) fn new(
        l: &'a SettingsLayout,
        palette: Palette,
        focused: Option<SettingsHit>,
    ) -> Self {
        Self::with_key(
            l,
            palette,
            focused,
            FontKey {
                dpi: l.dpi,
                quality: font_quality(),
            },
        )
    }

    fn with_key(
        l: &'a SettingsLayout,
        palette: Palette,
        focused: Option<SettingsHit>,
        key: FontKey,
    ) -> Self {
        Self {
            layout: l,
            fonts: panel_fonts(key),
            font_key: key,
            palette,
            focused,
        }
    }

    pub(crate) unsafe fn draw_complete(&self, dc: HDC) -> bool {
        unsafe { self.draw(dc, PanelPaint::Complete) }
    }

    /// Draw the stationary header, sidebar, sheet contour, focus and rail.
    pub(crate) unsafe fn draw_chrome(&self, dc: HDC) -> bool {
        unsafe { self.draw(dc, PanelPaint::Chrome) }
    }

    /// Draw only the keyed child into the compositor's bounded source, whose
    /// inverse clip can reach just outside the normal viewport.
    pub(crate) unsafe fn draw_body(&self, dc: HDC) -> bool {
        unsafe { self.draw(dc, PanelPaint::CapturedBody) }
    }

    unsafe fn draw(&self, dc: HDC, pass: PanelPaint) -> bool {
        unsafe {
            draw_layers(
                dc,
                self.layout,
                self.palette,
                self.focused,
                pass,
                &self.fonts,
            )
        }
    }
}

/// One Settings window's disposable display layers. The body is restricted
/// to its largest inverse-visible region; the optional fixed backing uses a
/// separate identical cap. Nothing here owns a window, a profile, or a snapshot.
#[cfg(windows)]
#[derive(Default)]
pub(crate) struct SettingsRasterCache {
    entry: Option<RasterEntry>,
    last_scroll: Option<i32>,
    scroll: Option<ScrollRaster>,
    scroll_rejected: Option<RasterKey>,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SettingsMotionRegion {
    pub clip: DeviceRect,
    pub content: DeviceRect,
    pub contour: Option<PanelContour>,
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
struct RasterKey {
    client: Rect,
    viewport: Rect,
    region: SettingsMotionRegion,
    colors: [u32; 12],
    palette_flags: (bool, bool),
    media: (usize, i32, i32, i32),
    font: FontKey,
    page: Section,
    scroll: i32,
    rail: Option<SettingsScrollbar>,
    fixed_focus: Option<Rect>,
    body_focus: Option<Rect>,
}

#[cfg(windows)]
impl RasterKey {
    unsafe fn new(
        dc: HDC,
        painter: &SettingsPainter<'_>,
        monitor: usize,
        region: SettingsMotionRegion,
    ) -> Self {
        let l = painter.layout;
        let p = painter.palette;
        let focus = |targets: &[SettingsTarget]| {
            let hit = painter.focused?;
            targets
                .iter()
                .find(|target| target.hit == hit)
                .map(|target| target.rect)
        };
        Self {
            client: l.client,
            viewport: l.viewport,
            region,
            colors: [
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
            ],
            palette_flags: (p.dark, p.high_contrast),
            media: unsafe {
                (
                    monitor,
                    GetDeviceCaps(dc, TECHNOLOGY as i32),
                    GetDeviceCaps(dc, BITSPIXEL as i32),
                    GetDeviceCaps(dc, PLANES as i32),
                )
            },
            font: painter.font_key,
            page: l.section,
            scroll: l.scroll,
            rail: l.scrollbar(),
            fixed_focus: focus(&l.targets[..l.static_target_count]),
            body_focus: focus(&l.targets[l.static_target_count..]),
        }
    }
}

#[cfg(windows)]
struct RasterEntry {
    key: RasterKey,
    chrome: Option<Surface>,
    chrome_items: Option<Vec<Item>>,
    body_bounds: Option<DeviceRect>,
    body_items: Option<Vec<Item>>,
    body: Option<SettingsBodyRaster>,
    tried_body: bool,
}

#[cfg(windows)]
fn raster_rect(d: DeviceRect) -> Rect {
    Rect::new(d.x, d.y, d.w, d.h)
}

#[cfg(windows)]
fn raster_items(items: &[Item], r: Rect) -> impl Iterator<Item = &Item> {
    items
        .iter()
        .filter(move |i| intersection(i.bounds(), r).is_some())
}

#[cfg(windows)]
fn chrome_cache_fits(r: Rect) -> bool {
    r.w > 0 && r.h > 0 && i64::from(r.w) * i64::from(r.h) <= MAX_PANEL_PIXELS as i64
}

#[cfg(windows)]
impl RasterEntry {
    fn matches(&self, key: RasterKey, l: &SettingsLayout) -> bool {
        self.key == key
            && self
                .chrome_items
                .as_ref()
                .is_none_or(|stored| stored.iter().eq(raster_items(&l.static_items, l.client)))
            && self.body_items.as_ref().is_none_or(|stored| {
                self.body_bounds.is_some_and(|bounds| {
                    stored
                        .iter()
                        .eq(raster_items(&l.body_items, raster_rect(bounds)))
                })
            })
    }

    unsafe fn capture(target: HDC, painter: &SettingsPainter<'_>, key: RasterKey) -> Option<Self> {
        let l = painter.layout;
        let body_bounds = settings_raster_bounds(key.region.clip, key.region.content, l.dpi);
        let chrome = if chrome_cache_fits(l.client) {
            unsafe { Surface::new(target, l.client) }.filter(|surface| unsafe {
                fill(surface.dc, l.client, painter.palette.background)
                    && painter.draw_chrome(surface.dc)
            })
        } else {
            None
        };
        if chrome.is_none() && body_bounds.is_none() {
            return None;
        }
        let chrome_items = chrome
            .as_ref()
            .map(|_| raster_items(&l.static_items, l.client).cloned().collect());
        let body_items = body_bounds.map(|bounds| {
            raster_items(&l.body_items, raster_rect(bounds))
                .cloned()
                .collect()
        });
        Some(Self {
            key,
            chrome,
            chrome_items,
            body_bounds,
            body_items,
            body: None,
            tried_body: false,
        })
    }
}

// An opaque document raster is safe only over the flat middle of the exact
// sheet. Body ranges preserve integer translation; neither Y-normalizing the
// cache key nor scrolling changes native text/AA/outline geometry.
#[cfg(windows)]
fn scroll_document(l: &SettingsLayout) -> Option<(Rect, Rect)> {
    if l.max_scroll <= 0 || l.body_items.is_empty() || l.body_items.len() > 1_024 {
        return None;
    }
    let shown = l.motion_content()?; // excludes the compact section picker
    let mut stored = shown;
    stored.y = shown.y.checked_add(l.scroll)?;
    let viewport = l.viewport;
    if stored.w <= 0
        || stored.h <= 0
        || i64::from(stored.w) * i64::from(stored.h) > MAX_PANEL_PIXELS as i64
        || shown.x < viewport.x
        || right(shown) > right(viewport)
    {
        return None;
    }
    if let Some((sheet, radius)) = l.sheet_contour() {
        // Only the X interval between the rounded sides has a uniform sheet
        // color at every viewport Y. Viewport itself excludes the outer stroke.
        if shown.x < sheet.x + radius + 1 || right(shown) > right(sheet) - radius - 1 {
            return None;
        }
    }
    Some((stored, intersection(shown, viewport)?))
}

#[cfg(windows)]
fn same_scrolled_item(stored: &Item, live: &Item, scroll: i32) -> bool {
    let mut bounds = live.bounds();
    let Some(y) = bounds.y.checked_add(scroll) else {
        return false;
    };
    bounds.y = y;
    if stored.bounds() != bounds {
        return false;
    }
    match (stored, live) {
        (Item::Surface(_, r, c, edge), Item::Surface(_, r2, c2, edge2)) => {
            (r, c, edge) == (r2, c2, edge2)
        }
        (
            Item::Text(_, a, ty, tone, wrap, center),
            Item::Text(_, b, ty2, tone2, wrap2, center2),
        ) => (a, ty, tone, wrap, center) == (b, ty2, tone2, wrap2, center2),
        (Item::Glyph(_, a, n, tone), Item::Glyph(_, b, n2, tone2)) => {
            (a, n, tone) == (b, n2, tone2)
        }
        (Item::AppIcon(_), Item::AppIcon(_)) => true,
        (Item::Swatch(_, theme), Item::Swatch(_, theme2)) => theme == theme2,
        _ => false,
    }
}

/// One cancellable UI-thread idle step; "Ready" always applies to the
/// current painter/monitor, not to an earlier section or appearance.
#[cfg(windows)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ScrollWarmStep {
    More,
    Ready,
    Unavailable,
}

#[cfg(windows)]
const SCROLL_STRIP_PIXELS: i32 = 112 * 1024;
#[cfg(windows)]
const SCROLL_STRIP_HEIGHT: i32 = 64;
#[cfg(windows)]
const SCROLL_STRIP_COUNT: usize = 96;
#[cfg(windows)]
struct ScrollBands {
    bounds: Rect,
    height: i32,
    strips: Vec<(Rect, Surface)>,
}

#[cfg(windows)]
impl ScrollBands {
    fn new(bounds: Rect) -> Option<Self> {
        if !(1..=4096).contains(&bounds.w) || bounds.h <= 0 {
            return None;
        }
        let height = (SCROLL_STRIP_PIXELS / bounds.w).min(SCROLL_STRIP_HEIGHT);
        Some(Self {
            bounds,
            height,
            strips: Vec::new(),
        })
    }

    fn count(&self) -> usize {
        (self.bounds.h as usize).div_ceil(self.height as usize)
    }

    fn next(&self) -> Option<Rect> {
        let y = self
            .strips
            .last()
            .map_or(self.bounds.y, |(r, _)| bottom(*r));
        let h = (bottom(self.bounds) - y).min(self.height);
        (h > 0).then_some(Rect::new(self.bounds.x, y, self.bounds.w, h))
    }

    unsafe fn prime_one(
        &mut self,
        reference: HDC,
        items: &[Item],
        painter: &SettingsPainter<'_>,
        base: u32,
    ) -> bool {
        let Some(r) = self.next() else {
            return true;
        };
        let mut count = 0;
        let mut label_bytes = 0usize;
        for item in raster_items(items, r) {
            count += 1;
            if let Item::Text(_, text, ..) = item {
                label_bytes = label_bytes.saturating_add(text.len());
            }
            if count > 96 || label_bytes > 16 * 1024 {
                return false;
            }
        }
        let Some(bitmap) = (unsafe { Surface::new(reference, r) }) else {
            return false;
        };
        unsafe {
            if !fill(bitmap.dc, r, base)
                || IntersectClipRect(bitmap.dc, r.x, r.y, right(r), bottom(r)) <= NULLREGION as i32
            {
                return false;
            }
            SetBkMode(bitmap.dc, TRANSPARENT as i32);
            draw_items(
                bitmap.dc,
                items,
                painter.layout.dpi,
                painter.palette,
                &painter.fonts,
            );
        }
        self.strips.push((r, bitmap));
        true
    }

    unsafe fn blit(&self, target: HDC, source: Rect, scroll: i32) -> bool {
        if intersection(self.bounds, source) != Some(source) || self.next().is_some() {
            return false;
        }
        self.strips.iter().all(|(bounds, raster)| {
            let Some(src) = intersection(*bounds, source) else {
                return true;
            };
            unsafe {
                BitBlt(
                    target,
                    src.x,
                    src.y - scroll,
                    src.w,
                    src.h,
                    raster.dc,
                    src.x,
                    src.y,
                    SRCCOPY,
                ) != 0
            }
        })
    }
}

#[cfg(windows)]
struct ScrollRaster {
    key: RasterKey,
    fonts: Rc<Fonts>,
    document_items: Vec<Item>,
    document: ScrollBands,
    chrome: Option<(ScrollBands, Vec<Item>)>,
}
#[cfg(windows)]
impl ScrollRaster {
    fn matches(&self, key: RasterKey, painter: &SettingsPainter<'_>) -> bool {
        let l = painter.layout;
        self.key == key
            && Rc::ptr_eq(&self.fonts, &painter.fonts)
            && self.document_items.len() == l.body_items.len()
            && self
                .document_items
                .iter()
                .zip(&l.body_items)
                .all(|(stored, live)| same_scrolled_item(stored, live, l.scroll))
            && self
                .chrome
                .as_ref()
                .is_none_or(|(_, items)| items == &l.static_items)
    }

    fn plan(painter: &SettingsPainter<'_>, key: RasterKey, document: Rect) -> Option<Self> {
        let l = painter.layout;
        let mut label_bytes = 0usize;
        let mut items = Vec::with_capacity(l.body_items.len());
        for item in &l.body_items {
            if let Item::Text(_, text, ..) = item {
                label_bytes = label_bytes.checked_add(text.len())?;
                if label_bytes > 256 * 1024 {
                    return None;
                }
            }
            let mut normal = item.clone();
            normal.moved_y(l.scroll);
            let r = normal.bounds();
            if r.w > 0 && r.h > 0 && intersection(r, document) != Some(r) {
                return None;
            }
            items.push(normal);
        }

        // The document and optional chrome share one ~16 MiB GDI budget.
        let combined = i64::from(document.w) * i64::from(document.h)
            + i64::from(l.client.w) * i64::from(l.client.h);
        let document = ScrollBands::new(document)?;
        if document.count() > SCROLL_STRIP_COUNT {
            return None;
        }
        let chrome = if chrome_cache_fits(l.client) && combined <= MAX_PANEL_PIXELS as i64 {
            ScrollBands::new(l.client)
                .filter(|bands| document.count() + bands.count() <= SCROLL_STRIP_COUNT)
                .map(|bands| (bands, l.static_items.clone()))
        } else {
            None
        };
        Some(Self {
            key,
            fonts: Rc::clone(&painter.fonts),
            document_items: items,
            document,
            chrome,
        })
    }

    fn ready(&self) -> bool {
        self.document.next().is_none()
            && self
                .chrome
                .as_ref()
                .is_none_or(|(bands, _)| bands.next().is_none())
    }

    fn retire_one(&mut self) -> bool {
        if let Some((chrome, _)) = &mut self.chrome
            && chrome.strips.pop().is_some()
        {
            return true;
        }
        self.document.strips.pop().is_some()
    }

    unsafe fn prime_one(&mut self, reference: HDC, painter: &SettingsPainter<'_>) -> bool {
        if self.document.next().is_some() {
            return unsafe {
                self.document.prime_one(
                    reference,
                    &self.document_items,
                    painter,
                    painter.palette.surface,
                )
            };
        }
        if let Some((chrome, items)) = &mut self.chrome {
            return unsafe {
                chrome.prime_one(reference, items, painter, painter.palette.background)
            };
        }
        true
    }
}

#[cfg(windows)]
unsafe fn scroll_key(
    reference: HDC,
    painter: &SettingsPainter<'_>,
    monitor: usize,
    document: Rect,
) -> Option<RasterKey> {
    if reference.is_null()
        || painter.fonts.0.iter().any(|font| font.is_null())
        || unsafe {
            GetGraphicsMode(reference) != GM_COMPATIBLE
                || GetMapMode(reference) != MM_TEXT
                || GetDeviceCaps(reference, BITSPIXEL as i32) != 32
                || GetDeviceCaps(reference, PLANES as i32) != 1
        }
    {
        return None;
    }
    // A default compatible memory DC has a monochrome stock bitmap,
    // even on a 32-bit display. Don't create strips from that reference.
    if unsafe { GetObjectType(reference) } == OBJ_MEMDC as u32 {
        let mut bitmap = BITMAP::default();
        if unsafe {
            GetObjectW(
                GetCurrentObject(reference, OBJ_BITMAP as u32),
                size_of::<BITMAP>() as i32,
                (&mut bitmap as *mut BITMAP).cast(),
            )
        } != size_of::<BITMAP>() as i32
            || bitmap.bmBitsPixel != 32
            || bitmap.bmPlanes != 1
        {
            return None;
        }
    }
    let l = painter.layout;
    let device = |r: Rect| DeviceRect::new(r.x, r.y, r.w, r.h);
    let region = SettingsMotionRegion {
        clip: device(l.viewport),
        content: device(document),
        contour: l
            .sheet_contour()
            .map(|(r, radius)| PanelContour::new(device(r), radius)),
    };
    let mut key = unsafe { RasterKey::new(reference, painter, monitor, region) };
    key.scroll = 0;
    key.rail = None;
    key.fixed_focus = None;
    key.body_focus = None;
    Some(key)
}

#[cfg(windows)]
impl SettingsRasterCache {
    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn clear_entrance(&mut self) {
        self.entry = None;
        self.last_scroll = None;
    }

    pub(crate) fn clear_scroll(&mut self) {
        self.scroll = None;
        self.scroll_rejected = None;
    }

    // Only called by the owning window's idle scheduler, never during
    // a paint or an active gesture. Planning, allocating one strip, and
    // retiring one stale strip are deliberately distinct work steps.
    pub(crate) unsafe fn prime_scroll_step(
        &mut self,
        reference: HDC,
        painter: &SettingsPainter<'_>,
        monitor: usize,
    ) -> ScrollWarmStep {
        let pending = scroll_document(painter.layout).and_then(|(doc, _)| {
            unsafe { scroll_key(reference, painter, monitor, doc) }.map(|key| (doc, key))
        });
        let Some((doc, key)) = pending else {
            if self.scroll.as_mut().is_some_and(ScrollRaster::retire_one) {
                return ScrollWarmStep::More;
            }
            self.clear_scroll();
            return ScrollWarmStep::Unavailable;
        };
        if self.scroll_rejected == Some(key) {
            if self.scroll.as_mut().is_some_and(ScrollRaster::retire_one) {
                return ScrollWarmStep::More;
            }
            self.scroll = None;
            return ScrollWarmStep::Unavailable;
        }
        self.scroll_rejected = None;
        if let Some(raster) = &mut self.scroll {
            if !raster.matches(key, painter) {
                if raster.retire_one() {
                    return ScrollWarmStep::More;
                }
                self.scroll = None;
                return ScrollWarmStep::More;
            }
            if raster.ready() {
                return ScrollWarmStep::Ready;
            }
            if !unsafe { raster.prime_one(reference, painter) } {
                self.scroll_rejected = Some(key);
                return ScrollWarmStep::More;
            }
            return if raster.ready() {
                ScrollWarmStep::Ready
            } else {
                ScrollWarmStep::More
            };
        }
        self.scroll = ScrollRaster::plan(painter, key, doc);
        if self.scroll.is_none() {
            self.scroll_rejected = Some(key);
            return ScrollWarmStep::Unavailable;
        }
        ScrollWarmStep::More
    }

    /// Read a completely warmed immutable bank or let the caller draw the
    /// ordinary frame. No capture/rebuild/retirement work is done here;
    /// cold and partially warmed gestures never pay rasterization on paint.
    pub(crate) unsafe fn paint_scroll(
        &mut self,
        target: HDC,
        painter: &SettingsPainter<'_>,
        monitor: usize,
    ) -> bool {
        let Some(raster) = self.scroll.as_ref().filter(|bank| bank.ready()) else {
            return false;
        };
        if target.is_null() || unsafe { GetObjectType(target) } != OBJ_MEMDC as u32 {
            return false;
        }
        let l = painter.layout;
        let Some((doc, dst)) = scroll_document(l) else {
            return false;
        };
        let Some(key) = (unsafe { scroll_key(target, painter, monitor, doc) }) else {
            return false;
        };
        if self.scroll_rejected == Some(key) || !raster.matches(key, painter) {
            return false;
        }
        let Some(source_y) = dst.y.checked_add(l.scroll) else {
            return false;
        };
        let backdrop = match raster.chrome.as_ref() {
            Some((chrome, _)) => unsafe { chrome.blit(target, l.client, 0) },
            None => unsafe { painter.draw(target, PanelPaint::ScrollBackdrop) },
        };
        let composed = backdrop
            && unsafe {
                let source = Rect::new(dst.x, source_y, dst.w, dst.h);
                raster.document.blit(target, source, l.scroll)
                    && painter.draw(target, PanelPaint::ScrollOverlays)
            };
        if !composed {
            // Do not destroy a generation of surfaces inside an active
            // frame after a device failure. Idle will retire the stale bank.
            self.scroll_rejected = Some(key);
        }
        composed
    }

    /// Returns false for any disqualified frame so the caller can render
    /// the real ordinary animation instead. Neither stale nor incomplete
    /// source pixels are published as evidence of a transform.
    pub(crate) unsafe fn paint_active(
        &mut self,
        target: HDC,
        painter: &SettingsPainter<'_>,
        monitor: usize,
        region: SettingsMotionRegion,
        frame: Frame,
    ) -> bool {
        self.clear_scroll();
        let l = painter.layout;
        if self
            .last_scroll
            .replace(l.scroll)
            .is_some_and(|old| old != l.scroll)
            || painter.fonts.0.iter().any(|font| font.is_null())
        {
            // A dragged thumb isn't necessarily an active easing; decline
            // to repeatedly capture a changing pane in that case, too.
            self.entry = None;
            return false;
        }
        let key = unsafe { RasterKey::new(target, painter, monitor, region) };
        if self
            .entry
            .as_ref()
            .is_some_and(|entry| !entry.matches(key, l))
        {
            self.entry = None;
        }
        if self.entry.is_none() {
            self.entry = unsafe { RasterEntry::capture(target, painter, key) };
        }
        let Some(entry) = self.entry.as_mut() else {
            return false;
        };
        let chrome = entry
            .chrome
            .as_ref()
            .is_some_and(|source| unsafe { source.copy_to(target, l.client) });
        if !chrome && !unsafe { painter.draw_chrome(target) } {
            return false;
        }
        // An initial zero-alpha frame must not pay to rasterize the body.
        if frame.opacity.is_finite()
            && frame.opacity.clamp(0.0, 1.0) * 255.0 >= 0.5
            && !entry.tried_body
        {
            entry.tried_body = true;
            entry.body = entry.body_bounds.and_then(|bounds| unsafe {
                SettingsBodyRaster::capture(target, bounds, painter.palette.surface, |source| {
                    painter.draw_body(source)
                })
            });
            if entry.body.is_none() {
                entry.body_items = None;
            }
        }
        if let Some(source) = entry.body.as_ref() {
            // On a failed cached blit let the caller redraw fresh chrome
            // before retrying, so no GDI failure can blend over a partial pass.
            return unsafe {
                source.paint(
                    target,
                    region.clip,
                    region.content,
                    region.contour,
                    l.dpi,
                    frame,
                )
            };
        }
        // Keep the stationary layer when the bounded body cannot be cached.
        unsafe {
            composite_settings_body(
                target,
                region.clip,
                region.content,
                region.contour,
                l.dpi,
                frame,
                painter.palette.surface,
                |source| painter.draw_body(source),
            )
        }
    }
}

/// Keep the static test entry point identical to a normal Settings frame.
#[cfg(all(windows, test))]
unsafe fn draw(
    dc: HDC,
    l: &SettingsLayout,
    _s: &Snapshot,
    palette: Palette,
    focused: Option<SettingsHit>,
) {
    unsafe { SettingsPainter::new(l, palette, focused).draw_complete(dc) };
}

#[cfg(windows)]
#[derive(Clone, Copy, PartialEq, Eq)]
enum PanelPaint {
    Complete,
    Chrome,
    CapturedBody,
    ScrollBackdrop,
    ScrollOverlays,
}

#[cfg(windows)]
unsafe fn draw_layers(
    dc: HDC,
    l: &SettingsLayout,
    palette: Palette,
    focused: Option<SettingsHit>,
    paint: PanelPaint,
    fonts: &Fonts,
) -> bool {
    if dc.is_null() {
        return false;
    }
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return false;
    }
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        if paint == PanelPaint::CapturedBody {
            draw_items(dc, &l.body_items, l.dpi, palette, fonts);
            draw_panel_focus(dc, &l.targets[l.static_target_count..], l.dpi, focused);
        } else {
            let client = l.client;
            if client.w <= 0
                || client.h <= 0
                || IntersectClipRect(dc, client.x, client.y, right(client), bottom(client)) <= 1
            {
                RestoreDC(dc, saved);
                return false;
            }
            if paint != PanelPaint::ScrollOverlays {
                draw_items(dc, &l.static_items, l.dpi, palette, fonts);
            }
            if paint == PanelPaint::ScrollBackdrop {
                return RestoreDC(dc, saved) != 0;
            }
            let clip = SaveDC(dc);
            if clip != 0 {
                let v = l.viewport;
                if v.w > 0 && v.h > 0 && IntersectClipRect(dc, v.x, v.y, right(v), bottom(v)) > 1 {
                    if paint == PanelPaint::Complete {
                        draw_items(dc, &l.body_items, l.dpi, palette, fonts);
                    }
                    if let Some(scrollbar) = l.scrollbar() {
                        let p = |n| px(l.dpi, n);
                        let rail = scrollbar.track.inset(p(3), 0);
                        let thumb = scrollbar.thumb.inset(p(2), 0);
                        shape(dc, rail, p(3), palette.muted, None);
                        shape(
                            dc,
                            thumb,
                            p(4),
                            crate::theme::mix(palette.border, palette.secondary_text, 48),
                            None,
                        );
                    }
                }
                RestoreDC(dc, clip);
            }
            let targets = if matches!(paint, PanelPaint::Complete | PanelPaint::ScrollOverlays) {
                &l.targets
            } else {
                &l.targets[..l.static_target_count]
            };
            if paint == PanelPaint::ScrollOverlays && focused.is_some() {
                // The bitmap restores chrome pixels, not the DC state that
                // ordinary static text leaves before the inner body/rail
                // SaveDC. Native XOR focus uses that foreground color.
                // Reproduce only the last static text write under this
                // exact client/dirty clip; no synthetic color if none drew.
                if let Some(ink) = last_static_text_ink(dc, &l.static_items, palette) {
                    SetTextColor(dc, ink);
                }
            }
            draw_panel_focus(dc, targets, l.dpi, focused);
        }
        RestoreDC(dc, saved) != 0
    }
}

#[cfg(windows)]
unsafe fn draw_panel_focus(
    dc: HDC,
    targets: &[SettingsTarget],
    dpi: u32,
    focused: Option<SettingsHit>,
) {
    if let Some(t) = targets.iter().find(|t| Some(t.hit) == focused) {
        let r = t.rect.inset(px(dpi, 2), px(dpi, 2)).win();
        unsafe { DrawFocusRect(dc, &r) };
    }
}

#[cfg(windows)]
unsafe fn item_clip(dc: HDC) -> Result<Option<Rect>, ()> {
    let mut raw_clip = RECT::default();
    match unsafe { GetClipBox(dc, &mut raw_clip) } {
        0 => Ok(None), // GDI query error: ordinary drawing visits all items
        1 => Err(()),  // empty region: no draw or foreground change
        _ => Ok(Some(Rect::from_win(raw_clip))),
    }
}

#[cfg(windows)]
unsafe fn last_static_text_ink(dc: HDC, items: &[Item], palette: Palette) -> Option<u32> {
    let clip = unsafe { item_clip(dc) }.ok()?;
    items.iter().rev().find_map(|item| match item {
        Item::Text(r, _, _, ink, ..)
            if r.w > 0 && r.h > 0 && clip.is_none_or(|c| intersection(c, *r).is_some()) =>
        {
            Some(ink.get(palette))
        }
        _ => None,
    })
}

#[cfg(windows)]
unsafe fn draw_items(dc: HDC, items: &[Item], dpi: u32, p: Palette, f: &Fonts) {
    let Ok(clip) = (unsafe { item_clip(dc) }) else {
        return;
    };
    for i in items {
        // In particular, do not allocate rounded-card raster buffers for
        // items outside the inverse-clipped source or current dirty area.
        if clip.is_some_and(|r| intersection(r, i.bounds()).is_none()) {
            continue;
        }
        unsafe {
            match i {
                Item::Surface(r, round, fill, stroke) => {
                    shape(dc, *r, *round, fill.get(p), stroke.map(|s| s.get(p)))
                }
                Item::Text(r, label, ty, tone, wrap, center) => {
                    if r.w <= 0 || r.h <= 0 {
                        continue;
                    }
                    let font = f.get(*ty);
                    let old = if font.is_null() {
                        std::ptr::null_mut()
                    } else {
                        SelectObject(dc, font)
                    };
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
                    if !old.is_null() && old as isize != -1 {
                        SelectObject(dc, old);
                    }
                }
                Item::Glyph(r, ico, n, c) => {
                    crate::icons::draw(dc, *ico, r.win(), *n, dpi, c.get(p))
                }
                Item::AppIcon(r) => {
                    crate::app_icon::draw_app_icon(dc, r.win());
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
        if radius > 0 && crate::native_aa::rounded_box(dc, r.win(), radius, background, stroke) {
            return;
        }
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
    #[cfg(windows)]
    fn test_motion_region(l: &SettingsLayout) -> SettingsMotionRegion {
        let device = |r: Rect| DeviceRect::new(r.x, r.y, r.w, r.h);
        let mut clip = l.viewport;
        if let Some(bar) = l.scrollbar() {
            clip.w = (bar.track.x - clip.x - 1).clamp(0, clip.w);
        }
        SettingsMotionRegion {
            clip: device(clip),
            content: device(l.motion_content().unwrap()),
            contour: l
                .sheet_contour()
                .map(|(sheet, radius)| PanelContour::new(device(sheet), radius)),
        }
    }

    #[cfg(windows)]
    fn exact_test_bitmap(dc: HDC, r: Rect) -> Vec<u32> {
        use std::{ffi::c_void, mem::size_of, slice};
        unsafe {
            GdiFlush();
            let bitmap = GetCurrentObject(dc, OBJ_BITMAP as u32);
            let mut section = DIBSECTION::default();
            assert_eq!(
                GetObjectW(
                    bitmap,
                    size_of::<DIBSECTION>() as i32,
                    (&mut section as *mut DIBSECTION).cast::<c_void>()
                ),
                size_of::<DIBSECTION>() as i32
            );
            // GDI normalizes the queried header on some Windows builds,
            // although Pixels::new requested a top-down DIB (negative height).
            // The test verifies actual row order with asymmetric GDI markers.
            assert_eq!(section.dsBmih.biHeight.unsigned_abs(), r.h as u32);
            assert_eq!(section.dsBmih.biWidth, r.w);
            assert_eq!(section.dsBm.bmHeight.unsigned_abs(), r.h as u32);
            assert_eq!(section.dsBm.bmWidth, r.w);
            assert_eq!(section.dsBm.bmBitsPixel, 32);
            assert!(section.dsBm.bmWidthBytes > 0 && section.dsBm.bmWidthBytes % 4 == 0);
            let pitch = (section.dsBm.bmWidthBytes / 4) as usize;
            assert!(pitch >= r.w as usize && !section.dsBm.bmBits.is_null());
            let raw =
                slice::from_raw_parts(section.dsBm.bmBits.cast::<u32>(), pitch * r.h as usize);
            raw.chunks_exact(pitch)
                .flat_map(|row| row[..r.w as usize].iter().map(|argb| argb & 0x00ff_ffff))
                .collect()
        }
    }

    #[cfg(windows)]
    #[test]
    fn stable_settings_layers_match_uncached_pixels_at_real_dpi_and_dirty_clips() {
        use crate::motion_surface::tests::Pixels;
        let s = snapshot();
        let mut frames = [
            Frame {
                opacity: 0.0,
                offset_y: 12.0,
                scale: 0.99,
                ..Frame::SHOWN
            },
            Frame {
                opacity: 0.31,
                offset_y: 8.28,
                scale: 0.9931,
                ..Frame::SHOWN
            },
            Frame {
                opacity: 0.72,
                offset_y: 3.36,
                scale: 0.9972,
                ..Frame::SHOWN
            },
            Frame {
                opacity: 0.9986,
                offset_y: 0.012,
                scale: 0.99998,
                ..Frame::SHOWN
            },
            Frame::SHOWN,
        ];
        for (dpi, dark, scroll) in [(96, false, 0), (144, true, 216)] {
            let r = Rect::new(0, 0, px(dpi, 960), px(dpi, 490));
            let layout =
                SettingsLayout::new(r, dpi, Section::Language, scroll, &s, PanelCaps::default());
            let region = test_motion_region(&layout);
            let palette = Palette::standard(dark);
            let painter = SettingsPainter::new(&layout, palette, Some(SettingsHit::Back));
            let mut cache = SettingsRasterCache::default();
            let canvas = Pixels::new(r.w, r.h);
            let expected_canvas = Pixels::new(r.w, r.h);
            for dc in [canvas.dc, expected_canvas.dc] {
                // Prove the real memory order independent of GetObjectW's
                // normalized header sign. Each frame re-seeds every pixel,
                // so these setup marks do not mask any compared RGB.
                let (top, bottom) = (0x00171717, 0x00d3d3d3);
                unsafe {
                    assert_ne!(SetPixelV(dc, 0, 0, top), 0);
                    assert_ne!(SetPixelV(dc, 0, r.h - 1, bottom), 0);
                }
                let raw = exact_test_bitmap(dc, r);
                assert_eq!(
                    raw[0], top,
                    "DPI {dpi}: first DIB row is not native client y=0"
                );
                assert_eq!(
                    raw[(r.h as usize - 1) * r.w as usize],
                    bottom,
                    "DPI {dpi}: last DIB row is not native client y={}",
                    r.h - 1
                );
            }
            for (index, frame) in frames.into_iter().enumerate() {
                // Deliberately leave both rounded corners and a clipped
                // right/bottom region untouched on alternate samples.
                let dirty = if index % 2 == 0 {
                    r
                } else {
                    Rect::new(
                        layout.viewport.x,
                        layout.viewport.y,
                        layout.viewport.w * 2 / 3,
                        layout.viewport.h * 3 / 4,
                    )
                };
                unsafe {
                    for dc in [canvas.dc, expected_canvas.dc] {
                        assert!(fill(dc, r, 0x00bc12af));
                    }
                    let a = SaveDC(canvas.dc);
                    let b = SaveDC(expected_canvas.dc);
                    assert_ne!(a, 0);
                    assert_ne!(b, 0);
                    for dc in [canvas.dc, expected_canvas.dc] {
                        assert!(
                            IntersectClipRect(dc, dirty.x, dirty.y, right(dirty), bottom(dirty))
                                > 1
                        );
                    }
                    assert!(cache.paint_active(canvas.dc, &painter, 1, region, frame));
                    assert!(painter.draw_chrome(expected_canvas.dc));
                    assert!(composite_settings_body(
                        expected_canvas.dc,
                        region.clip,
                        region.content,
                        region.contour,
                        dpi,
                        frame,
                        palette.surface,
                        |source| painter.draw_body(source),
                    ));
                    assert_ne!(RestoreDC(canvas.dc, a), 0);
                    assert_ne!(RestoreDC(expected_canvas.dc, b), 0);
                }
                let have = exact_test_bitmap(canvas.dc, r);
                let want = exact_test_bitmap(expected_canvas.dc, r);
                assert_eq!(have.len(), (r.w as usize) * (r.h as usize));
                assert_eq!(have.len(), want.len());
                if let Some(i) = have.iter().zip(&want).position(|(a, b)| a != b) {
                    let differs = have.iter().zip(&want).filter(|(a, b)| a != b).count();
                    panic!(
                        "DPI {dpi}, dark={dark}, scroll={}, frame {index} {frame:?}, dirty={dirty:?}: {differs}/{} RGB pixels differ; first ({}, {}): cached #{:06x}, ordinary #{:06x}",
                        layout.scroll,
                        have.len(),
                        i % r.w as usize,
                        i / r.w as usize,
                        have[i],
                        want[i]
                    );
                }
            }
            let warmed = cache.entry.as_ref().unwrap();
            assert!(warmed.chrome.is_some() && warmed.body.is_some());
            let bounds = warmed.body_bounds.unwrap();
            assert!(i64::from(bounds.w) * i64::from(bounds.h) <= MAX_PANEL_PIXELS as i64);
            cache.clear();
            assert!(cache.entry.is_none() && cache.last_scroll.is_none());
            frames.swap(1, 2);
        }
    }

    #[cfg(windows)]
    #[test]
    fn backup_scroll_raster_matches_the_ordinary_pane_at_exact_offsets() {
        use crate::motion_surface::tests::Pixels;
        let mut s = snapshot();
        s.language = Language::Russian;
        let mut status = example_backup();
        status.sources = (0..5)
            .map(|ix| BackupSourceStatus {
                id: 100 + ix,
                path: PathBuf::from(format!("C:/Synthetic Inputs/{ix}/Отчёты")),
            })
            .collect();
        let make = |dpi, status: &BackupPanelStatus, y, note| {
            SettingsLayout::new_with_feedback(
                Rect::new(0, 0, px(dpi, 970), px(dpi, 510)),
                dpi,
                Section::Backup,
                y,
                &s,
                PanelCaps {
                    show_backups: true,
                    ..Default::default()
                },
                Some(status),
                None,
                PanelFeedback {
                    host: note,
                    backup_error: None,
                },
            )
        };
        for (dpi, dark) in [(96, false), (144, true)] {
            let finish = make(dpi, &status, i32::MAX, "Synthetic backup status A");
            let client = finish.client;
            let max = finish.max_scroll;
            assert!(
                max >= px(dpi, 200),
                "fixture must use a genuinely long Backup pane"
            );
            let cached = Pixels::new(client.w, client.h);
            let ordinary = Pixels::new(client.w, client.h);
            let mut cache = SettingsRasterCache::default();
            let mut warm_document = None;
            let mut changed_status = status.clone();
            changed_status.sources[1].path = PathBuf::from("C:/Synthetic Inputs/1/Замена");
            for trial in 0..6 {
                let y = [0, px(dpi, 37), max / 2, max, px(dpi, 51), max / 3][trial];
                let (data, note) = if trial < 4 {
                    (&status, "Synthetic backup status A")
                } else {
                    (&changed_status, "Synthetic backup status B")
                };
                let l = make(dpi, data, y, note);
                assert_eq!(l.scroll, y);
                let focus = l
                    .targets()
                    .iter()
                    .find(|t| trial % 2 == 1 && matches!(t.hit, SettingsHit::BackupRemoveRoot(_)))
                    .map(|t| t.hit)
                    .or(Some(SettingsHit::Back));
                let p = SettingsPainter::new(&l, Palette::standard(dark), focus);
                let count = |cache: &SettingsRasterCache| {
                    cache.scroll.as_ref().map_or(0, |bank| {
                        bank.document.strips.len()
                            + bank
                                .chrome
                                .as_ref()
                                .map_or(0, |(bands, _)| bands.strips.len())
                    })
                };
                unsafe {
                    if trial == 0 || trial == 4 {
                        // A first visible paint must use the ordinary path:
                        // neither no bank nor a stale bank may rasterize here.
                        assert!(fill(cached.dc, client, 0x0071249b));
                        let before = count(&cache);
                        assert!(!cache.paint_scroll(cached.dc, &p, 1));
                        assert_eq!(count(&cache), before);
                        assert_eq!(GetPixel(cached.dc, 18, 14), 0x0071249b);
                        assert!(p.draw_complete(cached.dc));
                        if trial == 0 {
                            assert_eq!(
                                cache.prime_scroll_step(cached.dc, &p, 1),
                                ScrollWarmStep::More
                            );
                            assert_eq!(count(&cache), 0, "planning rasterized a strip");
                            assert_eq!(
                                cache.prime_scroll_step(cached.dc, &p, 1),
                                ScrollWarmStep::More
                            );
                            assert_eq!(count(&cache), 1);
                            assert!(!cache.paint_scroll(cached.dc, &p, 1));
                            assert_eq!(count(&cache), 1, "active paint advanced partial warming");
                        }
                    }
                    let mut ready = false;
                    for _ in 0..(SCROLL_STRIP_COUNT * 2 + 4) {
                        let before = count(&cache);
                        let completion = cache.prime_scroll_step(cached.dc, &p, 1);
                        let after = count(&cache);
                        assert!(
                            after.abs_diff(before) <= 1,
                            "one idle step moved multiple strips"
                        );
                        match completion {
                            ScrollWarmStep::More => {}
                            ScrollWarmStep::Ready => {
                                ready = true;
                                break;
                            }
                            ScrollWarmStep::Unavailable => panic!(
                                "five-root Backup warming refused at {dpi} DPI, trial {trial}"
                            ),
                        }
                    }
                    assert!(ready && count(&cache) >= 2 && count(&cache) <= SCROLL_STRIP_COUNT);
                    let mut slots = [0; 2];
                    for (idx, target) in [cached.dc, ordinary.dc].into_iter().enumerate() {
                        assert!(fill(target, client, 0x0071249b));
                        slots[idx] = SaveDC(target);
                        assert_ne!(slots[idx], 0);
                        // A viewport-only dirty paint sees no static labels.
                        // Both paths must then preserve the incoming focus ink.
                        if trial % 2 == 1 {
                            assert_ne!(SetTextColor(target, 0x000e2034), u32::MAX);
                        }
                        let clip = if trial % 2 == 0 {
                            client
                        } else {
                            Rect::new(
                                l.viewport.x - px(dpi, 1),
                                l.viewport.y,
                                l.viewport.w,
                                l.viewport.h,
                            )
                        };
                        assert!(
                            IntersectClipRect(target, clip.x, clip.y, right(clip), bottom(clip))
                                > 1
                        );
                        if trial == 2 {
                            let hole = l.viewport.inset(px(dpi, 31), px(dpi, 61));
                            assert!(
                                ExcludeClipRect(
                                    target,
                                    hole.x,
                                    hole.y,
                                    hole.x + px(dpi, 20),
                                    hole.y + px(dpi, 17),
                                ) > 1,
                            );
                        }
                    }
                    assert!(
                        cache.paint_scroll(cached.dc, &p, 1),
                        "DPI {dpi}, trial {trial} fell back instead of using the native scroll layer"
                    );
                    assert!(p.draw_complete(ordinary.dc));
                    assert_ne!(RestoreDC(cached.dc, slots[0]), 0);
                    assert_ne!(RestoreDC(ordinary.dc, slots[1]), 0);
                }
                let have = exact_test_bitmap(cached.dc, client);
                let want = exact_test_bitmap(ordinary.dc, client);
                if let Some(index) = have.iter().zip(&want).position(|(a, b)| a != b) {
                    panic!(
                        "Backup scroll pixel changed at {dpi} DPI, trial {trial}, offset={y}, ({},{}): {:06X} vs {:06X}",
                        index % client.w as usize,
                        index / client.w as usize,
                        have[index],
                        want[index],
                    );
                }
                let scroll = cache.scroll.as_ref().unwrap();
                if trial == 0 {
                    warm_document = Some(scroll.document.strips[0].1.dc);
                } else if trial < 4 {
                    assert_eq!(
                        Some(scroll.document.strips[0].1.dc),
                        warm_document,
                        "translation, rail or focus caused a scroll document rebuild",
                    );
                }
                if trial >= 4 {
                    assert!(
                        scroll.document_items.iter().any(|item| {
                            matches!(item, Item::Text(_, text, ..) if text.contains("Замена"))
                        }),
                        "cached scroll pane did not rebuild for the latest source label"
                    );
                }
                assert!(cache.entry.is_none());
            }
            cache.clear_scroll();
            assert!(cache.scroll.is_none() && cache.scroll_rejected.is_none());
            cache.clear();
        }
    }

    #[cfg(windows)]
    #[test]
    fn scroll_strips_are_capped_and_match_rounded_ink_and_text_across_every_seam() {
        use crate::motion_surface::tests::Pixels;
        let frame = Rect::new(0, 0, 310, 169);
        let items = [
            Item::Surface(
                Rect::new(9, 47, 281, 86),
                22,
                Tone::Muted,
                Some(Tone::Border),
            ),
            Item::Text(
                Rect::new(19, 43, 238, 44),
                "Русский текст / rounded seam".into(),
                Type::Title,
                Tone::Text,
                false,
                false,
            ),
            Item::Glyph(Rect::new(241, 95, 36, 51), Icon::Cloud, 29, Tone::AccentInk),
        ];
        for (dpi, dark) in [(96, false), (144, true)] {
            let l = SettingsLayout::new(
                frame,
                dpi,
                Section::Backup,
                0,
                &snapshot(),
                PanelCaps::default(),
            );
            let p = Palette::standard(dark);
            let painter = SettingsPainter::new(&l, p, None);
            let warmed = Pixels::new(frame.w, frame.h);
            let direct = Pixels::new(frame.w, frame.h);
            let mut strips = ScrollBands::new(frame).unwrap();
            assert_eq!(strips.height, 64);
            assert_eq!(strips.count(), 3);
            for y in [64, 128] {
                assert!(
                    items
                        .iter()
                        .any(|i| i.bounds().y < y && bottom(i.bounds()) > y)
                );
            }
            unsafe {
                for index in 0..3 {
                    assert_eq!(strips.strips.len(), index);
                    assert!(strips.prime_one(warmed.dc, &items, &painter, p.surface));
                }
                assert!(strips.next().is_none());
                for shift in [0, 11, 33] {
                    let source = Rect::new(0, shift, frame.w, frame.h - shift);
                    assert!(fill(warmed.dc, frame, p.surface));
                    assert!(fill(direct.dc, frame, p.surface));
                    assert!(strips.blit(warmed.dc, source, shift));
                    let moved = items.clone().map(|mut i| {
                        i.moved_y(-shift);
                        i
                    });
                    SetBkMode(direct.dc, TRANSPARENT as i32);
                    draw_items(direct.dc, &moved, dpi, p, &painter.fonts);
                    let have = exact_test_bitmap(warmed.dc, frame);
                    let want = exact_test_bitmap(direct.dc, frame);
                    if let Some(i) = have.iter().zip(&want).position(|(a, b)| a != b) {
                        panic!(
                            "Strip seam at {dpi} DPI, dark={dark}, offset={shift}, ({},{}): {:06X} vs {:06X}",
                            i % frame.w as usize,
                            i / frame.w as usize,
                            have[i],
                            want[i],
                        );
                    }
                }
            }
        }
        let wide = ScrollBands::new(Rect::new(0, 0, 3_840, 2_160)).unwrap();
        assert!(wide.height <= SCROLL_STRIP_HEIGHT);
        assert!(wide.bounds.w * wide.height <= SCROLL_STRIP_PIXELS);
        assert!(ScrollBands::new(Rect::new(0, 0, 4_097, 900)).is_none());
    }

    #[cfg(windows)]
    #[test]
    fn stable_layers_reject_changed_labels_palette_focus_monitor_font_and_geometry() {
        use crate::motion_surface::tests::Pixels;
        let s = snapshot();
        let r = Rect::new(0, 0, 910, 392);
        let backup = example_backup();
        let make = |text, scroll, rect| {
            SettingsLayout::new_with_feedback(
                rect,
                96,
                Section::Backup,
                scroll,
                &s,
                PanelCaps::default(),
                Some(&backup),
                None,
                PanelFeedback {
                    host: text,
                    backup_error: None,
                },
            )
        };
        let first = make("Backup status A", 0, r);
        let changed = make("Backup status B", 0, r);
        assert!(
            first.max_scroll >= 75,
            "the Backup fixture must overflow at its original size"
        );
        assert_eq!(
            first.motion_content(),
            changed.motion_content(),
            "text update must exercise the exact pixel key"
        );
        let canvas = Pixels::new(r.w, r.h);
        let style = Palette::standard(false);
        let painter = SettingsPainter::new(&first, style, None);
        let candidate = |layout: &SettingsLayout, palette, focus, monitor| {
            let painter = SettingsPainter::new(layout, palette, focus);
            unsafe { RasterKey::new(canvas.dc, &painter, monitor, test_motion_region(layout)) }
        };
        let key = candidate(&first, style, None, 67);
        let entry = unsafe { RasterEntry::capture(canvas.dc, &painter, key) }.unwrap();
        assert!(entry.matches(key, &first));
        assert!(!entry.matches(candidate(&changed, style, None, 67), &changed));
        assert!(!entry.matches(candidate(&first, Palette::standard(true), None, 67), &first));
        assert!(!entry.matches(
            candidate(&first, style, Some(SettingsHit::Back), 67),
            &first
        ));
        assert!(!entry.matches(candidate(&first, style, None, 68), &first));
        let different_quality = if key.font.quality == ANTIALIASED_QUALITY as u32 {
            NONANTIALIASED_QUALITY as u32
        } else {
            ANTIALIASED_QUALITY as u32
        };
        let quality = RasterKey {
            font: FontKey {
                quality: different_quality,
                ..key.font
            },
            ..key
        };
        assert!(!entry.matches(quality, &first));
        let shrunk = make("Backup status A", 0, Rect::new(0, 0, 855, 470));
        assert!(!entry.matches(candidate(&shrunk, style, None, 67), &shrunk));
        assert!(!chrome_cache_fits(Rect::new(0, 0, 3840, 2160)));
        let mut cache = SettingsRasterCache {
            entry: Some(entry),
            last_scroll: Some(0),
            ..Default::default()
        };
        let scrolled = make("Backup status A", 75, r);
        assert_eq!(
            scrolled.client, first.client,
            "isolate scroll invalidation from resize"
        );
        assert_eq!(scrolled.max_scroll, first.max_scroll);
        assert_eq!(scrolled.scroll, 75);
        let live = SettingsPainter::new(&scrolled, style, None);
        assert!(!unsafe {
            cache.paint_active(
                canvas.dc,
                &live,
                67,
                test_motion_region(&scrolled),
                Frame::SHOWN,
            )
        });
        assert!(cache.entry.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn settings_font_banks_are_bounded_by_dpi_and_smoothing_without_dropping_a_lease() {
        let regular = FontKey {
            dpi: 96,
            quality: ANTIALIASED_QUALITY as u32,
        };
        let hi_dpi = FontKey {
            dpi: 144,
            ..regular
        };
        let smoothing_off = FontKey {
            quality: NONANTIALIASED_QUALITY as u32,
            ..regular
        };

        FONT_BANKS.with(|banks| banks.borrow_mut().clear());
        let leased = panel_fonts(regular);
        assert!(leased.0.iter().all(|font| !font.is_null()));
        assert!(Rc::ptr_eq(&leased, &panel_fonts(regular)));
        let weak = Rc::downgrade(&leased);
        let larger = panel_fonts(hi_dpi);
        let unsmoothed = panel_fonts(smoothing_off);
        assert!(!Rc::ptr_eq(&leased, &larger));
        assert!(!Rc::ptr_eq(&leased, &unsmoothed));
        assert!(!Rc::ptr_eq(&larger, &unsmoothed));
        FONT_BANKS.with(|banks| {
            let keys: Vec<_> = banks.borrow().iter().map(|bank| bank.0).collect();
            assert_eq!(keys, [hi_dpi, smoothing_off]);
        });
        // The frame lease still has a real selected-capable font, even after
        // its key no longer occupies the two-entry thread-local cache.
        assert_eq!(
            unsafe { GetObjectType(leased.get(Type::Body)) },
            OBJ_FONT as u32
        );
        drop(leased);
        assert!(weak.upgrade().is_none());
        assert!(
            std::thread::spawn(|| FONT_BANKS.with(|banks| banks.borrow().is_empty()))
                .join()
                .unwrap()
        );
    }

    #[cfg(windows)]
    #[test]
    fn cached_settings_passes_match_fresh_fonts_and_restore_the_selected_font() {
        use crate::motion_surface::tests::Pixels;

        let s = snapshot();
        let r = Rect::new(0, 0, 820, 526);
        let layout = SettingsLayout::new(r, 120, Section::Language, 0, &s, PanelCaps::default());
        let clip = layout.motion_content().unwrap();
        let mut hc = Palette::standard(true);
        hc.high_contrast = true;
        let focus = Some(SettingsHit::Back);
        for (palette, quality) in [
            (Palette::standard(false), ANTIALIASED_QUALITY as u32),
            (Palette::standard(true), ANTIALIASED_QUALITY as u32),
            (hc, NONANTIALIASED_QUALITY as u32),
        ] {
            let key = FontKey {
                dpi: layout.dpi,
                quality,
            };
            for pass in [
                PanelPaint::Complete,
                PanelPaint::Chrome,
                PanelPaint::CapturedBody,
            ] {
                let cached_canvas = Pixels::new(r.w, r.h);
                let fresh_canvas = Pixels::new(r.w, r.h);
                let painter = SettingsPainter::with_key(&layout, palette, focus, key);
                unsafe {
                    let a = GetCurrentObject(cached_canvas.dc, OBJ_FONT as u32);
                    let b = GetCurrentObject(fresh_canvas.dc, OBJ_FONT as u32);
                    assert!(!a.is_null() && !b.is_null());
                    assert!(painter.draw(cached_canvas.dc, pass));
                    assert!(draw_layers(
                        fresh_canvas.dc,
                        &layout,
                        palette,
                        focus,
                        pass,
                        &Fonts::new(key)
                    ));
                    assert_eq!(GetCurrentObject(cached_canvas.dc, OBJ_FONT as u32), a);
                    assert_eq!(GetCurrentObject(fresh_canvas.dc, OBJ_FONT as u32), b);
                    GdiFlush();
                }
                // RGB comparisons in the stationary header and the actual
                // section-title band. No use of an on-screen window.
                let bands = [
                    Rect::new(95, 8, 180, 40),
                    Rect::new(clip.x, clip.y, 250, 65),
                ];
                for area in bands {
                    let mut painted = false;
                    let first = cached_canvas.pixel(area.x, area.y);
                    for y in (area.y..bottom(area)).step_by(4) {
                        for x in (area.x..right(area)).step_by(4) {
                            let value = cached_canvas.pixel(x, y);
                            assert_ne!(value, u32::MAX);
                            assert_eq!(value, fresh_canvas.pixel(x, y));
                            painted |= value != first;
                        }
                    }
                    if (pass == PanelPaint::Chrome && area.y == bands[0].y)
                        || (pass == PanelPaint::CapturedBody && area.y == clip.y)
                        || pass == PanelPaint::Complete
                    {
                        assert!(painted, "expected visible native glyphs");
                    }
                }
            }
        }
    }

    #[test]
    fn backup_error_is_visible_in_flow_without_changing_the_rounded_sheet() {
        let s = snapshot();
        let message = "Device Backup needs a private profile in the local application data folder.";
        let host = "Copied to clipboard";
        let feedback = PanelFeedback {
            host,
            backup_error: Some(message),
        };
        let notice_rect = |layout: &SettingsLayout, label: &str, tone: Tone| {
            layout.body_items.iter().find_map(|item| match item {
                Item::Text(r, text, Type::Small, color, true, false)
                    if text == label && *color == tone =>
                {
                    Some(*r)
                }
                _ => None,
            })
        };
        for dpi in [96, 144] {
            let p = |value| px(dpi, value);
            let client = Rect::new(0, 0, p(1050), p(490));
            let base =
                SettingsLayout::new(client, dpi, Section::Backup, 0, &s, PanelCaps::default());
            let layout = |section, scroll| {
                SettingsLayout::new_with_feedback(
                    client,
                    dpi,
                    section,
                    scroll,
                    &s,
                    PanelCaps::default(),
                    None,
                    None,
                    feedback,
                )
            };
            let failed = layout(Section::Backup, 0);
            let (sheet, radius) = failed.sheet_contour().expect("rounded desktop sheet");
            assert_eq!(failed.sheet_contour(), base.sheet_contour());
            assert_eq!(failed.viewport, base.viewport);
            assert_eq!(failed.static_items.len(), base.static_items.len());
            assert!(failed.max_scroll > base.max_scroll);
            let content = failed.motion_content().expect("body remains animated");
            let error = notice_rect(&failed, message, Tone::Danger).expect("real Backup failure");
            assert_eq!(intersection(failed.viewport, error), Some(error));
            assert_eq!(intersection(content, error), Some(error));
            assert!(error.x > sheet.x + radius && right(error) < right(sheet) - radius);
            assert!(error.y > sheet.y + radius && bottom(error) < bottom(sheet) - radius);
            let status =
                notice_rect(&failed, host, Tone::Secondary).expect("ordinary feedback retained");
            assert!(status.y > bottom(error));
            let scrolled = layout(Section::Backup, p(50));
            let moved = notice_rect(&scrolled, message, Tone::Danger).unwrap();
            assert_eq!(moved.y, error.y - scrolled.scroll);
            assert_eq!(scrolled.sheet_contour(), failed.sheet_contour());
            let general = layout(Section::General, 0);
            assert_eq!(notice_rect(&general, message, Tone::Danger), None);
            assert!(notice_rect(&general, host, Tone::Secondary).is_some());
        }
    }

    #[test]
    fn compact_section_picker_preserves_host_feedback_without_mounting_the_backup_pane() {
        let s = snapshot();
        let cap = PanelCaps {
            compact_menu: true,
            ..PanelCaps::default()
        };
        let layout = SettingsLayout::new_with_feedback(
            Rect::new(0, 0, 430, 600),
            96,
            Section::Backup,
            0,
            &s,
            cap,
            None,
            None,
            PanelFeedback {
                host: "Could not sign out",
                backup_error: Some("Private Backup store is unavailable"),
            },
        );
        assert!(layout.compact);
        assert_eq!(layout.motion_content(), None);
        assert!(layout.body_items.iter().any(|item| matches!(
            item,
            Item::Text(r, text, Type::Small, Tone::Secondary, true, false)
                if text == "Could not sign out" && intersection(*r, layout.viewport) == Some(*r)
        )));
        assert!(!layout.body_items.iter().any(|item| matches!(
            item, Item::Text(_, text, _, _, _, _) if text == "Private Backup store is unavailable"
        )));
    }

    #[test]
    fn connected_settings_have_real_actions_in_all_nine_sections() {
        let mut s = snapshot();
        s.mode = Mode::TelegramWritable;
        s.scope = crate::state::Scope::Settings;
        s.capabilities.refresh = true;
        s.capabilities.restore = true;
        s.capabilities.logout = true;
        let caps = PanelCaps {
            preferences: true,
            sign_out: true,
            sync_now: true,
            sync_interval_ms: Some(30000),
            change_sync: true,
            visit_source: true,
            show_backups: true,
            network: true,
            channel_id: Some(-42),
            copy_channel: true,
            auto_start: Some(false),
            start_minimized: Some(false),
            notifications_enabled: Some(true),
            notifications_background_only: Some(true),
            notification_status: Some(NotificationAvailability::Available),
            lock_method: Some(crate::app_lock::Method::Pin),
            ..Default::default()
        };
        let backup = example_backup();
        let proxy = ProxyPanelStatus {
            can_edit: true,
            ..Default::default()
        };
        for lang in [Language::English, Language::Russian] {
            s.language = lang;
            for &section in SECTIONS {
                let layout = SettingsLayout::new_with_status(
                    Rect::new(0, 0, 1200, 3000),
                    96,
                    section,
                    0,
                    &s,
                    caps,
                    Some(&backup),
                    Some(&proxy),
                );
                assert!(
                    layout.targets.len() > layout.static_target_count,
                    "{section:?}"
                );
                for item in &layout.body_items {
                    if let Item::Text(_, text, ..) = item {
                        assert!(
                            !matches!(
                                text.trim(),
                                "Недоступно" | "Unavailable" | "Проверьте доступ" | "Check access"
                            ),
                            "{section:?}: {text}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn all_original_settings_sections_have_a_real_natural_motion_box() {
        let s = snapshot();
        assert_eq!(SECTIONS.len(), 9);
        for &section in SECTIONS {
            for dpi in [96, 120, 144] {
                let p = |value| px(dpi, value);
                let client = Rect::new(0, 0, p(1920), p(740));
                let cap = PanelCaps {
                    network: true,
                    ..PanelCaps::default()
                };
                let layout = SettingsLayout::new(client, dpi, section, 0, &s, cap);
                let pane = layout
                    .motion_content()
                    .expect("section owns its max-w-4xl box");
                assert_eq!(layout.section, section);
                assert_eq!(
                    (pane.x, pane.y),
                    (layout.viewport.x + p(24), layout.viewport.y + p(24))
                );
                assert_eq!(pane.w, p(896));
                assert!(pane.h >= p(78));
                assert!(layout.body_items.iter().any(|item| matches!(
                    item,
                    Item::Text(r, _, Type::Title, _, _, _) if r.x == pane.x && r.y == pane.y
                )));
                let (sheet, radius) = layout.sheet_contour().expect("rounded desktop sheet");
                assert_eq!(sheet.inset(p(1), p(1)), layout.viewport);
                assert_eq!(radius, p(20));
                assert!(
                    layout.targets[..layout.static_target_count]
                        .iter()
                        .any(|candidate| candidate.hit == SettingsHit::Navigate(section))
                );
            }
        }
    }

    #[test]
    fn flow_origin_tracks_scroll_but_compact_navigation_has_no_animated_box() {
        let s = snapshot();
        let rect = Rect::new(0, 0, 580, 460);
        let cap = PanelCaps {
            compact_menu: true,
            network: true,
            ..PanelCaps::default()
        };
        let menu = SettingsLayout::new(rect, 96, Section::Language, 0, &s, cap);
        assert!(menu.compact);
        assert_eq!(menu.motion_content(), None);
        assert_eq!(menu.sheet_contour(), None);
        let content = PanelCaps {
            compact_menu: false,
            ..cap
        };
        let top = SettingsLayout::new(rect, 96, Section::Language, 0, &s, content);
        let scrolled = SettingsLayout::new(rect, 96, Section::Language, 82, &s, content);
        let a = top.motion_content().unwrap();
        let b = scrolled.motion_content().unwrap();
        assert!(scrolled.scroll > 0);
        assert_eq!((a.x, a.w, a.h), (b.x, b.w, b.h));
        assert_eq!(a.y - b.y, scrolled.scroll);
        assert_eq!(top.viewport, scrolled.viewport);
        assert_eq!(scrolled.sheet_contour(), None);
    }

    #[test]
    fn app_brand_icons_keep_transparent_slots_and_status_glyphs_remain_functional() {
        let s = snapshot();
        let client = Rect::new(0, 0, 1100, 740);
        for (section, status_icon) in [
            (Section::Account, Some(Icon::Smartphone)),
            (Section::Storage, Some(Icon::HardDrive)),
            (Section::About, None),
        ] {
            let layout = SettingsLayout::new(client, 96, section, 0, &s, PanelCaps::default());
            for (list, icon) in [
                (&layout.static_items, None),
                (&layout.body_items, status_icon),
            ] {
                let spot = list
                    .iter()
                    .find_map(|item| match (item, icon) {
                        (Item::AppIcon(r), None) => Some(*r),
                        (Item::Glyph(r, glyph, _, Tone::AccentInk), Some(icon))
                            if *glyph == icon =>
                        {
                            Some(*r)
                        }
                        _ => None,
                    })
                    .expect("authored app logo or flat functional glyph");
                assert!(!list.iter().any(|item| matches!(
                    item, Item::Surface(r, _, _, _) if r.w <= 56 && r.h <= 56 && intersection(*r, spot) == Some(spot)
                )));
                assert!(
                    !list
                        .iter()
                        .any(|item| matches!(item, Item::Glyph(_, Icon::Cloud, _, _)))
                );
            }
            let rail = layout
                .targets()
                .iter()
                .find(|target| target.hit == SettingsHit::Navigate(section))
                .unwrap();
            assert!(layout.static_items.iter().any(|item| matches!(
                item, Item::Surface(r, _, Tone::Selected, None) if *r == rail.rect
            )));
        }
    }

    #[test]
    fn settings_brand_slots_keep_their_physical_size_clear_of_text_and_controls() {
        let s = snapshot();
        for dpi in [96, 120, 144] {
            let p = |n| px(dpi, n);
            for width in [520, 1100] {
                let client = Rect::new(0, 0, p(width), p(740));
                let layout =
                    SettingsLayout::new(client, dpi, Section::About, 0, &s, PanelCaps::default());
                let brand = |items: &[Item]| {
                    items
                        .iter()
                        .find_map(|item| match item {
                            Item::AppIcon(r) => Some(*r),
                            _ => None,
                        })
                        .expect("Settings app icon")
                };
                for (list, icon) in [
                    (&layout.static_items, brand(&layout.static_items)),
                    (&layout.body_items, brand(&layout.body_items)),
                ] {
                    assert_eq!((icon.w, icon.h), (p(32), p(32)));
                    assert_eq!(intersection(client, icon), Some(icon));
                    assert!(!list.iter().any(
                        |item| matches!(item, Item::Text(r, ..) if intersection(*r, icon).is_some())
                    ));
                    assert_eq!(layout.hit(icon.x + icon.w / 2, icon.y + icon.h / 2), None);
                }
                assert!(layout.body_items.iter().any(|item| matches!(item, Item::Text(_, text, Type::Header, ..) if text == "RE-TeleDrive")));
            }
        }
    }

    #[test]
    fn localized_product_copy_does_not_overwrite_compatibility_labels() {
        assert_eq!(app_copy("在TeleDrive中"), "在RE-TeleDrive中");
        assert_eq!(
            app_copy("Start TeleDrive, then use RE-TeleDrive."),
            "Start RE-TeleDrive, then use RE-TeleDrive."
        );
        assert_eq!(
            app_copy("TeleDrive Storage / TeleDrive Backups"),
            "TeleDrive Storage / TeleDrive Backups"
        );
        let mut s = snapshot();
        for choice in LANGUAGES {
            s.language = Language::from_wire(choice.value);
            for section in [
                Section::Security,
                Section::Appearance,
                Section::General,
                Section::Language,
            ] {
                let layout = SettingsLayout::new(
                    Rect::new(0, 0, 1100, 740),
                    96,
                    section,
                    0,
                    &s,
                    PanelCaps::default(),
                );
                for item in layout.body_items {
                    if let Item::Text(_, text, ..) = item {
                        assert_eq!(app_copy(&text), text, "{section:?}, {}", choice.value);
                        assert!(!text.contains("RE-RE-TeleDrive"));
                    }
                }
            }
        }
    }

    #[test]
    fn selected_previews_keep_outline_and_check_without_primary_fills() {
        let mut s = snapshot();
        s.theme = Theme::Dark;
        s.language = Language::Russian;
        let client = Rect::new(0, 0, 1100, 950);
        let c = PanelCaps {
            preferences: true,
            ..PanelCaps::default()
        };
        for (section, hit) in [
            (Section::Appearance, SettingsHit::SetTheme(Theme::Dark)),
            (Section::Language, SettingsHit::SetLanguage("ru")),
        ] {
            let l = SettingsLayout::new(client, 96, section, 0, &s, c);
            assert!(l.targets().iter().any(|target| target.hit == hit));
            assert!(
                !l.body_items
                    .iter()
                    .any(|i| matches!(i, Item::Surface(_, _, Tone::Primary, _)))
            );
            let mark = l
                .body_items
                .iter()
                .find_map(|i| match i {
                    Item::Glyph(r, Icon::Check, _, Tone::SelectedAccent) => Some(*r),
                    _ => None,
                })
                .expect("non-color check indicates selection");
            assert!(l.body_items.iter().any(|i| matches!(
                i, Item::Surface(r, _, Tone::Selected, Some(Tone::SelectionOutline))
                    if *r != mark && intersection(*r, mark) == Some(mark)
            )));
        }
    }

    #[test]
    fn appearance_ends_at_theme_card_with_no_notice_or_phantom_scroll() {
        let mut s = snapshot();
        let caps = PanelCaps {
            preferences: true,
            ..PanelCaps::default()
        };
        for language in [Language::English, Language::Russian] {
            s.language = language;
            for dpi in [96, 120, 144] {
                for (width, height) in [(1100, 420), (520, 460)] {
                    let p = |n| px(dpi, n);
                    let layout = SettingsLayout::new(
                        Rect::new(0, 0, p(width), p(height)),
                        dpi,
                        Section::Appearance,
                        0,
                        &s,
                        caps,
                    );
                    let card = layout
                        .body_items
                        .iter()
                        .find_map(|item| match item {
                            Item::Surface(r, _, Tone::Surface, _) => Some(*r),
                            _ => None,
                        })
                        .expect("appearance's existing Theme mode card");
                    let pad = p(if layout.compact { 16 } else { 24 });
                    assert_eq!(
                        layout.max_scroll,
                        (bottom(card) + pad - bottom(layout.viewport)).max(0),
                        "the final page padding must not retain a gap or notice",
                    );
                    assert!(
                        layout.max_scroll > 0,
                        "exercise an actually scrollable layout"
                    );
                    assert!(
                        !layout
                            .body_items
                            .iter()
                            .any(|item| matches!(item, Item::Glyph(_, Icon::Info, _, _)))
                    );
                    assert_eq!(layout.hit(card.x + card.w / 2, bottom(card) + p(22)), None);
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn appearance_former_callout_pixels_are_plain_sheet_in_both_palettes() {
        let mut s = snapshot();
        s.language = Language::Russian;
        let client = Rect::new(0, 0, 1100, 650);
        let layout =
            SettingsLayout::new(client, 96, Section::Appearance, 0, &s, PanelCaps::default());
        let card = layout
            .body_items
            .iter()
            .find_map(|item| match item {
                Item::Surface(r, _, Tone::Surface, _) => Some(*r),
                _ => None,
            })
            .expect("Appearance card");
        let former_y = bottom(card) + 48;
        assert!(layout.viewport.contains(card.x + card.w / 2, former_y));
        unsafe {
            let dc = CreateCompatibleDC(std::ptr::null_mut());
            assert!(!dc.is_null());
            let header = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: client.w,
                biHeight: -client.h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(
                dc,
                &BITMAPINFO {
                    bmiHeader: header,
                    ..Default::default()
                },
                DIB_RGB_COLORS,
                &mut bits,
                std::ptr::null_mut(),
                0,
            );
            assert!(!bitmap.is_null() && !bits.is_null());
            let previous = SelectObject(dc, bitmap);
            for dark in [false, true] {
                let palette = Palette::standard(dark);
                draw(dc, &layout, &s, palette, None);
                for x in [card.x + 22, card.x + card.w / 2, right(card) - 22] {
                    assert_eq!(
                        GetPixel(dc, x, former_y),
                        palette.surface,
                        "dark={dark}, x={x}"
                    );
                }
            }
            SelectObject(dc, previous);
            DeleteDC(dc);
            DeleteObject(bitmap);
        }
    }

    #[cfg(windows)]
    #[test]
    fn selection_fills_are_neutral_but_accessible_contrast_colors_win() {
        for dark in [false, true] {
            let p = Palette::standard(dark);
            for role in [Tone::Selected, Tone::NeutralWell, Tone::SelectionOutline] {
                let [red, green, blue, _] = role.get(p).to_le_bytes();
                assert_eq!([red, green], [blue; 2], "{role:?}, dark={dark}");
            }
            assert_eq!(Tone::AccentInk.get(p), p.primary);
            let hc = Palette {
                active: 0x00112233,
                active_text: 0x00eeffcc,
                text: 0x00ddeeaa,
                high_contrast: true,
                ..p
            };
            assert_eq!(Tone::Selected.get(hc), hc.active);
            assert_eq!(Tone::SelectedAccent.get(hc), hc.active_text);
            assert_eq!(Tone::SelectionOutline.get(hc), hc.active_text);
            assert_eq!(Tone::AccentInk.get(hc), hc.text);
        }
    }

    fn proxy_texts(layout: &SettingsLayout) -> Vec<&str> {
        layout
            .body_items
            .iter()
            .filter_map(|item| match item {
                Item::Text(_, text, ..) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn proxy_actions_in_failed_telegram_session_work_at_normal_and_high_dpi() {
        let proxy = ProxyPanelStatus {
            active: None,
            saved: Some(ProxyRouteStatus::Custom {
                protocol: "SOCKS5",
                host: "2001:db8::42".into(),
                port: 1080,
            }),
            can_edit: true,
            feedback: Some("Telegram connection has not started.".into()),
            ..Default::default()
        };
        for (theme, dpi, client) in [
            (Theme::Light, 96, Rect::new(0, 0, 1090, 720)),
            (Theme::Dark, 144, Rect::new(5, 9, 560, 870)),
        ] {
            let mut s = Snapshot::starting(Mode::TelegramReadOnly);
            s.theme = theme;
            s.language = Language::English;
            assert!(!s.ready);
            let l = SettingsLayout::new_with_status(
                client,
                dpi,
                Section::Network,
                0,
                &s,
                PanelCaps::default(),
                None,
                Some(&proxy),
            );
            let words = proxy_texts(&l);
            for expected in [
                "No route reported",
                "Saved for next launch",
                "SOCKS5 · [2001:db8::42]:1080",
                "Telegram connection has not started.",
                "SOCKS5, HTTP, HTTPS or MTProto · Paste a link or enter settings manually.",
            ] {
                assert!(words.contains(&expected), "missing {expected}");
            }
            let mut actions = Vec::new();
            for hit in [SettingsHit::EditProxy, SettingsHit::UseDirectProxy] {
                let target = l.targets().iter().find(|target| target.hit == hit).unwrap();
                assert_eq!(intersection(target.rect, l.viewport), Some(target.rect));
                assert_eq!(
                    l.hit(
                        target.rect.x + target.rect.w / 2,
                        target.rect.y + target.rect.h / 2
                    ),
                    Some(hit)
                );
                actions.push(target.rect);
            }
            assert_eq!(intersection(actions[0], actions[1]), None);
            assert_eq!(actions[0].y != actions[1].y, dpi == 144);
        }
    }

    #[test]
    fn save_anyway_is_a_separate_target_only_for_an_editable_failed_test() {
        let mut s = snapshot();
        s.mode = Mode::TelegramReadOnly;
        s.language = Language::Russian;
        for (dpi, width) in [(96, 1110), (144, 560)] {
            for (failed_test, busy, can_edit, visible) in [
                (true, false, true, true),
                (false, false, true, false),
                (true, true, true, false),
                (true, false, false, false),
            ] {
                let status = ProxyPanelStatus {
                    failed_test,
                    busy,
                    can_edit,
                    ..Default::default()
                };
                let layout = SettingsLayout::new_with_status(
                    Rect::new(0, 0, width, 1300),
                    dpi,
                    Section::Network,
                    0,
                    &s,
                    PanelCaps::default(),
                    None,
                    Some(&status),
                );
                let button = layout
                    .targets()
                    .iter()
                    .find(|t| t.hit == SettingsHit::SaveFailedProxy);
                assert_eq!(button.is_some(), visible);
                assert_eq!(
                    proxy_texts(&layout).contains(&"Сохранить всё равно"),
                    visible
                );
                if let Some(button) = button {
                    let r = button.rect;
                    assert_eq!(
                        layout.hit(r.x + r.w / 2, r.y + r.h / 2),
                        Some(SettingsHit::SaveFailedProxy)
                    );
                    for other in layout.targets().iter().filter(|t| {
                        matches!(t.hit, SettingsHit::EditProxy | SettingsHit::UseDirectProxy)
                    }) {
                        assert_eq!(intersection(other.rect, r), None);
                    }
                }
            }
        }
    }

    #[test]
    fn unavailable_proxy_routes_never_get_hit_targets_in_offline_busy_or_absent_state() {
        let mut s = snapshot();
        s.language = Language::English;
        let client = Rect::new(0, 0, 1110, 1300);
        let editable = ProxyPanelStatus {
            active: Some(ProxyRouteStatus::Direct),
            saved: Some(ProxyRouteStatus::Environment),
            can_edit: true,
            ..Default::default()
        };
        let layout = |s: &Snapshot, v: Option<&ProxyPanelStatus>| {
            SettingsLayout::new_with_status(
                client,
                96,
                Section::Network,
                0,
                s,
                PanelCaps::default(),
                None,
                v,
            )
        };
        let assert_no_actions = |l: &SettingsLayout| {
            assert!(
                !l.targets()
                    .iter()
                    .any(|t| matches!(t.hit, SettingsHit::EditProxy | SettingsHit::UseDirectProxy))
            )
        };
        let offline = layout(&s, Some(&editable));
        assert_no_actions(&offline);
        let texts = proxy_texts(&offline);
        for expected in [
            "Offline mode",
            "From the app environment",
            "SOCKS5, HTTP, HTTPS or MTProto · Paste a link or enter settings manually.",
        ] {
            assert!(texts.contains(&expected), "missing {expected}");
        }
        s.mode = Mode::TelegramWritable;
        assert_no_actions(&layout(&s, None));
        let busy = ProxyPanelStatus {
            busy: true,
            ..editable
        };
        let l = layout(&s, Some(&busy));
        assert_no_actions(&l);
        assert!(proxy_texts(&l).contains(&"A proxy change or test is in progress."));
    }

    #[test]
    fn configured_direct_is_not_an_action_and_inherited_route_does_not_reveal_its_value() {
        let mut s = snapshot();
        s.mode = Mode::TelegramReadOnly;
        s.language = Language::English;
        let proxy = ProxyPanelStatus {
            active: Some(ProxyRouteStatus::Environment),
            saved: Some(ProxyRouteStatus::Direct),
            can_edit: true,
            ..Default::default()
        };
        let l = SettingsLayout::new_with_status(
            Rect::new(0, 0, 1110, 800),
            96,
            Section::Network,
            0,
            &s,
            PanelCaps::default(),
            None,
            Some(&proxy),
        );
        assert!(l.targets().iter().any(|t| t.hit == SettingsHit::EditProxy));
        assert!(
            !l.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::UseDirectProxy)
        );
        let texts = proxy_texts(&l);
        assert!(texts.contains(&"From the app environment"));
        assert!(texts.contains(&"Saved for next launch"));
        assert!(texts.contains(&"Direct"));
    }

    #[test]
    fn storage_recalculation_is_separate_from_sync_and_never_interrupts_backup() {
        let mut s = snapshot();
        s.mode = Mode::TelegramReadOnly;
        s.capabilities.refresh = true;
        let caps = PanelCaps {
            sync_now: true,
            ..Default::default()
        };
        let hits = |s: &Snapshot| {
            SettingsLayout::new(
                Rect::new(0, 0, 1100, 2200),
                96,
                Section::Storage,
                0,
                s,
                caps,
            )
            .targets()
            .iter()
            .map(|t| t.hit)
            .collect::<Vec<_>>()
        };
        let actions = hits(&s);
        assert!(actions.contains(&SettingsHit::RecalculateStorage));
        assert!(actions.contains(&SettingsHit::SyncNow));
        assert!(!actions.contains(&SettingsHit::ScanRecovery));
        s.mode = Mode::TelegramWritable;
        s.capabilities.restore = true;
        assert!(hits(&s).contains(&SettingsHit::ScanRecovery));
        s.backup.running = true;
        assert!(!hits(&s).contains(&SettingsHit::RecalculateStorage));
        s.backup.running = false;
        s.busy = true;
        assert!(!hits(&s).contains(&SettingsHit::RecalculateStorage));
    }

    #[test]
    fn channel_picker_pages_by_id_in_account_and_storage_and_blocks_changes_during_backup() {
        let mut s = snapshot();
        s.mode = Mode::TelegramReadOnly;
        s.capabilities.refresh = true;
        s.channel_choices = Some((1..=6).map(|n| (-n, "Same title".to_owned())).collect());
        let caps = PanelCaps {
            channel_id: Some(-1),
            ..Default::default()
        };
        for section in [Section::Account, Section::Storage] {
            let hits = |s: &Snapshot| {
                let layout =
                    SettingsLayout::new(Rect::new(0, 0, 1100, 2200), 96, section, 0, s, caps);
                layout.targets().iter().map(|t| t.hit).collect::<Vec<_>>()
            };
            s.channel_start = 0;
            s.backup.running = false;
            let first = hits(&s);
            assert!(first.contains(&SettingsHit::ListChannels));
            assert!(first.contains(&SettingsHit::SwitchChannel));
            assert!(first.contains(&SettingsHit::PageChannels(5)));
            assert!(first.contains(&SettingsHit::ChooseChannel(-2)));
            assert!(!first.contains(&SettingsHit::ChooseChannel(-1)));
            assert!(!first.contains(&SettingsHit::ChooseChannel(-6)));
            s.channel_start = 5;
            let last = hits(&s);
            assert!(last.contains(&SettingsHit::PageChannels(0)));
            assert!(last.contains(&SettingsHit::ChooseChannel(-6)));
            s.backup.running = true;
            assert!(!hits(&s).iter().any(|hit| matches!(
                hit,
                SettingsHit::ChooseChannel(_) | SettingsHit::SwitchChannel
            )));
        }
    }

    #[test]
    fn about_distinguishes_newer_current_local_and_failed_checks() {
        let lang = Language::English;
        assert_eq!(
            build_status(lang, Some(60), Ok(61)),
            "New build available: #61"
        );
        assert!(build_status(lang, Some(61), Ok(61)).starts_with("No newer build"));
        assert_eq!(
            build_status(lang, None, Ok(61)),
            "Latest successful build: #61"
        );
        assert!(build_status(lang, Some(60), Err(std::io::ErrorKind::TimedOut)).contains("failed"));
        let layout = SettingsLayout::new(
            Rect::new(0, 0, 1100, 1900),
            96,
            Section::About,
            0,
            &snapshot(),
            PanelCaps {
                visit_source: true,
                ..Default::default()
            },
        );
        assert!(
            layout
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::CheckUpdates)
        );
        assert!(layout.targets().iter().any(
            |t| matches!(t.hit, SettingsHit::OpenLink(url) if url.contains("/actions/workflows/"))
        ));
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
    fn telegram_account_entry_requires_the_explicit_ready_offline_capability() {
        let make = |s: &Snapshot, dpi, w, section, caps| {
            SettingsLayout::new(
                Rect::new(0, 0, px(dpi, w), px(dpi, 700)),
                dpi,
                section,
                0,
                s,
                caps,
            )
        };
        assert!(!PanelCaps::default().open_telegram);
        let eligible = PanelCaps {
            open_telegram: true,
            ..Default::default()
        };
        for (dpi, width, theme, lang, exact) in [
            (
                96,
                1100,
                Theme::Light,
                Language::English,
                "Connect Telegram",
            ),
            (
                144,
                480,
                Theme::Dark,
                Language::Russian,
                "Подключить Telegram",
            ),
        ] {
            let mut s = snapshot();
            s.theme = theme;
            s.language = lang;
            let default = make(&s, dpi, width, Section::Account, PanelCaps::default());
            let enabled = make(&s, dpi, width, Section::Account, eligible);
            assert!(
                !default
                    .targets()
                    .iter()
                    .any(|t| t.hit == SettingsHit::OpenTelegram)
            );
            assert!(
                !default
                    .body_items
                    .iter()
                    .any(|i| matches!(i, Item::Text(_, title, ..) if title == exact))
            );
            let mut entries = enabled
                .targets()
                .iter()
                .filter(|t| t.hit == SettingsHit::OpenTelegram);
            let entry = entries
                .next()
                .expect("enabled offline Account entry missing");
            assert!(entries.next().is_none());
            assert_eq!(entry.label, exact);
            let (x, y) = (
                entry.rect.x + entry.rect.w / 2,
                entry.rect.y + entry.rect.h / 2,
            );
            assert_eq!(enabled.hit(x, y), Some(SettingsHit::OpenTelegram));
            assert_eq!(intersection(enabled.viewport, entry.rect), Some(entry.rect));
            assert!(
                !enabled
                    .targets()
                    .iter()
                    .any(|t| t.hit == SettingsHit::TelegramSignIn)
            );
            let other_default = make(&s, dpi, width, Section::Appearance, PanelCaps::default());
            let other_enabled = make(&s, dpi, width, Section::Appearance, eligible);
            assert!(other_default.body_items == other_enabled.body_items);

            for (mode, ready, busy, loaded) in [
                (Mode::TelegramReadOnly, true, false, true),
                (Mode::TelegramWritable, true, false, true),
                (Mode::Offline, false, false, true),
                (Mode::Offline, true, true, true),
                (Mode::Offline, true, false, false),
            ] {
                let mut unavailable = snapshot();
                unavailable.mode = mode;
                unavailable.ready = ready;
                unavailable.busy = busy;
                unavailable.catalog_loaded = loaded;
                let before = make(
                    &unavailable,
                    dpi,
                    width,
                    Section::Account,
                    PanelCaps::default(),
                );
                let after = make(&unavailable, dpi, width, Section::Account, eligible);
                assert!(
                    before.body_items == after.body_items,
                    "{mode:?}, ready={ready}, busy={busy}, loaded={loaded}"
                );
                assert!(
                    !after
                        .targets()
                        .iter()
                        .any(|t| t.hit == SettingsHit::OpenTelegram)
                );
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn the_opted_in_telegram_account_row_renders_in_both_native_themes() {
        use crate::motion_surface::tests::Pixels;
        let s = snapshot();
        for (dark, dpi) in [(false, 96), (true, 144)] {
            let client = Rect::new(0, 0, px(dpi, 960), px(dpi, 680));
            let panel = |open_telegram| {
                SettingsLayout::new(
                    client,
                    dpi,
                    Section::Account,
                    0,
                    &s,
                    PanelCaps {
                        open_telegram,
                        ..Default::default()
                    },
                )
            };
            let base = panel(false);
            assert!(
                base.targets()
                    .iter()
                    .all(|t| t.hit != SettingsHit::OpenTelegram)
            );
            let with_row = panel(true);
            let row = with_row
                .targets()
                .iter()
                .find(|t| t.hit == SettingsHit::OpenTelegram)
                .unwrap()
                .rect;
            let normal = Pixels::new(client.w, client.h);
            let opted = Pixels::new(client.w, client.h);
            let colors = Palette::standard(dark);
            unsafe {
                assert!(SettingsPainter::new(&base, colors, None).draw_complete(normal.dc));
                assert!(SettingsPainter::new(&with_row, colors, None).draw_complete(opted.dc));
            }
            let normal = exact_test_bitmap(normal.dc, client);
            let opted = exact_test_bitmap(opted.dc, client);
            let mut distinct = 0;
            for y in row.y..bottom(row) {
                let from = (y * client.w + row.x) as usize;
                let until = (y * client.w + right(row)) as usize;
                distinct += normal[from..until]
                    .iter()
                    .zip(&opted[from..until])
                    .filter(|(a, b)| a != b)
                    .count();
            }
            assert!(
                distinct >= 40,
                "the visible native Account surface lacks the Telegram row at {dpi} DPI"
            );
        }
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
            notification_status: Some(NotificationAvailability::Available),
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
    fn general_shows_shell_state_and_opens_windows_settings_even_if_delivery_is_suppressed() {
        let mut s = snapshot();
        s.language = Language::Russian;
        for (status, text) in [
            (
                NotificationAvailability::Available,
                "Windows принимает уведомления",
            ),
            (
                NotificationAvailability::Suppressed,
                "Windows сейчас скрывает уведомления",
            ),
            (
                NotificationAvailability::Unavailable,
                "Проверьте параметры Windows",
            ),
        ] {
            let caps = PanelCaps {
                visit_source: true,
                notification_status: Some(status),
                ..Default::default()
            };
            let panel = SettingsLayout::new(
                Rect::new(0, 0, 1100, 950),
                96,
                Section::General,
                0,
                &s,
                caps,
            );
            assert!(
                panel
                    .body_items
                    .iter()
                    .any(|item| matches!(item, Item::Text(_, value, ..) if value.contains(text)))
            );
            assert!(
                panel
                    .targets()
                    .iter()
                    .any(|t| t.hit == SettingsHit::OpenLink("ms-settings:notifications"))
            );
            assert!(
                !panel
                    .targets()
                    .iter()
                    .any(|t| t.hit == SettingsHit::TestNotification)
            );
        }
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
    fn example_backup() -> BackupPanelStatus {
        BackupPanelStatus {
            sources: vec![
                BackupSourceStatus {
                    id: 82,
                    path: PathBuf::from("C:/Sources/Reports"),
                },
                BackupSourceStatus {
                    id: 15,
                    path: PathBuf::from("D:/Source/Fotos"),
                },
            ],
            schedule_minutes: 720,
            output: PathBuf::from("C:/Profile/device_backup/objects"),
            output_exists: true,
            can_edit: true,
            can_run: true,
            can_cancel: true,
            can_open_folder: true,
            ..Default::default()
        }
    }

    #[test]
    fn backup_layout_routes_owned_stable_ids_minutes_and_distinct_folders() {
        let s = snapshot();
        let backup = example_backup();
        let l = SettingsLayout::new_with_backup(
            Rect::new(0, 0, 1200, 1800),
            96,
            Section::Backup,
            0,
            &s,
            PanelCaps {
                show_backups: true,
                ..Default::default()
            },
            Some(&backup),
        );
        let hits: Vec<_> = l.targets().iter().map(|t| t.hit).collect();
        assert!(hits.contains(&SettingsHit::BackupRemoveRoot(82)));
        assert!(hits.contains(&SettingsHit::BackupRemoveRoot(15)));
        assert!(!hits.contains(&SettingsHit::BackupRemoveRoot(0)));
        assert!(hits.contains(&SettingsHit::BackupAddRoot));
        assert!(hits.contains(&SettingsHit::BackupEnterPath));
        assert!(hits.contains(&SettingsHit::BackupOnChange));
        assert!(hits.contains(&SettingsHit::BackupExclusions));
        assert!(hits.contains(&SettingsHit::BackupRepair));
        assert!(hits.contains(&SettingsHit::BackupRunNow));
        assert!(!hits.contains(&SettingsHit::BackupCancel));
        assert!(hits.contains(&SettingsHit::BackupOpenFolder));
        assert!(hits.contains(&SettingsHit::ShowBackups));
        let mut schedule: Vec<_> = hits
            .iter()
            .filter_map(|hit| {
                if let SettingsHit::BackupSetSchedule(minutes) = hit {
                    Some(*minutes)
                } else {
                    None
                }
            })
            .collect();
        schedule.sort_unstable();
        assert_eq!(schedule, vec![0, 360, 720, 1440]);
        for t in l.targets() {
            let x = t.rect.x + t.rect.w / 2;
            let y = t.rect.y + t.rect.h / 2;
            assert_eq!(l.hit(x, y), Some(t.hit));
        }
    }

    #[test]
    fn backup_running_can_cancel_but_never_edit_or_start_a_second_run() {
        let mut s = snapshot();
        s.busy = true; // an in-flight actor command must not block cancellation
        let mut backup = example_backup();
        backup.running = true;
        let caps = PanelCaps::default();
        let layout = |b: &BackupPanelStatus| {
            SettingsLayout::new_with_backup(
                Rect::new(0, 0, 1000, 1440),
                96,
                Section::Backup,
                0,
                &s,
                caps,
                Some(b),
            )
        };
        let t = layout(&backup);
        assert!(
            t.targets()
                .iter()
                .any(|t| t.hit == SettingsHit::BackupCancel)
        );
        assert!(!t.targets().iter().any(|t| matches!(
            t.hit,
            SettingsHit::BackupRunNow
                | SettingsHit::BackupSetSchedule(_)
                | SettingsHit::BackupAddRoot
                | SettingsHit::BackupEnterPath
                | SettingsHit::BackupRemoveRoot(_)
        )));
        backup.cancelling = true;
        assert!(
            !layout(&backup)
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::BackupCancel)
        );
    }

    #[test]
    fn backup_without_confirmed_paths_or_status_has_no_open_or_run() {
        let s = snapshot();
        let c = PanelCaps {
            show_backups: true,
            ..Default::default()
        };
        let client = Rect::new(0, 0, 1000, 1530);
        let missing = SettingsLayout::new(client, 96, Section::Backup, 0, &s, c);
        let count = |l: &SettingsLayout| {
            l.targets()
                .iter()
                .filter(|t| {
                    matches!(
                        t.hit,
                        SettingsHit::BackupOpenFolder | SettingsHit::BackupRunNow
                    )
                })
                .count()
        };
        assert_eq!(count(&missing), 0);
        let mut backup = example_backup();
        backup.sources.clear();
        backup.output_exists = false;
        let empty =
            SettingsLayout::new_with_backup(client, 96, Section::Backup, 0, &s, c, Some(&backup));
        assert_eq!(count(&empty), 0);
        assert!(
            empty
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::BackupAddRoot)
        );
        assert!(
            empty
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::ShowBackups)
        );
        assert!(empty.body_items.iter().any(
            |i| matches!(i,Item::Text(_,v,..) if v=="No local backup runs have been recorded.")
        ));
        assert!(!empty.body_items.iter().any(
            |i| matches!(i,Item::Text(_,v,..) if v.contains("Last run")&&v.contains("Completed"))
        ));
        backup.last_run = Some(BackupCompletedRun {
            status: BackupCompletion::Partial,
            copied: 4,
            skipped: 9,
            failed: 2,
            missing_roots: 1,
            completed_unix_ms: unix_now_ms(),
            warning: Some("Source unavailable".into()),
        });
        let report =
            SettingsLayout::new_with_backup(client, 96, Section::Backup, 0, &s, c, Some(&backup));
        assert!(
            report
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::BackupEditFolders)
        );
        assert!(
            !empty
                .targets()
                .iter()
                .any(|t| t.hit == SettingsHit::BackupEditFolders)
        );
        for expected in ["4", "9", "2", "Missing folders: 1", "Source unavailable"] {
            assert!(
                report
                    .body_items
                    .iter()
                    .any(|i| matches!(i,Item::Text(_,v,..) if v==expected)),
                "missing report field {expected}"
            );
        }
    }

    #[test]
    fn recovery_controls_follow_visible_groups_and_write_access_at_both_scales() {
        let mut s = snapshot();
        s.mode = Mode::TelegramWritable;
        s.scope = crate::state::Scope::Settings;
        s.capabilities.restore = true;
        let mut view = crate::state::Recovery::default();
        view.entries = (0..12)
            .map(|i| crate::state::RecoveryEntry {
                path: format!("/{i}.txt"),
                bytes: 128,
                snapshot: (i < 8).then_some(5000),
                trashed: i == 11,
            })
            .collect();
        view.selected = std::sync::Arc::new([0, 1].into_iter().collect());
        s.recovery = Some(view);
        for (dpi, width) in [(96, 480), (144, 1100)] {
            let layout = |s: &Snapshot| {
                SettingsLayout::new(
                    Rect::new(0, 0, px(dpi, width), px(dpi, 2400)),
                    dpi,
                    Section::Storage,
                    0,
                    s,
                    PanelCaps::default(),
                )
            };
            let panel = layout(&s);
            for hit in [
                SettingsHit::SelectAllRecovery,
                SettingsHit::ToggleRecoveryTrash,
                SettingsHit::CancelRecovery,
                SettingsHit::SelectRecoveryGroup(0),
                SettingsHit::SelectRecoveryGroup(8),
                SettingsHit::PageRecovery(10),
                SettingsHit::RestoreMissing,
            ] {
                let rect = panel.targets().iter().find(|t| t.hit == hit).unwrap().rect;
                assert_eq!(
                    panel.hit(rect.x + rect.w / 2, rect.y + rect.h / 2),
                    Some(hit)
                );
            }
            let mut blocked = s.clone();
            blocked.capabilities.restore = false;
            assert!(!layout(&blocked).targets().iter().any(|t| matches!(
                t.hit,
                SettingsHit::SelectRecovery(_)
                    | SettingsHit::SelectAllRecovery
                    | SettingsHit::RestoreMissing
            )));
        }
    }

    #[test]
    fn exclusion_rows_keep_their_own_remove_targets_at_the_limit() {
        let mut backup = example_backup();
        backup.exclusions = (0..20).map(|i| format!("folder-{i}")).collect();
        let hits = |backup: &BackupPanelStatus| {
            SettingsLayout::new_with_backup(
                Rect::new(0, 0, 1100, 3600),
                96,
                Section::Backup,
                0,
                &snapshot(),
                PanelCaps::default(),
                Some(backup),
            )
            .targets()
            .iter()
            .map(|t| t.hit)
            .collect::<Vec<_>>()
        };
        let full = hits(&backup);
        assert!(full.contains(&SettingsHit::BackupRemoveExclusion(19)));
        assert!(!full.contains(&SettingsHit::BackupExclusions));
        backup.exclusions.truncate(1);
        assert!(hits(&backup).contains(&SettingsHit::BackupRemoveExclusion(0)));
        backup.running = true;
        assert!(!hits(&backup).iter().any(|t| matches!(
            t,
            SettingsHit::BackupRemoveExclusion(_) | SettingsHit::BackupExclusions
        )));
    }

    #[test]
    fn folder_limit_blocks_both_source_entry_methods() {
        let mut backup = example_backup();
        backup.sources.resize(5, backup.sources[0].clone());
        let layout = SettingsLayout::new_with_backup(
            Rect::new(0, 0, 480, 1600),
            96,
            Section::Backup,
            0,
            &snapshot(),
            PanelCaps::default(),
            Some(&backup),
        );
        assert!(
            layout
                .targets()
                .iter()
                .any(|t| matches!(t.hit, SettingsHit::BackupRemoveRoot(_)))
        );
        assert!(!layout.targets().iter().any(|t| matches!(
            t.hit,
            SettingsHit::BackupAddRoot | SettingsHit::BackupEnterPath
        )));
    }

    #[test]
    fn backup_narrow_view_keeps_scroll_targets_within_viewport() {
        let s = snapshot();
        let c = PanelCaps::default();
        let b = example_backup();
        let client = Rect::new(20, 30, 500, 365);
        let l = SettingsLayout::new_with_backup(
            client,
            144,
            Section::Backup,
            i32::MAX,
            &s,
            c,
            Some(&b),
        );
        assert_eq!(l.scroll, l.max_scroll);
        assert!(l.max_scroll > 0 && l.compact);
        for target in l.targets().iter().filter(|t| {
            matches!(
                t.hit,
                SettingsHit::BackupAddRoot
                    | SettingsHit::BackupRemoveRoot(_)
                    | SettingsHit::BackupSetSchedule(_)
                    | SettingsHit::BackupRunNow
                    | SettingsHit::BackupCancel
                    | SettingsHit::BackupOpenFolder
            )
        }) {
            assert_eq!(intersection(l.viewport, target.rect), Some(target.rect));
        }
    }
    #[test]
    fn settings_scrollbar_uses_actual_viewport_and_both_drag_endpoints() {
        let s = snapshot();
        let c = PanelCaps::default();
        let b = example_backup();
        let client = Rect::new(15, 20, 760, 415);
        let max = SettingsLayout::new_with_backup(
            client,
            144,
            Section::Backup,
            i32::MAX,
            &s,
            c,
            Some(&b),
        );
        let bar = max.scrollbar().expect("long view scrolls");
        let track = bar.track;
        assert_eq!(intersection(max.viewport, track), Some(track));
        assert_eq!(bottom(track), bottom(bar.thumb));
        assert_eq!(bar.offset_at(i32::MIN, 7), 0);
        assert_eq!(bar.offset_at(i32::MAX, 7), max.max_scroll);
        assert_eq!(bar.offset_at(track.y + 7, 7), 0);
        assert_eq!(
            bar.offset_at(bottom(track) - bar.thumb.h + 7, 7),
            max.max_scroll
        );
        let mid = SettingsLayout::new_with_backup(
            client,
            144,
            Section::Backup,
            max.max_scroll / 2,
            &s,
            c,
            Some(&b),
        );
        let middle = mid.scrollbar().unwrap();
        let quantization = max.max_scroll / (track.h - bar.thumb.h) + 2;
        assert!((middle.offset_at(middle.thumb.y + 3, 3) - mid.scroll).abs() <= quantization);
        let large = SettingsLayout::new(
            Rect::new(0, 0, 1200, 2000),
            96,
            Section::Appearance,
            0,
            &s,
            c,
        );
        assert_eq!(large.scrollbar(), None);
    }
}
