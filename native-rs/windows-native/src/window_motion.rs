use super::*;
use crate::{
    motion::{Effect, Frame, Policy, Transition},
    settings_model::Section,
    settings_panel::{SettingsHit, SettingsLayout, SettingsScrollbar},
    widget_motion::{
        DeviceRect, FilterPress, PanelPlacement, ScrollEase, TabHighlight, composite_settings,
    },
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};

#[derive(Clone, Copy)]
enum ScrollDrag {
    Drive(i32),
    Settings(i32),
    Consumed,
}

#[derive(Clone, Copy)]
struct SettingsScrollGeometry {
    client: Rect,
    viewport: Rect,
    dpi: u32,
    max: i32,
    bar: Option<SettingsScrollbar>,
}
impl From<&SettingsLayout> for SettingsScrollGeometry {
    fn from(layout: &SettingsLayout) -> Self {
        Self {
            client: layout.client,
            viewport: layout.viewport,
            dpi: layout.dpi,
            max: layout.max_scroll,
            bar: layout.scrollbar(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DriveDamage {
    None,
    ScrollOnly,
    Full,
}

#[derive(Default)]
struct DrivePaintSchedule {
    finish_wide_pass: bool,
}
impl DrivePaintSchedule {
    fn arm(&mut self, wide_active: bool) {
        self.finish_wide_pass |= wide_active;
    }

    fn next(&mut self, wide_active: bool, scroll_changed: bool) -> DriveDamage {
        // A wide effect needs its ordinary endpoint published, even if the
        // next clock sample has expired and only scrolling remains live.
        let previous = std::mem::replace(&mut self.finish_wide_pass, wide_active);
        if previous || wide_active {
            DriveDamage::Full
        } else if scroll_changed {
            DriveDamage::ScrollOnly
        } else {
            DriveDamage::None
        }
    }
}

/// Only these pixels depend on the scroll offset. This includes the full
/// scrollbar track so both old/new thumbs get cleared within one paint.
fn drive_scroll_damage(client: Rect, list: Rect, track: Option<Rect>) -> Option<Rect> {
    let x = list.x.min(track.map_or(list.x, |r| r.x)).max(client.x);
    let y = list.y.min(track.map_or(list.y, |r| r.y)).max(client.y);
    let right = list
        .right()
        .max(track.map_or(list.right(), Rect::right))
        .min(client.right());
    let bottom = list
        .bottom()
        .max(track.map_or(list.bottom(), Rect::bottom))
        .min(client.bottom());
    (right > x && bottom > y).then(|| Rect::new(x, y, right - x, bottom - y))
}

fn is_scrolling_hit(hit: Hit) -> bool {
    matches!(
        hit,
        Hit::Cell(_) | Hit::Check(_) | Hit::RowMenu(_) | Hit::ScrollThumb | Hit::ScrollTrack
    )
}

const SCROLL_HISTORY_LIMIT: usize = 64;
const SCROLL_HISTORY_MAX_PATH: usize = 4096;

/// Exact logical offset as a rational physical-pixels/device-DPI pair.
/// Conversion rounds just once at the destination monitor; the stored value
/// doesn't drift when geometry changes before the next visible paint.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ScrollOffset {
    physical: u32,
    dpi: u32,
}
impl ScrollOffset {
    const TOP: Self = Self {
        physical: 0,
        dpi: 96,
    };

    fn from_pixels(physical: i32, dpi: u32) -> Self {
        Self {
            physical: physical.max(0) as u32,
            dpi: dpi.max(1),
        }
    }

    fn at_dpi(self, dpi: u32) -> i32 {
        let old = u64::from(self.dpi);
        let size = (u64::from(self.physical) * u64::from(dpi.max(1)) + old / 2) / old;
        size.min(i32::MAX as u64) as i32
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ScrollProjection {
    Keep,
    Jump(i32),
}

/// Geometry accepted by the route reducer is not proof of a displayed
/// scroll sample. Only a successful full-viewport paint publishes this.
#[derive(Default)]
struct ViewportScroll {
    generation: u64,
    dpi: Option<u32>,
    shown: Option<ScrollOffset>,
}
impl ViewportScroll {
    fn remount(&mut self) -> Option<ScrollOffset> {
        self.revise();
        self.dpi = None;
        self.shown.take()
    }

    fn revise(&mut self) {
        self.generation = self.generation.wrapping_add(1);
    }

    fn adopt_dpi(&mut self, dpi: u32, provisional: i32) -> Option<i32> {
        let dpi = dpi.max(1);
        let old = self.dpi.replace(dpi)?;
        if old == dpi {
            return None;
        }
        self.revise();
        Some(
            self.shown
                .unwrap_or_else(|| ScrollOffset::from_pixels(provisional, old))
                .at_dpi(dpi),
        )
    }

    fn shown_at(&self, dpi: u32, provisional: i32) -> i32 {
        self.shown
            .or_else(|| {
                self.dpi
                    .map(|before| ScrollOffset::from_pixels(provisional, before))
            })
            .map_or(provisional, |offset| offset.at_dpi(dpi))
    }

    fn present(&mut self, generation: u64, offset: ScrollOffset) {
        // WM_PAINT can run between a native DPI change and its deferred
        // accepted geometry update. Its old pixel offset isn't yet scaled.
        if generation == self.generation && self.dpi == Some(offset.dpi) {
            self.shown = Some(offset);
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct DriveScrollKey {
    scope: Scope,
    path: String,
}
impl DriveScrollKey {
    fn path(scope: Scope, path: &str) -> &str {
        // The upstream Search (and each fixed category) uses the default
        // folderPath "/"; its query is never part of the restoration key.
        if matches!(scope, Scope::Drive | Scope::Backups) {
            path
        } else {
            "/"
        }
    }

    fn matches(&self, scope: Scope, path: &str) -> bool {
        self.scope == scope && self.path == Self::path(scope, path)
    }
}

#[derive(Default)]
struct DriveScrollMemory {
    active: Option<DriveScrollKey>,
    visible: ViewportScroll,
    pending: Option<ScrollOffset>,
    history: std::collections::VecDeque<(DriveScrollKey, ScrollOffset)>,
}
impl DriveScrollMemory {
    fn observe(&mut self, next: Option<(Scope, &str)>) -> bool {
        if match (&self.active, next) {
            (None, None) => true,
            (Some(old), Some((scope, path))) => old.matches(scope, path),
            _ => false,
        } {
            return false;
        }
        let shown = self.visible.remount();
        if let (Some(old), Some(shown)) = (self.active.take(), shown) {
            self.remember(old, shown);
        }
        self.active = next.map(|(scope, path)| DriveScrollKey {
            scope,
            path: DriveScrollKey::path(scope, path).to_owned(),
        });
        self.pending = self.active.as_ref().map(|key| {
            let index = self.history.iter().position(|(old, _)| old == key);
            if let Some(entry) = index.and_then(|i| self.history.remove(i)) {
                let position = entry.1;
                self.history.push_back(entry);
                position
            } else {
                ScrollOffset::TOP
            }
        });
        true
    }

    fn remember(&mut self, key: DriveScrollKey, shown: ScrollOffset) {
        if key.path.len() > SCROLL_HISTORY_MAX_PATH {
            return;
        }
        if let Some(index) = self.history.iter().position(|(old, _)| *old == key) {
            self.history.remove(index);
        }
        if shown.physical == 0 {
            return;
        }
        if self.history.len() == SCROLL_HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back((key, shown));
    }

    fn project(&mut self, catalog_loaded: bool, dpi: u32, provisional: i32) -> ScrollProjection {
        let scaled = self.visible.adopt_dpi(dpi, provisional);
        if !catalog_loaded || self.active.is_none() {
            if self.active.is_some() && self.pending.is_none() {
                self.pending = self.visible.shown;
            }
            return ScrollProjection::Jump(0);
        }
        if let Some(saved) = self.pending.take() {
            ScrollProjection::Jump(saved.at_dpi(dpi))
        } else if let Some(scaled) = scaled {
            ScrollProjection::Jump(scaled)
        } else {
            ScrollProjection::Keep
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SettingsScrollScreen {
    Desktop,
    CompactSections,
    CompactPane(Section),
}
#[derive(Default)]
struct SettingsScrollMemory {
    screen: Option<SettingsScrollScreen>,
    section: Option<Section>,
    visible: ViewportScroll,
}
impl SettingsScrollMemory {
    fn leave(&mut self) {
        if self.screen.take().is_some() {
            self.section = None;
            self.visible.remount();
        }
    }

    fn project(
        &mut self,
        screen: SettingsScrollScreen,
        section: Section,
        dpi: u32,
        provisional: i32,
    ) -> (ScrollProjection, bool) {
        let moved_screen = self.screen.replace(screen) != Some(screen);
        let moved_section = self.section.replace(section) != Some(section);
        if moved_screen {
            self.visible.remount();
            self.visible.adopt_dpi(dpi, 0);
            return (ScrollProjection::Jump(0), true);
        }
        // Desktop keeps its actual scroller while React replaces the inner
        // section. A published offset is carried across and then clamped to
        // the new section, without an old input easing targeting new controls.
        if screen == SettingsScrollScreen::Desktop && moved_section {
            let shown = self.visible.shown_at(dpi, provisional);
            self.visible.revise();
            self.visible.adopt_dpi(dpi, shown);
            return (ScrollProjection::Jump(shown), true);
        }
        let projection = self
            .visible
            .adopt_dpi(dpi, provisional)
            .map_or(ScrollProjection::Keep, ScrollProjection::Jump);
        (projection, false)
    }
}

#[derive(Clone, Copy)]
enum ScrollPresentationPane {
    Drive,
    Settings,
}
#[derive(Clone, Copy)]
pub(super) struct ScrollPresentation {
    pane: ScrollPresentationPane,
    stamp: u64,
    offset: ScrollOffset,
    viewport: Rect,
}
impl ScrollPresentation {
    pub(super) fn viewport(self) -> Rect {
        self.viewport
    }
    pub(super) fn offset_px(self) -> i32 {
        self.offset.at_dpi(self.offset.dpi)
    }
}

fn fully_covers(dirty: Rect, viewport: Rect) -> bool {
    viewport.w > 0
        && viewport.h > 0
        && dirty.x <= viewport.x
        && dirty.y <= viewport.y
        && dirty.right() >= viewport.right()
        && dirty.bottom() >= viewport.bottom()
}

#[derive(Default)]
pub(super) struct ContentMotion {
    settings_painted_tween: bool,
    drive: ScrollEase,
    drive_layout: Option<Layout>,
    drive_damage: DrivePaintSchedule,
    drive_memory: DriveScrollMemory,
    settings: ScrollEase,
    settings_memory: SettingsScrollMemory,
    drag: Option<ScrollDrag>,
    settings_tab: MountedEntrance<Section>,
    settings_geometry: Option<SettingsScrollGeometry>,
    empty_tab: MountedEntrance<DrivePage>,
    drive_family: Option<DrivePage>,
    category: TabHighlight<usize>,
    category_visible: bool,
    filter_press: FilterPress<Hit>,
    last_scope: Option<Scope>,
}

// React's own mounted element, not a global transition timestamp. Multiple
// ordinary folder URLs share DriveBrowserPage, and Search query updates share
// SearchPage. Different sidebar-page component types mount a fresh EmptyState
// when empty. Populated Drive rows/cards do not have a CSS entrance class.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DrivePage {
    Files,
    Recent,
    Starred,
    Archive,
    Trash,
    Search,
    Backups,
    BackupFolder,
}
impl DrivePage {
    fn at(scope: Scope, path: &str) -> Option<Self> {
        Some(match scope {
            Scope::Drive => Self::Files,
            Scope::Recent => Self::Recent,
            Scope::Starred => Self::Starred,
            Scope::Archived => Self::Archive,
            Scope::Trash => Self::Trash,
            Scope::Search => Self::Search,
            Scope::Backups if path == re_teledrive_catalog::BACKUP_ROOT => Self::Backups,
            Scope::Backups => Self::BackupFolder,
            Scope::Settings => return None,
        })
    }
}

struct MountedEntrance<K> {
    mounted: Option<K>,
    generation: u64,
    entrance: Option<Transition>,
}
impl<K> Default for MountedEntrance<K> {
    fn default() -> Self {
        Self {
            mounted: None,
            generation: 0,
            entrance: None,
        }
    }
}
impl<K: Copy + Eq> MountedEntrance<K> {
    fn observe(&mut self, key: Option<K>, effect: Effect, now: Instant, policy: Policy) {
        if key != self.mounted {
            self.mounted = key;
            self.generation = self.generation.saturating_add(1);
            // Leaving an animating surface cannot revoke the new mount.
            // Only its latest accepted key owns a tween; no old callbacks
            // survive and repeated paints/polls never restart the clock.
            self.entrance =
                (key.is_some() && policy == Policy::Full).then(|| Transition::enter(effect, now));
        } else if policy == Policy::Reduced {
            self.entrance = None;
        }
    }

    fn frame(&self, now: Instant, policy: Policy) -> Option<Frame> {
        self.entrance
            .filter(|t| t.is_active(now, policy))
            .map(|t| t.sample(now, policy))
    }

    fn generation(&self) -> Option<u64> {
        self.mounted.map(|_| self.generation)
    }

    fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.entrance.is_some_and(|t| t.is_active(now, policy))
    }

    fn settle(&mut self) {
        self.entrance = None;
    }
}

pub(super) fn motion_device_rect(r: Rect) -> DeviceRect {
    DeviceRect::new(r.x, r.y, r.w, r.h)
}

fn wheel_distance(dpi: u32, page: i32) -> i32 {
    let mut lines = 3u32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            (&mut lines as *mut u32).cast(),
            0,
        )
    };
    if lines == u32::MAX {
        page.max(1)
    } else {
        paint::px(dpi, 48).saturating_mul(lines.min(20) as i32)
    }
}

impl State {
    /// The stationary Settings clip excludes the scrollbar. It is not the
    /// transform origin: the actual animated child is the natural flow box.
    pub(super) fn settings_body_rect(l: &SettingsLayout) -> DeviceRect {
        let mut v = l.viewport;
        if let Some(scrollbar) = l.scrollbar() {
            v.w = (scrollbar.track.x - v.x - 1).clamp(0, v.w);
        }
        DeviceRect::new(v.x, v.y, v.w, v.h)
    }

    pub(super) unsafe fn update_content_motion(&mut self, h: HWND) {
        let now = Instant::now();
        let policy = self.motion_policy();
        if !self
            .motion
            .as_ref()
            .is_some_and(|m| m.is_active(now, policy))
        {
            // A setting change may cancel the animation timer before its
            // next pulse. Never keep an expired or reduced outer entrance.
            self.motion = None;
        }
        if policy == Policy::Reduced {
            // A disabled clock may never get another pulse. Do not let an
            // old fractional scroll or category ease resume on re-enable.
            self.content_motion.drive.settle();
            self.content_motion.settings.settle();
            self.content_motion.category.settle();
        }
        let s = self.ctl.snapshot();
        let scope = s.scope;
        let catalog_loaded = s.catalog_loaded;
        let location = (s.ready && scope != Scope::Settings).then(|| (scope, s.path()));
        let changed_drive = self.content_motion.drive_memory.observe(location);
        if !s.ready {
            // Do not inherit a previous authenticated view's offsets after
            // the window returns to the login/credential-challenge screens.
            self.content_motion.drive_memory.history.clear();
        }
        let category = (s.ready && scope != Scope::Settings)
            .then(|| {
                paint::CATEGORIES
                    .iter()
                    .position(|&kind| kind == s.category)
            })
            .flatten();
        let changed = self.content_motion.last_scope.replace(scope) != Some(scope) || changed_drive;
        if changed {
            self.seal_scroll_drag();
            self.content_motion.filter_press = FilterPress::default();
        }
        if changed_drive {
            // The corresponding real entry offset is restored only after
            // this accepted location has a loaded visible catalog.
            self.content_motion.drive.reset(0, 0);
            self.scroll = 0;
        }
        let category_visible = category.is_some();
        if changed || self.content_motion.category_visible != category_visible {
            // A route/folder mount or first reveal shouldn't tint old chips.
            self.content_motion.category.reset(category);
        } else {
            self.content_motion
                .category
                .set_selected(category, now, policy);
        }
        self.content_motion.category_visible = category_visible;
        self.content_motion.filter_press.apply_policy(policy);
        let page = if scope == Scope::Settings {
            let settings = self.settings_layout(h);
            let clip = Self::settings_body_rect(&settings);
            let screen = if !settings.compact {
                SettingsScrollScreen::Desktop
            } else if self.settings.menu {
                SettingsScrollScreen::CompactSections
            } else {
                SettingsScrollScreen::CompactPane(settings.section)
            };
            let (projection, changed_panel) = self.content_motion.settings_memory.project(
                screen,
                settings.section,
                settings.dpi,
                self.settings.scroll,
            );
            if changed_panel {
                self.seal_scroll_drag();
            }
            self.content_motion.settings_geometry = Some((&settings).into());
            self.content_motion.drive_layout = None;
            self.content_motion.drive_damage = DrivePaintSchedule::default();
            match projection {
                ScrollProjection::Keep => {
                    self.content_motion
                        .settings
                        .resize(settings.max_scroll, now, policy);
                }
                ScrollProjection::Jump(offset) => {
                    self.content_motion
                        .settings
                        .reset(offset, settings.max_scroll);
                }
            }
            self.settings.scroll = self.content_motion.settings.position(now, policy);
            if clip.w > 0 && clip.h > 0 {
                settings.motion_content().map(|_| settings.section)
            } else {
                None
            }
        } else {
            self.content_motion.settings_memory.leave();
            self.content_motion.settings_geometry = None;
            self.content_motion.settings.reset(0, 0);
            self.settings.scroll = 0;
            let drive = self.layout(h);
            self.content_motion.drive_layout = Some(drive);
            match self
                .content_motion
                .drive_memory
                .project(catalog_loaded, drive.dpi, self.scroll)
            {
                ScrollProjection::Keep => {
                    self.content_motion
                        .drive
                        .resize(drive.max_scroll, now, policy);
                }
                ScrollProjection::Jump(offset) => {
                    self.content_motion.drive.reset(offset, drive.max_scroll);
                }
            }
            self.scroll = self.content_motion.drive.position(now, policy);
            None
        };
        // Budget begins once the real child layout is known, not while
        // calculating a possibly long Backup/Storage settings document.
        self.content_motion
            .settings_tab
            .observe(page, Effect::FadeUp, Instant::now(), policy);

        let frame = self.ctl.snapshot();
        let active_page = frame
            .ready
            .then(|| DrivePage::at(frame.scope, frame.path()))
            .flatten();
        let previous_page = self.content_motion.drive_family;
        self.content_motion.drive_family = active_page;
        let should_animate_empty = !self.smoke
            || self.smoke_settings.permits_drive_empty_motion()
            || self.smoke_tab_latency.wants_drive_motion();
        let empty_page = active_page
            .filter(|_| frame.catalog_loaded && frame.rows.is_empty() && should_animate_empty);
        if let Some(empty) = empty_page
            && previous_page.is_some()
            && previous_page != Some(empty)
        {
            // A different child has really mounted while the Drive shell
            // remains mounted. Its EmptyState owns the new entrance, not the
            // outer shell's previous transition (no double alpha or slide).
            self.motion = None;
        }
        let empty_policy = if self.motion.is_some() {
            Policy::Reduced
        } else {
            policy
        };
        self.content_motion
            .empty_tab
            .observe(empty_page, Effect::Empty, now, empty_policy);
        self.sync_motion_timer(h, now, policy);
    }

    /// Only the native chip colors sample the accepted 150 ms transition;
    /// other geometry, navigation and hits always use the live layout.
    pub(super) fn category_blend(&self) -> Option<[u8; paint::CATEGORIES.len()]> {
        self.content_motion
            .category
            .percentages(Instant::now(), self.motion_policy())
    }

    /// True only for a real, currently visible filter, even with reduced
    /// motion. The message handler owns capture and actual click semantics.
    pub(super) unsafe fn begin_filter_press(&mut self, h: HWND, hit: Hit) -> bool {
        let s = self.ctl.snapshot();
        if !s.ready
            || s.scope == Scope::Settings
            || !matches!(
                hit,
                Hit::Category(_) | Hit::DateFilter | Hit::SizeFilter | Hit::Filters
            )
            || !self
                .layout(h)
                .hover_rect(hit)
                .is_some_and(|rect| rect.w > 0 && rect.h > 0)
        {
            return false;
        }
        let now = Instant::now();
        let policy = self.motion_policy();
        if self.content_motion.filter_press.begin(hit, now, policy) {
            self.sync_motion_timer(h, now, policy);
            self.invalidate(h);
        }
        true
    }

    /// All real release/capture-loss/cancel paths use the same return tween.
    pub(super) unsafe fn end_filter_press(&mut self, h: HWND) -> bool {
        let now = Instant::now();
        let policy = self.motion_policy();
        if !self.content_motion.filter_press.end(now, policy) {
            return false;
        }
        self.sync_motion_timer(h, now, policy);
        self.invalidate(h);
        true
    }

    /// Drop the pressed or released tween before a synchronous nested popup.
    /// The caller will paint that chip in its normal state before entry.
    pub(super) unsafe fn cancel_filter_press(&mut self, h: HWND) -> bool {
        if !self.content_motion.filter_press.cancel() {
            return false;
        }
        self.sync_motion_timer(h, Instant::now(), self.motion_policy());
        true
    }

    /// Visual-only input to the renderer; never consumed by hit testing.
    pub(super) fn filter_press_frame(&self) -> Option<(Hit, f32)> {
        self.content_motion
            .filter_press
            .frame(Instant::now(), self.motion_policy())
    }

    pub(super) fn settings_body_frame(&self) -> Option<crate::motion::Frame> {
        self.content_motion
            .settings_tab
            .frame(Instant::now(), self.motion_policy())
    }

    pub(super) fn settings_entrance_generation(&self) -> Option<u64> {
        self.content_motion.settings_tab.generation()
    }

    pub(super) fn drive_empty_entrance_generation(&self) -> Option<u64> {
        self.content_motion.empty_tab.generation()
    }

    pub(super) unsafe fn settings_pointer(&self, h: HWND, x: i32, y: i32) -> Option<SettingsHit> {
        let l = self.settings_layout(h);
        let clip = Self::settings_body_rect(&l);
        let (x, y) = if clip.contains(x, y) {
            if let Some((frame, content)) = self.settings_body_frame().zip(l.motion_content()) {
                if let Some(placement) =
                    PanelPlacement::for_content(clip, motion_device_rect(content), l.dpi, frame)
                {
                    placement.to_layout(x, y)?
                } else {
                    (x, y) // no transform can be painted at this size
                }
            } else {
                (x, y)
            }
        } else {
            (x, y)
        };
        l.hit(x, y)
    }

    fn empty_body_frame(&self) -> Option<crate::motion::Frame> {
        let s = self.ctl.snapshot();
        if !s.rows.is_empty() || self.motion.is_some() || s.scope == Scope::Settings {
            return None;
        }
        self.content_motion
            .empty_tab
            .frame(Instant::now(), self.motion_policy())
    }

    pub(super) fn has_empty_transition(&self) -> bool {
        self.empty_body_frame().is_some()
    }

    pub(super) unsafe fn animate_empty(&self, dc: HDC, layout: Layout) -> Option<Frame> {
        let frame = self.empty_body_frame()?;
        let s = self.ctl.snapshot();
        let list = layout.list;
        let v = DeviceRect::new(list.x, list.y, list.w, list.h);
        composite_settings(dc, v, layout.dpi, frame, self.colors.surface, |target| {
            paint::render(
                target,
                layout,
                layout.client,
                s,
                self.hover,
                self.colors,
                &self.error,
                auth_label(s),
                s.permits("login_qr"),
                false,
            )
            .drawn
        })
        .then_some(frame)
    }

    fn drive_wide_effect_active(&self, now: Instant, policy: Policy) -> bool {
        self.motion
            .as_ref()
            .is_some_and(|m| m.is_active(now, policy))
            || self.content_motion.empty_tab.is_active(now, policy)
            || self.content_motion.category.is_active(now, policy)
            || self.content_motion.filter_press.is_active(now, policy)
    }

    /// An unchanged backend poll or repeated paint must not restart the
    /// clock. Track wide effects separately so scrolling needn't re-blit
    /// stationary chrome, and always deliver a wide effect's final frame.
    unsafe fn sync_motion_timer(&mut self, h: HWND, now: Instant, policy: Policy) {
        let in_settings = self.ctl.snapshot().scope == Scope::Settings;
        let wide = self.drive_wide_effect_active(now, policy);
        if !in_settings {
            self.content_motion.drive_damage.arm(wide);
        }
        let active = wide
            || self.content_motion.drive.is_active(now, policy)
            || self.content_motion.settings.is_active(now, policy)
            || self.content_motion.settings_tab.is_active(now, policy);
        self.set_motion_clock(h, active);
    }

    /// Input can arrive before a queued DPI/geometry update. A cheap client
    /// rectangle and DPI check rejects stale cached shapes on that path; the
    /// clock itself uses the last accepted layout, not a second layout per paint.
    unsafe fn scroll_geometry_matches(&self, h: HWND, client: Rect, dpi: u32) -> bool {
        let mut current = RECT::default();
        GetClientRect(h, &mut current) != 0
            && client == Rect::from_win(current)
            && dpi == effective_dpi(h, self.depth)
    }

    unsafe fn drive_scroll_layout(&mut self, h: HWND, input: bool) -> Layout {
        let mut l = self
            .content_motion
            .drive_layout
            .filter(|l| !input || self.scroll_geometry_matches(h, l.client, l.dpi))
            .unwrap_or_else(|| self.layout(h));
        self.content_motion.drive_layout = Some(l);
        l.scroll = self.scroll.clamp(0, l.max_scroll);
        l
    }

    unsafe fn settings_scroll_geometry(&mut self, h: HWND, input: bool) -> SettingsScrollGeometry {
        let geometry = self
            .content_motion
            .settings_geometry
            .filter(|g| !input || self.scroll_geometry_matches(h, g.client, g.dpi))
            .unwrap_or_else(|| (&self.settings_layout(h)).into());
        self.content_motion.settings_geometry = Some(geometry);
        geometry
    }

    pub(super) unsafe fn animation_pulse(&mut self, h: HWND) {
        self.advance_content_motion(h, Instant::now(), self.motion_policy());
    }

    unsafe fn advance_content_motion(&mut self, h: HWND, now: Instant, policy: Policy) {
        let wide = self.drive_wide_effect_active(now, policy);
        if policy == Policy::Reduced {
            self.content_motion.settings_tab.settle();
            self.content_motion.empty_tab.settle();
        }
        if !self
            .motion
            .as_ref()
            .is_some_and(|m| m.is_active(now, policy))
        {
            self.motion = None;
        }

        if self.ctl.snapshot().scope == Scope::Settings {
            let geometry = self.settings_scroll_geometry(h, false);
            let next = self.content_motion.settings.position(now, policy);
            let changed = self.settings.scroll != next;
            self.settings.scroll = next;
            let animated = self.content_motion.settings_tab.is_active(now, policy);
            let was_animated =
                std::mem::replace(&mut self.content_motion.settings_painted_tween, animated);
            let r = geometry.viewport;
            // Don't draw the same integer offset again during a pure scroll;
            // tab alpha/placement and one final settled pane still get paint.
            if (changed || animated || was_animated) && r.w > 0 && r.h > 0 {
                InvalidateRect(h, &r.win(), 0);
            }
            if !animated && !self.content_motion.settings.is_active(now, policy) {
                self.settings_warm_after_paint(h);
            }
        } else {
            self.content_motion.settings_painted_tween = false;
            let mut l = self.drive_scroll_layout(h, false);
            self.content_motion.drive.resize(l.max_scroll, now, policy);
            let scroll = self.content_motion.drive.position(now, policy);
            let changed = self.scroll != scroll;
            self.scroll = scroll;
            l.scroll = scroll;
            let damage = self.content_motion.drive_damage.next(wide, changed);
            let snapshot = self.ctl.snapshot();
            let overlay = changed && self.search_suggestions.view(now).is_some();
            if changed && !wide && !overlay && snapshot.ready && is_scrolling_hit(self.hover) {
                // Saved row/track hit indexes move under a stationary cursor.
                // Only remap an existing scrolling hover, not static chrome or
                // an owning popup. Pointer messages still own actual clicks.
                let mut cursor = POINT::default();
                if GetCursorPos(&mut cursor) != 0 && ScreenToClient(h, &mut cursor) != 0 {
                    let next = l.hit(cursor.x, cursor.y, snapshot);
                    self.hover = if is_scrolling_hit(next) {
                        next
                    } else {
                        Hit::Nothing
                    };
                }
            }
            match damage {
                DriveDamage::None => {}
                DriveDamage::Full => self.invalidate(h),
                DriveDamage::ScrollOnly
                    if snapshot.ready && snapshot.catalog_loaded && !overlay =>
                {
                    if let Some(r) =
                        drive_scroll_damage(l.client, l.list, l.scrollbar().map(|bar| bar.track))
                    {
                        InvalidateRect(h, &r.win(), 0);
                    }
                }
                DriveDamage::ScrollOnly => self.invalidate(h),
            }
        }
        self.sync_motion_timer(h, now, policy);
    }

    pub(super) unsafe fn wheel_owns_point(&mut self, h: HWND, x: i32, y: i32) -> bool {
        if self.ctl.snapshot().scope == Scope::Settings {
            self.settings_scroll_geometry(h, true)
                .viewport
                .contains(x, y)
        } else {
            let layout = self.drive_scroll_layout(h, true);
            layout.list.contains(x, y)
                || layout
                    .scrollbar()
                    .is_some_and(|bar| bar.track.contains(x, y))
        }
    }

    pub(super) fn focused_scroll_moving(&self) -> bool {
        let now = Instant::now();
        let policy = self.motion_policy();
        if self.ctl.snapshot().scope == Scope::Settings {
            self.content_motion.settings.is_active(now, policy)
        } else {
            self.content_motion.drive.is_active(now, policy)
        }
    }

    pub(super) unsafe fn wheel_input(&mut self, h: HWND, raw_delta: i32) {
        let now = Instant::now();
        let policy = self.motion_policy();
        let queued = if self.ctl.snapshot().scope == Scope::Settings {
            let g = self.settings_scroll_geometry(h, true);
            self.content_motion.settings.wheel(
                raw_delta,
                wheel_distance(g.dpi, g.viewport.h),
                g.max,
                now,
                policy,
            )
        } else {
            let l = self.drive_scroll_layout(h, true);
            self.content_motion.drive.wheel(
                raw_delta,
                wheel_distance(l.dpi, l.list.h),
                l.max_scroll,
                now,
                policy,
            )
        };
        if queued {
            self.advance_content_motion(h, now, policy);
        }
    }

    pub(super) fn settings_geometry_has_overflow(&self) -> bool {
        self.content_motion
            .settings_geometry
            .is_some_and(|g| g.max > 0 && g.viewport.w > 0 && g.viewport.h > 0)
    }

    pub(super) fn settings_scroll_pending(&self) -> bool {
        self.content_motion
            .settings
            .is_active(Instant::now(), self.motion_policy())
    }

    pub(super) fn settings_scroll_target(&self) -> i32 {
        self.content_motion.settings.target()
    }

    pub(super) fn reset_settings_scroll(&mut self) {
        self.seal_scroll_drag();
        self.settings.scroll = 0;
        self.content_motion.settings.reset(0, 0);
        let visible = &mut self.content_motion.settings_memory.visible;
        visible.revise();
        visible.shown = None;
    }

    /// Stamp the actual clamped layout, not an in-flight scroll target.
    /// The window only confirms this after a successful visible paint.
    pub(super) fn drive_scroll_presentation(&self, layout: Layout) -> Option<ScrollPresentation> {
        let memory = &self.content_motion.drive_memory;
        let frame = self.ctl.snapshot();
        if !frame.ready || !frame.catalog_loaded || memory.active.is_none() {
            return None;
        }
        Some(ScrollPresentation {
            pane: ScrollPresentationPane::Drive,
            stamp: memory.visible.generation,
            offset: ScrollOffset::from_pixels(layout.scroll, layout.dpi),
            viewport: layout.list,
        })
    }

    pub(super) fn settings_scroll_presentation(
        &self,
        l: &SettingsLayout,
    ) -> Option<ScrollPresentation> {
        let memory = &self.content_motion.settings_memory;
        if self.ctl.snapshot().scope != Scope::Settings || memory.screen.is_none() {
            return None;
        }
        Some(ScrollPresentation {
            pane: ScrollPresentationPane::Settings,
            stamp: memory.visible.generation,
            offset: ScrollOffset::from_pixels(l.scroll, l.dpi),
            viewport: l.viewport,
        })
    }

    pub(super) fn confirm_scroll_presented(&mut self, sample: ScrollPresentation, dirty: Rect) {
        if !fully_covers(dirty, sample.viewport) {
            return;
        }
        let visible = match sample.pane {
            ScrollPresentationPane::Drive => &mut self.content_motion.drive_memory.visible,
            ScrollPresentationPane::Settings => &mut self.content_motion.settings_memory.visible,
        };
        visible.present(sample.stamp, sample.offset);
    }

    pub(super) unsafe fn scroll_delta(&mut self, h: HWND, delta: i32) {
        let now = Instant::now();
        let policy = self.motion_policy();
        let queued = if self.ctl.snapshot().scope == Scope::Settings {
            let g = self.settings_scroll_geometry(h, true);
            self.content_motion.settings.by(delta, g.max, now, policy)
        } else {
            let l = self.drive_scroll_layout(h, true);
            self.content_motion
                .drive
                .by(delta, l.max_scroll, now, policy)
        };
        if queued {
            self.advance_content_motion(h, now, policy);
        }
    }

    pub(super) unsafe fn scrollbar_down(&mut self, h: HWND, x: i32, y: i32) -> bool {
        if self.ctl.snapshot().scope == Scope::Settings {
            // The hit needs the live thumb top, not its accepted-layout top.
            // Captured moves below use only the invariant track and thumb h.
            let l = self.settings_layout(h);
            let Some(bar) = l.scrollbar().filter(|b| b.track.contains(x, y)) else {
                return false;
            };
            self.content_motion.settings_geometry = Some((&l).into());
            let grip = if bar.thumb.contains(x, y) {
                y - bar.thumb.y
            } else {
                bar.thumb.h / 2
            };
            self.content_motion.drag = Some(ScrollDrag::Settings(grip));
            self.content_motion
                .settings
                .drag_to(bar.offset_at(y, grip), l.max_scroll);
        } else {
            let l = self.drive_scroll_layout(h, true);
            let Some(bar) = l.scrollbar().filter(|b| b.track.contains(x, y)) else {
                return false;
            };
            let grip = if bar.thumb.contains(x, y) {
                y - bar.thumb.y
            } else {
                bar.thumb.h / 2
            };
            self.content_motion.drag = Some(ScrollDrag::Drive(grip));
            self.content_motion
                .drive
                .drag_to(bar.offset_at(y, grip), l.max_scroll);
        }
        SetCapture(h);
        self.advance_content_motion(h, Instant::now(), self.motion_policy());
        true
    }

    pub(super) unsafe fn scrollbar_drag(&mut self, h: HWND, y: i32) -> bool {
        let settings = self.ctl.snapshot().scope == Scope::Settings;
        let moved = match self.content_motion.drag {
            Some(ScrollDrag::Drive(grip)) if !settings => {
                let l = self.drive_scroll_layout(h, true);
                l.scrollbar().is_some_and(|bar| {
                    self.content_motion
                        .drive
                        .drag_to(bar.offset_at(y, grip), l.max_scroll)
                })
            }
            Some(ScrollDrag::Settings(grip)) if settings => {
                let g = self.settings_scroll_geometry(h, true);
                g.bar.is_some_and(|bar| {
                    self.content_motion
                        .settings
                        .drag_to(bar.offset_at(y, grip), g.max)
                })
            }
            // A route change can disarm a drag but cannot turn the consumed
            // mouse pair into a click on the new panel.
            Some(_) => false,
            None => return false,
        };
        if moved {
            self.advance_content_motion(h, Instant::now(), self.motion_policy());
        }
        true
    }

    fn seal_scroll_drag(&mut self) {
        if self.content_motion.drag.is_some() {
            // The release still belongs to the scroller; don't activate an
            // underlying button in the newly accepted route or panel.
            self.content_motion.drag = Some(ScrollDrag::Consumed);
        }
    }

    pub(super) fn scrollbar_cancel(&mut self) -> bool {
        self.content_motion.drag.take().is_some()
    }
}

pub(super) unsafe fn release_scroll_capture(h: HWND) {
    if GetCapture() == h {
        ReleaseCapture();
    }
}

#[cfg(test)]
mod mounted_tests {
    use super::*;
    use std::time::Duration;

    fn at(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn drive_restores_only_a_painted_accepted_location_and_defers_until_catalog() {
        let mut history = DriveScrollMemory::default();
        assert!(history.observe(Some((Scope::Drive, "/Folder A"))));
        assert_eq!(history.project(true, 96, 0), ScrollProjection::Jump(0));

        let mut unused_easing = ScrollEase::default();
        assert!(unused_easing.by(790, 1400, Instant::now(), Policy::Full));
        let old = history.visible.generation;
        history
            .visible
            .present(old, ScrollOffset::from_pixels(177, 96));
        // Filter/sort/grid/no-op/preview changes do not replace this key.
        assert!(!history.observe(Some((Scope::Drive, "/Folder A"))));
        assert_eq!(
            history.project(true, 96, unused_easing.target()),
            ScrollProjection::Keep
        );

        assert!(history.observe(Some((Scope::Drive, "/Folder B"))));
        history
            .visible
            .present(old, ScrollOffset::from_pixels(790, 96)); // stale paint
        assert_eq!(history.project(true, 120, 0), ScrollProjection::Jump(0));
        assert_eq!(history.visible.shown, None);
        let second = history.visible.generation;
        history
            .visible
            .present(second, ScrollOffset::from_pixels(240, 120));

        assert!(history.observe(None)); // Settings is not a Drive folder
        assert!(history.observe(Some((Scope::Drive, "/Folder A"))));
        assert_eq!(history.project(false, 144, 0), ScrollProjection::Jump(0));
        assert_eq!(history.project(true, 144, 0), ScrollProjection::Jump(266));
        assert!(history.observe(Some((Scope::Drive, "/Folder B"))));
        assert_eq!(history.project(true, 96, 0), ScrollProjection::Jump(192));
        // Returning to A again after it was accepted but never painted
        // cannot replace 177px with its unpresented restoration candidate.
        assert!(history.observe(Some((Scope::Drive, "/Folder A"))));
        assert_eq!(history.project(true, 96, 0), ScrollProjection::Jump(177));
    }

    #[test]
    fn historical_offsets_are_view_scoped_lru_bounded_and_top_clears_old_positions() {
        let mut history = DriveScrollMemory::default();
        assert!(history.observe(Some((Scope::Search, "/temporary query A"))));
        assert!(!history.observe(Some((Scope::Search, "/temporary query B"))));
        assert!(history.observe(Some((Scope::Backups, "/TeleDrive Backups/laptop"))));
        assert!(history.observe(Some((Scope::Backups, "/TeleDrive Backups/phone"))));
        assert!(history.observe(Some((Scope::Drive, "/TeleDrive Backups/phone"))));
        let key = |i| DriveScrollKey {
            scope: Scope::Drive,
            path: format!("/folder-{i}"),
        };
        for i in 0..(SCROLL_HISTORY_LIMIT + 5) {
            history.remember(key(i), ScrollOffset::from_pixels(75, 96));
        }
        assert_eq!(history.history.len(), SCROLL_HISTORY_LIMIT);
        assert_eq!(history.history.front().unwrap().0, key(5));
        assert!(history.observe(Some((Scope::Drive, "/folder-5")))); // promotes the entry
        history.remember(key(999), ScrollOffset::from_pixels(33, 96));
        assert!(history.history.iter().any(|(item, _)| item == &key(5)));
        assert!(!history.history.iter().any(|(item, _)| item == &key(6)));
        history.remember(key(5), ScrollOffset::TOP);
        assert!(!history.history.iter().any(|(item, _)| item == &key(5)));
        let count = history.history.len();
        history.remember(
            DriveScrollKey {
                scope: Scope::Drive,
                path: "a".repeat(SCROLL_HISTORY_MAX_PATH + 1),
            },
            ScrollOffset::from_pixels(50, 96),
        );
        assert_eq!(history.history.len(), count);
    }

    #[test]
    fn monitor_change_scales_last_painted_logical_offset_only() {
        let mut view = ViewportScroll::default();
        assert_eq!(view.adopt_dpi(96, 0), None);
        let old = view.generation;
        view.present(old, ScrollOffset::from_pixels(137, 96));
        view.present(old, ScrollOffset::from_pixels(137, 120)); // early WM_PAINT before DPI acceptance
        assert_eq!(view.adopt_dpi(120, 900), Some(171));
        view.present(old, ScrollOffset::from_pixels(900, 96)); // earlier DPI paint token
        assert_eq!(view.adopt_dpi(144, 900), Some(206));
        assert_eq!(view.adopt_dpi(96, 900), Some(137));
        assert_eq!(
            ScrollOffset::from_pixels(i32::MAX, 1).at_dpi(u32::MAX),
            i32::MAX
        );
        let viewport = Rect::new(300, 200, 600, 500);
        assert!(fully_covers(Rect::new(0, 0, 925, 800), viewport));
        assert!(fully_covers(viewport, viewport));
        assert!(!fully_covers(Rect::new(0, 0, 925, 150), viewport));
        assert!(!fully_covers(Rect::new(300, 200, 600, 499), viewport));
    }

    #[test]
    fn desktop_settings_keeps_the_scroller_but_compact_views_remount_at_top() {
        use SettingsScrollScreen::{CompactPane, CompactSections, Desktop};

        let mut settings = SettingsScrollMemory::default();
        assert_eq!(
            settings.project(Desktop, Section::Language, 96, 0),
            (ScrollProjection::Jump(0), true)
        );
        let old = settings.visible.generation;
        settings
            .visible
            .present(old, ScrollOffset::from_pixels(201, 96));
        assert_eq!(
            settings.project(Desktop, Section::Backup, 144, 400),
            (ScrollProjection::Jump(302), true)
        );
        settings
            .visible
            .present(old, ScrollOffset::from_pixels(400, 96)); // retired section
        let mut ease = ScrollEase::default();
        ease.reset(302, 90); // new shorter desktop section clamps
        assert_eq!(ease.position(Instant::now(), Policy::Reduced), 90);
        let current = settings.visible.generation;
        settings
            .visible
            .present(current, ScrollOffset::from_pixels(90, 144));
        assert_eq!(
            settings.project(Desktop, Section::About, 144, 90),
            (ScrollProjection::Jump(90), true)
        );
        assert_eq!(
            settings.project(Desktop, Section::About, 144, 90),
            (ScrollProjection::Keep, false)
        );

        assert_eq!(
            settings.project(CompactSections, Section::About, 144, 90),
            (ScrollProjection::Jump(0), true)
        );
        assert_eq!(
            settings.project(CompactPane(Section::Storage), Section::Storage, 144, 88),
            (ScrollProjection::Jump(0), true)
        );
        assert_eq!(
            settings.project(CompactSections, Section::Storage, 144, 27),
            (ScrollProjection::Jump(0), true)
        );
        settings.leave();
        assert_eq!(
            settings.project(Desktop, Section::Account, 96, 27),
            (ScrollProjection::Jump(0), true)
        );
    }

    #[test]
    fn scroll_damage_excludes_fixed_header_footer_and_includes_the_entire_old_thumb_track() {
        let client = Rect::new(0, 0, 1600, 1000);
        let list = Rect::new(290, 219, 1246, 730);
        let track = Rect::new(1539, 219, 20, 730);
        let damage = drive_scroll_damage(client, list, Some(track)).unwrap();
        assert_eq!(damage, Rect::new(290, 219, 1269, 730));
        for (x, y) in [(309, 217), (37, 499), (700, 973), (1565, 490)] {
            assert!(!damage.contains(x, y));
        }
        assert!(damage.contains(track.x, track.y));
        assert!(damage.contains(track.right() - 1, track.bottom() - 1));
        assert_eq!(drive_scroll_damage(client, list, None), Some(list));
        assert_eq!(
            drive_scroll_damage(Rect::new(0, 0, 1545, 930), list, Some(track)),
            Some(Rect::new(290, 219, 1255, 711))
        );
        assert_eq!(
            drive_scroll_damage(client, Rect::new(30, 200, 0, 0), None),
            None
        );
    }

    #[test]
    fn scroll_presents_only_changed_pixels_but_finalizes_a_wide_effect() {
        let mut frames = DrivePaintSchedule::default();
        assert_eq!(frames.next(false, false), DriveDamage::None);
        assert_eq!(frames.next(false, true), DriveDamage::ScrollOnly);
        frames.arm(true);
        assert_eq!(frames.next(false, false), DriveDamage::Full);
        assert_eq!(frames.next(false, false), DriveDamage::None);
        assert_eq!(frames.next(true, true), DriveDamage::Full);
        assert_eq!(frames.next(true, false), DriveDamage::Full);
        assert_eq!(frames.next(false, true), DriveDamage::Full);
        assert_eq!(frames.next(false, true), DriveDamage::ScrollOnly);
        assert_eq!(frames.next(false, false), DriveDamage::None);
    }

    #[test]
    fn reduced_or_direct_scroll_finishes_without_restoring_an_old_interpolated_position() {
        let t = Instant::now();
        let mut ease = ScrollEase::default();
        assert!(ease.wheel(-30, 120, 900, t, Policy::Full));
        assert!(ease.wheel(-30, 120, 900, at(t, 8), Policy::Full));
        assert_eq!(ease.target(), 60);
        let interpolated = ease.position(at(t, 24), Policy::Full);
        assert!(interpolated > 0 && interpolated < 60);
        ease.settle();
        assert_eq!(ease.position(at(t, 25), Policy::Reduced), 60);
        assert_eq!(ease.position(at(t, 26), Policy::Full), 60);
        assert!(ease.drag_to(413, 900));
        assert_eq!(ease.position(at(t, 27), Policy::Full), 413);
        assert!(!ease.is_active(at(t, 27), Policy::Full));
        ease.reset(0, 900);
        assert_eq!(ease.position(at(t, 28), Policy::Full), 0);
    }

    #[test]
    fn each_observed_destination_restarts_after_an_interruption() {
        let t = Instant::now();
        let full = Policy::Full;
        let effect = Effect::FadeUp;
        let mut panes = MountedEntrance::default();
        panes.observe(Some('A'), effect, t, full);
        let a = panes.generation().unwrap();
        assert!(panes.is_active(at(t, 24), full));

        panes.observe(Some('B'), effect, at(t, 24), full);
        let b = panes.generation().unwrap();
        assert!(b > a);
        assert!(panes.is_active(at(t, 87), full));

        let start = at(t, 87);
        panes.observe(Some('C'), effect, start, full);
        let c = panes.generation().unwrap();
        assert!(c > b);
        let first = panes.frame(start, full).unwrap();
        assert_eq!(
            (first.opacity, first.offset_y, first.scale),
            (0.0, 12.0, 0.99)
        );
        let early = panes.frame(at(start, 31), full).unwrap();
        assert!(early.opacity > 0.0 && early.opacity < 1.0);
        assert!(early.offset_y > 0.0 && early.offset_y < first.offset_y);

        panes.observe(Some('C'), effect, at(start, 50), full);
        assert_eq!(panes.generation(), Some(c));
        assert!(panes.frame(at(start, 75), full).unwrap().opacity > early.opacity);
        assert!(panes.is_active(at(start, 449), full));
        assert_eq!(panes.frame(at(start, 450), full), None);
    }

    #[test]
    fn reduced_motion_and_unmounted_panes_cannot_resume_a_stale_entrance() {
        let t = Instant::now();
        let effect = Effect::FadeUp;
        let mut panes = MountedEntrance::default();
        panes.observe(Some(0), effect, t, Policy::Full);
        let generation = panes.generation();
        assert!(panes.is_active(at(t, 20), Policy::Full));

        panes.observe(Some(0), effect, at(t, 21), Policy::Reduced);
        panes.observe(Some(0), effect, at(t, 22), Policy::Full);
        assert_eq!(panes.generation(), generation);
        assert_eq!(panes.frame(at(t, 23), Policy::Full), None);

        panes.observe(None, effect, at(t, 24), Policy::Full);
        assert_eq!(panes.generation(), None);
        panes.observe(Some(0), effect, at(t, 25), Policy::Full);
        assert!(panes.generation() > generation);
        assert!(panes.is_active(at(t, 26), Policy::Full));

        panes.observe(Some(1), effect, at(t, 27), Policy::Reduced);
        assert_eq!(panes.frame(at(t, 28), Policy::Full), None);
    }

    #[test]
    fn drive_entrances_follow_empty_component_mounts_not_every_path() {
        let t = Instant::now();
        let full = Policy::Full;
        let root = DrivePage::at(Scope::Drive, "/");
        let nested = DrivePage::at(Scope::Drive, "/folder");
        let recent = DrivePage::at(Scope::Recent, "/recent");
        let starred = DrivePage::at(Scope::Starred, "/starred");
        assert_eq!(root, nested);
        assert_ne!(root, recent);
        assert_ne!(recent, starred);
        assert_ne!(
            DrivePage::at(Scope::Backups, re_teledrive_catalog::BACKUP_ROOT),
            DrivePage::at(Scope::Backups, "/backup-folder")
        );
        assert_eq!(
            DrivePage::at(Scope::Backups, "/a"),
            DrivePage::at(Scope::Backups, "/b")
        );
        assert_eq!(DrivePage::at(Scope::Settings, "/settings"), None);

        let mut empty = MountedEntrance::default();
        empty.observe(root, Effect::Empty, t, full);
        let first = empty.generation();
        empty.observe(nested, Effect::Empty, at(t, 15), full);
        assert_eq!(empty.generation(), first);
        empty.observe(recent, Effect::Empty, at(t, 30), full);
        let second = empty.generation();
        assert!(second > first);
        empty.observe(starred, Effect::Empty, at(t, 72), full);
        assert!(empty.generation() > second);
        let third = empty.frame(at(t, 72), full).unwrap();
        assert_eq!(
            (third.opacity, third.offset_y, third.scale),
            (0.0, 8.0, 1.0)
        );
        assert!(empty.is_active(at(t, 421), full));
        assert!(!empty.is_active(at(t, 422), full));

        // A populated/loading view doesn't mount EmptyState; its next real
        // mount within the same route type still gets an entrance.
        empty.observe(None, Effect::Empty, at(t, 80), full);
        assert_eq!(empty.frame(at(t, 81), full), None);
        empty.observe(starred, Effect::Empty, at(t, 82), full);
        assert!(empty.is_active(at(t, 83), full));
    }
}
