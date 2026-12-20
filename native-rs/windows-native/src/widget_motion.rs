//! Motion only for real mounted Settings, the Search EDIT focus, and an
//! accepted Refresh action. These adapters never own a timer or initiate I/O.
use crate::motion::{Effect, Frame, Loop, Policy, Property, ScalarTransition, Transition};
use std::time::{Duration, Instant};

/// Scope/section identity must describe actual mounted content, not a frame or
/// a backend revision. Pass None for an unmounted body, e.g. compact section list.
#[derive(Clone, Copy, Debug)]
pub struct TabEntrance<K> {
    key: Option<K>,
    content: TabContent,
    transition: Option<Transition>,
    last_settings_change: Option<Instant>,
}

/// The mounted surface's actual upstream effect. A normal Drive route swap
/// intentionally has no blanket content transition; the empty state mounts one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabContent {
    SettingsSection,
    DriveEmpty,
    #[default]
    Static,
}
pub type SettingsEntrance<K> = TabEntrance<K>;
impl<K> Default for TabEntrance<K> {
    fn default() -> Self {
        Self {
            key: None,
            content: TabContent::Static,
            transition: None,
            last_settings_change: None,
        }
    }
}
impl<K: Copy + Eq> TabEntrance<K> {
    pub fn set_page(&mut self, key: Option<K>, now: Instant, policy: Policy) -> bool {
        self.set_content(key, TabContent::SettingsSection, now, policy)
    }
    pub fn set_content(
        &mut self,
        key: Option<K>,
        content: TabContent,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let content = if key.is_none() {
            TabContent::Static
        } else {
            content
        };
        if self.key == key && self.content == content {
            if policy == Policy::Reduced {
                self.settle();
            }
            return false;
        }
        // If another section is chosen in the current entrance window,
        // publish the latest pane fully visible instead of resetting alpha
        // to zero (also for a third/fourth click in the same burst).
        // Unchanged observations above never postpone this quiet period.
        let rapid_settings = self.content == TabContent::SettingsSection
            && content == TabContent::SettingsSection
            && self.last_settings_change.is_some_and(|last| {
                now.saturating_duration_since(last) < Effect::FadeUp.duration()
            });
        self.last_settings_change = (content == TabContent::SettingsSection).then_some(now);
        self.key = key;
        self.content = content;
        let effect = match content {
            TabContent::SettingsSection => Some(Effect::FadeUp),
            TabContent::DriveEmpty => Some(Effect::Empty),
            TabContent::Static => None,
        };
        self.transition = if policy == Policy::Full && !rapid_settings {
            effect.map(|e| Transition::enter(e, now))
        } else {
            None
        };
        true
    }
    pub fn frame(&self, now: Instant, policy: Policy) -> Option<Frame> {
        self.transition
            .filter(|t| t.is_active(now, policy))
            .map(|t| t.sample(now, policy))
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.transition.is_some_and(|t| t.is_active(now, policy))
    }
    /// Drop an effect on a policy change without turning the current page into a new mount.
    pub fn settle(&mut self) {
        self.transition = None;
    }
}

impl TabEntrance<()> {
    /// The empty surface mounts only on absence -> presence. Routes can
    /// replace its text, but do not remount it while the surface is present.
    pub fn set_empty_mounted(
        &mut self,
        mounted: bool,
        navigated: bool,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let changed = self.set_content(mounted.then_some(()), TabContent::DriveEmpty, now, policy);
        if mounted && navigated && !changed {
            // Do not carry an early alpha from the previous route's text.
            self.settle();
        }
        changed
    }
}

/// Two independent native sidebar rows transition color in place. There is
/// no traveling nav pill. Only the latest old/new rows can keep a timer alive.
#[derive(Clone, Copy, Debug)]
pub struct TabHighlight<K> {
    selected: Option<K>,
    incoming: Option<ScalarTransition>,
    outgoing: Option<(K, ScalarTransition)>,
}
impl<K> Default for TabHighlight<K> {
    fn default() -> Self {
        Self {
            selected: None,
            incoming: None,
            outgoing: None,
        }
    }
}
impl<K: Copy + Eq> TabHighlight<K> {
    /// Set the initial tab or reset a different sidebar scope immediately.
    pub fn reset(&mut self, selected: Option<K>) {
        self.selected = selected;
        self.settle();
    }
    pub fn set_selected(&mut self, next: Option<K>, now: Instant, policy: Policy) -> bool {
        if self.selected == next {
            if policy == Policy::Reduced {
                self.settle();
            }
            return false;
        }
        if policy == Policy::Reduced {
            self.reset(next);
            return true;
        }
        let entered = next.map(|k| self.amount(k, now, policy));
        let previous = self.selected.map(|k| (k, self.amount(k, now, policy)));
        self.selected = next;
        self.incoming = entered.map(|a| ScalarTransition::new(a, 1.0, Property::Navigation, now));
        self.outgoing =
            previous.map(|(k, a)| (k, ScalarTransition::new(a, 0.0, Property::Navigation, now)));
        true
    }
    pub fn amount(&self, key: K, now: Instant, policy: Policy) -> f32 {
        if policy == Policy::Reduced {
            return f32::from(self.selected == Some(key));
        }
        if self.selected == Some(key) {
            self.incoming.map_or(1.0, |t| t.sample(now, policy))
        } else if let Some((previous, t)) = self.outgoing
            && previous == key
        {
            t.sample(now, policy)
        } else {
            0.0
        }
    }
    /// Use before/after set_selected to invalidate rows if a third tab displaces the old one.
    pub fn targets(&self) -> [Option<K>; 2] {
        [self.selected, self.outgoing.map(|(k, _)| k)]
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        policy == Policy::Full
            && (self.incoming.is_some_and(|t| t.is_active(now, policy))
                || self.outgoing.is_some_and(|(_, t)| t.is_active(now, policy)))
    }
    pub fn settle(&mut self) {
        self.incoming = None;
        self.outgoing = None;
    }
}

impl TabHighlight<usize> {
    /// The painter interpolates whole percentages, not byte alpha.
    pub fn percentages<const N: usize>(&self, now: Instant, policy: Policy) -> Option<[u8; N]> {
        self.is_active(now, policy).then(|| {
            std::array::from_fn(|index| (self.amount(index, now, policy) * 100.0).round() as u8)
        })
    }
}

/// Pinned FileBrowser category/date/size trigger:
/// `transition-all duration-150 active:scale-95`. The compositor scales
/// the visual around its center; the original layout/hit box is unchanged.
const FILTER_DOWN_SCALE: f32 = 0.95;

#[derive(Clone, Copy, Debug)]
pub struct FilterPress<K> {
    target: Option<K>,
    down: bool,
    scale: Option<ScalarTransition>,
}
impl<K> Default for FilterPress<K> {
    fn default() -> Self {
        Self {
            target: None,
            down: false,
            scale: None,
        }
    }
}
impl<K: Copy + Eq> FilterPress<K> {
    pub fn begin(&mut self, target: K, now: Instant, policy: Policy) -> bool {
        if self.target == Some(target) && self.down {
            self.apply_policy(policy);
            return false;
        }
        let from = if self.target == Some(target) {
            self.sample(now, policy)
        } else {
            1.0 // Retire the other chip immediately, never deform two hit slots.
        };
        self.target = Some(target);
        self.down = true;
        self.scale = (policy == Policy::Full)
            .then(|| ScalarTransition::new(from, FILTER_DOWN_SCALE, Property::Navigation, now));
        true
    }

    pub fn end(&mut self, now: Instant, policy: Policy) -> bool {
        if !self.down {
            self.apply_policy(policy);
            return false;
        }
        self.down = false;
        let from = self.sample(now, policy);
        self.scale = (policy == Policy::Full && from < 1.0)
            .then(|| ScalarTransition::new(from, 1.0, Property::Navigation, now));
        if self.scale.is_none() {
            self.target = None;
        }
        true
    }

    pub fn frame(&self, now: Instant, policy: Policy) -> Option<(K, f32)> {
        let scale = self.sample(now, policy);
        (scale < 1.0).then_some((self.target?, scale))
    }

    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        policy == Policy::Full && self.scale.is_some_and(|t| t.is_active(now, policy))
    }

    /// Immediate settle for a synchronous popup that cannot service an
    /// owner-window timer during its nested message loop.
    pub fn cancel(&mut self) -> bool {
        let tracked = self.target.is_some();
        *self = Self::default();
        tracked
    }

    pub fn apply_policy(&mut self, policy: Policy) {
        if policy == Policy::Reduced {
            self.scale = None;
            if !self.down {
                self.target = None;
            }
        }
    }

    fn sample(&self, now: Instant, policy: Policy) -> f32 {
        if policy == Policy::Reduced {
            return 1.0;
        }
        self.scale.map_or(1.0, |t| t.sample(now, policy))
    }
}

pub const SCROLL_EASE_MS: u64 = 180;

/// Native pixel scroll. Widgets use the *displayed* position for paint and
/// hit mapping; only pending wheel/keyboard input accumulates on the target.
/// This is a usability adaptation, not a web layout/animation dependency.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollEase {
    from: f64,
    target: f64,
    max: i32,
    began: Option<Instant>,
    duration: Duration,
    // Initial slope in units of segment distance / duration, always 0..=3.
    start_slope: f64,
}

#[derive(Clone, Copy)]
struct ScrollSample {
    position: f64,
    velocity: f64,
}

