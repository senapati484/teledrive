//! Opt-in, in-memory Win32 timing aggregates. The caller decides whether to
//! instantiate a collector and where to write the report. No I/O lives here.
use crate::{settings_model::Section, state::Scope};
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

const RECENT_SAMPLES: usize = 256;
const ROUTE_QUARANTINE_CAP: usize = 40; // Above the total number of supported enum-only destinations.
const MAX_TAB_WAIT: Duration = Duration::from_secs(10);
const WHEEL_SPLIT_GAP: Duration = Duration::from_millis(350);
const WHEEL_NO_CHANGE_GRACE: Duration = Duration::from_millis(220);
const WHEEL_WAIT_LIMIT: Duration = Duration::from_secs(3);
const GROUP_NAMES: [&str; 4] = [
    "normal_file_view",
    "normal_settings",
    "maximized_file_view",
    "maximized_settings",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    View(Scope),
    Settings(Section),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WindowKind {
    Normal,
    Maximized,
}

fn group(route: Route, window: WindowKind) -> usize {
    2 * usize::from(window == WindowKind::Maximized)
        + usize::from(matches!(
            route,
            Route::Settings(_) | Route::View(Scope::Settings)
        ))
}

#[derive(Clone, Copy)]
pub(super) struct Paint {
    pub route: Route,
    pub window: WindowKind,
    pub geometry: u64,
    pub offset: i32,
    pub started: Instant,
    pub ended: Instant,
    pub drawn: bool,
    pub visible: bool,
    pub full_destination: bool,
}

impl Paint {
    fn eligible(self) -> bool {
        self.drawn && self.visible && self.full_destination && self.ended >= self.started
    }
}

fn increment(counter: &mut u64) {
    *counter = counter.saturating_add(1);
}

#[derive(Default)]
struct Series {
    samples: VecDeque<Duration>,
    seen: u64,
}

impl Series {
    fn add(&mut self, value: Duration) {
        if self.samples.len() == RECENT_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(value);
        increment(&mut self.seen);
    }

    fn report(&self) -> serde_json::Value {
        let mut sorted: Vec<_> = self.samples.iter().copied().collect();
        sorted.sort_unstable();
        let n = sorted.len();
        let median = (n > 0).then(|| {
            if n % 2 == 0 {
                (to_ms(sorted[n / 2 - 1]) + to_ms(sorted[n / 2])) / 2.0
            } else {
                to_ms(sorted[n / 2])
            }
        });
        serde_json::json!({
            "count": self.seen, "retained": n, "median_ms": median,
            "p95_ms": (n > 0).then(|| to_ms(sorted[(n * 95).div_ceil(100) - 1])),
            "max_ms": sorted.last().copied().map(to_ms)
        })
    }
}

fn to_ms(duration: Duration) -> f64 {
    // Sub-millisecond precision while sharing no raw clock or wall-clock origin.
    (duration.as_secs_f64() * 1_000_000.0).round() / 1_000.0
}

#[derive(Default)]
struct TabGroup {
    accepted: u64,
    superseded: u64,
    expired: u64,
    ambiguous: u64,
    accepted_to_start: Series,
    paint_duration: Series,
    accepted_to_end: Series,
}

impl TabGroup {
    fn report(&self, unfinished: bool) -> serde_json::Value {
        serde_json::json!({
            "accepted": self.accepted, "superseded": self.superseded,
            "expired_without_visible_destination": self.expired,
            "omitted_ambiguous_reentry": self.ambiguous, "unfinished_at_report": u8::from(unfinished),
            "accepted_to_paint_start": self.accepted_to_start.report(),
            "first_wm_paint_wall_time": self.paint_duration.report(),
            "accepted_to_first_visible_end_paint": self.accepted_to_end.report(),
        })
    }
}

#[derive(Clone, Copy)]
struct Tab {
    target: Route,
    window: WindowKind,
    accepted: Instant,
    ambiguous: bool,
}

#[derive(Default)]
struct WheelGroup {
    episodes: u64,
    inputs: u64,
    changed_paints: u64,
    settled: u64,
    interrupted: u64,
    no_visible_motion: u64,
    first_input_to_first_paint: Series,
    changed_end_paint_intervals: Series,
    changed_wm_paint_wall: Series,
    first_input_to_verified_settle: Series,
    last_input_to_verified_settle: Series,
}

impl WheelGroup {
    fn report(&self, unfinished: bool) -> serde_json::Value {
        serde_json::json!({
            "episodes": self.episodes, "wheel_inputs": self.inputs,
            "distinct_changed_paints": self.changed_paints,
            "naturally_settled": self.settled, "interrupted_or_unverified": self.interrupted,
            "without_visible_scroll_change": self.no_visible_motion,
            "unfinished_at_report": u8::from(unfinished),
            "first_input_to_first_changed_end_paint": self.first_input_to_first_paint.report(),
            "changed_end_paint_intervals": self.changed_end_paint_intervals.report(),
            "changed_wm_paint_wall_time": self.changed_wm_paint_wall.report(),
            "first_input_to_verified_settle": self.first_input_to_verified_settle.report(),
            "last_input_to_verified_settle": self.last_input_to_verified_settle.report(),
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct WheelContext {
    route: Route,
    window: WindowKind,
    geometry: u64,
}

struct Wheel {
    context: WheelContext,
    began: Instant,
    last_input: Instant,
    last_drawn_offset: i32,
    last_changed_end: Option<Instant>,
    stopped: Option<(i32, Instant)>,
}

impl Wheel {
    fn group(&self) -> usize {
        group(self.context.route, self.context.window)
    }

    fn settled_at(&self) -> Option<Instant> {
        let changed = self.last_changed_end?;
        let (offset, stopped) = self.stopped?;
        (offset == self.last_drawn_offset && stopped >= self.last_input)
            .then_some(changed.max(stopped))
    }
}

/// No allocation for diagnostics unless the owner opts in. Once enabled, the
/// memory cost is bounded by the enum route set and retained sample windows.
#[derive(Default)]
pub(super) struct FrameDiagnostics {
    tabs: [TabGroup; 4],
    wheels: [WheelGroup; 4],
    pending_tab: Option<Tab>,
    retired_targets: Vec<Route>,
    target_tracking_saturated: bool,
    active_wheel: Option<Wheel>,
}

impl FrameDiagnostics {
    fn quarantine(&mut self, target: Route) {
        if !self.retired_targets.contains(&target) {
            if self.retired_targets.len() < ROUTE_QUARANTINE_CAP {
                self.retired_targets.push(target);
            } else {
                // Do not fabricate a correlation if a future route set grows
                // beyond our ability to remember older unpainted accepts.
                self.target_tracking_saturated = true;
            }
        }
    }

    /// Call only on a true native route action, at the accepted dispatch.
    /// A re-click of the already accepted source is not a presentation change.
    pub(super) fn accepted_tab(
        &mut self,
        source: Route,
        target: Route,
        window: WindowKind,
        at: Instant,
    ) {
        if source == target || self.pending_tab.is_some_and(|t| at < t.accepted) {
            return;
        }
        self.cancel_wheel();
        self.expire_tab(at);
        if let Some(previous) = self.pending_tab.take() {
            increment(&mut self.tabs[group(previous.target, previous.window)].superseded);
            self.quarantine(previous.target);
        }
        increment(&mut self.tabs[group(target, window)].accepted);
        self.pending_tab = Some(Tab {
            target,
            window,
            accepted: at,
            ambiguous: self.target_tracking_saturated || self.retired_targets.contains(&target),
        });
    }

    fn expire_tab(&mut self, now: Instant) {
        if self
            .pending_tab
            .is_some_and(|t| now.saturating_duration_since(t.accepted) > MAX_TAB_WAIT)
            && let Some(old) = self.pending_tab.take()
        {
            increment(&mut self.tabs[group(old.target, old.window)].expired);
            self.quarantine(old.target);
        }
    }

    fn paint_tab(&mut self, paint: Paint) {
        self.expire_tab(paint.ended);
        if !paint.eligible() {
            return;
        }
        self.retired_targets.retain(|route| *route != paint.route);
        let Some(tab) = self.pending_tab else {
            return;
        };
        if paint.route != tab.target || paint.window != tab.window || paint.started < tab.accepted {
            return;
        }
        self.pending_tab = None;
        let out = &mut self.tabs[group(tab.target, tab.window)];
        if tab.ambiguous {
            increment(&mut out.ambiguous);
            return;
        }
        out.accepted_to_start
            .add(paint.started.duration_since(tab.accepted));
        out.paint_duration
            .add(paint.ended.duration_since(paint.started));
        out.accepted_to_end
            .add(paint.ended.duration_since(tab.accepted));
    }

    /// Record input before the actual scrolling action, with the old logical
    /// position. Context and positions are only for local correlation, not JSON.
    pub(super) fn wheel_input(
        &mut self,
        route: Route,
        window: WindowKind,
        geometry: u64,
        offset_before: i32,
        at: Instant,
    ) {
        let context = WheelContext {
            route,
            window,
            geometry,
        };
        self.expire_tab(at);
        if self
            .active_wheel
            .as_ref()
            .is_some_and(|w| at < w.last_input)
        {
            return;
        }
        if self.active_wheel.as_ref().is_some_and(|w| {
            w.context != context || at.saturating_duration_since(w.last_input) > WHEEL_SPLIT_GAP
        }) {
            self.cancel_wheel();
        }
        let out = &mut self.wheels[group(route, window)];
        increment(&mut out.inputs);
        if let Some(active) = &mut self.active_wheel {
            active.last_input = at;
            active.stopped = None;
        } else {
            increment(&mut out.episodes);
            self.active_wheel = Some(Wheel {
                context,
                began: at,
                last_input: at,
                last_drawn_offset: offset_before,
                last_changed_end: None,
                stopped: None,
            });
        }
    }

    /// Optional on a non-wheel navigation/drag/keyboard scroll that would
    /// otherwise mingle unrelated movement into a wheel episode.
    pub(super) fn cancel_wheel(&mut self) {
        if let Some(active) = self.active_wheel.take() {
            increment(&mut self.wheels[active.group()].interrupted);
        }
    }

    fn finish_wheel(&mut self) {
        if self
            .active_wheel
            .as_ref()
            .and_then(Wheel::settled_at)
            .is_none()
        {
            return;
        }
        let active = self
            .active_wheel
            .take()
            .expect("verified wheel episode exists");
        let at = active
            .settled_at()
            .expect("wheel stop and painted destination match");
        let stats = &mut self.wheels[active.group()];
        increment(&mut stats.settled);
        if let Some(first) = at.checked_duration_since(active.began) {
            stats.first_input_to_verified_settle.add(first);
        }
        if let Some(last) = at.checked_duration_since(active.last_input) {
            stats.last_input_to_verified_settle.add(last);
        }
    }

    /// Actual production clock observation. It can stop after the final
    /// rounded pixel has already painted, and must not force another paint.
    pub(super) fn wheel_clock(
        &mut self,
        route: Route,
        window: WindowKind,
        geometry: u64,
        offset: i32,
        moving: bool,
        at: Instant,
    ) {
        let Some(active) = self.active_wheel.as_mut() else {
            return;
        };
        if at < active.last_input {
            return;
        }
        if active.context
            != (WheelContext {
                route,
                window,
                geometry,
            })
        {
            self.cancel_wheel();
            return;
        }
        if moving {
            active.stopped = None;
        } else {
            if active
                .stopped
                .is_none_or(|(stopped_offset, _)| stopped_offset != offset)
            {
                active.stopped = Some((offset, at));
            }
            if active.last_changed_end.is_none()
                && active.last_drawn_offset == offset
                && at.saturating_duration_since(active.last_input) >= WHEEL_NO_CHANGE_GRACE
            {
                increment(&mut self.wheels[active.group()].no_visible_motion);
                self.active_wheel = None;
                return;
            }
        }
        self.finish_wheel();
        if self
            .active_wheel
            .as_ref()
            .is_some_and(|w| at.saturating_duration_since(w.last_input) > WHEEL_WAIT_LIMIT)
        {
            self.cancel_wheel();
        }
    }

    /// After EndPaint, with the native renderer's real coverage and visibility.
    pub(super) fn paint(&mut self, paint: Paint) {
        self.paint_tab(paint);
        let Some(active) = self.active_wheel.as_mut() else {
            return;
        };
        if paint.ended < active.began {
            return;
        }
        if active.context
            != (WheelContext {
                route: paint.route,
                window: paint.window,
                geometry: paint.geometry,
            })
        {
            self.cancel_wheel();
            return;
        }
        if !paint.eligible()
            || paint.started < active.began
            || paint.offset == active.last_drawn_offset
        {
            return;
        }
        if paint.ended.saturating_duration_since(active.last_input) > WHEEL_WAIT_LIMIT {
            self.cancel_wheel();
            return;
        }
        let group = &mut self.wheels[active.group()];
        if let Some(last) = active.last_changed_end {
            let Some(gap) = paint.ended.checked_duration_since(last) else {
                return;
            };
            if gap.is_zero() {
                return;
            }
            group.changed_end_paint_intervals.add(gap);
        } else {
            group
                .first_input_to_first_paint
                .add(paint.ended.duration_since(active.began));
        }
        group
            .changed_wm_paint_wall
            .add(paint.ended.duration_since(paint.started));
        increment(&mut group.changed_paints);
        active.last_changed_end = Some(paint.ended);
        active.last_drawn_offset = paint.offset;
        self.finish_wheel();
    }

    /// Aggregate only: no row/query/profile/user data, route specifics, pointer
    /// coordinates, offsets, identities, serials, or absolute timestamps.
    pub(super) fn report(&self) -> serde_json::Value {
        let groups: serde_json::Map<String,serde_json::Value> = GROUP_NAMES.into_iter().enumerate().map(|(i,name)| {
            (name.to_owned(),serde_json::json!({
                "tabs": self.tabs[i].report(self.pending_tab.is_some_and(|t| group(t.target,t.window) == i)),
                "wheel": self.wheels[i].report(self.active_wheel.as_ref().is_some_and(|w| w.group() == i)),
            }))
        }).collect();
        serde_json::json!({
            "schema": 1, "series_capacity":RECENT_SAMPLES,
            "about": "Opt-in local app timings. EndPaint is completion of native drawing, not compositor presentation, monitor scanout, or FPS. Wall times are elapsed monotonic durations rather than CPU time. Median/p95/max describe retained samples only.",
            "groups":groups,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const DRIVE: Route = Route::View(Scope::Drive);
    const RECENT: Route = Route::View(Scope::Recent);
    const BACKUPS: Route = Route::View(Scope::Backups);
    const ACCOUNT: Route = Route::Settings(Section::Account);
    const NORMAL: WindowKind = WindowKind::Normal;
    const MAX: WindowKind = WindowKind::Maximized;
    fn age(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }
    fn paint(
        t: Instant,
        route: Route,
        window: WindowKind,
        offset: i32,
        started: u64,
        ended: u64,
    ) -> Paint {
        Paint {
            route,
            window,
            offset,
            geometry: 787351,
            started: age(t, started),
            ended: age(t, ended),
            drawn: true,
            visible: true,
            full_destination: true,
        }
    }

    #[test]
    fn tab_wait_equals_prepaint_wait_plus_visible_complete_drawing_wall_time() {
        let now = Instant::now();
        let mut d = FrameDiagnostics::default();
        d.accepted_tab(DRIVE, RECENT, NORMAL, age(now, 8));
        d.paint(paint(now, DRIVE, NORMAL, 0, 9, 10));
        d.paint(Paint {
            visible: false,
            ..paint(now, RECENT, NORMAL, 0, 11, 12)
        });
        d.paint(Paint {
            full_destination: false,
            ..paint(now, RECENT, NORMAL, 0, 13, 14)
        });
        d.paint(paint(now, RECENT, NORMAL, 0, 7, 15));
        d.paint(paint(now, RECENT, MAX, 0, 16, 18));
        assert_eq!(d.tabs[0].accepted_to_end.seen, 0);
        d.paint(paint(now, RECENT, NORMAL, 0, 20, 26));
        let value = d.report();
        let tabs = &value["groups"]["normal_file_view"]["tabs"];
        assert_eq!(tabs["accepted_to_paint_start"]["median_ms"], 12.0);
        assert_eq!(tabs["first_wm_paint_wall_time"]["median_ms"], 6.0);
        assert_eq!(
            tabs["accepted_to_first_visible_end_paint"]["median_ms"],
            18.0
        );
    }

    #[test]
    fn superseded_or_ambiguous_destinations_never_fake_latencies() {
        let now = Instant::now();
        let mut d = FrameDiagnostics::default();
        d.accepted_tab(DRIVE, RECENT, NORMAL, age(now, 1));
        d.accepted_tab(DRIVE, BACKUPS, NORMAL, age(now, 2));
        d.accepted_tab(DRIVE, RECENT, NORMAL, age(now, 3));
        d.paint(paint(now, BACKUPS, NORMAL, 0, 4, 5));
        d.paint(paint(now, RECENT, NORMAL, 0, 6, 7));
        assert_eq!(d.tabs[0].superseded, 2);
        assert_eq!(d.tabs[0].ambiguous, 1);
        assert_eq!(d.tabs[0].accepted_to_end.seen, 0);
        d.accepted_tab(RECENT, ACCOUNT, MAX, age(now, 9));
        d.paint(paint(now, ACCOUNT, MAX, 0, 12, 15));
        assert_eq!(d.tabs[3].accepted_to_end.seen, 1);
    }

    #[test]
    fn wheel_counts_painted_changes_only_and_proves_stop_with_no_extra_draw() {
        let now = Instant::now();
        let mut d = FrameDiagnostics::default();
        d.wheel_input(DRIVE, MAX, 787351, 699437, now);
        d.paint(paint(now, DRIVE, MAX, 699437, 3, 5));
        d.paint(Paint {
            drawn: false,
            ..paint(now, DRIVE, MAX, 699448, 7, 9)
        });
        d.paint(paint(now, DRIVE, MAX, 699450, 10, 13));
        d.wheel_input(DRIVE, MAX, 787351, 699450, age(now, 20));
        d.paint(paint(now, DRIVE, MAX, 699502, 25, 28));
        d.wheel_clock(DRIVE, MAX, 787351, 699530, false, age(now, 34));
        assert_eq!(d.wheels[2].settled, 0);
        d.paint(paint(now, DRIVE, MAX, 699530, 36, 41));
        let value = d.report();
        let q = &value["groups"]["maximized_file_view"]["wheel"];
        assert_eq!(q["distinct_changed_paints"], 3);
        assert_eq!(
            q["first_input_to_first_changed_end_paint"]["median_ms"],
            13.0
        );
        assert_eq!(q["changed_end_paint_intervals"]["median_ms"], 14.0);
        assert_eq!(q["last_input_to_verified_settle"]["median_ms"], 21.0);
        assert_eq!(q["naturally_settled"], 1);
        for private in ["699437", "699450", "699502", "699530", "787351"] {
            assert!(!value.to_string().contains(private));
        }
    }

    #[test]
    fn geometry_changes_are_interrupted_and_series_memory_is_bounded() {
        let now = Instant::now();
        let mut d = FrameDiagnostics::default();
        d.wheel_input(ACCOUNT, NORMAL, 1, 0, now);
        d.paint(Paint {
            geometry: 2,
            ..paint(now, ACCOUNT, NORMAL, 40, 1, 3)
        });
        assert_eq!(d.wheels[1].interrupted, 1);
        assert_eq!(d.wheels[1].changed_paints, 0);
        for ms in 0..1000 {
            d.tabs[0].accepted_to_end.add(Duration::from_millis(ms));
        }
        let bounded = d.tabs[0].accepted_to_end.report();
        assert_eq!(bounded["count"], 1000);
        assert_eq!(bounded["retained"], 256);
        assert_eq!(bounded["median_ms"], 871.5);
        assert_eq!(bounded["max_ms"], 999.0);
    }
}
