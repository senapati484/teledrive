//! A long-list cadence test of the actual packaged HWND. Its separate CI-only
//! offline profile has a metadata catalog prepared before the process starts;
//! this smoke reads it through the ordinary actor, never imports or writes it.
//! These timestamps describe this app's WM_PAINT, not display scanout.
use super::*;

const ENABLE: &str = "RE_TELEDRIVE_DRIVE_SCROLL_SYNTHETIC";
const FOLDER: &str = "retd-native-scroll-fixture";
const FOLDER_ID: &str = "scroll-folder";
const ROOT_PATH: &str = "/retd-native-scroll-fixture";
const ROWS: usize = 128;
const ROW_SIZE: u64 = 24;
const INPUTS: u8 = 12;
const INPUT_GAP: Duration = Duration::from_millis(48);
const DENSE_MIN_PAINTS: usize = 4;
const BURST_LIMIT: Duration = Duration::from_secs(4);
const ROUTE_LIMIT: Duration = Duration::from_secs(6);
const MAX_SAMPLES: usize = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Start,
    Opening,
    Forward,
    Reverse,
    Dense,
    Returning,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Forward,
    Reverse,
}

impl Direction {
    fn name(self) -> &'static str {
        match self {
            Self::Forward => "forward",
            Self::Reverse => "reverse",
        }
    }
    fn signed_wheel(self, magnitude: i16) -> i16 {
        match self {
            Self::Forward => -magnitude,
            Self::Reverse => magnitude,
        }
    }
    fn progressed(self, old: i32, new: i32) -> bool {
        match self {
            Self::Forward => new > old,
            Self::Reverse => new < old,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Geometry {
    viewport_px: i32,
    row_px: i32,
    max_scroll: i32,
    wheel_units: i16,
    travel_px: i32,
    screen_lparam: isize,
    geometry_serial: u64,
}

#[derive(Clone, Copy, Debug)]
struct GoalPaint {
    offset: i32,
    ended: Instant,
    paint_time: Duration,
}

#[derive(Clone, Copy, Debug)]
struct Settled {
    goal: GoalPaint,
    goal_after_input: Duration,
    inactive_after_input: Duration,
    inactive_after_goal: Duration,
}

#[derive(Debug)]
struct Burst {
    direction: Direction,
    began: Instant,
    delivered: u8,
    first_input: Option<Instant>,
    last_input: Option<Instant>,
    from: i32,
    last_offset: i32,
    destination: i32,
    first_changed_paint: Option<Instant>,
    first_changed_offset: Option<i32>,
    last_changed_paint: Option<Instant>,
    input_at_last_change: Option<u8>,
    continuous_between_inputs: usize,
    repeated_offset_paints: usize,
    gaps: Vec<Duration>,
    paints: Vec<Duration>,
    goal_paint: Option<GoalPaint>,
    settled: Option<Settled>,
}

impl Burst {
    fn new(direction: Direction, from: i32, destination: i32, now: Instant) -> Self {
        Self {
            direction,
            began: now,
            delivered: 0,
            first_input: None,
            last_input: None,
            from,
            last_offset: from,
            destination,
            first_changed_paint: None,
            first_changed_offset: None,
            last_changed_paint: None,
            input_at_last_change: None,
            continuous_between_inputs: 0,
            repeated_offset_paints: 0,
            gaps: Vec::with_capacity(128),
            paints: Vec::with_capacity(128),
            goal_paint: None,
            settled: None,
        }
    }

    fn due(&self, now: Instant) -> bool {
        self.delivered < INPUTS
            && self
                .last_input
                .is_none_or(|at| now.saturating_duration_since(at) >= INPUT_GAP)
    }

    fn record(
        &mut self,
        offset: i32,
        moving: bool,
        began_paint: Instant,
        finished: Instant,
        drawn: bool,
    ) -> Result<(), String> {
        let Some(input) = self.last_input else {
            return Ok(()); // Real static paint may be queued from before first input.
        };
        let elapsed = finished
            .checked_duration_since(began_paint)
            .filter(|_| began_paint >= self.began)
            .ok_or("Invalid native Drive paint timestamp.")?;
        let changed = offset != self.last_offset;
        if self.settled.is_some() {
            if changed || moving {
                return Err("Drive scroll moved after its naturally settled paint.".into());
            }
            return Ok(());
        }
        if !drawn {
            if changed {
                return Err(
                    "Drive scroll advanced without a successfully drawn list paint.".into(),
                );
            }
            return Ok(());
        }
        let at_goal = self.at_goal(offset);
        if changed {
            if !self.direction.progressed(self.last_offset, offset)
                || (self.direction.progressed(self.destination, offset) && !at_goal)
            {
                return Err(format!(
                    "Drive {} paint moved outside its target: previous={}, actual={offset}, goal={}.",
                    self.direction.name(),
                    self.last_offset,
                    self.destination
                ));
            }
            if self.paints.len() >= MAX_SAMPLES {
                return Err("Drive cadence paint sample limit exceeded.".into());
            }
            if let Some(last) = self.last_changed_paint {
                let gap = finished
                    .checked_duration_since(last)
                    .filter(|t| !t.is_zero())
                    .ok_or("Drive EndPaint timestamps did not increase.")?;
                self.gaps.push(gap);
            }
            if self.first_changed_paint.is_none() {
                self.first_changed_paint = Some(finished);
                self.first_changed_offset = Some(offset);
            }
            self.last_changed_paint = Some(finished);
            if moving && self.input_at_last_change == Some(self.delivered) {
                self.continuous_between_inputs += 1;
            }
            self.input_at_last_change = Some(self.delivered);
            self.paints.push(elapsed);
            self.last_offset = offset;
        } else if moving {
            self.repeated_offset_paints += 1;
        }
        if self.delivered == INPUTS
            && at_goal
            && began_paint >= input
            && self.goal_paint.is_none_or(|p| p.offset != offset)
        {
            self.goal_paint = Some(GoalPaint {
                offset,
                ended: finished,
                paint_time: elapsed,
            });
        }
        Ok(())
    }

    fn at_goal(&self, offset: i32) -> bool {
        // Repeated sub-notch sums can straddle a physical half pixel. Only
        // the forward target gets that arithmetic tolerance; reverse must
        // return to precisely zero. Clock and presented pixel still agree exactly.
        let tolerance = u32::from(self.direction == Direction::Forward);
        offset.abs_diff(self.destination) <= tolerance
    }

    /// Observe the ordinary message/frame pump, independently of WM_PAINT.
    /// The scheduler can skip the last tick's paint when its pixel is unchanged.
    fn observe_clock(&mut self, offset: i32, moving: bool, now: Instant) -> Result<(), String> {
        if let Some(settled) = self.settled {
            if moving || offset != settled.goal.offset {
                return Err("Drive scroll restarted after its natural clock stop.".into());
            }
            return Ok(());
        }
        if moving || self.delivered != INPUTS {
            return Ok(());
        }
        let (Some(goal), Some(input)) = (self.goal_paint, self.last_input) else {
            return Ok(()); // An actual endpoint paint may still be queued.
        };
        if offset != goal.offset {
            if self.at_goal(offset) && self.direction.progressed(goal.offset, offset) {
                return Ok(()); // One more real rounded pixel has not yet been painted.
            }
            return Err(format!(
                "Drive {} clock stopped at {offset} after painting {}, expected {}.",
                self.direction.name(),
                goal.offset,
                self.destination
            ));
        }
        let goal_after_input = goal
            .ended
            .checked_duration_since(input)
            .ok_or("Drive endpoint was painted before its last posted wheel input.")?;
        let inactive_after_input = now
            .checked_duration_since(input)
            .ok_or("Drive clock was observed inactive before its last posted wheel input.")?;
        let inactive_after_goal = now
            .checked_duration_since(goal.ended)
            .ok_or("Drive clock was observed inactive before the accepted endpoint paint.")?;
        self.settled = Some(Settled {
            goal,
            goal_after_input,
            inactive_after_input,
            inactive_after_goal,
        });
        Ok(())
    }

    fn verify(&self, geom: Geometry) -> Result<(), String> {
        self.verify_pattern(geom, usize::from(INPUTS) + 2, "paced")
    }

    fn verify_dense(&self, geom: Geometry) -> Result<(), String> {
        self.verify_pattern(geom, DENSE_MIN_PAINTS, "dense")?;
        let first = self
            .first_input
            .ok_or("Dense Drive wheel queue never recorded its first post.")?;
        let last = self
            .last_input
            .ok_or("Dense Drive wheel queue never recorded its last post.")?;
        if last < first || self.first_changed_paint.is_none_or(|end| end <= last) {
            return Err("Dense Drive wheel timing did not separate the full queued input batch from its first changed paint.".into());
        }
        let initial_change = self
            .first_changed_offset
            .ok_or("Dense Drive first changed end paint is missing.")?;
        if !self.direction.progressed(self.from, initial_change) || self.at_goal(initial_change) {
            return Err("Dense Drive wheel queue did not produce real intermediate content before its target.".into());
        }
        Ok(())
    }

    fn verify_pattern(
        &self,
        geom: Geometry,
        min_paints: usize,
        pattern: &str,
    ) -> Result<(), String> {
        let term = self
            .settled
            .ok_or("The Drive wheel burst never presented its settled position.")?;
        if self.delivered != INPUTS
            || self.paints.len() < min_paints
            || self.continuous_between_inputs < 2
            || self.gaps.len() != self.paints.len().saturating_sub(1)
            || (term.goal.offset / geom.viewport_px).abs_diff(self.from / geom.viewport_px) < 3
        {
            return Err(format!(
                "Drive {} {pattern} wheel burst was not meaningful: events={}, distinct paints={}, changes without a new wheel message={}, EndPaint intervals={}, px={}->{}, viewport={}.",
                self.direction.name(),
                self.delivered,
                self.paints.len(),
                self.continuous_between_inputs,
                self.gaps.len(),
                self.from,
                term.goal.offset,
                geom.viewport_px
            ));
        }
        Ok(())
    }

    fn report(&self, geom: Geometry, hz: Option<u32>) -> serde_json::Value {
        let last = self
            .settled
            .map(|s| s.goal.offset)
            .unwrap_or(self.last_offset);
        serde_json::json!({
            "direction": self.direction.name(), "wheel_messages": self.delivered,
            "wheel_delta_per_message": self.direction.signed_wheel(geom.wheel_units),
            "offset_start_px": self.from, "offset_end_px": last,
            "first_list_row_start": self.from / geom.row_px,
            "first_list_row_end": last / geom.row_px,
            "viewport_boundaries_crossed": (last / geom.viewport_px).abs_diff(self.from / geom.viewport_px),
            "distinct_scroll_paints": self.paints.len(),
            "changes_without_a_new_wheel_message": self.continuous_between_inputs,
            "additional_unchanged_active_paints": self.repeated_offset_paints,
            "settled_by_production_clock": self.settled.is_some(),
            "last_input_to_settled_end_paint_ms": self.settled.map(|s| rounded_ms(s.goal_after_input)),
            "settled_wm_paint_to_end_paint_ms": self.settled.map(|s| rounded_ms(s.goal.paint_time)),
            "last_input_to_clock_inactive_observation_ms": self.settled.map(|s| rounded_ms(s.inactive_after_input)),
            "goal_end_paint_to_clock_inactive_observation_ms": self.settled.map(|s| rounded_ms(s.inactive_after_goal)),
            "end_paint_intervals": interval_report(&self.gaps, hz),
            "active_wm_paint_to_end_paint": durations(&self.paints),
        })
    }

    fn dense_report(&self, geom: Geometry, hz: Option<u32>) -> serde_json::Value {
        let mut out = self.report(geom, hz);
        let duration = |end: Option<Instant>| {
            end.zip(self.first_input)
                .and_then(|(end, first)| end.checked_duration_since(first))
                .map(rounded_ms)
        };
        out["input_pattern"] = "Real WM_MOUSEWHEEL messages posted in one UI turn, then no further synthetic wheel posts. Multiple inputs can contribute to one paint; this does not timestamp message dispatch or infer that input was lost.".into();
        if let Some(map) = out.as_object_mut() {
            map.remove("changes_without_a_new_wheel_message");
        }
        out["changes_without_another_test_post"] = self.continuous_between_inputs.into();
        out["posted_span_ms"] = duration(self.last_input).into();
        out["first_post_to_first_changed_end_paint_ms"] = duration(self.first_changed_paint).into();
        out["first_changed_offset_px"] = self.first_changed_offset.into();
        out["whole_batch_posted_before_first_changed_paint"] = self
            .first_changed_paint
            .zip(self.last_input)
            .is_some_and(|(end, last)| end > last)
            .into();
        out
    }
}

/// Deliberate test-only object: no profile is provisioned or touched without
/// the host's smoke flag plus the independent synthetic-fixture opt-in.
#[derive(Default)]
pub(super) struct DriveScrollSmoke {
    phase: Phase,
    pending_since: Option<Instant>,
    geometry: Option<Geometry>,
    current: Option<Burst>,
    completed: Vec<Burst>,
    dense: Option<Burst>,
}

impl DriveScrollSmoke {
    pub(super) fn measuring(&self) -> bool {
        matches!(self.phase, Phase::Forward | Phase::Reverse | Phase::Dense)
    }

    pub(super) fn phase(&self) -> String {
        self.current.as_ref().map_or_else(
            || format!("{:?}", self.phase),
            |b| format!("{:?} ({} of {INPUTS} wheel messages, last drawn offset {}, target {}, {} changing paints, drawn goal={:?})",
                self.phase, b.delivered, b.last_offset, b.destination, b.paints.len(), b.goal_paint.map(|p| p.offset)),
        )
    }

    pub(super) fn report(&self, reported_refresh_hz: Option<u32>) -> serde_json::Value {
        let Some(geom) = self.geometry else {
            return serde_json::Value::Null;
        };
        let hz = reported_refresh_hz.filter(|&hz| (20..=1000).contains(&hz));
        let gaps: Vec<_> = self
            .completed
            .iter()
            .flat_map(|b| b.gaps.iter().copied())
            .collect();
        let paints: Vec<_> = self
            .completed
            .iter()
            .flat_map(|b| b.paints.iter().copied())
            .collect();
        serde_json::json!({
            "kind": "Synthetic offline long list in the native HWND, with normal paced message handling and no on-sample pixel capture or forced redraw. EndPaint intervals are not scanout, compositor timestamps, or physical display FPS.",
            "fixture_rows": ROWS, "fixture_source": "preseeded isolated offline metadata catalog",
            "viewport_px": geom.viewport_px, "row_height_px": geom.row_px,
            "max_scroll_px": geom.max_scroll, "sampled_reported_monitor_refresh_hz": hz,
            "wheel_message_min_spacing_ms": rounded_ms(INPUT_GAP),
            "verified": self.phase == Phase::Done && self.completed.len() == 2 && self.dense.as_ref().is_some_and(|b| b.settled.is_some()),
            "end_paint_intervals": interval_report(&gaps, hz),
            "active_wm_paint_to_end_paint": durations(&paints),
            "paint_duration_note": "Elapsed wall time for changed list paints; the last distinct paint may be the natural settled paint. Not CPU time or DWM/vblank latency.",
            "directions": self.completed.iter().map(|b| b.report(geom, hz)).collect::<Vec<_>>(),
            "dense": self.dense.as_ref().map(|b| b.dense_report(geom, hz)),
        })
    }
}

fn rounded_ms(t: Duration) -> f64 {
    (t.as_secs_f64() * 1_000_000.0).round() / 1000.0
}

fn durations(samples: &[Duration]) -> serde_json::Value {
    let mut ms: Vec<_> = samples.iter().copied().map(rounded_ms).collect();
    ms.sort_unstable_by(f64::total_cmp);
    let n = ms.len();
    let median = (n > 0).then(|| {
        if n % 2 == 0 {
            (ms[n / 2 - 1] + ms[n / 2]) / 2.0
        } else {
            ms[n / 2]
        }
    });
    serde_json::json!({"sample_count": n, "median_ms": median, "p95_ms": (n > 0).then(|| ms[(n * 95).div_ceil(100) - 1]), "max_ms": ms.last()})
}

fn interval_report(samples: &[Duration], hz: Option<u32>) -> serde_json::Value {
    let mut report = durations(samples);
    if let Some(hz) = hz {
        let period = 1.0 / f64::from(hz);
        let extra = samples
            .iter()
            .map(|d| ((d.as_secs_f64() / period).round().max(1.0) as u64).saturating_sub(1))
            .sum::<u64>();
        report["nominal_slot_ms"] = rounded_ms(Duration::from_secs_f64(period)).into();
        report["estimated_extra_nominal_slots"] = extra.into();
    }
    report
}

/// Use the real system wheel setting, but send adjusted WHEEL_DELTA units so
/// the same number of native messages crosses pages at several DPI/viewport sizes.
fn wheel_plan(viewport: i32, bound: i32, per_notch: i32) -> Option<(i16, i32)> {
    if viewport <= 0 || per_notch <= 0 || bound < viewport.saturating_mul(5) {
        return None;
    }
    let travel = i64::from(viewport) * 4;
    let divisor = i64::from(per_notch) * i64::from(INPUTS);
    let units = (travel * 120 + divisor / 2) / divisor;
    let usable = i16::try_from(units).ok().filter(|u| *u > 0)?;
    let total = i32::try_from((units * divisor + 60) / 120).ok()?;
    (total >= viewport.saturating_mul(3) && total < bound).then_some((usable, total))
}

fn row_id(i: usize) -> String {
    format!("scroll-row-{i:03}")
}

fn root_has_only_fixture(frame: &Snapshot) -> bool {
    if frame.scope != Scope::Drive || frame.path() != "/" {
        return false;
    }
    let [folder] = frame.rows.as_slice() else {
        return false;
    };
    folder.id == FOLDER_ID
        && folder.name == FOLDER
        && folder.path == ROOT_PATH
        && folder.is_dir
        && folder.mime == "inode/directory"
}

unsafe fn geometry(h: HWND, s: &State) -> Result<Geometry, String> {
    let l = s.layout(h);
    if l.grid || l.row_count != ROWS || s.scroll != 0 || l.row_h <= 0 || l.list.w <= 0 {
        return Err(format!(
            "Expected the real {ROWS}-row Drive list at its top (grid={}, rows={}, offset={}).",
            l.grid, l.row_count, s.scroll
        ));
    }
    let mut lines = 3u32;
    if SystemParametersInfoW(
        SPI_GETWHEELSCROLLLINES,
        0,
        (&mut lines as *mut u32).cast(),
        0,
    ) == 0
    {
        return Err("Drive wheel fixture could not read the caller's system wheel setting.".into());
    }
    let per_notch = if lines == u32::MAX {
        l.list.h
    } else {
        l.p(48).saturating_mul(lines.min(20) as i32)
    };
    let Some((wheel_units, travel_px)) = wheel_plan(l.list.h, l.max_scroll, per_notch) else {
        return Err(format!(
            "This Drive fixture cannot scroll several pages using the actual system wheel setting: wheel_lines={lines}, viewport={}, max={}",
            l.list.h, l.max_scroll
        ));
    };
    let mut at = POINT {
        x: l.list.x + l.list.w / 2,
        y: l.list.y + l.list.h / 2,
    };
    if ClientToScreen(h, &mut at) == 0 {
        return Err("Could not locate the real Drive list on screen.".into());
    }
    let packed = i16::try_from(at.x)
        .ok()
        .zip(i16::try_from(at.y).ok())
        .map(|(x, y)| x as u16 as isize | ((y as u16 as isize) << 16))
        .ok_or("Drive viewport is outside packed WM_MOUSEWHEEL coordinates.")?;
    Ok(Geometry {
        viewport_px: l.list.h,
        row_px: l.row_h,
        max_scroll: l.max_scroll,
        wheel_units,
        travel_px,
        screen_lparam: packed,
        geometry_serial: s.geometry_seq,
    })
}

fn valid_rows(s: &Snapshot) -> bool {
    if s.rows.len() != ROWS {
        return false;
    }
    let mut found = [false; ROWS];
    for r in &s.rows {
        let Some(i) = r
            .name
            .strip_prefix("scroll-row-")
            .and_then(|v| v.strip_suffix(".txt"))
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|&i| i < ROWS)
        else {
            return false;
        };
        let expected = row_id(i);
        if r.is_dir
            || r.path != ROOT_PATH
            || r.id != expected
            || r.name != format!("{expected}.txt")
            || r.mime != "text/plain"
            || r.size != ROW_SIZE
            || found[i]
        {
            return false;
        }
        found[i] = true;
    }
    true
}

unsafe fn post_wheel(
    h: HWND,
    burst: &mut Burst,
    geom: Geometry,
    posted: Instant,
) -> Result<(), String> {
    // Upper word carries a signed, possibly high-resolution/sub-notch delta.
    // Ordinary WM_MOUSEWHEEL route; no forced redraws or additional test timer.
    let wparam = usize::from(burst.direction.signed_wheel(geom.wheel_units) as u16) << 16;
    if PostMessageW(h, WM_MOUSEWHEEL, wparam, geom.screen_lparam) == 0 {
        return Err("Could not post native Drive wheel input.".into());
    }
    burst.delivered += 1;
    burst.first_input.get_or_insert(posted);
    burst.last_input = Some(posted);
    Ok(())
}

unsafe fn post_next(
    h: HWND,
    burst: &mut Burst,
    geom: Geometry,
    now: Instant,
) -> Result<(), String> {
    if burst.due(now) {
        post_wheel(h, burst, geom, Instant::now())?;
    }
    Ok(())
}

unsafe fn post_dense(h: HWND, s: &State, prior: Geometry) -> Result<Burst, String> {
    if IsZoomed(h) == 0 || geometry(h, s)? != prior {
        return Err(
            "Dense Drive wheel trial did not start on the same maximized viewport at its top."
                .into(),
        );
    }
    let l = s.layout(h);
    let x = l.list.x + l.list.w / 2;
    let y = l.list.y + l.list.h / 2;
    if !matches!(l.hit(x,y,s.ctl.snapshot()), Hit::Cell(i) if i < ROWS) {
        return Err("Dense Drive wheel anchor did not hit an actual synthetic list row.".into());
    }
    let mut burst = Burst::new(Direction::Forward, 0, prior.travel_px, Instant::now());
    for _ in 0..INPUTS {
        post_wheel(h, &mut burst, prior, Instant::now())?;
    }
    Ok(burst)
}

pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    if !s.smoke || s.ctl.snapshot().mode != crate::state::Mode::Offline {
        return Err("Drive cadence refuses to operate outside offline smoke mode.".into());
    }
    let phase = s.smoke_drive_scroll.phase;
    let now = Instant::now();
    match phase {
        Phase::Start => {
            if std::env::var_os(ENABLE).is_none_or(|v| v != "1") {
                return Ok(true);
            }
            if !root_has_only_fixture(s.ctl.snapshot()) {
                return Err("Drive cadence requires an isolated preseeded offline catalog with exactly its one synthetic root folder.".into());
            }
            if s.ctl.snapshot().grid {
                s.dispatch(h, Action::SetGrid(false));
                return Ok(false);
            }
            let proof = &mut s.smoke_drive_scroll;
            proof.pending_since = Some(now);
            proof.phase = Phase::Opening;
            s.dispatch(h, Action::Open(FOLDER_ID.to_owned()));
        }
        Phase::Opening => {
            if s.ctl.has_pending() {
                if s.smoke_drive_scroll
                    .pending_since
                    .is_some_and(|at| now.saturating_duration_since(at) > ROUTE_LIMIT)
                {
                    return Err(
                        "Drive cadence did not open the synthetic folder through the local actor."
                            .into(),
                    );
                }
                return Ok(false);
            }
            let frame = s.ctl.snapshot();
            if frame.scope != Scope::Drive || frame.path() != ROOT_PATH {
                return Err(format!(
                    "Drive cadence local actor became idle without opening the synthetic folder (scope={:?}, projected_rows={}).",
                    frame.scope,
                    frame.rows.len()
                ));
            }
            if !valid_rows(frame) {
                return Err(format!(
                    "The local catalog did not project the {ROWS} exact synthetic metadata rows (projected_rows={}).",
                    frame.rows.len()
                ));
            }
            if s.frame_clock.roles() & frame_clock::MOTION != 0 {
                return Ok(false);
            }
            let geom = geometry(h, s)?;
            let proof = &mut s.smoke_drive_scroll;
            proof.geometry = Some(geom);
            proof.phase = Phase::Forward;
            let mut burst = Burst::new(Direction::Forward, 0, geom.travel_px, now);
            post_next(h, &mut burst, geom, now)?;
            proof.current = Some(burst);
        }
        Phase::Forward | Phase::Reverse | Phase::Dense => {
            let geom = live_geometry(s)?;
            let moving = s.frame_clock.roles() & frame_clock::MOTION != 0;
            let proof = &mut s.smoke_drive_scroll;
            let burst = proof
                .current
                .as_mut()
                .ok_or("Missing Drive burst cadence state.")?;
            if now.saturating_duration_since(burst.began) >= BURST_LIMIT {
                return Err(format!(
                    "Drive scroll burst did not naturally settle: {}.",
                    proof.phase()
                ));
            }
            burst.observe_clock(s.scroll, moving, now)?;
            if burst.settled.is_none() {
                if phase != Phase::Dense {
                    post_next(h, burst, geom, now)?;
                }
                return Ok(false);
            }
            let actual = burst
                .settled
                .ok_or("Missing naturally settled Drive offset.")?
                .goal
                .offset;
            if phase == Phase::Dense {
                burst.verify_dense(geom)?;
                proof.dense = proof.current.take();
                proof.phase = Phase::Returning;
                proof.pending_since = Some(now);
                // Return through the normal actor and prove we did not alter its catalog.
                s.dispatch(h, Action::Navigate(Scope::Drive));
            } else {
                burst.verify(geom)?;
                proof.completed.push(
                    proof
                        .current
                        .take()
                        .ok_or("Missing completed Drive cadence burst.")?,
                );
                if phase == Phase::Forward {
                    let mut back = Burst::new(Direction::Reverse, actual, 0, now);
                    post_next(h, &mut back, geom, now)?;
                    proof.current = Some(back);
                    proof.phase = Phase::Reverse;
                } else {
                    let dense = post_dense(h, s, geom)?;
                    s.smoke_drive_scroll.current = Some(dense);
                    s.smoke_drive_scroll.phase = Phase::Dense;
                }
            }
        }
        Phase::Returning => {
            if s.smoke_drive_scroll
                .pending_since
                .is_some_and(|at| now.saturating_duration_since(at) > ROUTE_LIMIT)
            {
                return Err("Drive scroll fixture could not return to the ordinary root.".into());
            }
            if !s.ctl.has_pending() {
                if !root_has_only_fixture(s.ctl.snapshot()) {
                    return Err(
                        "Drive cadence did not return to the unchanged synthetic root catalog."
                            .into(),
                    );
                }
                s.smoke_drive_scroll.phase = Phase::Done;
                return Ok(true);
            }
        }
        Phase::Done => return Ok(true),
    }
    Ok(false)
}