impl ScrollEase {
    pub fn reset(&mut self, pixels: i32, max_px: i32) {
        let max = max_px.max(0);
        let p = f64::from(pixels.clamp(0, max));
        *self = Self {
            from: p,
            target: p,
            max,
            began: None,
            duration: Duration::ZERO,
            start_slope: 0.0,
        };
    }
    /// Immediate bounds update when the owner does not have a frame time.
    /// For a visible/active view, prefer resize to preserve the sampled point.
    pub fn set_bounds(&mut self, max_px: i32) -> bool {
        let max = max_px.max(0);
        if self.max == max {
            return false;
        }
        self.max = max;
        self.from = self.from.min(f64::from(max));
        self.target = self.target.min(f64::from(max));
        if self.from == self.target {
            self.settle();
        }
        true
    }
    /// Update visible bounds without restarting the full easing interval. If
    /// the destination moves, sample the currently visible point and retain
    /// no more than the old time left. A reduced maximum is never exceeded.
    pub fn resize(&mut self, max_px: i32, now: Instant, policy: Policy) -> bool {
        let max = max_px.max(0);
        if self.max == max {
            return false;
        }
        let sample = self.sample(now, policy);
        let current = sample.position.min(f64::from(max));
        let remaining = self.began.map_or(Duration::ZERO, |began| {
            self.duration
                .saturating_sub(now.saturating_duration_since(began))
        });
        let needs_adjustment = self.target > f64::from(max) || self.from > f64::from(max);
        self.set_bounds(max);
        if needs_adjustment {
            if remaining.is_zero() || policy == Policy::Reduced || current == self.target {
                self.settle();
            } else {
                self.start_segment(current, Some(sample.velocity), remaining, now);
            }
        }
        true
    }
    /// WHEEL_DELTA=120, positive is above the current view. Retain fractional
    /// client pixels for partial legacy wheel deltas without inferring a device.
    pub fn wheel(
        &mut self,
        raw_delta: i32,
        pixels_per_notch: i32,
        max_px: i32,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let changed = self.resize(max_px, now, policy);
        let add = -f64::from(raw_delta) * f64::from(pixels_per_notch.max(0)) / 120.0;
        self.relative(add, now, policy, true) || changed
    }
    /// Physical-pixel PageUp/Down or arrow request, not a wheel notch.
    pub fn by(&mut self, delta_px: i32, max_px: i32, now: Instant, policy: Policy) -> bool {
        let changed = self.resize(max_px, now, policy);
        self.relative(f64::from(delta_px), now, policy, false) || changed
    }
    /// Absolute Home/End or other navigational scroll command.
    pub fn to(&mut self, position_px: i32, max_px: i32, now: Instant, policy: Policy) -> bool {
        let changed = self.resize(max_px, now, policy);
        self.retarget(
            f64::from(position_px),
            self.sample(now, policy),
            false,
            now,
            policy,
        ) || changed
    }
    /// Direct pointer/scrollbar travel never lags behind the actual thumb.
    pub fn drag_to(&mut self, position_px: i32, max_px: i32) -> bool {
        let previous = *self;
        self.reset(position_px, max_px);
        previous.max != self.max || previous.target != self.target || previous.began.is_some()
    }
    /// Snap an in-flight position to its bounded target on a policy change.
    pub fn settle(&mut self) {
        self.from = self.target;
        self.began = None;
        self.duration = Duration::ZERO;
        self.start_slope = 0.0;
    }
    pub fn target(&self) -> i32 {
        self.target.round() as i32
    }
    pub fn position(&self, now: Instant, policy: Policy) -> i32 {
        self.exact(now, policy).round() as i32
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        policy == Policy::Full
            && self
                .began
                .is_some_and(|start| now.saturating_duration_since(start) < self.duration)
            && self.position(now, policy) != self.target()
    }
    fn relative(&mut self, delta: f64, now: Instant, policy: Policy, wheel: bool) -> bool {
        if delta == 0.0 {
            return false;
        }
        let current = self.sample(now, policy);
        let remaining = self.target - current.position;
        // A wheel reversal discards the undisplayed old target, even below
        // one physical pixel. Keyboard repeat retains its original policy.
        let reversing = remaining.signum() != delta.signum()
            && if wheel {
                remaining != 0.0
            } else {
                remaining.abs() >= 0.5
            };
        let base = if reversing {
            current.position
        } else {
            self.target
        };
        self.retarget(
            base + delta,
            current,
            wheel && !reversing && remaining != 0.0,
            now,
            policy,
        )
    }
    fn retarget(
        &mut self,
        target: f64,
        current: ScrollSample,
        carry_velocity: bool,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let target = target.clamp(0.0, f64::from(self.max));
        if target == self.target {
            if policy == Policy::Reduced && self.began.is_some() {
                self.settle();
                return true;
            }
            return false;
        }
        self.target = target;
        if policy == Policy::Reduced || current.position == target {
            self.settle();
        } else {
            self.start_segment(
                current.position,
                carry_velocity.then_some(current.velocity),
                Duration::from_millis(SCROLL_EASE_MS),
                now,
            );
        }
        true
    }
    fn start_segment(
        &mut self,
        from: f64,
        velocity: Option<f64>,
        mut duration: Duration,
        now: Instant,
    ) {
        let travel = self.target - from;
        let start_slope = match velocity {
            // Slope 3 with a flat endpoint is exactly the old cubic-out.
            None => 3.0,
            Some(velocity) => {
                let fractional_speed = (velocity / travel).max(0.0);
                // With endpoint slope zero, a cubic Hermite segment is
                // monotone for start slope 0..=3. Shorten only when needed
                // to carry the old speed without exceeding this bound.
                if fractional_speed * duration.as_secs_f64() > 3.0 {
                    duration = Duration::from_secs_f64(3.0 / fractional_speed)
                        .max(Duration::from_nanos(1));
                }
                (fractional_speed * duration.as_secs_f64()).min(3.0)
            }
        };
        self.from = from;
        self.began = Some(now);
        self.duration = duration;
        self.start_slope = start_slope;
    }
    fn exact(&self, now: Instant, policy: Policy) -> f64 {
        self.sample(now, policy).position
    }
    fn sample(&self, now: Instant, policy: Policy) -> ScrollSample {
        if let Some(start) = self.began.filter(|_| policy == Policy::Full) {
            let elapsed = now.saturating_duration_since(start);
            if elapsed < self.duration {
                let seconds = self.duration.as_secs_f64();
                let t = elapsed.as_secs_f64() / seconds;
                let left = 1.0 - t;
                let m = self.start_slope;
                let travel = self.target - self.from;
                let ease = t * (m * left * left + t * (3.0 - 2.0 * t));
                // Factor the derivative so both terms are nonnegative for
                // 0<=m<=3; the sign of velocity is the sign of travel.
                let slope = left * (m * left + (6.0 - 2.0 * m) * t);
                return ScrollSample {
                    position: self.from + travel * ease.clamp(0.0, 1.0),
                    velocity: travel * slope / seconds,
                };
            }
        }
        ScrollSample {
            position: self.target,
            velocity: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FocusMotion {
    focused: bool,
    change: Option<ScalarTransition>,
}
impl FocusMotion {
    /// Use real focus events, not cursor-over or layout completion.
    pub fn set_focused(&mut self, focused: bool, now: Instant, policy: Policy) -> bool {
        if self.focused == focused {
            return false;
        }
        let current = self.amount(now, policy);
        self.focused = focused;
        self.change = Some(ScalarTransition::new(
            current,
            f32::from(self.focused),
            Property::Focus,
            now,
        ));
        true
    }
    pub fn amount(&self, now: Instant, policy: Policy) -> f32 {
        self.change
            .map_or(f32::from(self.focused), |t| t.sample(now, policy))
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.change.is_some_and(|t| t.is_active(now, policy))
    }
    pub fn settle(&mut self) {
        self.change = None;
    }
}

/// Exact upstream 1-second rotation only while an accepted action is pending.
/// Caller owns actual action semantics, the visibility check and the timer.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefreshSpin {
    started: Option<Instant>,
}
impl RefreshSpin {
    pub fn set_pending(&mut self, pending: bool, now: Instant) -> bool {
        if self.started.is_some() == pending {
            return false;
        }
        self.started = pending.then_some(now);
        true
    }
    pub fn degrees(&self, now: Instant, policy: Policy) -> f32 {
        self.started.map_or(0.0, |start| {
            Loop::Spin
                .sample(now.saturating_duration_since(start), policy)
                .degrees
        })
    }
    pub fn is_active(&self, policy: Policy) -> bool {
        Loop::Spin.needs_frame(self.started.is_some(), policy)
    }
}

/// Mix two Win32 COLORREF values. No part of the search field should move in
/// response to focus; only accumulated tint changes (focus indicator remains real).
pub fn blend_colorref(from: u32, to: u32, amount: f32) -> u32 {
    let p = if amount.is_finite() {
        amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    [0, 8, 16].into_iter().fold(0, |out, shift| {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        out | (((a + (b - a) * p).round() as u32) << shift)
    })
}

/// Current client pixels (not DIPs). Used for a viewport, never the full window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl DeviceRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        self.w > 0
            && self.h > 0
            && x >= self.x
            && y >= self.y
            && x < self.x.saturating_add(self.w)
            && y < self.y.saturating_add(self.h)
    }

    fn edges(self) -> Option<(i32, i32)> {
        if self.w <= 0 || self.h <= 0 {
            return None;
        }
        Some((self.x.checked_add(self.w)?, self.y.checked_add(self.h)?))
    }

    fn intersect(self, other: Self) -> Option<Self> {
        let (ar, ab) = self.edges()?;
        let (br, bb) = other.edges()?;
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let w = ar.min(br).checked_sub(x)?;
        let h = ab.min(bb).checked_sub(y)?;
        (w > 0 && h > 0).then_some(Self::new(x, y, w, h))
    }

    fn within_budget(self) -> bool {
        self.edges().is_some() && i64::from(self.w) * i64::from(self.h) <= MAX_PANEL_PIXELS as i64
    }
}
/// Up to 16 MiB of compatible bitmap data for one visible animation sample.
/// The virtual scrolled content and main window need not fit this budget.
pub const MAX_PANEL_PIXELS: u64 = 4_194_304;

/// The painted outer Settings card, including its one-device-pixel border.
/// Compact Settings has no rounded card: pass None instead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelContour {
    panel: DeviceRect,
    radius: i32,
}
impl PanelContour {
    pub const fn new(panel: DeviceRect, radius_px: i32) -> Self {
        Self {
            panel,
            radius: radius_px,
        }
    }

