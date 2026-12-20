//! Opt-in maximized Settings scrolling in the packaged native HWND.
//! Endpoint-only pixel evidence is outside the timed wheel/paint intervals.
use super::*;
use crate::{
    settings_model::Section,
    settings_panel::{
        BackupCompletedRun, BackupCompletion, BackupPanelStatus, BackupSourceStatus, SettingsHit,
    },
};

const ENABLE: &str = "RE_TELEDRIVE_SETTINGS_SCROLL_SYNTHETIC";
const COLD: &str = "RE_TELEDRIVE_SETTINGS_COLD_SYNTHETIC";
pub(super) const SOURCE_ROWS: usize = 5;
const PACE: Duration = Duration::from_millis(48);
const QUIET: Duration = Duration::from_millis(115);
const TIMEOUT: Duration = Duration::from_secs(5);
const WARM_TIMEOUT: Duration = Duration::from_secs(6);
const MAX_PAINTS: usize = 512;

pub(super) fn fixture_enabled() -> bool {
    std::env::var_os(ENABLE).is_some_and(|v| v == "1")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CacheScenario {
    Reference,
    Warm,
    Cold,
}

impl CacheScenario {
    fn select(enabled: bool, cold: bool) -> Result<Self, String> {
        match (enabled, cold) {
            (false, false) => Ok(Self::Reference),
            (true, false) => Ok(Self::Warm),
            (true, true) => Ok(Self::Cold),
            (false, true) => Err("The Settings reference and idle-prime-disabled cold conditions cannot be combined.".into()),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Reference => "reference",
            Self::Warm => "warm",
            Self::Cold => "cold",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CacheCounts {
    idle_steps: u64,
    idle_max_step_us: u64,
    paints: u64,
}

impl CacheCounts {
    fn read(s: &State) -> Self {
        Self {
            idle_steps: s.settings_scroll_warm_steps(),
            idle_max_step_us: s.settings_scroll_warm_max_step_us(),
            paints: s.settings_scroll_cached_paints(),
        }
    }
}
/// Relative display labels only: never passed to the real Backup adapter,
/// never created on disk, and no commands, output, or enrollment capability.
pub(super) fn synthetic_backup_panel() -> BackupPanelStatus {
    // Keep the fictional "less than a minute" row stable during each
    // short run, including runs that straddle an actual wall-clock minute.
    static COMPLETED_AT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    let completed_unix_ms = *COMPLETED_AT.get_or_init(|| {
        let elapsed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
    });
    BackupPanelStatus {
        sources: (1..=SOURCE_ROWS)
            .map(|i| BackupSourceStatus {
                id: i as u64,
                path: PathBuf::from(format!("Synthetic display row {i:02}")),
            })
            .collect(),
        last_run: Some(BackupCompletedRun {
            status: BackupCompletion::Partial,
            copied: 27,
            skipped: 13,
            failed: 2,
            missing_roots: 1,
            completed_unix_ms,
            warning: Some("Example run only. Two fictional entries were unavailable in this native rendering fixture; the other rows remain visible for scroll and clipping verification. No sources or destination were opened or written.".into()),
        }),
        ..BackupPanelStatus::default()
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Paint {
    pub offset: i32,
    pub viewport: Rect,
    pub dirty: Rect,
    pub drawn: bool,
    pub started: Instant,
    pub ended: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Start,
    Maximizing,
    Opening,
    Backup,
    Forward,
    Reverse,
    Dense,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pattern {
    Forward,
    Reverse,
    Dense,
}
impl Pattern {
    fn key(self) -> &'static str {
        match self {
            Self::Forward => "paced_down",
            Self::Reverse => "paced_up",
            Self::Dense => "dense_partial_down",
        }
    }

    fn units(self) -> i16 {
        match self {
            Self::Forward => -120,
            Self::Reverse => 120,
            Self::Dense => -30,
        }
    }

    fn increasing(self) -> bool {
        self != Self::Reverse
    }
}

#[derive(Clone, Copy, Debug)]
struct Geometry {
    client: Rect,
    viewport: Rect,
    outer: Rect,
    work: Rect,
    dpi: u32,
    full_height: i32,
    max: i32,
    scroll_lines: u32,
    per_notch: i32,
    count: u8,
    travel: i32,
    wheel_point: LPARAM,
    serial: u64,
}

#[derive(Default)]
pub(super) struct SettingsScrollPerfSmoke {
    phase: Phase,
    phase_at: Option<Instant>,
    initial_geometry: u64,
    initially_zoomed: bool,
    initial_paint: Option<Paint>,
    scenario: Option<CacheScenario>,
    cache_counts: CacheCounts,
    geometry: Option<Geometry>,
    active: Option<Burst>,
    completed: Vec<Burst>,
    baseline: Option<Witness>,
}

#[derive(Debug)]
struct Burst {
    pattern: Pattern,
    from: i32,
    goal: i32,
    expected: u8,
    entered: Instant,
    warm_wait_since: Option<Instant>,
    warm_wait: Option<Duration>,
    cache_at_post: Option<CacheCounts>,
    cache_at_stop: Option<CacheCounts>,
    cached_through_first_paint: Option<u64>,
    cache_ready_before_first_post: bool,
    posted: u8,
    received: u8,
    first_post: Option<Instant>,
    last_post: Option<Instant>,
    first_received: Option<Instant>,
    last_received: Option<Instant>,
    offsets: Vec<i32>,
    post_gaps: Vec<Duration>,
    posted_at: Vec<Instant>,
    post_to_dispatch: Vec<Duration>,
    receive_gaps: Vec<Duration>,
    gaps: Vec<Duration>,
    paint_walls: Vec<Duration>,
    last_changed: Option<Instant>,
    first_changed: Option<Instant>,
    landed: Option<Instant>,
    stopped: Option<Instant>,
    changes_without_input: usize,
    received_at_last_change: u8,
    unchanged_paints: usize,
    quiet_paints: usize,
    endpoint_checked: bool,
}

impl Burst {
    fn new(pattern: Pattern, g: Geometry, now: Instant) -> Self {
        let (from, goal) = if pattern.increasing() {
            (0, g.travel)
        } else {
            (g.travel, 0)
        };
        Self {
            pattern,
            from,
            goal,
            expected: if pattern == Pattern::Dense {
                4 * g.count
            } else {
                g.count
            },
            entered: now,
            warm_wait_since: None,
            warm_wait: None,
            cache_at_post: None,
            cache_at_stop: None,
            cached_through_first_paint: None,
            cache_ready_before_first_post: false,
            posted: 0,
            received: 0,
            first_post: None,
            last_post: None,
            first_received: None,
            last_received: None,
            offsets: Vec::with_capacity(128),
            post_gaps: Vec::with_capacity(48),
            posted_at: Vec::with_capacity(48),
            post_to_dispatch: Vec::with_capacity(48),
            receive_gaps: Vec::with_capacity(48),
            gaps: Vec::with_capacity(128),
            paint_walls: Vec::with_capacity(128),
            last_changed: None,
            first_changed: None,
            landed: None,
            stopped: None,
            changes_without_input: 0,
            received_at_last_change: 0,
            unchanged_paints: 0,
            quiet_paints: 0,
            endpoint_checked: false,
        }
    }

    fn last_offset(&self) -> i32 {
        self.offsets.last().copied().unwrap_or(self.from)
    }

    /// True only after actual preparation is proven, never on a prediction
    /// that the next WM_PAINT will build or finish the scroll raster bank.
    fn arm_cache(
        &mut self,
        scenario: CacheScenario,
        ready: bool,
        counts: CacheCounts,
        now: Instant,
    ) -> Result<bool, String> {
        if self.cache_at_post.is_some() {
            return Ok(true);
        }
        match scenario {
            CacheScenario::Warm => {
                let wait = *self.warm_wait_since.get_or_insert(now);
                if !ready {
                    return Ok(false);
                }
                if counts.idle_steps == 0 {
                    return Err("The Settings warm bank reported ready without doing any native idle prime steps.".into());
                }
                self.warm_wait = Some(now.saturating_duration_since(wait));
            }
            CacheScenario::Reference | CacheScenario::Cold => {
                if ready || counts != CacheCounts::default() {
                    return Err(format!(
                        "Settings {} unexpectedly primed or used its native scroll cache before the first wheel packet: ready={ready}, counts={counts:?}.",
                        scenario.key()
                    ));
                }
            }
        }
        self.cache_ready_before_first_post = ready;
        self.cache_at_post = Some(counts);
        Ok(true)
    }

    fn check_timed_cache(
        &self,
        scenario: CacheScenario,
        counts: CacheCounts,
    ) -> Result<(), String> {
        let Some(before) = self.cache_at_post else {
            return Ok(());
        };
        if counts.idle_steps != before.idle_steps
            || counts.idle_max_step_us != before.idle_max_step_us
            || counts.paints < before.paints
            || (scenario != CacheScenario::Warm && counts != CacheCounts::default())
        {
            return Err(format!(
                "Settings {} {} changed its idle prime counters during real timed wheel motion, or used a cache in an unprimed control: pre-input={before:?}, current={counts:?}.",
                scenario.key(),
                self.pattern.key()
            ));
        }
        Ok(())
    }

    fn finish_cache(&mut self, scenario: CacheScenario, counts: CacheCounts) -> Result<(), String> {
        self.check_timed_cache(scenario, counts)?;
        let before = self
            .cache_at_post
            .ok_or("Settings cache evidence was not armed before native input.")?;
        if scenario == CacheScenario::Warm && counts.paints <= before.paints {
            return Err(format!(
                "Settings {} never actually painted scrolling content from its primed raster bank.",
                self.pattern.key()
            ));
        }
        self.cache_at_stop = Some(counts);
        Ok(())
    }

    fn may_post_paced(&self, now: Instant) -> bool {
        self.posted == self.received
            && self.posted < self.expected
            && self
                .last_post
                .is_none_or(|t| now.saturating_duration_since(t) >= PACE)
    }

    fn note_post(&mut self, at: Instant) {
        if let Some(last) = self.last_post {
            self.post_gaps.push(at.saturating_duration_since(last));
        }
        self.first_post.get_or_insert(at);
        self.last_post = Some(at);
        self.posted_at.push(at);
        self.posted += 1;
    }

    fn note_delivery(
        &mut self,
        w: WPARAM,
        l: LPARAM,
        at: Instant,
        g: Geometry,
    ) -> Result<(), String> {
        let delta = ((w >> 16) as u16) as i16;
        if self.received >= self.posted
            || delta != self.pattern.units()
            || w & 0xffff != 0
            || l != g.wheel_point
            || self.last_received.is_some_and(|previous| at < previous)
        {
            return Err(format!(
                "Unexpected actual WM_MOUSEWHEEL for {}: signed delta={delta}, key mask=0x{:04x}, posted={}, received={}.",
                self.pattern.key(),
                w & 0xffff,
                self.posted,
                self.received
            ));
        }
        let queued_at = self
            .posted_at
            .get(usize::from(self.received))
            .copied()
            .ok_or("A native Settings wheel dispatch has no matching posted packet.")?;
        let latency = at
            .checked_duration_since(queued_at)
            .ok_or("Settings WM_MOUSEWHEEL entered before its own packet was posted.")?;
        self.post_to_dispatch.push(latency);
        if let Some(last) = self.last_received {
            self.receive_gaps.push(at - last);
        }
        self.first_received.get_or_insert(at);
        self.last_received = Some(at);
        self.received += 1;
        Ok(())
    }

    fn record(&mut self, paint: Paint, g: Geometry) -> Result<(), String> {
        let Some(input) = self.first_received else {
            return Ok(());
        };
        let changed = paint.offset != self.last_offset();
        let full_body =
            paint.drawn && paint.viewport == g.viewport && encloses(paint.dirty, g.viewport);
        if self.stopped.is_some() {
            if changed {
                return Err(
                    "Settings changed its painted offset after native motion became idle.".into(),
                );
            }
            self.quiet_paints += usize::from(full_body);
            return Ok(());
        }
        if !changed {
            self.unchanged_paints += usize::from(full_body);
            return Ok(());
        }
        let in_order = if self.pattern.increasing() {
            paint.offset > self.last_offset() && paint.offset <= self.goal
        } else {
            paint.offset < self.last_offset() && paint.offset >= self.goal
        };
        if !full_body || !in_order || paint.started < input || paint.ended < paint.started {
            return Err(format!(
                "Settings {} did not present its actual unclipped scroll advance: old={}, new={}, goal={}, shown={}, viewport={:?}, dirty={:?}.",
                self.pattern.key(),
                self.last_offset(),
                paint.offset,
                self.goal,
                paint.drawn,
                paint.viewport,
                paint.dirty,
            ));
        }
        if self.offsets.len() >= MAX_PAINTS {
            return Err("Settings scroll paint sample cap reached.".into());
        }
        if let Some(last) = self.last_changed {
            let gap = paint
                .ended
                .checked_duration_since(last)
                .filter(|t| !t.is_zero())
                .ok_or("Settings changed EndPaint timestamps did not increase.")?;
            self.gaps.push(gap);
        }
        if self.first_changed.is_none() && paint.offset == self.goal {
            return Err(format!(
                "Settings {} snapped to its endpoint before showing an intermediate frame.",
                self.pattern.key()
            ));
        }
        self.first_changed.get_or_insert(paint.ended);
        self.last_changed = Some(paint.ended);
        self.offsets.push(paint.offset);
        self.paint_walls.push(paint.ended - paint.started);
        if self.received_at_last_change == self.received {
            self.changes_without_input += 1;
        }
        self.received_at_last_change = self.received;
        if paint.offset == self.goal && self.received == self.expected {
            self.landed = Some(paint.ended);
        }
        Ok(())
    }

    fn ready_to_observe_stop(&self) -> bool {
        self.received == self.expected && self.landed.is_some()
    }

    fn observe_stop(
        &mut self,
        active: bool,
        sampled: i32,
        target: i32,
        now: Instant,
    ) -> Result<bool, String> {
        if !self.ready_to_observe_stop() {
            return Ok(false);
        }
        if let Some(stopped) = self.stopped {
            if active || sampled != self.goal || target != self.goal {
                return Err(
                    "Settings resumed motion or moved its endpoint during the quiet verification."
                        .into(),
                );
            }
            return Ok(now.saturating_duration_since(stopped) >= QUIET);
        }
        if active {
            return Ok(false);
        }
        if sampled != self.goal || target != self.goal || self.last_offset() != self.goal {
            return Err(format!(
                "Settings stopped without a matching actual endpoint: sampled={sampled}, target={target}, painted={}, goal={}.",
                self.last_offset(),
                self.goal
            ));
        }
        if self.offsets.len() < 4
            || self.post_to_dispatch.len() != usize::from(self.expected)
            || self.changes_without_input < 2
            || self.gaps.len() + 1 != self.offsets.len()
        {
            return Err(format!(
                "Settings {} did not exercise sustained native scrolling: {} changed paints, {} changes after an unchanged input count.",
                self.pattern.key(),
                self.offsets.len(),
                self.changes_without_input
            ));
        }
        if self.pattern == Pattern::Dense
            && self
                .first_changed
                .zip(self.last_received)
                .is_none_or(|(drawn, input)| drawn <= input)
        {
            return Err(
                "Settings dense packets were not all handled before the first changed paint."
                    .into(),
            );
        }
        self.stopped = Some(now);
        Ok(false)
    }

    fn report(&self) -> serde_json::Value {
        let duration = |from: Option<Instant>, to: Option<Instant>| {
            from.zip(to)
                .and_then(|(a, b)| b.checked_duration_since(a))
                .map(ms)
        };
        let counters = self.cache_at_post.zip(self.cache_at_stop);
        serde_json::json!({
            "cache_ready_before_first_post": self.cache_ready_before_first_post,
            "idle_warm_wait_ms": self.warm_wait.map(ms),
            "phase_to_first_post_ms": duration(Some(self.entered), self.first_post),
            "idle_warm_steps_during_motion": counters.map(|(a,b)| b.idle_steps - a.idle_steps),
            "cached_motion_paints_during_burst": counters.map(|(a,b)| b.paints - a.paints),
            "cached_motion_paints_through_first_changed_end_paint": self.cached_through_first_paint,
            "input_pattern": self.pattern.key(), "signed_wheel_delta": self.pattern.units(),
            "low_word_mouse_key_mask": 0, "posted_messages": self.posted, "received_messages": self.received,
            "start_offset_px": self.from, "first_changed_offset_px": self.offsets.first(),
            "end_offset_px": self.last_offset(), "expected_end_offset_px": self.goal,
            "changed_paints": self.offsets.len(), "changes_without_new_input": self.changes_without_input,
            "unchanged_full_viewport_paints_before_stop": self.unchanged_paints,
            "unchanged_full_viewport_paints_during_quiet": self.quiet_paints,
            "first_post_to_first_delivery_ms": duration(self.first_post, self.first_received),
            "first_post_to_first_changed_end_paint_ms": duration(self.first_post, self.first_changed),
            "first_delivery_to_first_changed_end_paint_ms": duration(self.first_received, self.first_changed),
            "last_delivery_to_endpoint_end_paint_ms": duration(self.last_received, self.landed),
            "last_delivery_to_native_stop_ms": duration(self.last_received, self.stopped),
            "end_paint_to_native_stop_ms": duration(self.landed, self.stopped),
            "post_span_ms": duration(self.first_post, self.last_post),
            "delivery_span_ms": duration(self.first_received, self.last_received),
            "post_intervals": stats(&self.post_gaps), "delivery_intervals": stats(&self.receive_gaps),
            "post_to_dispatch": stats(&self.post_to_dispatch),
            "end_paint_intervals": stats(&self.gaps), "wm_paint_to_end_paint": stats(&self.paint_walls),
            "native_clock_stopped": self.stopped.is_some(), "untimed_endpoint_pixels_verified": self.endpoint_checked,
        })
    }
}

impl SettingsScrollPerfSmoke {
    pub(super) fn measuring(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|burst| burst.posted != 0 && burst.stopped.is_none())
    }

    pub(super) fn phase(&self) -> String {
        self.active.as_ref().map_or_else(
            || format!("{:?}", self.phase),
            |b| {
                format!(
                    "{} (scenario={:?}, idle prime steps={}, awaiting readiness={}, posted={}, received={}, offset={}, target={}, paints={})",
                    b.pattern.key(),
                    self.scenario,
                    self.cache_counts.idle_steps,
                    b.cache_at_post.is_none(),
                    b.posted,
                    b.received,
                    b.last_offset(),
                    b.goal,
                    b.offsets.len()
                )
            },
        )
    }

    pub(super) fn report(&self, hz: Option<u32>) -> serde_json::Value {
        let Some(g) = self.geometry else {
            return serde_json::Value::Null;
        };
        serde_json::json!({
            "kind": "Maximized native Settings Backup pane, fictional read-only displayed rows. Real posted WM_MOUSEWHEEL packets, not physical Precision Touchpad input. Timestamped WM_PAINT/EndPaint, not DWM or scanout FPS. Pixel reads only outside timed motion.",
            "verified": self.phase == Phase::Done && self.completed.len() == 3,
            "cache_scenario": self.scenario.map(CacheScenario::key),
            "idle_warm_steps": self.cache_counts.idle_steps,
            "idle_max_step_us": self.cache_counts.idle_max_step_us,
            "cached_motion_paints": self.cache_counts.paints,
            "cache_timing_note": "Warm readiness is verified before posting. Idle work and its maximum wall step are reported separately from scroll latency. Cold leaves scroll caching enabled but opts out of idle priming; reference disables the scroll cache.",
            "fixture_display_rows": SOURCE_ROWS, "maximized": true, "dpi": g.dpi,
            "client_width_px": g.client.w, "client_height_px": g.client.h,
            "outer_width_px": g.outer.w, "outer_height_px": g.outer.h,
            "monitor_work_width_px": g.work.w, "monitor_work_height_px": g.work.h,
            "viewport_width_px": g.viewport.w, "viewport_height_px": g.viewport.h,
            "natural_body_height_px": g.full_height, "max_scroll_px": g.max,
            "system_wheel_scroll_lines": g.scroll_lines,
            "system_wheel_mode": if g.scroll_lines == u32::MAX {"page"} else {"lines"},
            "wheel_pixels_per_120_units": g.per_notch,
            "paced_min_post_gap_ms": ms(PACE), "native_quiet_window_ms": ms(QUIET),
            "reported_output_refresh_hz": hz,
            "directions": self.completed.iter().map(Burst::report).collect::<Vec<_>>(),
        })
    }
}

fn ms(d: Duration) -> f64 {
    (d.as_secs_f64() * 1_000_000.0).round() / 1000.0
}

fn stats(values: &[Duration]) -> serde_json::Value {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let median = (n > 0).then(|| {
        if n % 2 == 0 {
            (ms(sorted[n / 2 - 1]) + ms(sorted[n / 2])) * 0.5
        } else {
            ms(sorted[n / 2])
        }
    });
    serde_json::json!({
        "count": n, "median_ms": median,
        "p95_ms": (n > 0).then(|| ms(sorted[(n * 95).div_ceil(100) - 1])),
        "max_ms": sorted.last().copied().map(ms),
    })
}

fn encloses(outer: Rect, inner: Rect) -> bool {
    inner.w > 0
        && inner.h > 0
        && outer.x <= inner.x
        && outer.y <= inner.y
        && outer.right() >= inner.right()
        && outer.bottom() >= inner.bottom()
}

fn pack(x: i32, y: i32) -> Result<LPARAM, String> {
    let x =
        i16::try_from(x).map_err(|_| "Settings fixture x is outside signed Win32 coordinates.")?;
    let y =
        i16::try_from(y).map_err(|_| "Settings fixture y is outside signed Win32 coordinates.")?;
    Ok((x as u16 as isize) | ((y as u16 as isize) << 16))
}

unsafe fn click(h: HWND, r: Rect) -> Result<(), String> {
    if r.w <= 0 || r.h <= 0 {
        return Err("The real Settings click target has no area.".into());
    }
    let l = pack(r.x + r.w / 2, r.y + r.h / 2)?;
    if PostMessageW(h, WM_LBUTTONDOWN, 1, l) == 0 || PostMessageW(h, WM_LBUTTONUP, 0, l) == 0 {
        return Err("Could not queue the real Settings click pair.".into());
    }
    Ok(())
}

/// Ordinary +/-120 input, enough real room for paced samples, no end clamp.
fn plan(max: i32, viewport: i32, per_notch: i32) -> Option<(u8, i32)> {
    if max <= 0 || viewport <= 0 || per_notch <= 0 {
        return None;
    }
    let available = ((max - 1) / per_notch).min(12);
    let near_three_quarters =
        (i64::from(max) * 3 / 4 + i64::from(per_notch) / 2) / i64::from(per_notch);
    let count = (near_three_quarters.clamp(2, 12) as i32).min(available);
    let travel = count.checked_mul(per_notch)?;
    (count >= 2 && travel >= viewport / 6 && travel < max).then_some((count as u8, travel))
}

unsafe fn geometry(h: HWND, s: &State, initial: Paint) -> Result<Geometry, String> {
    let layout = s.settings_layout(h);
    let content = layout
        .motion_content()
        .ok_or("Backup has no actual Settings flow box.")?;
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST);
    let mut outer = RECT::default();
    if IsZoomed(h) == 0
        || monitor.is_null()
        || GetMonitorInfoW(monitor, &mut info) == 0
        || GetWindowRect(h, &mut outer) == 0
    {
        return Err(
            "Could not confirm the real maximized Settings window and output work area.".into(),
        );
    }
    let outer = Rect::from_win(outer);
    let work = Rect::from_win(info.rcWork);
    let margin = paint::px(layout.dpi, 80);
    let full_width = layout.client.w >= work.w.saturating_sub(margin)
        && outer.w.abs_diff(work.w) <= margin as u32;
    let full_height = layout.client.h >= work.h.saturating_sub(margin)
        && outer.h.abs_diff(work.h) <= margin as u32;
    if !full_width
        || !full_height
        || layout.compact
        || layout.scroll != 0
        || initial.offset != 0
        || initial.viewport != layout.viewport
        || layout.scrollbar().is_none()
        || content.h < (SOURCE_ROWS as i32).saturating_mul(paint::px(layout.dpi, 44))
    {
        return Err(format!(
            "Backup fixture is not a full-width/full-height maximized scroller with {} displayed rows: client={:?}, outer={outer:?}, work={work:?}, viewport={:?}, content={content:?}, max={}.",
            SOURCE_ROWS, layout.client, layout.viewport, layout.max_scroll
        ));
    }
    let mut lines = 0u32;
    if SystemParametersInfoW(
        SPI_GETWHEELSCROLLLINES,
        0,
        (&mut lines as *mut u32).cast(),
        0,
    ) == 0
    {
        return Err("Could not read the actual Windows wheel configuration.".into());
    }
    let per_notch = if lines == u32::MAX {
        layout.viewport.h
    } else {
        paint::px(layout.dpi, 48).saturating_mul(lines.min(20) as i32)
    };
    let (count, travel) = plan(layout.max_scroll, layout.viewport.h, per_notch)
        .ok_or_else(|| format!("Backup fixture cannot fit enough ordinary wheel steps with current settings: lines={lines}, per-notch={per_notch}, viewport={}, max={}.", layout.viewport.h, layout.max_scroll))?;
    let mut pointer = POINT {
        x: layout.viewport.x + layout.viewport.w / 2,
        y: layout.viewport.y + layout.viewport.h / 2,
    };
    if ClientToScreen(h, &mut pointer) == 0 {
        return Err(
            "Could not locate the actual Backup wheel target in screen coordinates.".into(),
        );
    }
    Ok(Geometry {
        client: layout.client,
        viewport: layout.viewport,
        outer,
        work,
        dpi: layout.dpi,
        full_height: content.h,
        max: layout.max_scroll,
        scroll_lines: lines,
        per_notch,
        count,
        travel,
        wheel_point: pack(pointer.x, pointer.y)?,
        serial: s.geometry_seq,
    })
}

struct Witness {
    fixed: Vec<u32>,
    body: Vec<u32>,
}

/// Only called before first posting or after a naturally quiescent burst.
/// Native client pixels, not screenshots of anything outside the window.
unsafe fn witness(h: HWND, g: Geometry) -> Result<Witness, String> {
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not verify untimed presented Settings pixels.".into());
    }
    let p = |n| paint::px(g.dpi, n);
    let mut fixed = Vec::with_capacity(96);
    for y in (15..49).step_by(5) {
        for x in (77..220).step_by(7) {
            fixed.push(GetPixel(dc, p(x), p(y)));
        }
    }
    let mut body = Vec::with_capacity(1500);
    let x0 = g.viewport.x + p(24);
    let y0 = g.viewport.y + p(14);
    let xr = g.viewport.right().min(x0 + p(468));
    let yb = g.viewport.bottom().min(y0 + p(218));
    for y in (y0..yb).step_by(p(7).max(1) as usize) {
        for x in (x0..xr).step_by(p(9).max(1) as usize) {
            body.push(GetPixel(dc, x, y));
        }
    }
    ReleaseDC(h, dc);
    if fixed.contains(&u32::MAX)
        || body.contains(&u32::MAX)
        || fixed
            .first()
            .is_none_or(|first| fixed.iter().all(|p| p == first))
        || body
            .first()
            .is_none_or(|first| body.iter().all(|p| p == first))
    {
        return Err(
            "Untimed Settings header/body were blank or the live pixels could not be read.".into(),
        );
    }
    Ok(Witness { fixed, body })
}

unsafe fn post(h: HWND, burst: &mut Burst, g: Geometry) -> Result<(), String> {
    let signed = burst.pattern.units() as u16 as usize;
    let at = Instant::now();
    if PostMessageW(h, WM_MOUSEWHEEL, signed << 16, g.wheel_point) == 0 {
        return Err("Could not queue the real Settings wheel packet.".into());
    }
    burst.note_post(at);
    Ok(())
}

pub(super) fn record_wheel(
    s: &mut State,
    w: WPARAM,
    l: LPARAM,
    received: Instant,
) -> Result<(), String> {
    let counts = CacheCounts::read(s);
    let perf = &mut s.smoke_settings_scroll_perf;
    if let (Some(b), Some(g), Some(scenario)) = (perf.active.as_mut(), perf.geometry, perf.scenario)
    {
        b.check_timed_cache(scenario, counts)?;
        b.note_delivery(w, l, received, g)?;
    }
    Ok(())
}

pub(super) fn record_paint(s: &mut State, paint: Paint) -> Result<(), String> {
    if s.ctl.snapshot().scope != Scope::Settings || s.settings.active != Section::Backup {
        return Ok(());
    }
    if s.smoke_settings_scroll_perf.phase == Phase::Backup {
        if paint.drawn
            && paint.offset == 0
            && encloses(paint.dirty, paint.viewport)
            && s.settings_body_frame().is_none()
        {
            s.smoke_settings_scroll_perf.initial_paint = Some(paint);
        }
    } else {
        let counts = CacheCounts::read(s);
        let perf = &mut s.smoke_settings_scroll_perf;
        if let (Some(b), Some(g), Some(scenario)) =
            (perf.active.as_mut(), perf.geometry, perf.scenario)
        {
            if b.stopped.is_none() && b.posted != 0 {
                b.check_timed_cache(scenario, counts)?;
            }
            let already_changed = b.first_changed.is_some();
            b.record(paint, g)?;
            if !already_changed && b.first_changed.is_some() {
                b.cached_through_first_paint =
                    b.cache_at_post.map(|before| counts.paints - before.paints);
            }
        }
    }
    Ok(())
}

pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    if !s.smoke || !fixture_enabled() || s.ctl.snapshot().mode != crate::state::Mode::Offline {
        return Err(
            "Settings scroll verification requires its explicit offline smoke opt-in.".into(),
        );
    }
    let now = Instant::now();
    let phase = s.smoke_settings_scroll_perf.phase;
    if phase == Phase::Done {
        return Ok(true);
    }
    let counts = CacheCounts::read(s);
    let perf = &mut s.smoke_settings_scroll_perf;
    perf.cache_counts = counts;
    let timed_out = if let Some(burst) = perf.active.as_ref() {
        if let Some(first_post) = burst.first_post {
            now.saturating_duration_since(first_post) > TIMEOUT
        } else {
            let wait = burst.warm_wait_since.unwrap_or(burst.entered);
            let limit = if perf.scenario == Some(CacheScenario::Warm) {
                WARM_TIMEOUT
            } else {
                TIMEOUT
            };
            now.saturating_duration_since(wait) > limit
        }
    } else {
        perf.phase_at
            .is_some_and(|at| now.saturating_duration_since(at) > TIMEOUT)
    };
    if timed_out {
        return Err(format!(
            "Timed out in native Settings scroll verification: {}.",
            perf.phase()
        ));
    }
    match phase {
        Phase::Start
            if s.ctl.snapshot().ready
                && s.ctl.snapshot().catalog_loaded
                && !s.ctl.has_pending() =>
        {
            if s.motion_policy() != crate::motion::Policy::Full {
                return Err("Settings scrolling cadence fixture requires its explicit full-motion test policy.".into());
            }
            let cold = std::env::var_os(COLD).is_some_and(|v| v == "1");
            s.smoke_settings_scroll_perf.scenario =
                Some(CacheScenario::select(s.scroll_caches_enabled, cold)?);
            s.smoke_settings_scroll_perf.initial_geometry = s.geometry_seq;
            s.smoke_settings_scroll_perf.initially_zoomed = IsZoomed(h) != 0;
            if !s.smoke_settings_scroll_perf.initially_zoomed
                && PostMessageW(h, WM_SYSCOMMAND, SC_MAXIMIZE as usize, 0) == 0
            {
                return Err("Could not request real Settings fixture maximization.".into());
            }
            s.smoke_settings_scroll_perf.phase = Phase::Maximizing;
            s.smoke_settings_scroll_perf.phase_at = Some(now);
        }
        Phase::Maximizing
            if IsZoomed(h) != 0
                && (s.smoke_settings_scroll_perf.initially_zoomed
                    || s.geometry_seq > s.smoke_settings_scroll_perf.initial_geometry) =>
        {
            let r = s
                .layout(h)
                .hover_rect(Hit::Settings)
                .ok_or("The maximized Drive has no Settings gear.")?;
            click(h, r)?;
            s.smoke_settings_scroll_perf.phase = Phase::Opening;
            s.smoke_settings_scroll_perf.phase_at = Some(now);
        }
        Phase::Opening
            if s.ctl.snapshot().scope == Scope::Settings && s.settings_body_frame().is_none() =>
        {
            let l = s.settings_layout(h);
            let target = l
                .targets()
                .iter()
                .find(|t| t.hit == SettingsHit::Navigate(Section::Backup))
                .ok_or("The Settings sidebar has no real Backup tab.")?;
            click(h, target.rect)?;
            s.smoke_settings_scroll_perf.phase = Phase::Backup;
            s.smoke_settings_scroll_perf.phase_at = Some(now);
        }
        Phase::Backup if s.smoke_settings_scroll_perf.initial_paint.is_some() => {
            let g = geometry(h, s, s.smoke_settings_scroll_perf.initial_paint.unwrap())?;
            let baseline = witness(h, g)?;
            s.smoke_settings_scroll_perf.geometry = Some(g);
            s.smoke_settings_scroll_perf.baseline = Some(baseline);
            let after_witness = Instant::now();
            s.smoke_settings_scroll_perf.active =
                Some(Burst::new(Pattern::Forward, g, after_witness));
            s.smoke_settings_scroll_perf.phase = Phase::Forward;
            s.smoke_settings_scroll_perf.phase_at = Some(after_witness);
        }
        Phase::Forward | Phase::Reverse | Phase::Dense => {
            let g = s
                .smoke_settings_scroll_perf
                .geometry
                .ok_or("Missing real Settings scroll geometry.")?;
            if s.ctl.snapshot().scope != Scope::Settings
                || s.settings.active != Section::Backup
                || s.geometry_seq != g.serial
            {
                return Err(
                    "The real Settings route or viewport changed during timed scrolling.".into(),
                );
            }
            let scenario = s
                .smoke_settings_scroll_perf
                .scenario
                .ok_or("Missing Settings scroll cache scenario.")?;
            let counts = CacheCounts::read(s);
            let before_first_post = s
                .smoke_settings_scroll_perf
                .active
                .as_ref()
                .is_some_and(|burst| burst.posted == 0);
            let ready = before_first_post && s.settings_scroll_cache_ready();
            let perf = &mut s.smoke_settings_scroll_perf;
            let b = perf
                .active
                .as_mut()
                .ok_or("Missing active native Settings wheel burst.")?;
            if !b.arm_cache(scenario, ready, counts, now)? {
                return Ok(false);
            }
            if b.stopped.is_none() {
                b.check_timed_cache(scenario, counts)?;
            }
            if b.pattern == Pattern::Dense && b.posted == 0 {
                while b.posted < b.expected {
                    post(h, b, g)?;
                }
            } else if b.pattern != Pattern::Dense && b.may_post_paced(now) {
                post(h, b, g)?;
            }
            if !b.ready_to_observe_stop() {
                return Ok(false);
            }
            let active =
                s.settings_scroll_pending() || s.frame_clock.roles() & frame_clock::MOTION != 0;
            let rendered = s.settings.scroll;
            let target = s.settings_scroll_target();
            let counts = CacheCounts::read(s);
            let b = s.smoke_settings_scroll_perf.active.as_mut().unwrap();
            let done = b.observe_stop(active, rendered, target, now)?;
            if b.stopped.is_some() && b.cache_at_stop.is_none() {
                b.finish_cache(scenario, counts)?;
            }
            if !done {
                return Ok(false);
            }
            // Only after settled and quiet; no reads contaminated the cadence.
            let pixels = witness(h, g)?;
            let counts = CacheCounts::read(s);
            if scenario != CacheScenario::Warm && counts != CacheCounts::default() {
                return Err(format!(
                    "Settings {} constructed or used a scroll cache outside its measured burst: {counts:?}.",
                    scenario.key()
                ));
            }
            let perf = &mut s.smoke_settings_scroll_perf;
            perf.cache_counts = counts;
            let base = perf
                .baseline
                .as_ref()
                .ok_or("Missing initial Settings viewport pixel proof.")?;
            let same_body = pixels.body == base.body;
            if pixels.fixed != base.fixed || same_body != (phase == Phase::Reverse) {
                return Err(format!(
                    "Settings {:?} did not preserve the fixed header and show its correct real scroll endpoint (body_matches_top={same_body}).",
                    phase
                ));
            }
            let mut completed = perf.active.take().unwrap();
            completed.endpoint_checked = true;
            perf.completed.push(completed);
            let (next, pattern) = match phase {
                Phase::Forward => (Phase::Reverse, Pattern::Reverse),
                Phase::Reverse => (Phase::Dense, Pattern::Dense),
                Phase::Dense => {
                    perf.phase = Phase::Done;
                    return Ok(true);
                }
                _ => unreachable!(),
            };
            let started = Instant::now();
            perf.phase_at = Some(started);
            perf.phase = next;
            perf.active = Some(Burst::new(pattern, g, started));
        }
        _ => {}
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn geometry_for_test() -> Geometry {
        let client = Rect::new(0, 0, 1400, 900);
        Geometry {
            client,
            viewport: Rect::new(300, 65, 1080, 820),
            outer: client,
            work: client,
            dpi: 96,
            full_height: 2500,
            max: 1680,
            scroll_lines: 3,
            per_notch: 144,
            count: 8,
            travel: 1152,
            wheel_point: 257,
            serial: 11,
        }
    }

    #[test]
    fn synthetic_panel_rows_are_display_only_and_non_actionable() {
        let panel = synthetic_backup_panel();
        assert_eq!(panel.sources.len(), SOURCE_ROWS);
        assert!(panel.sources.iter().all(|row| !row.path.is_absolute()));
        assert!(!panel.can_run && !panel.can_edit && !panel.can_cancel && !panel.can_open_folder);
        assert!(!panel.output_exists && panel.output.as_os_str().is_empty());
    }

    #[test]
    fn plan_uses_real_notches_and_keeps_dense_packets_strictly_partial() {
        assert_eq!(plan(1680, 820, 144), Some((9, 1296)));
        assert_eq!(plan(472, 880, 144), Some((2, 288)));
        assert_eq!(plan(600, 500, 0), None);
        assert_eq!(plan(600, 500, 500), None);
        assert_eq!(
            4 * i32::from(Pattern::Dense.units()),
            i32::from(Pattern::Forward.units())
        );
    }

    #[test]
    fn exact_packet_latency_uses_its_own_post_not_the_batch_start() {
        let g = geometry_for_test();
        let origin = Instant::now();
        let at = |n| origin + Duration::from_millis(n);
        let mut burst = Burst::new(Pattern::Dense, g, origin);
        let w = (Pattern::Dense.units() as u16 as usize) << 16;
        burst.note_post(at(1));
        burst.note_post(at(11));
        burst.note_delivery(w, g.wheel_point, at(3), g).unwrap();
        assert!(burst.note_delivery(w, g.wheel_point, at(10), g).is_err());
        burst.note_delivery(w, g.wheel_point, at(14), g).unwrap();
        assert_eq!(
            burst.post_to_dispatch,
            [Duration::from_millis(2), Duration::from_millis(3)]
        );
        assert_eq!(burst.report()["post_to_dispatch"]["median_ms"], 2.5);
    }

    #[test]
    fn warm_priming_is_outside_motion_and_cold_and_reference_stay_uncached() {
        let g = geometry_for_test();
        let origin = Instant::now();
        let at = |n| origin + Duration::from_millis(n);
        let mut warm = Burst::new(Pattern::Forward, g, origin);
        let empty = CacheCounts::default();
        use CacheScenario::{Cold, Reference, Warm};
        assert_eq!(CacheScenario::select(false, false).unwrap(), Reference);
        assert_eq!(CacheScenario::select(true, false).unwrap(), Warm);
        assert_eq!(CacheScenario::select(true, true).unwrap(), Cold);
        assert!(CacheScenario::select(false, true).is_err());

        assert!(!warm.arm_cache(Warm, false, empty, at(20)).unwrap());
        assert!(warm.arm_cache(Warm, true, empty, at(22)).is_err());
        let prepared = CacheCounts {
            idle_steps: 10,
            idle_max_step_us: 73,
            paints: 4,
        };
        assert!(warm.arm_cache(Warm, true, prepared, at(170)).unwrap());
        assert_eq!(warm.warm_wait, Some(Duration::from_millis(150)));
        let first_burst = CacheCounts {
            paints: 9,
            ..prepared
        };
        warm.check_timed_cache(Warm, first_burst).unwrap();
        assert!(
            warm.check_timed_cache(
                Warm,
                CacheCounts {
                    idle_steps: 11,
                    ..first_burst
                }
            )
            .is_err()
        );
        assert!(
            warm.finish_cache(Warm, prepared).is_err(),
            "warmed but never used"
        );
        warm.finish_cache(Warm, first_burst).unwrap();
        assert_eq!(warm.report()["cached_motion_paints_during_burst"], 5);
        assert_eq!(warm.report()["idle_warm_steps_during_motion"], 0);

        for scenario in [Cold, Reference] {
            let mut no_cache = Burst::new(Pattern::Forward, g, origin);
            assert!(no_cache.arm_cache(scenario, true, empty, at(1)).is_err());
            assert!(
                no_cache
                    .arm_cache(scenario, false, prepared, at(1))
                    .is_err()
            );
            assert!(no_cache.arm_cache(scenario, false, empty, at(1)).unwrap());
            assert!(
                no_cache
                    .check_timed_cache(scenario, CacheCounts { paints: 1, ..empty })
                    .is_err()
            );
            no_cache.finish_cache(scenario, empty).unwrap();
            assert_eq!(no_cache.report()["idle_warm_steps_during_motion"], 0);
            assert_eq!(no_cache.report()["cached_motion_paints_during_burst"], 0);
            assert!(no_cache.report()["idle_warm_wait_ms"].is_null());
        }

        let mut smoke = SettingsScrollPerfSmoke {
            active: Some(warm),
            ..Default::default()
        };
        assert!(
            !smoke.measuring(),
            "preparation cannot prevent the idle prime"
        );
        let b = smoke.active.as_mut().unwrap();
        b.note_post(at(172));
        assert!(
            smoke.measuring(),
            "the posted-but-undispatched input also freezes priming"
        );
        smoke.active.as_mut().unwrap().stopped = Some(at(301));
        assert!(
            !smoke.measuring(),
            "no forced extra motion paint after natural stop"
        );
    }

    #[test]
    fn changed_paint_requires_actual_drawn_body_and_reports_native_stop_separately() {
        let g = geometry_for_test();
        let begin = Instant::now();
        let at = |n| begin + Duration::from_millis(n);
        let mut b = Burst::new(Pattern::Dense, g, begin);
        let w = (Pattern::Dense.units() as u16 as usize) << 16;
        for _ in 0..b.expected {
            b.note_post(at(1));
        }
        for _ in 0..b.expected {
            b.note_delivery(w, g.wheel_point, at(2), g).unwrap();
        }
        let draw = |offset, t, dirty| Paint {
            offset,
            viewport: g.viewport,
            dirty,
            drawn: true,
            started: at(t),
            ended: at(t + 1),
        };
        assert!(b.record(draw(24, 4, Rect::new(0, 0, 120, 60)), g).is_err());
        for (i, offset) in [130, 560, 934, g.travel].into_iter().enumerate() {
            b.record(draw(offset, 4 + 8 * i as u64, g.viewport), g)
                .unwrap();
        }
        assert!(!b.observe_stop(true, g.travel, g.travel, at(45)).unwrap());
        assert!(!b.observe_stop(false, g.travel, g.travel, at(46)).unwrap());
        assert!(b.observe_stop(false, g.travel, g.travel, at(166)).unwrap());
        assert_eq!(b.gaps.len(), 3);
        assert_eq!(b.quiet_paints, 0);
        assert!(b.record(draw(g.travel - 1, 170, g.viewport), g).is_err());
    }
}