fn live_geometry(s: &State) -> Result<Geometry, String> {
    let frame = s.ctl.snapshot();
    let original = s
        .smoke_drive_scroll
        .geometry
        .filter(|g| g.geometry_serial == s.geometry_seq)
        .ok_or("Drive viewport or fixture changed during timing.")?;
    if frame.scope != Scope::Drive
        || frame.path() != ROOT_PATH
        || frame.grid
        || frame.rows.len() != ROWS
    {
        return Err("Drive viewport or fixture changed during timing.".into());
    }
    Ok(original)
}

/// The host passes timestamps before any smoke/readback hook. No oracle here
/// causes a WM_PAINT or samples a window pixel; only actual positions are read.
pub(super) fn record_paint(
    s: &mut State,
    observed_drawn: bool,
    paint_started: Instant,
    paint_ended: Instant,
) -> Result<(), String> {
    if !s.smoke_drive_scroll.measuring() {
        return Ok(());
    }
    live_geometry(s)?;
    let moving = s.frame_clock.roles() & frame_clock::MOTION != 0;
    let burst = s
        .smoke_drive_scroll
        .current
        .as_mut()
        .ok_or("No active Drive wheel cadence burst.")?;
    burst.record(s.scroll, moving, paint_started, paint_ended, observed_drawn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dedicated_catalog_requires_its_unique_root_and_every_exact_row() {
        fn row(id: String, name: String, mime: &str, size: u64, is_dir: bool) -> crate::state::Row {
            crate::state::Row {
                id,
                name,
                path: ROOT_PATH.to_owned(),
                mime: mime.to_owned(),
                size,
                is_dir,
                modified: 0,
                starred: false,
                archived: false,
                trashed: false,
            }
        }
        let mut frame = Snapshot::starting(crate::state::Mode::Offline);
        let root = row(
            FOLDER_ID.to_owned(),
            FOLDER.to_owned(),
            "inode/directory",
            0,
            true,
        );
        frame.rows = vec![root.clone()];
        assert!(root_has_only_fixture(&frame));
        frame.rows.push(root);
        assert!(!root_has_only_fixture(&frame));
        frame.rows = (0..ROWS)
            .map(|i| {
                let id = row_id(i);
                row(
                    id.clone(),
                    format!("{id}.txt"),
                    "text/plain",
                    ROW_SIZE,
                    false,
                )
            })
            .collect();
        assert!(valid_rows(&frame));
        frame.rows[0].size += 1;
        assert!(!valid_rows(&frame));
        frame.rows[0].size = ROW_SIZE;
        frame.rows[ROWS - 1] = frame.rows[0].clone();
        assert!(!valid_rows(&frame));
    }

    #[test]
    fn raw_signed_wheel_units_cover_four_actual_viewports() {
        for (page, wheel) in [(424, 144), (600, 216), (800, 800), (793, 1440)] {
            let (units, pos) = wheel_plan(page, page * 9, wheel).unwrap();
            assert!(units > 0);
            assert!((3 * page..5 * page).contains(&pos));
            assert_eq!(
                Direction::Forward.signed_wheel(units),
                -Direction::Reverse.signed_wheel(units)
            );
        }
        assert!(wheel_plan(600, 6000, 0).is_none());
        assert!(wheel_plan(600, 600, 144).is_none());
    }

    #[test]
    fn only_actual_changed_paints_make_intervals_and_only_production_end_settles() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let mut forward = Burst::new(Direction::Forward, 0, 1000, began);
        assert!(forward.due(at(0)));
        forward.delivered = 1;
        forward.last_input = Some(at(0));
        assert!(!forward.due(at(47)) && forward.due(at(48)));
        forward.record(60, true, at(4), at(8), true).unwrap();
        forward.record(60, true, at(8), at(10), true).unwrap();
        forward.record(130, true, at(16), at(20), true).unwrap();
        assert!(forward.record(150, true, at(22), at(24), false).is_err());
        assert!(forward.record(120, true, at(22), at(24), true).is_err());
        assert!(forward.settled.is_none());
        forward.delivered = INPUTS;
        forward.last_input = Some(at(24));
        forward.record(1000, true, at(50), at(54), true).unwrap();
        assert!(forward.settled.is_none());
        forward.observe_clock(1000, true, at(60)).unwrap();
        assert!(forward.settled.is_none());
        // No paint happened on the last tick, because the rounded offset was unchanged.
        forward.observe_clock(1000, false, at(63)).unwrap();
        assert_eq!(forward.paints.len(), 3);
        assert_eq!(forward.repeated_offset_paints, 1);
        assert_eq!(forward.continuous_between_inputs, 1);
        assert_eq!(
            forward.gaps,
            [Duration::from_millis(12), Duration::from_millis(34)]
        );
        assert_eq!(
            forward.settled.unwrap().goal_after_input,
            Duration::from_millis(30)
        );
        assert_eq!(
            forward.settled.unwrap().inactive_after_input,
            Duration::from_millis(39)
        );
        assert_eq!(
            forward.settled.unwrap().inactive_after_goal,
            Duration::from_millis(9)
        );
        assert!(forward.record(1001, true, at(68), at(70), true).is_err());
        assert!(forward.observe_clock(1000, true, at(73)).is_err());
    }

    #[test]
    fn inactive_clock_cannot_adopt_an_unpainted_rounded_pixel_or_stale_goal() {
        let began = Instant::now();
        let at = |ms| began + Duration::from_millis(ms);
        let mut forward = Burst::new(Direction::Forward, 0, 1000, began);
        forward.delivered = INPUTS;
        forward.last_input = Some(at(10));
        forward.record(999, true, at(9), at(11), true).unwrap();
        forward.observe_clock(999, false, at(12)).unwrap();
        assert!(forward.goal_paint.is_none() && forward.settled.is_none());
        forward.record(999, true, at(13), at(14), true).unwrap();
        assert_eq!(forward.goal_paint.unwrap().offset, 999);
        assert!(forward.observe_clock(1002, false, at(15)).is_err());
        forward.observe_clock(1000, false, at(16)).unwrap();
        assert!(forward.settled.is_none());
        assert!(forward.record(1000, false, at(17), at(18), false).is_err());
        forward.record(1000, false, at(19), at(20), true).unwrap();
        forward.observe_clock(1000, false, at(21)).unwrap();
        assert_eq!(forward.settled.unwrap().goal.offset, 1000);
        assert_eq!(
            forward.settled.unwrap().inactive_after_goal,
            Duration::from_millis(1)
        );
    }

    #[test]
    fn dense_batch_uses_real_post_span_and_distinct_paints_without_weakening_paced_minimum() {
        let at = Instant::now();
        let time = |millis| at + Duration::from_millis(millis);
        let g = Geometry {
            viewport_px: 200,
            row_px: 40,
            max_scroll: 2000,
            wheel_units: 120,
            travel_px: 800,
            screen_lparam: 0,
            geometry_serial: 1,
        };
        let mut burst = Burst::new(Direction::Forward, 0, 800, at);
        burst.delivered = INPUTS;
        burst.first_input = Some(at);
        burst.last_input = Some(time(1));
        for (scroll, start, end, moving) in [
            (100, 10, 12, true),
            (340, 30, 32, true),
            (690, 60, 62, true),
            (800, 109, 111, false),
        ] {
            burst
                .record(scroll, moving, time(start), time(end), true)
                .unwrap();
        }
        burst.observe_clock(800, false, time(119)).unwrap();
        assert!(burst.verify(g).is_err());
        burst.verify_dense(g).unwrap();
        let report = burst.dense_report(g, Some(60));
        assert_eq!(report["posted_span_ms"], 1.0);
        assert_eq!(report["first_post_to_first_changed_end_paint_ms"], 12.0);
        assert_eq!(
            report["whole_batch_posted_before_first_changed_paint"],
            true
        );
        assert_eq!(report["end_paint_intervals"]["sample_count"], 3);
        burst.first_changed_paint = Some(at);
        assert!(burst.verify_dense(g).is_err());
    }

    #[test]
    fn refresh_slot_estimate_is_optional_and_never_uses_dpi() {
        let gaps = [
            Duration::from_millis(7),
            Duration::from_millis(14),
            Duration::from_millis(20),
        ];
        let no_mode = interval_report(&gaps, None);
        assert!(no_mode["estimated_extra_nominal_slots"].is_null());
        assert_eq!(no_mode["median_ms"], 14.0);
        let known = interval_report(&gaps, Some(144));
        assert_eq!(known["estimated_extra_nominal_slots"], 3);
        assert_eq!(known["sample_count"], 3);
        assert_eq!(known["p95_ms"], 20.0);
    }
}