    fn inner(self) -> Option<(DeviceRect, i32)> {
        self.panel.edges()?;
        let rect = DeviceRect::new(
            self.panel.x.checked_add(1)?,
            self.panel.y.checked_add(1)?,
            self.panel.w.checked_sub(2)?,
            self.panel.h.checked_sub(2)?,
        );
        rect.edges()?;
        let radius = self
            .radius
            .saturating_sub(1)
            .min(rect.w / 2)
            .min(rect.h / 2)
            .clamp(0, 64);
        Some((rect, radius))
    }

    fn span(radius: i32, edge_y: i32) -> i32 {
        if radius <= 1 || edge_y >= radius {
            return 0;
        }
        // native_aa::corner samples 4×4 subpixels. Use the furthest one
        // in this quadrant to admit only full coverage, not the AA fringe.
        // That preserves the actual existing stroke and card/background
        // pixels regardless of palette or draft source content.
        let limit = radius * 8;
        let row = limit - (edge_y * 8 + 1);
        (0..radius)
            .find(|&x| {
                let col = limit - (x * 8 + 1);
                col * col + row * row <= limit * limit
            })
            .unwrap_or(radius)
    }

    /// Hit-test the same full-opacity inner silhouette used by the compositor.
    pub fn contains(self, x: i32, y: i32) -> bool {
        let Some((rect, radius)) = self.inner() else {
            return false;
        };
        if !rect.contains(x, y) {
            return false;
        }
        let row = (y - rect.y).min(rect.y + rect.h - 1 - y);
        let left = Self::span(radius, row);
        x >= rect.x + left && x < rect.x + rect.w - left
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelPlacement {
    pub viewport: DeviceRect,
    pub content: DeviceRect,
    pub destination: DeviceRect,
    pub alpha: u8,
}
impl PanelPlacement {
    /// Backward-compatible rectangular movement, e.g. the Drive empty panel.
    pub fn new(viewport: DeviceRect, dpi: u32, frame: Frame) -> Option<Self> {
        viewport.within_budget().then_some(())?;
        Self::for_content(viewport, viewport, dpi, frame)
    }

    /// Scale about the natural content box, not the parent sheet or visible
    /// scroll viewport. The content coordinates already include scroll.
    pub fn for_content(
        clip: DeviceRect,
        content: DeviceRect,
        dpi: u32,
        frame: Frame,
    ) -> Option<Self> {
        clip.edges()?;
        content.edges()?;
        if !frame.opacity.is_finite()
            || !frame.scale.is_finite()
            || !frame.offset_x.is_finite()
            || !frame.offset_y.is_finite()
        {
            return None;
        }
        let pixels = f64::from(dpi.clamp(48, 768)) / 96.0;
        let w = (f64::from(content.w) * f64::from(frame.scale.clamp(0.01, 1.0))).round() as i32;
        let h = (f64::from(content.h) * f64::from(frame.scale.clamp(0.01, 1.0))).round() as i32;
        let w = w.max(1);
        let h = h.max(1);
        let off_x = (f64::from(frame.offset_x) * pixels).round() as i32;
        let off_y = (f64::from(frame.offset_y) * pixels).round() as i32;
        let destination = DeviceRect::new(
            content
                .x
                .checked_add((content.w - w) / 2)?
                .checked_add(off_x)?,
            content
                .y
                .checked_add((content.h - h) / 2)?
                .checked_add(off_y)?,
            w,
            h,
        );
        destination.edges()?;
        Some(Self {
            viewport: clip,
            content,
            destination,
            alpha: (frame.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        })
    }

    /// Crop to the inverse-visible source plus one destination pixel's worth
    /// of padding for rounding/filtering; never allocate a huge virtual pane.
    fn raster_crop(self, visible: DeviceRect) -> Option<(DeviceRect, DeviceRect)> {
        fn span(
            visible: i32,
            count: i32,
            src: i32,
            raw: i32,
            dst: i32,
            scaled: i32,
        ) -> Option<((i32, i32), (i32, i32))> {
            let a = i64::from(visible) - i64::from(dst);
            let b = a + i64::from(count);
            let raw64 = i64::from(raw);
            let scaled64 = i64::from(scaled);
            if !(0 <= a && a < b && b <= scaled64) {
                return None;
            }
            let pad = (raw64 + scaled64 - 1) / scaled64 + 1;
            let l = (a * raw64 / scaled64 - pad).max(0);
            let r = ((b * raw64 + scaled64 - 1) / scaled64 + pad).min(raw64);
            let project =
                |n: i64| i32::try_from(i64::from(dst) + (n * scaled64 + raw64 / 2) / raw64).ok();
            let dl = project(l)?;
            let dr = project(r)?;
            Some((
                (
                    src.checked_add(i32::try_from(l).ok()?)?,
                    i32::try_from(r - l).ok()?,
                ),
                (dl, dr.checked_sub(dl)?),
            ))
        }
        let d = self.destination;
        let s = self.content;
        let ((sx, sw), (dx, dw)) = span(visible.x, visible.w, s.x, s.w, d.x, d.w)?;
        let ((sy, sh), (dy, dh)) = span(visible.y, visible.h, s.y, s.h, d.y, d.h)?;
        let source = DeviceRect::new(sx, sy, sw, sh);
        let projected = DeviceRect::new(dx, dy, dw, dh);
        (source.within_budget() && projected.edges().is_some()).then_some((source, projected))
    }

    /// Clipped or fully transparent content has no pointer hit target.
    pub fn to_layout(self, x: i32, y: i32) -> Option<(i32, i32)> {
        if self.alpha == 0 || !self.viewport.contains(x, y) || !self.destination.contains(x, y) {
            return None;
        }
        let d = self.destination;
        let a = self.content;
        let x = i64::from(x - d.x) * i64::from(a.w) / i64::from(d.w);
        let y = i64::from(y - d.y) * i64::from(a.h) / i64::from(d.h);
        Some((
            a.x.checked_add(i32::try_from(x).ok()?)?,
            a.y.checked_add(i32::try_from(y).ok()?)?,
        ))
    }
}

/// Bounded source coverage for the pinned FadeUp's 0.99..1 scale and
/// 12-DIP translation. Only the visible flow plus its possible reveal
/// margin is retained; the remainder of a long settings document isn't
/// rasterized. Each actual pose still validates its exact crop.
#[cfg(any(windows, test))]
pub(crate) fn settings_raster_bounds(
    clip: DeviceRect,
    content: DeviceRect,
    dpi: u32,
) -> Option<DeviceRect> {
    let (vr, vb) = clip.edges()?;
    let (cr, cb) = content.edges()?;
    let opening = PanelPlacement::for_content(
        clip,
        content,
        dpi,
        Frame {
            offset_y: 12.0,
            scale: 0.99,
            ..Frame::HIDDEN
        },
    )?;
    let sx = i64::from(content.w - opening.destination.w + 1) / 2;
    let sy = i64::from(content.h - opening.destination.h + 1) / 2;
    let shift_y = i64::from(opening.destination.y)
        - i64::from(content.y)
        - i64::from(content.h - opening.destination.h) / 2;
    // Allow the exact inverse crop's filtering padding and integer rounding.
    const PAD: i64 = 4;
    let left = (i64::from(clip.x) - sx - PAD).max(i64::from(content.x));
    let top = (i64::from(clip.y) - sy - shift_y.max(0) - PAD).max(i64::from(content.y));
    let right = (i64::from(vr) + sx + PAD).min(i64::from(cr));
    let bottom = (i64::from(vb) + sy + PAD).min(i64::from(cb));
    let bounds = DeviceRect::new(
        i32::try_from(left).ok()?,
        i32::try_from(top).ok()?,
        i32::try_from(right - left).ok()?,
        i32::try_from(bottom - top).ok()?,
    );
    bounds.within_budget().then_some(bounds)
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rotation {
    c: f32,
    sine: f32,
    dx: f32,
    dy: f32,
}
fn centered_rotation(slot: DeviceRect, degrees: f32) -> Option<Rotation> {
    if slot.w <= 0 || slot.h <= 0 || !degrees.is_finite() {
        return None;
    }
    let d = degrees.rem_euclid(360.0);
    if d == 0.0 {
        return None;
    }
    let (sine, c) = d.to_radians().sin_cos();
    let x = slot.x as f32 + slot.w as f32 / 2.0;
    let y = slot.y as f32 + slot.h as f32 / 2.0;
    Some(Rotation {
        c,
        sine,
        dx: x - c * x + sine * y,
        dy: y - sine * x - c * y,
    })
}

#[cfg(windows)]
mod gdi {
    use super::*;
    use crate::{
        motion_surface::{Surface, blend, buffered_frame, fill, intersect_pixel_bands},
        paint::Rect,
    };
    use windows_sys::Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::*,
    };

    impl DeviceRect {
        fn rect(self) -> Rect {
            Rect::new(self.x, self.y, self.w, self.h)
        }
    }

    struct Saved {
        dc: HDC,
        state: i32,
    }
    impl Saved {
        fn new(dc: HDC) -> Option<Self> {
            // SAFETY: caller supplies a live DC for the duration of paint.
            let state = unsafe { SaveDC(dc) };
            (state != 0).then_some(Self { dc, state })
        }
    }
    impl Drop for Saved {
        fn drop(&mut self) {
            unsafe { RestoreDC(self.dc, self.state) };
        }
    }

    /// Overlay only the animated body. Chrome/scrollbar belong to the
    /// caller's normal frame. Fill, capture and alpha happen on private
    /// bitmaps; the destination receives one final clipped body blit.
    /// False leaves the caller's ordinary frame in place.
    ///
    /// # Safety
    /// The destination is a live GDI DC for this UI thread and the capture
    /// callback paints synchronously in ordinary client coordinates.
    pub unsafe fn composite_settings(
        target: HDC,
        viewport: DeviceRect,
        dpi: u32,
        frame: Frame,
        background: COLORREF,
        render: impl FnOnce(HDC) -> bool,
    ) -> bool {
        let Some(m) = PanelPlacement::new(viewport, dpi, frame) else {
            return false;
        };
        if m.alpha == 255 && m.destination == viewport {
            return false;
        }
        let region = viewport.rect();
        unsafe {
            buffered_frame(target, region, |stage| {
                if !fill(stage, region, background) {
                    return false;
                }
                if m.alpha == 0 {
                    // A fully transparent body needs only the prepared background.
                    return true;
                }
                let Some(source) = Surface::new(target, region) else {
                    return false;
                };
                fill(source.dc, region, background)
                    && render(source.dc)
                    && blend(stage, m.destination.rect(), &source, region, m.alpha)
            })
        }
    }

    unsafe fn clip_panel(target: HDC, contour: PanelContour) -> Option<bool> {
        let (r, radius) = contour.inner()?;
        if radius <= 1 {
            return unsafe { intersect_pixel_bands(target, std::iter::once(r.rect())) };
        }
        let band = |row, y| {
            let skip = PanelContour::span(radius, row);
            Rect::new(r.x + skip, y, r.w - 2 * skip, 1)
        };
        let tops = (0..radius).map(|row| band(row, r.y + row));
        let middle = std::iter::once(Rect::new(r.x, r.y + radius, r.w, r.h - 2 * radius));
        let tails = (0..radius).rev().map(|row| band(row, r.y + r.h - 1 - row));
        unsafe { intersect_pixel_bands(target, tops.chain(middle).chain(tails)) }
    }

    #[derive(Clone, Copy)]
    enum SettingsPose {
        Identity(Rect),
        Scaled {
            crop: DeviceRect,
            dest: DeviceRect,
            alpha: u8,
        },
    }

    /// Animate only the already-laid-out Settings flow. The destination is
    /// the caller's private frame, painted with fixed chrome (not body).
    /// Its rounded sheet, AA border, header, rail and other dirty clipping
    /// are never sent through a scaled bitmap. A failed transformed capture
    /// writes no pixels to the target. A quantized identity pose is drawn
    /// directly into the caller's private frame, with the same clipping.
    ///
    /// # Safety
    /// The target DC belongs to this thread. The callback draws only moving
    /// content in client coordinates. It must not retain the DC nor clip to
    /// the original viewport when drawing into a transformed scratch DC.
    #[allow(clippy::too_many_arguments)]
    pub unsafe fn composite_settings_body(
        target: HDC,
        clip: DeviceRect,
        content: DeviceRect,
        contour: Option<PanelContour>,
        dpi: u32,
        frame: Frame,
        background: COLORREF,
        draw_body: impl FnOnce(HDC) -> bool,
    ) -> bool {
        unsafe {
            compose_settings_pose(target, clip, content, contour, dpi, frame, |stage, pose| {
                match pose {
                    SettingsPose::Identity(_) => draw_body(stage),
                    SettingsPose::Scaled { crop, dest, alpha } => {
                        let crop = crop.rect();
                        let Some(source) = Surface::new(stage, crop) else {
                            return false;
                        };
                        fill(source.dc, crop, background)
                            && draw_body(source.dc)
                            && blend(stage, dest.rect(), &source, crop, alpha)
                    }
                }
            })
        }
    }

    /// A single pane's inverse-visible source, already rasterized with its
    /// caller's exact fonts/focus and opaque sheet background. It owns no HWND
    /// or target DC and is destroyed when the owning Settings cache retires.
    pub(crate) struct SettingsBodyRaster {
        bounds: DeviceRect,
        surface: Surface,
    }
    impl SettingsBodyRaster {
        pub(crate) unsafe fn capture(
            target: HDC,
            bounds: DeviceRect,
            background: COLORREF,
            draw_body: impl FnOnce(HDC) -> bool,
        ) -> Option<Self> {
            bounds.within_budget().then_some(())?;
            let rect = bounds.rect();
            unsafe {
                let surface = Surface::new(target, rect)?;
                (fill(surface.dc, rect, background) && draw_body(surface.dc))
                    .then_some(Self { bounds, surface })
            }
        }

        pub(crate) unsafe fn paint(
            &self,
            target: HDC,
            clip: DeviceRect,
            content: DeviceRect,
            contour: Option<PanelContour>,
            dpi: u32,
            frame: Frame,
        ) -> bool {
            unsafe {
                compose_settings_pose(target, clip, content, contour, dpi, frame, |stage, pose| {
                    match pose {
                        SettingsPose::Identity(r) => {
                            let region = DeviceRect::new(r.x, r.y, r.w, r.h);
                            self.bounds.intersect(region) == Some(region)
                                && self.surface.copy_to(stage, r)
                        }
                        SettingsPose::Scaled { crop, dest, alpha } => {
                            self.bounds.intersect(crop) == Some(crop)
                                && blend(stage, dest.rect(), &self.surface, crop.rect(), alpha)
                        }
                    }
                })
            }
        }
    }

    /// Both raster paths use the same clipped inverse source, rounded
    /// contour and integer destination. Blending a larger rectangle here
    /// would change GDI's sampling of fractional edges.
    unsafe fn compose_settings_pose(
        target: HDC,
        clip: DeviceRect,
        content: DeviceRect,
        contour: Option<PanelContour>,
        dpi: u32,
        frame: Frame,
        draw: impl FnOnce(HDC, SettingsPose) -> bool,
    ) -> bool {
        let Some(m) = PanelPlacement::for_content(clip, content, dpi, frame) else {
            return false;
        };
        if m.alpha == 0 {
            return true;
        }
        let identity = m.alpha == 255 && m.destination == content;
        let Some(visible) = clip.intersect(m.destination) else {
            return true;
        };
        unsafe {
            let Some(_saved) = Saved::new(target) else {
                return false;
            };
            let c = (if identity { visible } else { clip }).rect().win();
            let clipped = IntersectClipRect(target, c.left, c.top, c.right, c.bottom);
            if clipped == RGN_ERROR {
                return false;
            }
            if clipped == NULLREGION as i32 {
                return true;
            }
            if let Some(mask) = contour {
                match clip_panel(target, mask) {
                    Some(true) => {}
                    Some(false) => return true,
                    None => return false,
                }
            }
            // Account for the actual dirty DC when projecting the source.
            let mut dirty = RECT::default();
            let kind = GetClipBox(target, &mut dirty);
            if kind == RGN_ERROR {
                return false;
            }
            if kind == NULLREGION as i32 {
                return true;
            }
            let dirty = Rect::from_win(dirty);
            let Some(visible) =
                visible.intersect(DeviceRect::new(dirty.x, dirty.y, dirty.w, dirty.h))
            else {
                return true;
            };
            if identity {
                // Quantized full alpha/no movement is still an active frame.
                return draw(target, SettingsPose::Identity(visible.rect()));
            }
            let Some((crop, dest)) = m.raster_crop(visible) else {
                return false;
            };
            draw(
                target,
                SettingsPose::Scaled {
                    crop,
                    dest,
                    alpha: m.alpha,
                },
            )
        }
    }

    /// Draw the existing Lucide refresh glyph on its actual hit slot. This
    /// does not rotate controls, focus rings, or hit regions. Falls back to a
    /// static glyph on incompatible DCs; caller doesn't need a second pass.
    ///
    /// # Safety
    /// The supplied DC is borrowed for synchronous drawing only.
    pub unsafe fn draw_refresh_rotated(
        target: HDC,
        slot: DeviceRect,
        degrees: f32,
        draw: impl FnOnce(HDC),
    ) {
        let Some(t) = centered_rotation(slot, degrees) else {
            draw(target);
            return;
        };
        let Some(saved) = Saved::new(target) else {
            draw(target);
            return;
        };
        let xf = XFORM {
            eM11: t.c,
            eM12: t.sine,
            eM21: -t.sine,
            eM22: t.c,
            eDx: t.dx,
            eDy: t.dy,
        };
        // SAFETY: saved state guard restores the caller's GDI context; no DC is retained.
        if unsafe { SetGraphicsMode(target, GM_ADVANCED) } == 0
            || unsafe { ModifyWorldTransform(target, &xf, MWT_LEFTMULTIPLY) } == 0
        {
            drop(saved);
            draw(target);
            return;
        }
        draw(target);
    }
}
#[cfg(windows)]
pub(crate) use gdi::SettingsBodyRaster;
#[cfg(windows)]
pub use gdi::{composite_settings, composite_settings_body, draw_refresh_rotated};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} != {b}");
    }

