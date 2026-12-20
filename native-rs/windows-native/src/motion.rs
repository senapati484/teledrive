//! Native, paint-independent counterparts of the pinned TeleDrive CSS motion.
//! All clocks belong to the window, not to worker threads or a render loop.
use std::time::{Duration, Instant};

pub const FRAME_INTERVAL_MS: u32 = 16;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Policy {
    #[default]
    Full,
    Reduced,
}
impl Policy {
    /// Pass the current Win32 SPI_GETCLIENTAREAANIMATION result here. If the
    /// system preference cannot be read, pass false rather than force motion.
    pub const fn from_client_animations(enabled: bool) -> Self {
        if enabled { Self::Full } else { Self::Reduced }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub opacity: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub scale: f32,
}
impl Frame {
    pub const SHOWN: Self = Self {
        opacity: 1.0,
        offset_x: 0.0,
        offset_y: 0.0,
        scale: 1.0,
    };
    pub const HIDDEN: Self = Self {
        opacity: 0.0,
        ..Self::SHOWN
    };

    fn transformed(opacity: f32, dx: f32, dy: f32, scale: f32) -> Self {
        Self {
            opacity,
            offset_x: dx,
            offset_y: dy,
            scale,
        }
    }
    fn lerp(self, b: Self, p: f32) -> Self {
        Self::transformed(
            lerp(self.opacity, b.opacity, p).clamp(0.0, 1.0),
            lerp(self.offset_x, b.offset_x, p),
            lerp(self.offset_y, b.offset_y, p),
            lerp(self.scale, b.scale, p),
        )
    }
}
impl Default for Frame {
    fn default() -> Self {
        Self::SHOWN
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Right,
    Bottom,
    Left,
}
impl Side {
    fn outward(self, x: f32, y: f32) -> (f32, f32) {
        match self {
            Self::Top => (0.0, -y),
            Self::Right => (x, 0.0),
            Self::Bottom => (0.0, y),
            Self::Left => (-x, 0.0),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Content,
    Empty,
    FadeUp,
    Dialog,
    Backdrop,
    Menu(Side),
    NewMenu,
    Tooltip(Side),
    Sheet(Side),
    SheetBackdrop,
    Toast,
    Lock,
    DragOverlay,
    DropBadge,
    Auth,
    CompactSearch,
    BulkSelection,
    Backup,
    Viewer,
    ViewerDetails(Side),
    SpeedMenu,
    PrivacyShield,
}
impl Effect {
    pub const fn duration(self) -> Duration {
        Duration::from_millis(match self {
            Self::Content | Self::Empty => 350,
            Self::FadeUp => 450,
            Self::Dialog
            | Self::Backdrop
            | Self::Sheet(_)
            | Self::ViewerDetails(_)
            | Self::Auth
            | Self::Lock
            | Self::DragOverlay => 200,
            Self::Menu(_) | Self::NewMenu | Self::SheetBackdrop => 100,
            Self::Tooltip(_) | Self::CompactSearch | Self::Viewer | Self::SpeedMenu => 150,
            Self::DropBadge => 180,
            Self::Backup => 300,
            Self::Toast => 250,
            // The upstream bulk selection references an undefined keyframe.
            // A privacy mask must cover immediately, never wait for a paint tween.
            Self::BulkSelection | Self::PrivacyShield => 0,
        })
    }
    const fn curve(self) -> Cubic {
        match self {
            Self::Content | Self::Empty | Self::FadeUp | Self::DropBadge | Self::Toast => {
                EMPHASIZED
            }
            Self::Dialog | Self::Backdrop => EASE_OUT,
            Self::Sheet(_) => EASE_IN_OUT,
            _ => EASE,
        }
    }
    fn hidden(self, phase: Direction, width: f32, height: f32) -> Frame {
        let entering = phase == Direction::Enter;
        match self {
            Self::Content | Self::Empty => Frame::transformed(0.0, 0.0, 8.0, 1.0),
            Self::FadeUp => Frame::transformed(0.0, 0.0, 12.0, 0.99),
            Self::Dialog | Self::DragOverlay => Frame::transformed(0.0, 0.0, 0.0, 0.95),
            Self::Menu(side) | Self::Tooltip(side) => {
                let (x, y) = if entering {
                    side.outward(-8.0, -8.0)
                } else {
                    (0.0, 0.0)
                };
                Frame::transformed(0.0, x, y, 0.95)
            }
            Self::NewMenu => Self::Menu(Side::Bottom).hidden(phase, width, height),
            Self::Sheet(side) => {
                let (x, y) = side.outward(40.0, 40.0);
                Frame::transformed(0.0, x, y, 1.0)
            }
            Self::Toast => Frame::transformed(0.0, 0.0, height, 1.0),
            Self::Backup => Frame::transformed(0.0, 0.0, 16.0, 1.0),
            Self::DropBadge => Frame::transformed(0.0, 0.0, 0.0, if entering { 0.72 } else { 1.0 }),
            Self::ViewerDetails(side) => {
                let (x, y) = side.outward(width, height);
                Frame::transformed(1.0, x, y, 1.0)
            }
            Self::SpeedMenu => Frame::transformed(0.0, 0.0, 8.0, 1.0),
            _ => Frame::HIDDEN,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Enter,
    Exit,
}

/// One lifecycle event. Measure in DIPs then let the renderer convert for DPI.
/// A new frame is derived from wall-clock elapsed time, not from timer counts.
#[derive(Clone, Copy, Debug)]
pub struct Transition {
    effect: Effect,
    started: Instant,
    phase: Direction,
    extent: (f32, f32),
    from: Option<Frame>,
}
impl Transition {
    pub const fn enter(effect: Effect, now: Instant) -> Self {
        Self {
            effect,
            started: now,
            phase: Direction::Enter,
            extent: (16.0, 16.0),
            from: None,
        }
    }
    pub const fn exit(effect: Effect, now: Instant) -> Self {
        Self {
            phase: Direction::Exit,
            ..Self::enter(effect, now)
        }
    }
    /// Measured popup/preview size for percentage translations, if present.
    pub fn with_extent(mut self, width: f32, height: f32) -> Self {
        self.extent = (extent(width), extent(height));
        self
    }
    /// Continue from what is actually on screen when open/close flips.
    /// Do not call repeatedly on identical UI states.
    pub fn reversed(self, now: Instant, policy: Policy) -> Self {
        Self {
            started: now,
            phase: if self.phase == Direction::Enter {
                Direction::Exit
            } else {
                Direction::Enter
            },
            from: Some(self.sample(now, policy)),
            ..self
        }
    }
    pub fn sample(&self, now: Instant, policy: Policy) -> Frame {
        let (w, h) = self.extent;
        let hidden = self.effect.hidden(self.phase, w, h);
        if policy == Policy::Reduced || self.effect.duration().is_zero() {
            return if self.phase == Direction::Enter {
                Frame::SHOWN
            } else {
                Frame::HIDDEN
            };
        }
        let p = ratio(
            now.saturating_duration_since(self.started),
            self.effect.duration(),
        );
        if p >= 1.0 {
            return if self.phase == Direction::Enter {
                Frame::SHOWN
            } else {
                Frame::HIDDEN
            };
        }
        let (start, end) = if self.phase == Direction::Enter {
            (self.from.unwrap_or(hidden), Frame::SHOWN)
        } else {
            (self.from.unwrap_or(Frame::SHOWN), hidden)
        };
        let curve = self.effect.curve();
        if self.effect == Effect::DropBadge && self.phase == Direction::Enter && self.from.is_none()
        {
            let peak = Frame::transformed(1.0, 0.0, 0.0, 1.08);
            // CSS applies the timing to each keyframe segment, not to the full timeline.
            return if p <= 0.65 {
                start.lerp(peak, curve.sample(p / 0.65))
            } else {
                peak.lerp(end, curve.sample((p - 0.65) / 0.35))
            };
        }
        start.lerp(end, curve.sample(p))
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        policy == Policy::Full
            && now.saturating_duration_since(self.started) < self.effect.duration()
    }
}

#[derive(Clone, Copy, Debug)]
struct Cubic(f32, f32, f32, f32);
const EMPHASIZED: Cubic = Cubic(0.16, 1.0, 0.3, 1.0);
const EASE: Cubic = Cubic(0.25, 0.1, 0.25, 1.0);
const EASE_OUT: Cubic = Cubic(0.0, 0.0, 0.2, 1.0);
const CSS_EASE_OUT: Cubic = Cubic(0.0, 0.0, 0.58, 1.0);
const CSS_EASE_IN_OUT: Cubic = Cubic(0.42, 0.0, 0.58, 1.0);
const EASE_IN_OUT: Cubic = Cubic(0.4, 0.0, 0.2, 1.0);
const PULSE_CURVE: Cubic = Cubic(0.4, 0.0, 0.6, 1.0);
impl Cubic {
    fn sample(self, p: f32) -> f32 {
        if p <= 0.0 {
            return 0.0;
        }
        if p >= 1.0 {
            return 1.0;
        }
        // Solve x(t)=elapsed, then evaluate y(t); evaluating y(elapsed)
        // does not reproduce a CSS cubic-bezier.
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..18 {
            let mid = (lo + hi) * 0.5;
            if bezier(mid, self.0, self.2) < p {
                lo = mid
            } else {
                hi = mid
            }
        }
        bezier((lo + hi) * 0.5, self.1, self.3)
    }
}
fn bezier(t: f32, a: f32, b: f32) -> f32 {
    let s = 1.0 - t;
    3.0 * s * s * t * a + 3.0 * s * t * t * b + t * t * t
}
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
fn extent(x: f32) -> f32 {
    if x.is_finite() {
        x.clamp(0.0, 32_768.0)
    } else {
        0.0
    }
}
fn ratio(a: Duration, b: Duration) -> f32 {
    if b.is_zero() || a >= b {
        1.0
    } else {
        (a.as_secs_f64() / b.as_secs_f64()) as f32
    }
}
fn periodic(elapsed: Duration, millis: u64) -> f32 {
    let period = Duration::from_millis(millis).as_nanos();
    (elapsed.as_nanos() % period) as f32 / period as f32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Property {
    RowHover,
    CardHover,
    Navigation,
    Focus,
    Icon,
    Switch,
    TransferLayout,
    TransferProgress,
    TransferRing,
    ImageSnap,
}
impl Property {
    const fn timing(self) -> (u64, Cubic) {
        match self {
            Self::RowHover => (100, EASE_IN_OUT),
            Self::CardHover => (150, EASE_OUT),
            Self::Navigation => (150, EASE_IN_OUT),
            Self::Focus | Self::Icon | Self::Switch => (200, EASE_IN_OUT),
            Self::TransferLayout => (300, EASE_IN_OUT),
            Self::TransferProgress => (300, EASE_OUT),
            Self::TransferRing => (300, EASE_IN_OUT),
            Self::ImageSnap => (200, EMPHASIZED),
        }
    }
    pub const fn duration(self, policy: Policy) -> Duration {
        Duration::from_millis(match policy {
            Policy::Full => self.timing().0,
            Policy::Reduced => match self {
                Self::Icon | Self::ImageSnap => 0,
                _ => 120,
            },
        })
    }
}
/// Hover colors, thumb/progress positions and resizing can share this small
/// interpolator. Neither it nor Transition owns a timer or lifetime policy.
#[derive(Clone, Copy, Debug)]
pub struct ScalarTransition {
    from: f32,
    to: f32,
    started: Instant,
    property: Property,
}
impl ScalarTransition {
    pub fn new(from: f32, to: f32, property: Property, now: Instant) -> Self {
        let to = if to.is_finite() { to } else { 0.0 };
        Self {
            from: if from.is_finite() { from } else { to },
            to,
            started: now,
            property,
        }
    }
    pub fn sample(&self, now: Instant, policy: Policy) -> f32 {
        let p = ratio(
            now.saturating_duration_since(self.started),
            self.property.duration(policy),
        );
        if p == 1.0 {
            self.to
        } else {
            lerp(self.from, self.to, self.property.timing().1.sample(p))
        }
    }
    pub fn retarget(self, target: f32, now: Instant, policy: Policy) -> Self {
        if target == self.to {
            self
        } else {
            Self::new(self.sample(now, policy), target, self.property, now)
        }
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.from != self.to
            && now.saturating_duration_since(self.started) < self.property.duration(policy)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loop {
    Spin,
    Pulse,
    Ping,
    Indeterminate,
    BackupIndeterminate,
    AudioDisc,
    Equalizer(usize),
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopFrame {
    pub opacity: f32,
    pub scale: f32,
    pub degrees: f32,
    /// X measured in widths of the progress bar, not the whole track.
    pub bar_widths: f32,
    /// Height fraction available for an equalizer column.
    pub height: f32,
}
impl LoopFrame {
    const STILL: Self = Self {
        opacity: 1.0,
        scale: 1.0,
        degrees: 0.0,
        bar_widths: 0.0,
        height: 0.20,
    };
}
impl Loop {
    /// While paused/hidden, do not request another timer tick. To resume an
    /// audio disc from the same phase, retain elapsed time in the owner.
    pub fn needs_frame(self, visible_and_running: bool, policy: Policy) -> bool {
        visible_and_running && policy == Policy::Full
    }
    pub fn sample(self, elapsed: Duration, policy: Policy) -> LoopFrame {
        let mut f = LoopFrame::STILL;
        if policy == Policy::Reduced {
            return f;
        }
        match self {
            Self::Spin => f.degrees = 360.0 * periodic(elapsed, 1_000),
            Self::AudioDisc => f.degrees = 360.0 * periodic(elapsed, 12_000),
            Self::Pulse => {
                let p = periodic(elapsed, 2_000);
                f.opacity = if p < 0.5 {
                    lerp(1.0, 0.5, PULSE_CURVE.sample(p * 2.0))
                } else {
                    lerp(0.5, 1.0, PULSE_CURVE.sample((p - 0.5) * 2.0))
                }
            }
            Self::Ping => {
                let p = periodic(elapsed, 1_000);
                let q = Cubic(0.0, 0.0, 0.2, 1.0).sample((p / 0.75).min(1.0));
                f.opacity = 1.0 - q;
                f.scale = 1.0 + q;
            }
            Self::Indeterminate => {
                let p = periodic(elapsed, 1_400);
                f.bar_widths = if p < 0.5 {
                    lerp(-1.0, 1.0, EASE_IN_OUT.sample(p * 2.0))
                } else {
                    lerp(1.0, 3.0, EASE_IN_OUT.sample((p - 0.5) * 2.0))
                }
            }
            Self::BackupIndeterminate => {
                f.bar_widths = lerp(-1.0, 4.0, CSS_EASE_IN_OUT.sample(periodic(elapsed, 1_400)));
            }
            Self::Equalizer(index) => {
                let i = index.min(8);
                let delay = Duration::from_millis(i as u64 * 100);
                let (low, high) = [
                    (0.15, 0.75),
                    (0.30, 0.95),
                    (0.20, 0.60),
                    (0.40, 0.85),
                    (0.10, 1.00),
                ][i % 5];
                if elapsed < delay {
                    f.height = 1.0;
                    return f;
                }
                let p = periodic(elapsed - delay, 1_600);
                f.height = if p < 0.5 {
                    lerp(low, high, CSS_EASE_IN_OUT.sample(p * 2.0))
                } else {
                    lerp(high, low, CSS_EASE_IN_OUT.sample((p - 0.5) * 2.0))
                };
            }
        }
        f
    }
}

/// CSS filter easing of the old task-switch shield, for reference only. The
/// native app must not animate the reveal of protected content on loss of focus.
pub fn privacy_filter_reference(elapsed: Duration) -> f32 {
    28.0 * CSS_EASE_OUT.sample(ratio(elapsed, Duration::from_millis(150)))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.0002, "{a} != {b}");
    }

    #[test]
    fn keyframes_are_source_aligned() {
        let now = Instant::now();
        let body = Transition::enter(Effect::Content, now);
        assert_eq!(body.sample(now, Policy::Full).offset_y, 8.0);
        let halfway = body.sample(now + ms(175), Policy::Full);
        assert!(halfway.opacity > 0.9 && halfway.opacity < 1.0);
        assert_eq!(body.sample(now + ms(350), Policy::Full), Frame::SHOWN);
        assert!(!body.is_active(now + ms(350), Policy::Full));
        let badge = Transition::enter(Effect::DropBadge, now);
        close(badge.sample(now + ms(117), Policy::Full).scale, 1.08);
        close(badge.sample(now + ms(180), Policy::Full).scale, 1.0);
        let menu = Transition::enter(Effect::Menu(Side::Bottom), now);
        close(menu.sample(now, Policy::Full).offset_y, -8.0);
        let exit = Transition::exit(Effect::Menu(Side::Bottom), now);
        assert_eq!(exit.sample(now + ms(100), Policy::Full), Frame::HIDDEN);
        assert_eq!(exit.sample(now + ms(50), Policy::Full).offset_y, 0.0);
    }

    #[test]
    fn bezier_inverts_elapsed_x_and_is_stable() {
        close(EASE.sample(0.5), 0.8024034);
        close(EMPHASIZED.sample(0.5), 0.9717791);
        close(EASE.sample(0.0), 0.0);
        close(EASE.sample(1.0), 1.0);
        for curve in [
            EASE,
            EMPHASIZED,
            EASE_OUT,
            EASE_IN_OUT,
            CSS_EASE_IN_OUT,
            PULSE_CURVE,
        ] {
            let mut previous = 0.0;
            for i in 1..=100 {
                let x = curve.sample(i as f32 / 100.0);
                assert!(x >= previous && x <= 1.0);
                previous = x;
            }
        }
    }

    #[test]
    fn reversal_and_progress_updates_have_no_visual_jump() {
        let now = Instant::now();
        let changed = now + ms(65);
        let t = Transition::enter(Effect::Dialog, now);
        let reverse = t.reversed(changed, Policy::Full);
        assert_eq!(
            t.sample(changed, Policy::Full),
            reverse.sample(changed, Policy::Full)
        );
        let x = ScalarTransition::new(0.0, 0.6, Property::TransferProgress, now);
        let retarget = x.retarget(0.8, changed, Policy::Full);
        close(
            x.sample(changed, Policy::Full),
            retarget.sample(changed, Policy::Full),
        );
        close(retarget.sample(changed + ms(300), Policy::Full), 0.8);
        assert!(!retarget.is_active(changed + ms(300), Policy::Full));
    }

    #[test]
    fn reduced_motion_snaps_lifecycle_and_stops_loops() {
        let now = Instant::now();
        let policy = Policy::from_client_animations(false);
        assert_eq!(policy, Policy::Reduced);
        let opening = Transition::enter(Effect::Dialog, now);
        let closing = Transition::exit(Effect::Dialog, now);
        assert_eq!(opening.sample(now, policy), Frame::SHOWN);
        assert_eq!(closing.sample(now, policy), Frame::HIDDEN);
        assert!(!opening.is_active(now, policy));
        assert_eq!(Loop::Spin.sample(ms(615), policy), LoopFrame::STILL);
        assert!(!Loop::Spin.needs_frame(true, policy));
        assert!(!Loop::Spin.needs_frame(false, Policy::Full));
        assert_eq!(Property::CardHover.duration(policy), ms(120));
        assert_eq!(Property::ImageSnap.duration(policy), Duration::ZERO);
    }

    #[test]
    fn full_loops_respect_their_actual_source_period_and_progress_reference() {
        close(Loop::Spin.sample(ms(250), Policy::Full).degrees, 90.0);
        close(Loop::Spin.sample(ms(1000), Policy::Full).degrees, 0.0);
        close(
            Loop::AudioDisc.sample(ms(6000), Policy::Full).degrees,
            180.0,
        );
        close(Loop::Pulse.sample(ms(1000), Policy::Full).opacity, 0.5);
        close(
            Loop::Indeterminate.sample(ms(0), Policy::Full).bar_widths,
            -1.0,
        );
        close(
            Loop::Indeterminate.sample(ms(700), Policy::Full).bar_widths,
            1.0,
        );
        close(
            Loop::BackupIndeterminate
                .sample(ms(700), Policy::Full)
                .bar_widths,
            1.5,
        );
        close(
            Loop::Equalizer(1).sample(ms(100), Policy::Full).height,
            0.30,
        );
        close(
            Loop::Equalizer(1).sample(ms(900), Policy::Full).height,
            0.95,
        );
    }

    #[test]
    fn queue_ring_and_boot_progress_keep_distinct_curves() {
        let now = Instant::now();
        let ring = ScalarTransition::new(0.0, 1.0, Property::TransferRing, now);
        let rail = ScalarTransition::new(0.0, 1.0, Property::TransferProgress, now);
        let t = now + ms(75);
        assert!(rail.sample(t, Policy::Full) > ring.sample(t, Policy::Full));
        close(ring.sample(now + ms(300), Policy::Full), 1.0);
    }

    #[test]
    fn percentage_drawers_use_measured_extent_and_static_controls_do_not_tick() {
        let now = Instant::now();
        let details =
            Transition::enter(Effect::ViewerDetails(Side::Right), now).with_extent(288.0, 100.0);
        close(details.sample(now, Policy::Full).offset_x, 288.0);
        assert!(!Transition::enter(Effect::BulkSelection, now).is_active(now, Policy::Full));
        assert!(!Transition::enter(Effect::PrivacyShield, now).is_active(now, Policy::Full));
    }
}
