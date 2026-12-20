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
pub(super) const SOURCE_ROWS: usize = 5;
const PACE: Duration = Duration::from_millis(48);
const QUIET: Duration = Duration::from_millis(115);
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_PAINTS: usize = 512;

pub(super) fn fixture_enabled() -> bool {
    std::env::var_os(ENABLE).is_some_and(|v| v == "1")
}

/// Relative display labels only: never passed to the real Backup adapter,
/// never created on disk, and no commands, output, or enrollment capability.
pub(super) fn synthetic_backup_panel() -> BackupPanelStatus {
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
            completed_unix_ms: 1_735_689_600_000,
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
    posted: u8,
    received: u8,
    first_post: Option<Instant>,
    last_post: Option<Instant>,
    first_received: Option<Instant>,
    last_received: Option<Instant>,
    offsets: Vec<i32>,
    post_gaps: Vec<Duration>,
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
            posted: 0,
            received: 0,
            first_post: None,
            last_post: None,
            first_received: None,
            last_received: None,
            offsets: Vec::with_capacity(128),
            post_gaps: Vec::with_capacity(48),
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
            || self.first_post.is_none_or(|posted| at < posted)
        {
            return Err(format!(
                "Unexpected actual WM_MOUSEWHEEL for {}: signed delta={delta}, key mask=0x{:04x}, posted={}, received={}.",
                self.pattern.key(),
                w & 0xffff,
                self.posted,
                self.received
            ));
        }
        if let Some(last) = self.last_received {
            self.receive_gaps.push(at.saturating_duration_since(last));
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
        serde_json::json!({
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
            "end_paint_intervals": stats(&self.gaps), "wm_paint_to_end_paint": stats(&self.paint_walls),
            "native_clock_stopped": self.stopped.is_some(), "untimed_endpoint_pixels_verified": self.endpoint_checked,
        })
    }
}

impl SettingsScrollPerfSmoke {
    pub(super) fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Forward | Phase::Reverse | Phase::Dense)
    }

    pub(super) fn phase(&self) -> String {
        self.active.as_ref().map_or_else(
            || format!("{:?}", self.phase),
            |b| {
                format!(
                    "{} (posted={}, received={}, offset={}, target={}, paints={})",
                    b.pattern.key(),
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
    let perf = &mut s.smoke_settings_scroll_perf;
    if let (Some(b), Some(g)) = (perf.active.as_mut(), perf.geometry) {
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
    } else if let (Some(b), Some(g)) = (
        s.smoke_settings_scroll_perf.active.as_mut(),
        s.smoke_settings_scroll_perf.geometry,
    ) {
        b.record(paint, g)?;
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
    if s.smoke_settings_scroll_perf
        .phase_at
        .is_some_and(|at| now.saturating_duration_since(at) > TIMEOUT)
        || s.smoke_settings_scroll_perf
            .active
            .as_ref()
            .is_some_and(|b| now.saturating_duration_since(b.entered) > TIMEOUT)
    {
        return Err(format!(
            "Timed out in native Settings scroll verification: {}.",
            s.smoke_settings_scroll_perf.phase()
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
            s.smoke_settings_scroll_perf.active = Some(Burst::new(Pattern::Forward, g, now));
            s.smoke_settings_scroll_perf.phase = Phase::Forward;
            s.smoke_settings_scroll_perf.phase_at = Some(now);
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
            let perf = &mut s.smoke_settings_scroll_perf;
            let b = perf
                .active
                .as_mut()
                .ok_or("Missing active native Settings wheel burst.")?;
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
            let done = s
                .smoke_settings_scroll_perf
                .active
                .as_mut()
                .unwrap()
                .observe_stop(active, rendered, target, now)?;
            if !done {
                return Ok(false);
            }
            // Only after settled and quiet; no reads contaminated the cadence.
            let pixels = witness(h, g)?;
            let perf = &mut s.smoke_settings_scroll_perf;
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