    #[test]
    fn settings_layer_retains_each_inverse_crop_but_not_offscreen_document() {
        for dpi in [96, 120, 144, 192, 288] {
            let clip = DeviceRect::new(170, 61, 630, 437);
            for content in [
                DeviceRect::new(189, 84, 569, 302),
                DeviceRect::new(189, -503, 569, 1904),
                DeviceRect::new(172, -17_018, 629, 30_100),
            ] {
                let retained = settings_raster_bounds(clip, content, dpi).unwrap();
                assert_eq!(retained.intersect(content), Some(retained));
                assert!(retained.h < clip.h + 400);
                let t = Instant::now();
                let transition = Transition::enter(Effect::FadeUp, t);
                for ms in 0..=450 {
                    let frame =
                        transition.sample(t + std::time::Duration::from_millis(ms), Policy::Full);
                    let pose = PanelPlacement::for_content(clip, content, dpi, frame).unwrap();
                    let Some(visible) = pose.destination.intersect(clip) else {
                        continue;
                    };
                    for dirty in [visible, DeviceRect::new(202, 81, 400, 298)] {
                        let Some(out) = visible.intersect(dirty) else {
                            continue;
                        };
                        let (r, _) = pose.raster_crop(out).unwrap();
                        assert_eq!(retained.intersect(r), Some(r), "DPI {dpi}, sample {ms}");
                    }
                }
            }
        }
        let unbounded = DeviceRect::new(0, 0, 4096, 4096);
        assert!(settings_raster_bounds(unbounded, unbounded, 96).is_none());
    }

    #[test]
    fn only_real_settings_subpage_mounts_enter() {
        let mut x = SettingsEntrance::default();
        let now = Instant::now();
        assert!(!x.set_page(None, now, Policy::Full));
        assert!(x.set_page(Some(1), now, Policy::Full));
        let a = x.frame(now, Policy::Full).unwrap();
        assert_eq!(a.offset_y, 12.0);
        close(a.scale, 0.99);
        assert!(!x.set_page(Some(1), now + ms(50), Policy::Full));
        let b = x.frame(now + ms(225), Policy::Full).unwrap();
        assert!(b.opacity > 0.95 && b.opacity < 1.0);
        assert!(x.frame(now + ms(450), Policy::Full).is_none());
        assert!(x.set_page(Some(2), now + ms(500), Policy::Full));
        assert_eq!(x.frame(now + ms(500), Policy::Full).unwrap().opacity, 0.0);
        assert!(x.set_page(None, now + ms(501), Policy::Full));
        assert!(!x.is_active(now + ms(501), Policy::Full));
        assert!(x.set_page(Some(3), now + ms(510), Policy::Reduced));
        assert!(x.frame(now + ms(510), Policy::Reduced).is_none());
        assert!(!x.is_active(now + ms(511), Policy::Full));
    }
    #[test]
    fn rapid_settings_burst_shows_latest_pane_and_quiet_click_returns_to_original_motion() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut x = SettingsEntrance::default();
        assert!(x.set_page(Some(1), t, f));
        assert!(x.frame(t + ms(40), f).is_some());
        assert!(x.set_page(Some(2), t + ms(40), f));
        assert!(x.frame(t + ms(40), f).is_none());
        assert!(x.set_page(Some(3), t + ms(95), f));
        assert!(!x.is_active(t + ms(95), f));
        assert!(!x.set_page(Some(3), t + ms(530), f)); // repeated poll is not a switch
        assert!(x.set_page(Some(4), t + ms(545), f));
        assert_eq!(x.frame(t + ms(545), f).unwrap().opacity, 0.0);
        assert!(!x.set_page(Some(4), t + ms(546), Policy::Reduced));
        assert!(x.frame(t + ms(548), f).is_none()); // reduced policy truly settles it
    }

    #[test]
    fn continuously_empty_main_tabs_do_not_restart_or_carry_an_entrance() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut x = TabEntrance::default();
        assert!(x.set_empty_mounted(true, true, t, f)); // first genuine mount
        assert!(x.frame(t + ms(30), f).is_some());
        assert!(!x.set_empty_mounted(true, false, t + ms(35), f)); // unchanged observation
        assert!(x.frame(t + ms(36), f).is_some());
        assert!(!x.set_empty_mounted(true, true, t + ms(40), f)); // adjacent still-empty tab
        assert!(!x.is_active(t + ms(41), f));
        assert!(!x.set_empty_mounted(true, true, t + ms(42), f)); // third tab, nothing restarts
        assert!(!x.is_active(t + ms(43), f));
        assert!(x.set_empty_mounted(false, true, t + ms(45), f));
        assert!(x.set_empty_mounted(true, true, t + ms(60), f)); // reappeared after absence
        assert!(x.frame(t + ms(70), f).is_some());
    }

    #[cfg(windows)]
    #[test]
    fn panel_target_changes_only_for_a_finished_body_and_preserves_clip() {
        use crate::motion_surface::{
            fill,
            tests::{BACK, BODY, OLD, Pixels},
        };
        use windows_sys::Win32::Graphics::Gdi::IntersectClipRect;
        let dest = Pixels::new(24, 24);
        let pane = DeviceRect::new(5, 5, 12, 12);
        let frame = Frame {
            offset_y: 2.0,
            ..Frame::SHOWN
        };
        unsafe {
            assert!(!composite_settings(dest.dc, pane, 96, frame, BACK, |dc| {
                assert!(fill(dc, crate::paint::Rect::new(5, 5, 12, 12), BODY));
                assert_eq!(dest.pixel(7, 7), OLD);
                false
            }));
            assert_eq!(dest.pixel(7, 7), OLD);
            assert!(IntersectClipRect(dest.dc, 6, 5, 15, 19) > 1);
            assert!(composite_settings(dest.dc, pane, 96, frame, BACK, |dc| {
                assert!(fill(dc, crate::paint::Rect::new(5, 5, 12, 12), BODY));
                assert_eq!(dest.pixel(7, 7), OLD);
                true
            }));
            assert_eq!(dest.pixel(7, 5), BACK);
            assert_eq!(dest.pixel(7, 7), BODY);
            assert_eq!(dest.pixel(7, 17), OLD);
            assert_eq!(dest.pixel(16, 9), u32::MAX); // original target clip was not modified
        }
    }

    #[test]
    fn settings_transform_uses_natural_scroll_box_and_crops_only_visible_source() {
        let clip = DeviceRect::new(260, 64, 1080, 630);
        let content = DeviceRect::new(284, -2000, 896, 14000);
        let frame = Frame {
            opacity: 0.5,
            offset_y: 12.0,
            scale: 0.99,
            ..Frame::SHOWN
        };
        let m = PanelPlacement::for_content(clip, content, 96, frame).unwrap();
        assert_ne!(m.destination.x, clip.x);
        assert_eq!(m.destination.x, 288); // center of the w-max-4xl content, not the card
        assert!(!content.within_budget());
        let visible = clip.intersect(m.destination).unwrap();
        let (crop, at) = m.raster_crop(visible).unwrap();
        assert!(crop.h < clip.h + 18);
        assert!(crop.within_budget());
        assert_eq!(at.intersect(visible), Some(visible));
        assert!(m.to_layout(295, 100).is_some());
        assert!(m.to_layout(265, 100).is_none());
        let narrow = DeviceRect::new(260, 64, 370, 410);
        let mn = PanelPlacement::for_content(narrow, content, 96, frame).unwrap();
        let vis = mn.destination.intersect(narrow).unwrap();
        let ((sc, dc), (_, old)) = (mn.raster_crop(vis).unwrap(), crop.edges().unwrap());
        assert_eq!(dc.intersect(vis), Some(vis));
        assert!(sc.w < crop.w && sc.h < crop.h && sc.y < old);
        assert!(mn.to_layout(700, 110).is_none());
    }

    #[test]
    fn rounded_panel_contour_is_symmetric_and_protects_the_border_at_both_dpis() {
        for (sh, n) in [(100, 20), (150, 30)] {
            let r = DeviceRect::new(18, 27, sh, sh);
            let m = PanelContour::new(r, n);
            for x in [r.x + 1, r.x + r.w - 2] {
                for y in [r.y + 1, r.y + r.h - 2] {
                    assert!(!m.contains(x, y));
                }
            }
            assert!(m.contains(r.x + sh / 2, r.y + 1));
            assert!(m.contains(r.x + 1, r.y + sh / 2));
            assert!(!m.contains(r.x, r.y + sh / 2));
            assert!(!m.contains(r.x + sh / 2, r.y));
        }
    }

    fn final_active_settings_sample() -> Frame {
        let started = Instant::now();
        let mut entrance = SettingsEntrance::default();
        assert!(entrance.set_page(Some(1), started, Policy::Full));
        let frame = entrance.frame(started + ms(425), Policy::Full).unwrap();
        assert_ne!(frame, Frame::SHOWN);
        assert_eq!(entrance.frame(started + ms(450), Policy::Full), None);
        frame
    }

    #[test]
    fn settings_can_quantize_to_identity_before_the_entrance_is_complete() {
        let frame = final_active_settings_sample();
        for (dpi, scale) in [(96, 2), (144, 3)] {
            let clip = DeviceRect::new(125 * scale, 30 * scale, 300 * scale, 255 * scale);
            let content = DeviceRect::new(148 * scale, -40 * scale, 284 * scale, 470 * scale);
            let pose = PanelPlacement::for_content(clip, content, dpi, frame).unwrap();
            assert_eq!(pose.alpha, 255);
            assert_eq!(pose.destination, content);
        }
    }

    #[cfg(windows)]
    #[test]
    fn final_active_settings_identity_draws_directly_with_corner_and_dirty_clips() {
        use crate::{
            motion_surface::{fill, tests::Pixels},
            paint::Rect,
        };
        use windows_sys::Win32::Graphics::Gdi::{ExcludeClipRect, PtVisible, RestoreDC, SaveDC};
        let frame = final_active_settings_sample();
        for (dpi, scale) in [(96, 2), (144, 3)] {
            let client = Rect::new(0, 0, 65 * scale, 60 * scale);
            let target = Pixels::new(client.w, client.h);
            let sheet = Rect::new(6 * scale, 4 * scale, 51 * scale, 48 * scale);
            let corner = 10 * scale;
            let contour =
                PanelContour::new(DeviceRect::new(sheet.x, sheet.y, sheet.w, sheet.h), corner);
            let clip = DeviceRect::new(sheet.x + 1, sheet.y + 1, sheet.w - 2, sheet.h - 2);
            let hole = Rect::new(20 * scale, 21 * scale, 3 * scale, 4 * scale).win();
            let (parent, surface, stroke, mark) = (0x00fdfaf8, 0x00ffffff, 0x00e1e1e1, 0x0051300a);
            unsafe {
                assert!(fill(target.dc, client, parent));
                assert!(crate::native_aa::rounded_box(
                    target.dc,
                    sheet.win(),
                    corner,
                    surface,
                    Some(stroke)
                ));
                let mut protected = Vec::new();
                for x in 0..corner {
                    for y in 0..corner {
                        for xx in [sheet.x + x, sheet.x + sheet.w - 1 - x] {
                            for yy in [sheet.y + y, sheet.y + sheet.h - 1 - y] {
                                if !contour.contains(xx, yy) {
                                    protected.push((xx, yy, target.pixel(xx, yy)));
                                }
                            }
                        }
                    }
                }
                let saved = SaveDC(target.dc);
                assert_ne!(saved, 0);
                assert!(
                    ExcludeClipRect(target.dc, hole.left, hole.top, hole.right, hole.bottom) > 1
                );
                assert!(composite_settings_body(
                    target.dc,
                    clip,
                    clip,
                    Some(contour),
                    dpi,
                    frame,
                    surface,
                    |direct| {
                        assert_eq!(direct, target.dc, "identity must not allocate a capture");
                        fill(direct, client, mark)
                    },
                ));
                // Restore the caller's complex dirty clip, not the rounded
                // intersection passed temporarily to the direct body painter.
                assert_ne!(PtVisible(target.dc, sheet.x, sheet.y), 0);
                assert_eq!(PtVisible(target.dc, hole.left, hole.top), 0);
                assert_ne!(RestoreDC(target.dc, saved), 0);
                assert_eq!(target.pixel(30 * scale, 28 * scale), mark);
                assert_eq!(target.pixel(hole.left, hole.top), surface);
                assert_eq!(target.pixel(0, 0), parent);
                for (x, y, pixel) in protected {
                    assert_eq!(target.pixel(x, y), pixel, "dpi={dpi} pixel {x} {y}");
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn moving_settings_preserves_all_rounded_corners_in_committed_gdi_pixels() {
        use crate::{
            motion_surface::{fill, tests::Pixels},
            paint::Rect,
        };
        use windows_sys::Win32::Graphics::Gdi::{IntersectClipRect, RestoreDC, SaveDC};
        assert_eq!(crate::native_aa::SAMPLE, 4);
        for dpi in [96u32, 144] {
            let px = |dip: i32| (dip * dpi as i32 + 48) / 96;
            for dark in [false, true] {
                // Match real light/dark Settings surface and workspace colors.
                let (parent, surface, stroke, mark) = if dark {
                    (0x00000000, 0x000a0a0a, 0x00232323, 0x00cc9051)
                } else {
                    (0x00fdfaf8, 0x00ffffff, 0x00e1e1e1, 0x0051300a)
                };
                for width in [224, 173] {
                    // ensure clipping is rebuilt after resize
                    let target = Pixels::new(px(260), px(204));
                    let client = Rect::new(0, 0, px(260), px(204));
                    let sheet = DeviceRect::new(px(16), px(18), px(width), px(170));
                    let contour = PanelContour::new(sheet, px(20));
                    let clip = DeviceRect::new(
                        sheet.x + 1,
                        sheet.y + 1,
                        sheet.w - 2 - px(12),
                        sheet.h - 2,
                    );
                    let content = DeviceRect::new(clip.x, clip.y, clip.w, clip.h);
                    let clientsheet = Rect::new(sheet.x, sheet.y, sheet.w, sheet.h);
                    unsafe {
                        let base = || {
                            assert!(fill(target.dc, client, parent));
                            assert!(crate::native_aa::rounded_box(
                                target.dc,
                                clientsheet.win(),
                                px(20),
                                surface,
                                Some(stroke)
                            ));
                        };
                        base();
                        let corner_px = px(20);
                        let mut protected = Vec::new();
                        for y in 0..corner_px {
                            for x in 0..corner_px {
                                for (xx, yy) in [
                                    (sheet.x + x, sheet.y + y),
                                    (sheet.x + sheet.w - 1 - x, sheet.y + y),
                                    (sheet.x + x, sheet.y + sheet.h - 1 - y),
                                    (sheet.x + sheet.w - 1 - x, sheet.y + sheet.h - 1 - y),
                                ] {
                                    if !contour.contains(xx, yy) {
                                        protected.push((xx, yy, target.pixel(xx, yy)));
                                    }
                                }
                            }
                        }
                        assert!(protected.iter().any(|p| p.2 == parent));
                        assert!(
                            protected
                                .iter()
                                .any(|p| p.2 != parent && p.2 != stroke && p.2 != surface)
                        );
                        assert!(composite_settings_body(
                            target.dc,
                            clip,
                            content,
                            Some(contour),
                            dpi,
                            Frame::HIDDEN,
                            surface,
                            |_| panic!("zero alpha must not allocate or capture"),
                        ));
                        let crowd = Frame {
                            opacity: 0.55,
                            scale: 0.99,
                            ..Frame::SHOWN
                        };
                        assert!(composite_settings_body(
                            target.dc,
                            clip,
                            content,
                            Some(contour),
                            dpi,
                            crowd,
                            surface,
                            |dc| {
                                fill(
                                    dc,
                                    Rect::new(content.x, content.y, content.w, content.h),
                                    mark,
                                )
                            }
                        ));
                        assert_ne!(
                            target.pixel(clip.x + clip.w / 2, clip.y + clip.h / 2),
                            surface
                        );
                        for &(x, y, value) in &protected {
                            assert_eq!(
                                target.pixel(x, y),
                                value,
                                "dpi={dpi}, dark={dark}, w={width}, pixel {x} {y}"
                            );
                        }
                        // The scrollbar/margin remains outside the motion clip.
                        assert_eq!(
                            target.pixel(clip.x + clip.w + 2, clip.y + clip.h / 2),
                            surface
                        );

                        base();
                        let tag = Rect::new(content.x + px(36), content.y + px(44), px(38), px(5));
                        let frame = Frame {
                            offset_y: 12.0,
                            opacity: 0.75,
                            scale: 0.99,
                            ..Frame::SHOWN
                        };
                        let x = tag.x + tag.w / 2;
                        let newy = tag.y + px(12) + px(2);
                        let untouched_x = tag.x + px(2);
                        let status = SaveDC(target.dc);
                        assert!(status != 0);
                        assert!(IntersectClipRect(target.dc, x - 1, newy - 2, x + 6, newy + 3) > 1);
                        assert!(composite_settings_body(
                            target.dc,
                            clip,
                            content,
                            Some(contour),
                            dpi,
                            frame,
                            surface,
                            |dc| { fill(dc, tag, mark) }
                        ));
                        assert_ne!(target.pixel(x, newy), surface); // content really moved
                        assert!(RestoreDC(target.dc, status) != 0);
                        assert_eq!(target.pixel(x, tag.y + px(2)), surface);
                        assert_eq!(target.pixel(untouched_x, newy), surface); // parent dirty clip not enlarged
                        for &(a, b, value) in &protected {
                            assert_eq!(target.pixel(a, b), value);
                        }
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn compact_settings_keeps_its_intentionally_unrounded_content_clip() {
        use crate::motion_surface::{
            fill,
            tests::{BACK, BODY, OLD, Pixels},
        };
        use crate::paint::Rect;
        let target = Pixels::new(46, 46);
        let crop = DeviceRect::new(4, 7, 29, 29);
        unsafe {
            assert!(fill(
                target.dc,
                Rect::new(crop.x, crop.y, crop.w, crop.h),
                BACK
            ));
            assert!(composite_settings_body(
                target.dc,
                crop,
                crop,
                None,
                96,
                Frame {
                    opacity: 0.5,
                    ..Frame::SHOWN
                },
                BACK,
                |dc| fill(dc, Rect::new(crop.x, crop.y, crop.w, crop.h), BODY)
            ));
            let corner = target.pixel(crop.x, crop.y);
            assert_ne!(corner, BACK);
            assert_ne!(corner, OLD);
            assert_eq!(target.pixel(crop.x - 1, crop.y), OLD);
        }
    }

    #[test]
    fn real_tab_pills_tint_without_inventing_a_route_animation() {
        let now = Instant::now();
        let mut x = TabHighlight::default();
        x.reset(Some(1));
        close(x.amount(1, now, Policy::Full), 1.0);
        assert!(!x.is_active(now, Policy::Full));
        assert!(x.set_selected(Some(2), now, Policy::Full));
        assert_eq!(x.targets(), [Some(2), Some(1)]);
        let p = now + ms(70);
        close(
            x.amount(1, p, Policy::Full) + x.amount(2, p, Policy::Full),
            1.0,
        );
        let in_flight = x.amount(1, p, Policy::Full);
        assert!(x.set_selected(Some(1), p, Policy::Full));
        close(in_flight, x.amount(1, p, Policy::Full));
        close(x.amount(1, p + ms(150), Policy::Full), 1.0);
        assert!(!x.is_active(p + ms(150), Policy::Full));
        assert!(x.set_selected(Some(2), p + ms(200), Policy::Reduced));
        assert!(!x.is_active(p + ms(320), Policy::Reduced));
        let mut tab = TabEntrance::default();
        assert!(tab.set_content(Some(1), TabContent::Static, now, Policy::Full));
        assert!(tab.frame(now, Policy::Full).is_none());
        assert!(tab.set_content(Some(2), TabContent::Static, now, Policy::Full));
        assert!(tab.frame(now, Policy::Full).is_none());
        assert!(tab.set_content(Some(2), TabContent::DriveEmpty, now, Policy::Full));
        assert_eq!(tab.frame(now, Policy::Full).unwrap().offset_y, 8.0);
        assert!(tab.frame(now + ms(350), Policy::Full).is_none());
    }

    #[test]
    fn chip_tint_uses_latest_three_rapid_selections_and_never_resumes_after_reduced() {
        let t = Instant::now();
        let f = Policy::Full;
        let r = Policy::Reduced;
        let mut x = TabHighlight::default();
        x.reset(Some(0));
        assert!(x.set_selected(Some(1), t, f));
        let click = t + ms(35);
        let active = x.amount(1, click, f);
        assert!(x.set_selected(Some(2), click, f));
        assert!(!x.set_selected(Some(2), click + ms(35), f));
        close(x.amount(1, click, f), active);
        close(x.amount(0, click, f), 0.0);
        assert!(x.is_active(click + ms(149), f));
        assert!(!x.is_active(click + ms(150), f));
        assert!(x.set_selected(Some(3), click + ms(170), f));
        assert!(!x.set_selected(Some(3), click + ms(171), r));
        assert!(!x.is_active(click + ms(172), f));
        close(x.amount(3, click + ms(172), f), 1.0);
    }

    #[test]
    fn chip_strengths_are_whole_percentages_with_real_intermediate_progress() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut x = TabHighlight::<usize>::default();
        x.reset(Some(0));
        assert!(x.set_selected(Some(1), t, f));
        assert_eq!(x.percentages::<3>(t, f), Some([100, 0, 0]));
        let [old, new, unrelated] = x.percentages::<3>(t + ms(75), f).unwrap();
        assert!((1..100).contains(&old) && (1..100).contains(&new));
        assert_eq!(old + new, 100);
        assert_eq!(unrelated, 0);
        assert_eq!(x.percentages::<3>(t + ms(150), f), None);
        assert_eq!(x.percentages::<3>(t + ms(10), Policy::Reduced), None);
    }

    #[test]
    fn filter_press_uses_pinned_center_scale_curve_and_latched_hold() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut chip = FilterPress::default();
        assert!(chip.begin("category", t, f));
        assert!(chip.is_active(t, f));
        assert_eq!(chip.frame(t, f), None);
        assert!(!chip.begin("category", t + ms(20), f)); // duplicate edge is not a restart
        let (key, half) = chip.frame(t + ms(75), f).unwrap();
        assert_eq!(key, "category");
        assert!((half - 0.961_222).abs() < 0.000_01, "half: {half}");
        assert_eq!(chip.frame(t + ms(150), f), Some(("category", 0.95)));
        assert!(!chip.is_active(t + ms(150), f));
        assert_eq!(chip.frame(t + ms(420), f), Some(("category", 0.95)));
        assert!(chip.end(t + ms(420), f));
        assert!(!chip.end(t + ms(430), f));
        assert_eq!(chip.frame(t + ms(420), f), Some(("category", 0.95)));
        let (_, half_back) = chip.frame(t + ms(495), f).unwrap();
        assert!(
            (half_back - 0.988_778).abs() < 0.000_01,
            "half back: {half_back}"
        );
        assert!(!chip.is_active(t + ms(570), f));
        assert_eq!(chip.frame(t + ms(570), f), None);
    }

    #[test]
    fn filter_press_reverses_in_flight_and_retires_a_different_chip() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut chip = FilterPress::default();
        assert!(chip.begin(1, t, f));
        let release = t + ms(43);
        let before = chip.frame(release, f);
        assert!(chip.end(release, f));
        assert_eq!(chip.frame(release, f), before);
        let press_again = t + ms(64);
        let during_release = chip.frame(press_again, f).unwrap().1;
        assert!(during_release > before.unwrap().1);
        assert!(chip.begin(1, press_again, f));
        assert_eq!(chip.frame(press_again, f), Some((1, during_release)));
        let replace = t + ms(85);
        assert!(chip.begin(2, replace, f));
        assert_eq!(chip.frame(replace, f), None); // old chip is normal, new one starts at 1
        assert_eq!(chip.frame(replace + ms(150), f), Some((2, 0.95)));
        assert!(chip.end(replace + ms(200), f)); // same edge for real release/capture lost
        assert_eq!(chip.frame(replace + ms(350), f), None);
    }

    #[test]
    fn synchronous_popup_can_settle_a_just_released_chip_without_another_frame() {
        let t = Instant::now();
        let f = Policy::Full;
        let mut chip = FilterPress::default();
        assert!(chip.begin(1, t, f));
        assert!(chip.end(t + ms(100), f));
        assert!(chip.is_active(t + ms(101), f));
        assert!(chip.cancel());
        assert!(!chip.cancel());
        assert!(!chip.end(t + ms(102), f));
        assert!(!chip.is_active(t + ms(103), f));
        assert_eq!(chip.frame(t + ms(103), f), None);
    }

    #[test]
    fn reduced_filter_press_never_emits_geometry_and_early_release_never_fakes_a_pulse() {
        let t = Instant::now();
        let f = Policy::Full;
        let r = Policy::Reduced;
        let mut chip = FilterPress::default();
        assert!(chip.begin(1, t, r));
        assert_eq!(chip.frame(t + ms(35), r), None);
        assert!(!chip.is_active(t + ms(35), r));
        assert!(chip.end(t + ms(35), r));
        assert!(chip.begin(2, t + ms(50), f));
        assert!(chip.end(t + ms(50), f));
        assert_eq!(chip.frame(t + ms(65), f), None);
        assert!(chip.begin(3, t + ms(70), f));
        assert!(chip.frame(t + ms(110), f).is_some());
        assert_eq!(chip.frame(t + ms(110), r), None);
        chip.apply_policy(r);
        assert_eq!(chip.frame(t + ms(111), f), None);
        assert!(chip.end(t + ms(120), f));
        assert!(!chip.is_active(t + ms(121), f));
    }

    #[test]
    fn wheel_accumulates_partial_notches_then_reverses_without_a_jump() {
        let now = Instant::now();
        let mut s = ScrollEase::default();
        s.reset(0, 1000);
        let f = Policy::Full;
        assert!(s.wheel(-30, 144, 1000, now, f));
        assert_eq!(s.target(), 36);
        let next = now + ms(25);
        let actual = s.position(next, f);
        assert!(actual > 0 && actual < 36);
        assert!(s.wheel(-30, 144, 1000, next, f));
        assert_eq!(s.target(), 72);
        assert_eq!(s.position(next, f), actual);
        let rev = now + ms(75);
        let rendered = s.position(rev, f);
        assert!(s.wheel(15, 144, 1000, rev, f));
        assert_eq!(s.position(rev, f), rendered);
        assert!(s.target() < rendered);
        assert!(s.position(rev + ms(20), f) < rendered);
        assert!(!s.is_active(rev + ms(180), f));
        assert_eq!(s.position(rev + ms(180), f), s.target());
    }

    #[test]
    fn wheel_keeps_initial_cubic_and_then_carries_position_and_speed_in_either_direction() {
        let now = Instant::now();
        let f = Policy::Full;
        let dt = Duration::from_micros(10);
        for (initial, delta) in [(0, -120), (1000, 120)] {
            let mut s = ScrollEase::default();
            s.reset(initial, 1000);
            assert!(s.wheel(delta, 144, 1000, now, f));
            let midpoint = now + ms(90);
            assert_eq!(
                s.exact(midpoint, f),
                f64::from(initial) - f64::from(delta.signum()) * 144.0 * 0.875
            );
            let before = s.sample(midpoint, f);
            let derivative_before =
                (before.position - s.exact(midpoint - dt, f)) / dt.as_secs_f64();
            assert!(s.wheel(delta / 2, 144, 1000, midpoint, f));
            let after = s.sample(midpoint, f);
            assert_eq!(after.position, before.position);
            assert!((after.velocity - before.velocity).abs() < 1e-9);
            let derivative_after = (s.exact(midpoint + dt, f) - after.position) / dt.as_secs_f64();
            assert!((derivative_before - derivative_after).abs() < 0.25);
            assert_eq!(s.duration, ms(SCROLL_EASE_MS));
            assert_eq!(s.sample(midpoint + ms(SCROLL_EASE_MS), f).velocity, 0.0);
        }
    }

    #[test]
    fn wheel_reversal_discards_subpixel_momentum_and_keeps_new_fraction() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(40, 200);
        assert!(s.wheel(-1, 36, 200, now, f)); // 0.30 px, all still in the old destination.
        let t = now + ms(1);
        let old = s.sample(t, f);
        assert!(old.velocity > 0.0 && s.target - old.position < 0.5);
        assert!(s.wheel(1, 12, 200, t, f)); // Reverse by 0.10 px, not back toward 40.20.
        assert_eq!(s.exact(t, f), old.position);
        assert!((s.target - (old.position - 0.1)).abs() < 1e-12);
        assert!(s.sample(t, f).velocity < 0.0);
        assert!(s.exact(t + ms(20), f) < old.position);
    }

    #[test]
    fn short_retarget_near_limit_does_not_overshoot_or_restart_on_further_clipped_input() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(0, 101);
        assert!(s.wheel(-120, 100, 101, now, f));
        let t = now + ms(125);
        let sample = s.sample(t, f);
        assert!(s.wheel(-20, 100, 101, t, f));
        assert_eq!(s.exact(t, f), sample.position);
        assert!((s.sample(t, f).velocity - sample.velocity).abs() < 0.000_01);
        assert!(s.duration < ms(SCROLL_EASE_MS));
        assert!(!s.wheel(-120, 100, 101, t + ms(10), f));
        assert_eq!(s.began, Some(t));
        let mut previous = sample.position;
        for i in 0..=SCROLL_EASE_MS {
            let frame = s.sample(t + ms(i), f);
            assert!(frame.position >= previous && frame.position <= 101.0);
            assert!(frame.velocity >= 0.0);
            previous = frame.position;
        }
        assert_eq!(previous, 101.0);
    }

    #[test]
    fn dense_partial_wheel_retargets_keep_fractional_totals_and_never_jump() {
        let now = Instant::now();
        let f = Policy::Full;
        for (initial, direction) in [(350, -1), (4900, 1)] {
            let mut s = ScrollEase::default();
            s.reset(initial, 5000);
            let mut elapsed = 0;
            let mut delivered = 0;
            let mut previous = f64::from(initial);
            for i in 0..160 {
                elapsed += 5 + i % 10;
                let t = now + ms(elapsed);
                let delta = direction * [7, 3, 18, 11, 23, 8, 15][i as usize % 7];
                let before = s.sample(t, f);
                assert!((before.position - previous) * f64::from(direction) <= 0.0);
                assert!(s.wheel(delta, 107, 5000, t, f));
                delivered += delta;
                assert_eq!(s.exact(t, f), before.position);
                assert!((s.sample(t, f).velocity - before.velocity).abs() < 1e-9 || i == 0);
                previous = before.position;
            }
            let end = now + ms(elapsed + SCROLL_EASE_MS);
            let expected = f64::from(initial) - f64::from(delivered) * 107.0 / 120.0;
            assert!((s.exact(end, f) - expected).abs() < 1e-9);
            assert!(!s.is_active(end, f));
        }
    }

    #[test]
    fn scroll_bounds_key_actions_direct_drag_and_reduced_motion() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(10, 1000);
        assert!(s.by(720, 1000, now, f)); // PageDown.
        assert_eq!(s.target(), 730);
        assert!(s.by(720, 1000, now + ms(1), f));
        assert_eq!(s.target(), 1000);
        assert!(s.set_bounds(500));
        assert_eq!(s.target(), 500);
        assert!(s.position(now + ms(75), f) <= 500);
        assert!(s.drag_to(40, 500));
        assert_eq!(s.position(now + ms(76), f), 40);
        assert!(!s.is_active(now + ms(76), f));
        assert!(s.to(-50, 500, now + ms(100), f));
        assert_eq!(s.target(), 0);
        let r = Policy::Reduced;
        assert!(s.to(900, 500, now + ms(105), r)); // End: cap at max, no motion.
        assert_eq!(s.position(now + ms(105), r), 500);
        assert!(!s.is_active(now + ms(105), r));
        assert!(s.wheel(1, 12, 500, now + ms(106), r));
        assert_eq!(s.position(now + ms(106), r), 500);
        for _ in 0..9 {
            s.wheel(1, 12, 500, now + ms(107), r);
        }
        assert_eq!(s.position(now + ms(107), r), 499);
        assert!(s.set_bounds(-1));
        assert_eq!(s.position(now + ms(108), f), 0);
    }

    #[test]
    fn resize_retains_visible_position_when_only_pending_target_is_clamped() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(0, 1000);
        assert!(s.to(1000, 1000, now, f));
        let resized = now + ms(25);
        let visible = s.position(resized, f);
        assert!(visible < 600);
        assert!(s.resize(600, resized, f));
        assert_eq!(s.position(resized, f), visible);
        assert_eq!(s.target(), 600);
        assert_eq!(s.position(now + ms(SCROLL_EASE_MS), f), 600);
        assert!(!s.is_active(now + ms(SCROLL_EASE_MS), f));
    }

    #[test]
    fn resize_carries_speed_when_possible_and_drops_travel_outside_new_geometry() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(0, 1000);
        assert!(s.wheel(-120, 120, 1000, now, f));
        let t = now + ms(30);
        let old = s.sample(t, f);
        assert!(s.resize(100, t, f));
        assert_eq!(s.exact(t, f), old.position);
        assert!((s.sample(t, f).velocity - old.velocity).abs() < 0.000_01);
        assert!(s.duration < ms(150));
        let next = t + ms(25);
        let prior = s.sample(next, f);
        assert!(s.resize(250, next, f)); // More room, no visible change or stale target.
        assert_eq!(s.exact(next, f), prior.position);
        assert_eq!(s.sample(next, f).velocity, prior.velocity);
        assert_eq!(s.target(), 100);
        assert!(s.resize(15, next, f)); // Both sampled position and target were outside.
        assert_eq!(s.exact(next, f), 15.0);
        assert_eq!(s.sample(next, f).velocity, 0.0);
        assert!(!s.is_active(next, f));
    }

    #[test]
    fn focus_uses_actual_edges_and_reverses_without_jumping() {
        let mut x = FocusMotion::default();
        let now = Instant::now();
        assert_eq!(x.amount(now, Policy::Full), 0.0);
        assert!(x.set_focused(true, now, Policy::Full));
        let t = now + ms(90);
        let v = x.amount(t, Policy::Full);
        assert!(v > 0.0 && v < 1.0);
        assert!(!x.set_focused(true, t, Policy::Full));
        assert!(x.set_focused(false, t, Policy::Full));
        close(v, x.amount(t, Policy::Full));
        assert_eq!(x.amount(t + ms(200), Policy::Full), 0.0);
        assert!(!x.is_active(t + ms(200), Policy::Full));
        assert_eq!(blend_colorref(0x101010, 0x303030, 0.5), 0x202020);
        assert_eq!(blend_colorref(0, 0xff80cc, 1.0), 0xff80cc);
        assert!(x.set_focused(true, now + ms(400), Policy::Reduced));
        assert!(!x.is_active(now + ms(520), Policy::Reduced));
        assert_eq!(x.amount(now + ms(520), Policy::Reduced), 1.0);
    }
    #[test]
    fn refresh_loop_depends_on_pending_without_minimum_fake_duration() {
        let mut x = RefreshSpin::default();
        let now = Instant::now();
        assert!(!x.set_pending(false, now));
        assert!(x.set_pending(true, now));
        assert!(!x.set_pending(true, now + ms(100)));
        assert!(x.is_active(Policy::Full));
        close(x.degrees(now + ms(250), Policy::Full), 90.0);
        close(x.degrees(now + ms(1450), Policy::Full), 162.0);
        assert_eq!(x.degrees(now + ms(450), Policy::Reduced), 0.0);
        assert!(!x.is_active(Policy::Reduced));
        assert!(x.set_pending(false, now + ms(455)));
        assert!(!x.is_active(Policy::Full));
        assert_eq!(x.degrees(now + ms(456), Policy::Full), 0.0);
    }
    #[test]
    fn placement_scales_and_clips_at_real_dpi() {
        let rect = DeviceRect::new(220, 65, 800, 500);
        let frame = Frame {
            opacity: 0.5,
            offset_x: 0.0,
            offset_y: 12.0,
            scale: 0.99,
        };
        let m = PanelPlacement::new(rect, 144, frame).unwrap();
        assert_eq!(m.alpha, 128);
        assert_eq!(m.destination, DeviceRect::new(224, 85, 792, 495));
        assert_eq!(m.to_layout(224, 85), Some((220, 65)));
        assert_eq!(m.to_layout(620, 334), Some((620, 316)));
        assert!(m.to_layout(222, 80).is_none());
        assert!(m.to_layout(500, 568).is_none()); // translated beyond viewport's bottom
        let m = PanelPlacement::new(rect, 96, Frame::SHOWN).unwrap();
        assert_eq!(m.destination, rect);
        assert_eq!(m.to_layout(222, 80), Some((222, 80)));
        assert!(
            PanelPlacement::new(rect, 96, Frame::HIDDEN)
                .unwrap()
                .to_layout(222, 80)
                .is_none()
        );
    }
    #[test]
    fn bounded_source_and_centered_rotation() {
        let big = DeviceRect::new(0, 0, 4096, 2160);
        assert!(PanelPlacement::new(big, 96, Frame::SHOWN).is_none());
        assert!(PanelPlacement::new(DeviceRect::new(5, 5, 0, 10), 96, Frame::SHOWN).is_none());
        assert!(
            PanelPlacement::new(DeviceRect::new(i32::MAX, 8, 800, 500), 96, Frame::SHOWN).is_none()
        );
        let slot = DeviceRect::new(80, 40, 40, 40);
        let r = centered_rotation(slot, 90.0).unwrap();
        let point = |x: f32, y: f32| (r.c * x - r.sine * y + r.dx, r.sine * x + r.c * y + r.dy);
        let center = point(100.0, 60.0);
        close(center.0, 100.0);
        close(center.1, 60.0);
        let q = point(100.0, 40.0);
        close(q.0, 120.0);
        close(q.1, 60.0);
        assert!(centered_rotation(slot, 360.0).is_none());
    }
}
