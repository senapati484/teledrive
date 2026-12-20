//! Real HWND input, app settings persistence, and a measured native entrance.
//! Opt-in only in offline smoke runs with disposable worker-owned profiles.
use super::*;
use crate::{motion::Frame, settings_model::Section, settings_panel::SettingsHit};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Begin,
    Opening,
    Appearance,
    ScrollDown,
    ScrollUp,
    SaveTheme,
    AllSettings,
    UnprobedSettings,
    RapidSettings,
    LeavingCompactSection,
    Returning,
    RapidDrive,
    FilterHeld,
    FilterReleased,
    CategoryReflow,
    CategoryRestore,
    Search,
    Done,
}

#[derive(Default)]
pub(super) struct SettingsSmoke {
    stage: Stage,
    pub exercised: bool,
    pub verified_reopen: bool,
    pub motion_paints: usize,
    pub tab_paints: usize,
    pub scroll_intermediates: usize,
    pub reduced_verified: bool,
    pub rapid_settings_paints: usize,
    pub rapid_drive_paints: usize,
    pub rapid_settings_interruptions: usize,
    pub rapid_drive_interruptions: usize,
    pub rapid_settings_destination_moved: bool,
    pub rapid_drive_destination_moved: bool,
    rapid_panel_paint: Option<(Section, u64, Frame)>,
    rapid_body: Option<BurstBody>,
    rapid_previous_generation: Option<u64>,
    pub filter_press_paints: usize,
    pub filter_release_paints: usize,
    pub filter_reflow_verified: bool,
    rapid_index: usize,
    fixed_chrome: Vec<u32>,
    panes: PaneProof,
    cadence: CadenceProof,
    seen_settings: Option<Section>,
    seen_drive: Option<Scope>,
    chip_before: Vec<u32>,
    chip_rect: Option<Rect>,
    chip_row_before: Vec<Rect>,
    reduced_paint: bool,
    tab_early: Option<f32>,
    tab_late: bool,
    start: Option<Instant>,
    early_alpha: Option<f32>,
    late: bool,
}
struct BurstBody {
    generation: u64,
    alpha: f32,
    pixels: Vec<u32>,
    moved: bool,
}
impl SettingsSmoke {
    pub(super) fn phase(&self) -> String {
        let pane = if self.stage == Stage::UnprobedSettings {
            self.cadence.current.as_ref().map(|v| v.section)
        } else {
            self.panes.trial.as_ref().map(|v| v.section)
        };
        format!(
            "{:?} / pane {pane:?} / rapid index {}",
            self.stage, self.rapid_index
        )
    }

    /// Seed resize evidence stays static. Only the separate real HWND route
    /// burst opts into measuring secondary empty-state entrances.
    pub fn permits_drive_empty_motion(&self) -> bool {
        self.stage == Stage::RapidDrive
    }

    pub fn has_started_animation(&self) -> bool {
        self.stage == Stage::Returning
    }

    pub(super) fn panes_report(&self) -> serde_json::Value {
        serde_json::json!({
            "full_sections": self.panes.full_sections,
            "reduced_sections": self.panes.reduced_sections,
            "stopped_sections": self.panes.stopped_sections,
            "corner_checks": self.panes.corner_checks,
            "timing": interval_report(self.panes.timed_frames, &self.panes.gaps),
            "timing_note": "Separate visual proof; HWND corner and body pixel readbacks add work between this pass's paints.",
            "unprobed_cadence": self.cadence.report(),
        })
    }
}

pub(super) fn forced_policy() -> Option<crate::motion::Policy> {
    if expected_reopen() {
        Some(crate::motion::Policy::Reduced)
    } else if is_exercise() {
        Some(crate::motion::Policy::Full)
    } else {
        None
    }
}

fn is_exercise() -> bool {
    std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").is_some()
}
fn expected_reopen() -> bool {
    std::env::var_os("RE_TELEDRIVE_EXPECT_DARK_REOPEN").is_some_and(|v| v == "1")
}
fn evidence_dir() -> Result<PathBuf, String> {
    let Some(dir) = std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").map(PathBuf::from) else {
        return Err("Missing visual smoke output.".into());
    };
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("The visual smoke directory is invalid.".into());
    }
    Ok(dir)
}

unsafe fn click(h: HWND, r: Rect) -> Result<(), String> {
    button_message(h, r, WM_LBUTTONUP)
}
unsafe fn button_message(h: HWND, r: Rect, message: u32) -> Result<(), String> {
    let x = r.x + r.w / 2;
    let y = r.y + r.h / 2;
    let position = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .ok_or("The settings smoke target is outside native mouse coordinates.")?;
    let packed = (position.0 as u16 as isize) | ((position.1 as u16 as isize) << 16);
    if PostMessageW(
        h,
        message,
        if message == WM_LBUTTONDOWN { 1 } else { 0 },
        packed,
    ) == 0
    {
        return Err("Could not send the settings smoke click.".into());
    }
    Ok(())
}
unsafe fn click_panel(h: HWND, s: &State, hit: SettingsHit) -> Result<(), String> {
    let l = s.settings_layout(h);
    let wanted = l
        .targets()
        .iter()
        .find(|target| target.hit == hit)
        .ok_or_else(|| format!("Settings smoke target missing: {hit:?}."))?;
    click(h, wanted.rect)
}
#[derive(Default)]
struct PaneProof {
    index: usize,
    trial: Option<PaneTrial>,
    corners: Vec<u32>,
    full_sections: Vec<&'static str>,
    reduced_sections: Vec<&'static str>,
    stopped_sections: Vec<&'static str>,
    corner_checks: usize,
    timed_frames: usize,
    gaps: Vec<Duration>,
}
struct PaneTrial {
    section: Section,
    started: Instant,
    prior_generation: Option<u64>,
    generation: Option<u64>,
    active_presentations: usize,
    previous_present: Option<Instant>,
    first_body: Option<(f32, Vec<u32>)>,
    changed: bool,
    settled: Option<Vec<u32>>,
    stop_probe_posted: bool,
    stopped: bool,
}

impl PaneTrial {
    fn new(section: Section, prior_generation: Option<u64>) -> Self {
        Self {
            section,
            started: Instant::now(),
            prior_generation,
            generation: None,
            active_presentations: 0,
            previous_present: None,
            first_body: None,
            changed: false,
            settled: None,
            stop_probe_posted: false,
            stopped: false,
        }
    }

    /// `sample` was read for this exact WM_PAINT, not recalculated after the
    /// deadline. A prior pane may still paint before the posted click arrives.
    fn accept_present(
        &mut self,
        section: Section,
        generation: Option<u64>,
        sample: Option<Frame>,
        composited: bool,
        reduced: bool,
    ) -> Result<bool, String> {
        if section != self.section {
            return Ok(false);
        }
        let describe = |reason: &str| {
            let frame = sample.map_or_else(
                || "static".to_owned(),
                |f| {
                    format!(
                        "opacity={:.6}, offset=({:.6}, {:.6}) DIP, scale={:.6}",
                        f.opacity, f.offset_x, f.offset_y, f.scale
                    )
                },
            );
            format!(
                "Settings {section:?}: {reason} (generation={generation:?}, accepted={:?}, prior={:?}, composite={composited}, active_paints={}, static_seen={}, stop_probe={}, {frame}).",
                self.generation,
                self.prior_generation,
                self.active_presentations,
                self.settled.is_some(),
                self.stop_probe_posted
            )
        };
        let accepted = generation.ok_or_else(|| describe("paint had no accepted pane mount"))?;
        if self.prior_generation == Some(accepted) {
            return Err(describe(
                "destination paint still belonged to the preceding mount",
            ));
        }
        if self.generation.is_some_and(|prev| prev != accepted) {
            return Err(describe("paint changed the accepted pane generation"));
        }
        if sample.is_some() {
            if reduced {
                return Err(describe(
                    "Reduced Motion unexpectedly produced an active sample",
                ));
            }
            if self.settled.is_some() {
                return Err(describe("animation restarted after a static presentation"));
            }
            if !composited {
                return Err(describe(
                    "active sample was not presented by the compositor",
                ));
            }
            self.active_presentations += 1;
        } else if composited {
            return Err(describe("static sample was marked as composited motion"));
        }
        // Both active and static reports must belong to this same mount,
        // including the one deliberately repainted after the animation ends.
        self.generation = Some(accepted);
        Ok(true)
    }
}

const ALL_SECTIONS: [Section; 9] = [
    Section::Account,
    Section::Backup,
    Section::Security,
    Section::General,
    Section::Network,
    Section::Appearance,
    Section::Language,
    Section::Storage,
    Section::About,
];

fn millis(t: Duration) -> f64 {
    t.as_secs_f64() * 1000.0
}

fn report_ms(ms: f64) -> f64 {
    (ms * 1000.0).round() / 1000.0
}

fn time_quantiles(samples: &[Duration]) -> (Option<f64>, Option<f64>, Option<f64>) {
    let n = samples.len();
    if n == 0 {
        return (None, None, None);
    }
    let mut times: Vec<_> = samples.iter().copied().map(millis).collect();
    times.sort_by(f64::total_cmp);
    let median = if n % 2 == 0 {
        (times[n / 2 - 1] + times[n / 2]) / 2.0
    } else {
        times[n / 2]
    };
    (
        Some(report_ms(median)),
        Some(report_ms(times[(n * 95).div_ceil(100) - 1])),
        Some(report_ms(times[n - 1])),
    )
}

fn interval_report(presentations: usize, gaps: &[Duration]) -> serde_json::Value {
    let (median, p95, max) = time_quantiles(gaps);
    let n = gaps.len();
    let estimated_slots = gaps
        .iter()
        .copied()
        .map(millis)
        .map(|gap| (gap / (1000.0 / 60.0)).round().max(1.0) as usize)
        .sum::<usize>();
    serde_json::json!({
        "kind": "consecutive HWND EndPaint timestamps within the same pane transition; not display FPS",
        "presented_frames": presentations,
        "interval_samples": n,
        "median_ms": median,
        "p95_ms": p95,
        "max_ms": max,
        "estimated_nominal_16_7ms_slots": estimated_slots,
        "estimated_extra_nominal_16_7ms_slots": estimated_slots.saturating_sub(n)
    })
}

fn paint_duration_report(durations: &[Duration]) -> serde_json::Value {
    let (median, p95, max) = time_quantiles(durations);
    serde_json::json!({
        "kind": "elapsed monotonic wall time from native WM_PAINT entry through EndPaint (not CPU time or compositor present latency)",
        "sample_count": durations.len(),
        "median_ms": median,
        "p95_ms": p95,
        "max_ms": max,
    })
}

const CADENCE_SECTIONS: [Section; 4] = [
    Section::Account,
    Section::Backup,
    Section::Appearance,
    Section::Language,
];

#[derive(Default)]
struct CadenceProof {
    current: Option<CadenceMount>,
    complete: Vec<CadenceMount>,
}

struct CadenceMount {
    section: Section,
    posted: Instant,
    prior_generation: u64,
    generation: Option<u64>,
    last_active: Option<Instant>,
    gaps: Vec<Duration>,
    paint_durations: Vec<Duration>,
    settled: Option<Duration>,
}

impl CadenceMount {
    fn new(section: Section, prior_generation: u64, posted: Instant) -> Self {
        Self {
            section,
            posted,
            prior_generation,
            generation: None,
            last_active: None,
            gaps: Vec::with_capacity(64),
            paint_durations: Vec::with_capacity(64),
            settled: None,
        }
    }

    fn record(
        &mut self,
        section: Section,
        generation: Option<u64>,
        active: bool,
        composited: bool,
        paint_started: Instant,
        paint_ended: Instant,
    ) -> Result<(), String> {
        if section != self.section {
            return Ok(()); // Actual prior pane may paint before the posted click.
        }
        let error = |reason: &str| {
            format!(
                "Unprobed Settings cadence {section:?}: {reason} (generation={generation:?}, accepted={:?}, prior={}, active={}, composited={composited}, active_paints={}, static_seen={}).",
                self.generation,
                self.prior_generation,
                active,
                self.paint_durations.len(),
                self.settled.is_some()
            )
        };
        let next = generation
            .filter(|g| *g != self.prior_generation)
            .ok_or_else(|| error("paint did not belong to the clicked new pane mount"))?;
        if self.generation.is_some_and(|g| g != next) {
            return Err(error("paint changed the already accepted mount"));
        }
        if composited != active {
            return Err(error("paint did not present the expected animation state"));
        }
        if active && self.settled.is_some() {
            return Err(error("motion restarted after a static paint"));
        }
        let elapsed = paint_ended
            .checked_duration_since(paint_started)
            .filter(|_| paint_started >= self.posted)
            .ok_or_else(|| error("invalid paint timestamps"))?;
        if active {
            if self.paint_durations.len() == 256 {
                return Err(error("paint sample bound exceeded"));
            }
            if let Some(last) = self.last_active {
                let gap = paint_ended
                    .checked_duration_since(last)
                    .filter(|gap| !gap.is_zero())
                    .ok_or_else(|| error("active paint timestamps did not increase"))?;
                self.gaps.push(gap);
            }
            self.last_active = Some(paint_ended);
            self.paint_durations.push(elapsed);
        } else if self.settled.is_none() {
            if self.gaps.is_empty() {
                return Err(error(
                    "static paint arrived before two actual active presents",
                ));
            }
            self.settled = Some(elapsed);
        }
        self.generation = Some(next);
        Ok(())
    }
}

impl CadenceProof {
    fn report(&self) -> serde_json::Value {
        let gaps: Vec<_> = self
            .complete
            .iter()
            .flat_map(|run| run.gaps.iter().copied())
            .collect();
        let durations: Vec<_> = self
            .complete
            .iter()
            .flat_map(|run| run.paint_durations.iter().copied())
            .collect();
        serde_json::json!({
            "kind": "Production Win32 painting in the initial synthetic offline smoke under Full Motion. No per-frame test pixel readbacks, screenshots, forced paints or logging; this is not physical display FPS or an interactive/user-PC trace.",
            "mount_count": self.complete.len(),
            "settled_sections": self.complete.iter().map(|run| run.section.key()).collect::<Vec<_>>(),
            "end_paint_intervals": interval_report(durations.len(), &gaps),
            "active_wm_paint_to_end_paint": paint_duration_report(&durations),
            "mounts": self.complete.iter().map(|run| serde_json::json!({
                "section": run.section.key(), "generation": run.generation,
                "end_paint_intervals": interval_report(run.paint_durations.len(), &run.gaps),
                "active_wm_paint_to_end_paint": paint_duration_report(&run.paint_durations),
                "first_settled_wm_paint_ms": run.settled.map(millis).map(report_ms),
            })).collect::<Vec<_>>(),
        })
    }
}

const CORNER_OFFSETS: [(i32, i32); 9] = [
    (0, 0),
    (2, 1),
    (4, 3),
    (7, 4),
    (10, 6),
    (13, 7),
    (16, 3),
    (20, 2),
    (22, 4),
];
const CORNER_NAMES: [&str; 4] = ["top-left", "top-right", "bottom-left", "bottom-right"];

/// Describe an unreadable HWND pixel without reading pixels from other windows.
/// A clip exclusion by itself does not establish what obscured the point.
unsafe fn corner_visibility(h: HWND, point: POINT, in_clip: bool) -> String {
    let mut client = RECT::default();
    let has_client = GetClientRect(h, &mut client) != 0;
    let in_client = has_client.then(|| {
        Rect::new(
            client.left,
            client.top,
            client.right - client.left,
            client.bottom - client.top,
        )
        .contains(point.x, point.y)
    });
    let mut screen = point;
    let owner = if in_client != Some(true) || ClientToScreen(h, &mut screen) == 0 {
        "not available".to_owned()
    } else {
        let found = WindowFromPoint(screen);
        if found == h {
            "expected HWND".to_owned()
        } else if found.is_null() {
            "no HWND at screen point".to_owned()
        } else if IsChild(h, found) != 0 {
            format!("own child HWND ({found:p}) covers point")
        } else {
            format!("different HWND ({found:p}) covers point")
        }
    };
    format!(
        "inside_hwnd_client={in_client:?}, in_owner_dc_clip={in_clip}, screen=({}, {}), hit={owner}",
        screen.x, screen.y
    )
}

/// Outside, antialiased edge, and inside of each fixed rounded pane corner.
/// <=7 DIP vertically excludes the scrollbar, which starts at 8 DIP.
unsafe fn corner_pixels(
    h: HWND,
    l: &crate::settings_panel::SettingsLayout,
    reference: Option<&[u32]>,
) -> Result<Vec<u32>, String> {
    let p = |n| paint::px(l.dpi, n);
    let (sheet, radius) = l
        .sheet_contour()
        .ok_or("Settings corner proof needs the native desktop sheet.")?;
    let client = l.client;
    let context = || {
        format!(
            "section={:?}, pass={}, dpi={}, radius={radius}, sheet={sheet:?}, viewport={:?}, client={client:?}",
            l.section,
            if reference.is_some() {
                "against seeded mask"
            } else {
                "initial seed"
            },
            l.dpi,
            l.viewport,
        )
    };
    if sheet.w < p(96) || sheet.h < p(40) || radius < p(16) {
        return Err(format!(
            "Settings corner proof needs the real rounded sheet ({})",
            context()
        ));
    }
    let left = sheet.x;
    let right = sheet.right() - 1;
    let top = sheet.y;
    let bottom = sheet.bottom() - 1;
    let positions = |corner: usize, point: usize| {
        let (x, y, dx, dy) = [
            (left, top, 1, 1),
            (right, top, -1, 1),
            (left, bottom, 1, -1),
            (right, bottom, -1, -1),
        ][corner];
        let (u, v) = CORNER_OFFSETS[point];
        POINT {
            x: x + dx * p(u),
            y: y + dy * p(v),
        }
    };
    let n = CORNER_OFFSETS.len();
    let color_at = |colors: &[u32], index| {
        colors
            .get(index)
            .map_or_else(|| "none".to_owned(), |c| format!("{c:#010X}"))
    };
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err(format!(
            "Could not sample the Settings window corners ({})",
            context()
        ));
    }
    let mut pixels = Vec::with_capacity(CORNER_NAMES.len() * n);
    for (corner, name) in CORNER_NAMES.iter().enumerate() {
        for (point, offset) in CORNER_OFFSETS.iter().enumerate() {
            let at = positions(corner, point);
            let color = GetPixel(dc, at.x, at.y);
            if color == u32::MAX {
                let in_clip = PtVisible(dc, at.x, at.y) != 0;
                ReleaseDC(h, dc);
                let visibility = corner_visibility(h, at, in_clip);
                let seeded = reference
                    .map_or_else(|| "none".to_owned(), |r| color_at(r, corner * n + point));
                return Err(format!(
                    "Settings {name} corner point {point} offset={offset:?} at ({}, {}) was unreadable: CLR_INVALID={color:#010X}, seed={seeded}, {visibility} ({}).",
                    at.x,
                    at.y,
                    context()
                ));
            }
            pixels.push(color);
        }
    }
    ReleaseDC(h, dc);
    for (corner, actual) in pixels.chunks_exact(n).enumerate() {
        let name = CORNER_NAMES[corner];
        let seeded = reference.and_then(|r| r.get(corner * n..(corner + 1) * n));
        if actual.iter().all(|&c| c == actual[0]) {
            let a = positions(corner, 0);
            let b = positions(corner, n - 1);
            let seed_colors = seeded.map_or_else(|| "none".to_owned(), |r| format!("{r:X?}"));
            return Err(format!(
                "Settings {name} corner had {n} readable but uniform COLORREFs {:#010X}; samples from ({}, {}) to ({}, {}), seed={seed_colors} ({}).",
                actual[0],
                a.x,
                a.y,
                b.x,
                b.y,
                context()
            ));
        }
        if let Some(seeded) = seeded
            && let Some(point) = actual.iter().zip(seeded).position(|(a, b)| a != b)
        {
            let at = positions(corner, point);
            return Err(format!(
                "Settings {name} corner point {point} offset={:?} at ({}, {}) changed COLORREF from {:#010X} to {:#010X} ({}).",
                CORNER_OFFSETS[point],
                at.x,
                at.y,
                seeded[point],
                actual[point],
                context()
            ));
        }
    }
    if reference.is_some_and(|r| r.len() != pixels.len()) {
        return Err(format!(
            "Settings corner reference had an invalid sample count ({})",
            context()
        ));
    }
    Ok(pixels)
}

fn pane_region(l: &crate::settings_panel::SettingsLayout) -> Result<Rect, String> {
    let body = l
        .motion_content()
        .ok_or("The selected Settings shell has no real body.")?;
    let v = l.viewport;
    let x = body.x.max(v.x);
    let y = body.y.max(v.y);
    let p = |n| paint::px(l.dpi, n);
    let right = body.right().min(v.right()).min(x + p(380));
    let bottom = body.bottom().min(v.bottom()).min(y + p(110));
    (right - x >= p(70) && bottom - y >= p(38))
        .then(|| Rect::new(x, y, right - x, bottom - y))
        .ok_or("The real Settings title/details did not fit within the visible pane.".into())
}

unsafe fn start_pane(h: HWND, s: &mut State, index: usize) -> Result<(), String> {
    let section = ALL_SECTIONS[index];
    if section == s.settings.active {
        return Err("Settings suite would not mount a new destination.".into());
    }
    let prior_generation = s.settings_entrance_generation();
    if s.settings_body_frame().is_some() || prior_generation.is_none() {
        return Err(format!(
            "Settings {section:?} suite requires the preceding pane's accepted static mount (previous={:?}, generation={prior_generation:?}).",
            s.settings.active
        ));
    }
    s.smoke_settings.panes.index = index;
    s.smoke_settings.panes.trial = Some(PaneTrial::new(section, prior_generation));
    s.smoke_settings.stage = Stage::AllSettings;
    click_panel(h, s, SettingsHit::Navigate(section))
}

unsafe fn start_all_panes(h: HWND, s: &mut State) -> Result<(), String> {
    let l = s.settings_layout(h);
    s.smoke_settings.panes.corners = corner_pixels(h, &l, None)?;
    start_pane(h, s, 0)
}

/// One real native navigation message per run; the normal animation clock
/// delivers all paint work, including the transition's ordinary static end.
unsafe fn start_cadence_mount(h: HWND, s: &mut State, section: Section) -> Result<(), String> {
    let prior = s
        .settings_entrance_generation()
        .filter(|_| s.settings.active != section && s.settings_body_frame().is_none())
        .ok_or("Unprobed cadence requires a preceding static Settings pane.")?;
    s.smoke_settings.cadence.current = Some(CadenceMount::new(section, prior, Instant::now()));
    s.smoke_settings.stage = Stage::UnprobedSettings;
    click_panel(h, s, SettingsHit::Navigate(section))
}

unsafe fn verify_pane_corners(
    h: HWND,
    s: &mut State,
    l: &crate::settings_panel::SettingsLayout,
) -> Result<(), String> {
    corner_pixels(h, l, Some(&s.smoke_settings.panes.corners))?;
    s.smoke_settings.panes.corner_checks += 1;
    Ok(())
}

/// Timestamp immediately after the owner presents and ends its paint.
/// Sparse body probes only until motion is proven, or at static boundaries.
unsafe fn record_all_panes(
    hwnd: HWND,
    s: &mut State,
    sample: Option<Frame>,
    composited: bool,
    timestamp: Instant,
) -> Result<(), String> {
    let l = s.settings_layout(hwnd);
    verify_pane_corners(hwnd, s, &l)?;
    let section = s.settings.active;
    let generation = s.settings_entrance_generation();
    let pane = &mut s.smoke_settings.panes;
    let Some(trial) = pane.trial.as_mut() else {
        return Ok(());
    };
    if !trial.accept_present(section, generation, sample, composited, expected_reopen())? {
        return Ok(());
    }
    if let Some(frame) = sample {
        if let Some(previous) = trial.previous_present.replace(timestamp)
            && timestamp > previous
            && pane.gaps.len() < 1024
        {
            pane.gaps.push(timestamp - previous);
        }
        pane.timed_frames += 1;
        if !trial.changed && (0.045..0.992).contains(&frame.opacity) {
            let body = burst_pixels(hwnd, pane_region(&l)?)?;
            if !body.iter().all(|p| *p == body[0]) {
                if let Some((alpha, first)) = &trial.first_body {
                    if frame.opacity > *alpha + 0.010 && body != *first {
                        trial.changed = true;
                    }
                } else {
                    trial.first_body = Some((frame.opacity, body));
                }
            }
        }
    } else {
        if trial.settled.is_none() || trial.stop_probe_posted && !trial.stopped {
            let body = burst_pixels(hwnd, pane_region(&l)?)?;
            if body.iter().all(|p| *p == body[0]) {
                return Err(format!("The real {section:?} Settings pane was blank."));
            }
            if let Some(last) = &trial.settled {
                if *last != body {
                    return Err(format!(
                        "Settings {section:?} moved after its transition was supposed to stop."
                    ));
                }
                trial.stopped = true;
            } else {
                trial.settled = Some(body);
            }
        }
    }
    Ok(())
}

const RAPID_SECTIONS: [Section; 4] = [
    Section::Network,
    Section::General,
    Section::Backup,
    Section::Appearance,
];
const RAPID_DRIVE: [Scope; 4] = [Scope::Recent, Scope::Starred, Scope::Archived, Scope::Drive];

/// Sample the actual presented client HWND immediately after EndPaint.
/// Only sample fixed non-input chrome, never the desktop or other windows.
unsafe fn header_pixels(h: HWND, dpi: u32) -> Result<Vec<u32>, String> {
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not sample the Win32 client's fixed header.".into());
    }
    let p = |v| paint::px(dpi, v);
    let mut colors = Vec::with_capacity(256);
    for y in (17..48).step_by(3) {
        for x in (75..191).step_by(4) {
            colors.push(GetPixel(dc, p(x), p(y)));
        }
    }
    ReleaseDC(h, dc);
    if colors.contains(&u32::MAX) || colors.iter().all(|px| *px == colors[0]) {
        return Err("The presented fixed header was blank or could not be read.".into());
    }
    Ok(colors)
}
unsafe fn chip_pixels(h: HWND, rect: Rect) -> Result<Vec<u32>, String> {
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not read the rendered filter button.".into());
    }
    let points = [
        rect.y + rect.h / 4,
        rect.y + rect.h / 2,
        rect.y + rect.h * 3 / 4,
    ];
    let mut result = Vec::new();
    for y in points {
        for x in rect.x..rect.right() {
            result.push(GetPixel(dc, x, y));
        }
    }
    ReleaseDC(h, dc);
    if result.is_empty() || result.contains(&u32::MAX) {
        return Err("The actual filter pixels were unavailable.".into());
    }
    Ok(result)
}

unsafe fn copy_presented(h: HWND, s: &State, name: &str) -> Result<(), String> {
    let r = s.layout(h).client;
    crate::visual_evidence::capture(h, &evidence_dir()?.join(name), r.w, r.h, |dest| {
        let dc = GetDC(h);
        if dc.is_null() {
            return false;
        }
        let ok = BitBlt(dest, 0, 0, r.w, r.h, dc, 0, 0, SRCCOPY) != 0;
        ReleaseDC(h, dc);
        ok
    })
}

/// A bounded sample of actual displayed body pixels, after a completed
/// EndPaint (never a re-render used as evidence). The panel-specific crop
/// surrounds its label/icon rather than sampling white expanse or chrome.
unsafe fn burst_pixels(h: HWND, rect: Rect) -> Result<Vec<u32>, String> {
    if rect.w < 4 || rect.h < 4 {
        return Err("Rapid motion has no visible pane to sample.".into());
    }
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not read the presented rapid-motion body.".into());
    }
    let mut pixels = Vec::with_capacity(576);
    let xstep = (rect.w / 24).max(1) as usize;
    let ystep = (rect.h / 22).max(1) as usize;
    for y in (rect.y..rect.bottom()).step_by(ystep) {
        for x in (rect.x..rect.right()).step_by(xstep) {
            pixels.push(GetPixel(dc, x, y));
        }
    }
    ReleaseDC(h, dc);
    if pixels.contains(&u32::MAX) || pixels.iter().all(|&p| p == 0x00ff_ffff) {
        return Err("Rapid motion sampled unavailable pixels or an all-white body.".into());
    }
    Ok(pixels)
}

fn burst_frame(
    smoke: &mut SettingsSmoke,
    generation: u64,
    sample: Frame,
    pixels: Vec<u32>,
) -> Result<bool, String> {
    if smoke
        .rapid_previous_generation
        .is_some_and(|prior| generation <= prior)
    {
        return Err("A previous mount was presented as the latest rapid destination.".into());
    }
    if pixels.iter().all(|px| *px == pixels[0]) || !(0.06..0.995).contains(&sample.opacity) {
        // The entering body's initial zero alpha can legitimately be all
        // sheet color. It cannot count as presentation evidence.
        return Ok(false);
    }
    match &mut smoke.rapid_body {
        Some(pane) if pane.generation == generation => {
            if sample.opacity > pane.alpha + 0.015 && pane.pixels != pixels {
                pane.moved = true;
            }
        }
        Some(_) => {
            return Err("Rapid motion accepted an unrequested extra pane generation.".into());
        }
        slot => {
            *slot = Some(BurstBody {
                generation,
                alpha: sample.opacity,
                pixels,
                moved: false,
            })
        }
    }
    Ok(true)
}

pub(super) unsafe fn record_presented(
    h: HWND,
    s: &mut State,
    empty_sample: Option<Frame>,
) -> Result<(), String> {
    match s.smoke_settings.stage {
        Stage::FilterHeld | Stage::FilterReleased => {
            let expected = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing stable filter rectangle.")?;
            let layout = s.layout(h);
            if layout.filter_press_rect(Hit::Category(0)) != Some(expected)
                || layout.hit(
                    expected.x + expected.w / 2,
                    expected.y + expected.h / 2,
                    s.ctl.snapshot(),
                ) != Hit::Category(0)
            {
                return Err("Animating the chip changed its fixed hit rectangle.".into());
            }
            if let Some((Hit::Category(0), scale)) = s.filter_press_frame()
                && (0.952..0.997).contains(&scale)
                && chip_pixels(h, expected)? != s.smoke_settings.chip_before
            {
                if s.smoke_settings.stage == Stage::FilterHeld {
                    if s.smoke_settings.filter_press_paints == 0 {
                        copy_presented(h, s, "filter-pressed.bmp")?;
                    }
                    s.smoke_settings.filter_press_paints += 1;
                } else {
                    s.smoke_settings.filter_release_paints += 1;
                }
            }
            return Ok(());
        }
        Stage::RapidSettings | Stage::RapidDrive => {}
        _ => return Ok(()),
    }
    if header_pixels(h, s.layout(h).dpi)? != s.smoke_settings.fixed_chrome {
        return Err("Fixed header pixels changed during rapid tab navigation.".into());
    }
    if s.smoke_settings.stage == Stage::RapidSettings {
        let l = s.settings_layout(h);
        verify_pane_corners(h, s, &l)?;
        let Some((section, generation, sample)) = s.smoke_settings.rapid_panel_paint.take() else {
            return Ok(());
        };
        if s.settings.active != section || s.settings_entrance_generation() != Some(generation) {
            return Err("The Settings paint did not belong to the accepted section.".into());
        }
        if RAPID_SECTIONS.get(s.smoke_settings.rapid_index) != Some(&section) {
            return Ok(());
        }
        let l = s.settings_layout(h);
        let v = State::settings_body_rect(&l);
        let inset = paint::px(l.dpi, 8);
        let region = Rect::new(
            v.x + inset,
            v.y + inset,
            (v.w - inset * 2).min(paint::px(l.dpi, 450)),
            (v.h - inset * 2).min(paint::px(l.dpi, 170)),
        );
        if burst_frame(
            &mut s.smoke_settings,
            generation,
            sample,
            burst_pixels(h, region)?,
        )? {
            s.smoke_settings.rapid_settings_paints += 1;
            s.smoke_settings.seen_settings = Some(section);
        }
    } else {
        if s.motion_frame().is_some() {
            return Err("Ordinary sidebar navigation restarted the whole Drive outlet.".into());
        }
        let scope = s.ctl.snapshot().scope;
        if RAPID_DRIVE.get(s.smoke_settings.rapid_index) != Some(&scope) {
            return Ok(());
        }
        let Some(sample) = empty_sample else {
            return Ok(());
        };
        let generation = s
            .drive_empty_entrance_generation()
            .ok_or("An animated Drive empty-state paint had no accepted mount.")?;
        let l = s.layout(h);
        let list = l.list;
        let width = list.w.min(l.p(350));
        let height = list.h.min(l.p(180));
        let region = Rect::new(
            list.x + (list.w - width) / 2,
            list.y + (list.h - height) / 2,
            width,
            height,
        );
        if burst_frame(
            &mut s.smoke_settings,
            generation,
            sample,
            burst_pixels(h, region)?,
        )? {
            s.smoke_settings.rapid_drive_paints += 1;
            s.smoke_settings.seen_drive = Some(scope);
        }
    }
    Ok(())
}

unsafe fn drive_switch(h: HWND, s: &State, scope: Scope) -> Result<(), String> {
    let i = paint::NAV
        .iter()
        .position(|&candidate| candidate == scope)
        .ok_or("Rapid Drive smoke target was absent from the rail.")?;
    let rect = s
        .layout(h)
        .hover_rect(Hit::Nav(i))
        .ok_or("Rapid Drive smoke target had no rectangle.")?;
    click(h, rect)
}

fn chip_row(layout: Layout, snapshot: &Snapshot) -> Result<Vec<Rect>, String> {
    paint::CATEGORIES
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let hit = Hit::Category(i);
            let r = layout
                .filter_press_rect(hit)
                .ok_or("File category did not fit at desktop size.")?;
            if layout.hit(r.x + r.w / 2, r.y + r.h / 2, snapshot) != hit {
                return Err("A reflowed button's painted center has the wrong hit target.".into());
            }
            Ok(r)
        })
        .collect()
}

// Called after both real resize and repaint evidence and outside the default
// move/size loop. It posts actual mouse/key messages, never invokes setters.
unsafe fn wheel_screen_position(h: HWND, s: &State) -> Result<LPARAM, String> {
    let viewport = s.settings_layout(h).viewport;
    let mut p = POINT {
        x: viewport.x + viewport.w / 2,
        y: viewport.y + viewport.h / 2,
    };
    if viewport.w <= 0 || viewport.h <= 0 || ClientToScreen(h, &mut p) == 0 {
        return Err("The Settings wheel fixture could not locate its actual scroll panel.".into());
    }
    let x = i16::try_from(p.x).map_err(|_| "Unrepresentable Settings wheel X.")?;
    let y = i16::try_from(p.y).map_err(|_| "Unrepresentable Settings wheel Y.")?;
    Ok((x as u16 as isize) | ((y as u16 as isize) << 16))
}

pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let reopen = expected_reopen();
    if !is_exercise() && !reopen {
        return Ok(true);
    }
    if reopen {
        if s.ctl.snapshot().theme != Theme::Dark {
            return Err("The second Windows process did not read the persisted dark theme.".into());
        }
        s.smoke_settings.verified_reopen = true;
    }
    if s.ctl.has_pending() {
        return Ok(false);
    }
    let frame = s.ctl.snapshot();
    match s.smoke_settings.stage {
        Stage::Begin => {
            let l = s.layout(h);
            let rect = l
                .hover_rect(Hit::Settings)
                .ok_or("Drive settings gear is missing.")?;
            click(h, rect)?;
            s.smoke_settings.stage = Stage::Opening;
        }
        Stage::Opening if frame.scope == Scope::Settings && s.settings_body_frame().is_none() => {
            click_panel(h, s, SettingsHit::Navigate(Section::Appearance))?;
            s.smoke_settings.stage = Stage::Appearance;
        }
        Stage::Appearance if s.settings.active == Section::Appearance => {
            if reopen {
                if s.settings_body_frame().is_some() {
                    return Err("A reduced-motion tab started an animation.".into());
                }
                if s.smoke_settings.reduced_paint {
                    s.smoke_settings.reduced_verified = true;
                    start_all_panes(h, s)?;
                }
            } else if s.settings_body_frame().is_none() {
                if s.smoke_settings.tab_paints < 2 || !s.smoke_settings.tab_late {
                    return Err(format!(
                        "Settings tab animation was not drawn in two distinct states: {} frames.",
                        s.smoke_settings.tab_paints
                    ));
                }
                if s.settings_layout(h).max_scroll < 20 {
                    return Err(
                        "Cannot exercise wheel scrolling: Appearance unexpectedly fits.".into(),
                    );
                }
                let position = wheel_screen_position(h, s)?;
                if PostMessageW(h, WM_MOUSEWHEEL, (-120i16 as u16 as usize) << 16, position) == 0 {
                    return Err("Could not send the Settings wheel test.".into());
                }
                s.smoke_settings.stage = Stage::ScrollDown;
            }
        }
        Stage::ScrollDown if s.settings.scroll > 0 => {
            if !s.settings_scroll_pending() {
                if s.smoke_settings.scroll_intermediates == 0 {
                    return Err("Settings wheel jumped without any intermediate position.".into());
                }
                let position = wheel_screen_position(h, s)?;
                if PostMessageW(h, WM_MOUSEWHEEL, 120usize << 16, position) == 0 {
                    return Err("Could not reverse the Settings wheel test.".into());
                }
                s.smoke_settings.stage = Stage::ScrollUp;
            }
        }
        Stage::ScrollUp if s.settings.scroll == 0 && !s.settings_scroll_pending() => {
            click_panel(h, s, SettingsHit::SetTheme(Theme::Dark))?;
            s.smoke_settings.stage = Stage::SaveTheme;
        }
        Stage::SaveTheme if frame.theme == Theme::Dark => {
            let l = s.layout(h);
            let dc = GetDC(h);
            if dc.is_null() {
                return Ok(false);
            }
            let current = GetPixel(dc, paint::px(l.dpi, 5), paint::px(l.dpi, 5));
            ReleaseDC(h, dc);
            if current != s.colors.background {
                return Ok(false); // wait until WM_PAINT has presented the new theme
            }
            crate::visual_evidence::capture(
                h,
                &evidence_dir()?.join("settings-appearance.bmp"),
                l.client.w,
                l.client.h,
                |dc| {
                    s.paint_settings(h, dc);
                    true
                },
            )?;
            let settings = s.settings_layout(h);
            if settings.compact {
                return Err("Rapid sidebar smoke expected the ordinary desktop layout.".into());
            }
            s.smoke_settings.fixed_chrome = header_pixels(h, l.dpi)?;
            start_all_panes(h, s)?;
        }
        Stage::AllSettings => {
            let trial = s
                .smoke_settings
                .panes
                .trial
                .as_mut()
                .ok_or("Missing Settings pane trial.")?;
            let section = trial.section;
            if trial.started.elapsed() > Duration::from_secs(3) {
                return Err(format!(
                    "Native Settings motion proof timed out for {section:?} (selected={:?}, prior={:?}, accepted={:?}, active_paints={}, static_seen={}, stop_probe={}).",
                    s.settings.active,
                    trial.prior_generation,
                    trial.generation,
                    trial.active_presentations,
                    trial.settled.is_some(),
                    trial.stop_probe_posted
                ));
            }
            if trial.settled.is_none() {
                return Ok(false);
            }
            if !reopen && !trial.changed {
                return Err(format!(
                    "The native {section:?} Settings pane settled without two different intermediate body frames (generation={:?}, active_paints={}, first_nonblank_opacity={:?}).",
                    trial.generation,
                    trial.active_presentations,
                    trial.first_body.as_ref().map(|(opacity, _)| opacity)
                ));
            }
            if !trial.stop_probe_posted {
                trial.stop_probe_posted = true;
                InvalidateRect(h, null(), 0);
                return Ok(false);
            }
            if !trial.stopped {
                return Ok(false);
            }
            if s.settings_body_frame().is_some() {
                return Err(format!(
                    "Settings {section:?} remained active after a verified static repaint."
                ));
            }
            let key = section.key();
            if reopen {
                s.smoke_settings.panes.reduced_sections.push(key);
            } else {
                s.smoke_settings.panes.full_sections.push(key);
            }
            s.smoke_settings.panes.stopped_sections.push(key);
            eprintln!("[settings-pane-smoke] {key} verified (reduced={reopen})");
            if !reopen {
                let pane = &s.smoke_settings.panes;
                eprintln!(
                    "[settings-pane-timing] through {key}: {}",
                    interval_report(pane.timed_frames, &pane.gaps)
                );
            }
            let next = s.smoke_settings.panes.index + 1;
            if next < ALL_SECTIONS.len() {
                start_pane(h, s, next)?;
            } else if reopen {
                s.smoke_settings.stage = Stage::Done;
                return Ok(true);
            } else {
                start_cadence_mount(h, s, CADENCE_SECTIONS[0])?;
            }
        }
        Stage::UnprobedSettings => {
            let trial = s
                .smoke_settings
                .cadence
                .current
                .as_ref()
                .ok_or("Missing unprobed Settings cadence trial.")?;
            if trial.posted.elapsed() > Duration::from_secs(3) {
                return Err(format!(
                    "Unprobed Settings cadence timed out for {:?} (generation={:?}, selected={:?}, active_paints={}).",
                    trial.section,
                    trial.generation,
                    s.settings.active,
                    trial.paint_durations.len()
                ));
            }
            if trial.settled.is_none() {
                return Ok(false);
            }
            if s.settings_body_frame().is_some()
                || s.settings.active != trial.section
                || s.settings_entrance_generation() != trial.generation
            {
                return Err(format!(
                    "Unprobed {:?} mount did not remain static.",
                    trial.section
                ));
            }
            let proof = &mut s.smoke_settings.cadence;
            proof.complete.push(
                proof
                    .current
                    .take()
                    .ok_or("Missing completed cadence trial.")?,
            );
            if let Some(&next) = CADENCE_SECTIONS.get(proof.complete.len()) {
                start_cadence_mount(h, s, next)?;
            } else {
                eprintln!("[settings-unprobed-cadence] {}", proof.report());
                click_panel(h, s, SettingsHit::Navigate(RAPID_SECTIONS[0]))?;
                s.smoke_settings.rapid_index = 0;
                s.smoke_settings.stage = Stage::RapidSettings;
            }
        }
        Stage::RapidSettings
            if s.smoke_settings.seen_settings
                == Some(RAPID_SECTIONS[s.smoke_settings.rapid_index]) =>
        {
            if let Some(&next) = RAPID_SECTIONS.get(s.smoke_settings.rapid_index + 1) {
                if s.settings_body_frame().is_none() {
                    return Err(
                        "The rapid Settings click did not interrupt an active visible pane.".into(),
                    );
                }
                let old = s
                    .smoke_settings
                    .rapid_body
                    .take()
                    .ok_or("Missing prior Settings body pixels.")?;
                s.smoke_settings.rapid_previous_generation = Some(old.generation);
                s.smoke_settings.rapid_settings_interruptions += 1;
                s.smoke_settings.rapid_index += 1;
                s.smoke_settings.seen_settings = None;
                click_panel(h, s, SettingsHit::Navigate(next))?;
                return Ok(false);
            }
            if !s
                .smoke_settings
                .rapid_body
                .as_ref()
                .is_some_and(|p| p.moved)
            {
                if s.settings_body_frame().is_none() {
                    return Err("Latest Settings destination had no two distinct visible intermediate frames.".into());
                }
                return Ok(false);
            }
            s.smoke_settings.rapid_settings_destination_moved = true;
            let settings = s.settings_layout(h);
            let stage = if settings.compact && !s.settings.menu {
                Stage::LeavingCompactSection
            } else {
                Stage::Returning
            };
            if PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as usize, 0) == 0 {
                return Err("Could not return to Drive from Settings.".into());
            }
            s.smoke_settings.stage = stage;
            s.smoke_settings.start = Some(Instant::now());
        }
        Stage::LeavingCompactSection if s.settings.menu => {
            if PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as usize, 0) == 0 {
                return Err("Could not leave compact Settings navigation.".into());
            }
            s.smoke_settings.stage = Stage::Returning;
            s.smoke_settings.start = Some(Instant::now());
        }
        Stage::Returning if frame.scope == Scope::Drive && s.motion.is_none() => {
            let elapsed = s
                .smoke_settings
                .start
                .map(|time| time.elapsed())
                .unwrap_or_default();
            if s.smoke_settings.motion_paints < 2
                || !s.smoke_settings.late
                || elapsed < Duration::from_millis(300)
                || elapsed > Duration::from_secs(3)
            {
                return Err(format!(
                    "Drive entrance proof incomplete: {} frames, {:?}.",
                    s.smoke_settings.motion_paints, elapsed
                ));
            }
            s.smoke_settings.fixed_chrome = header_pixels(h, s.layout(h).dpi)?;
            drive_switch(h, s, RAPID_DRIVE[0])?;
            s.smoke_settings.rapid_index = 0;
            s.smoke_settings.rapid_body = None;
            s.smoke_settings.rapid_previous_generation = None;
            s.smoke_settings.stage = Stage::RapidDrive;
        }
        Stage::RapidDrive
            if s.smoke_settings.seen_drive == Some(RAPID_DRIVE[s.smoke_settings.rapid_index]) =>
        {
            if let Some(&next) = RAPID_DRIVE.get(s.smoke_settings.rapid_index + 1) {
                if !s.has_empty_transition() {
                    return Err(
                        "The rapid Drive click did not interrupt an active visible empty state."
                            .into(),
                    );
                }
                let old = s
                    .smoke_settings
                    .rapid_body
                    .take()
                    .ok_or("Missing prior Drive body pixels.")?;
                s.smoke_settings.rapid_previous_generation = Some(old.generation);
                s.smoke_settings.rapid_drive_interruptions += 1;
                s.smoke_settings.rapid_index += 1;
                s.smoke_settings.seen_drive = None;
                drive_switch(h, s, next)?;
            } else {
                if !s
                    .smoke_settings
                    .rapid_body
                    .as_ref()
                    .is_some_and(|p| p.moved)
                {
                    if !s.has_empty_transition() {
                        return Err("Latest Drive destination had no two distinct visible intermediate frames.".into());
                    }
                    return Ok(false);
                }
                s.smoke_settings.rapid_drive_destination_moved = true;
                let rect = s
                    .layout(h)
                    .filter_press_rect(Hit::Category(0))
                    .ok_or("Drive smoke needs the actual category button.")?;
                s.smoke_settings.chip_rect = Some(rect);
                s.smoke_settings.chip_row_before = chip_row(s.layout(h), s.ctl.snapshot())?;
                s.smoke_settings.chip_before = chip_pixels(h, rect)?;
                copy_presented(h, s, "filter-before.bmp")?;
                button_message(h, rect, WM_LBUTTONDOWN)?;
                s.smoke_settings.stage = Stage::FilterHeld;
            }
        }
        Stage::FilterHeld if s.smoke_settings.filter_press_paints > 0 => {
            let rect = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing filter button for release.")?;
            button_message(h, rect, WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::FilterReleased;
        }
        Stage::FilterReleased
            if s.filter_press_frame().is_none() && s.smoke_settings.filter_release_paints > 0 =>
        {
            let rect = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing released filter button.")?;
            if chip_pixels(h, rect)? != s.smoke_settings.chip_before {
                return Ok(false); // final static present is still queued
            }
            let next = s
                .layout(h)
                .filter_press_rect(Hit::Category(1))
                .ok_or("Missing alternate filter.")?;
            button_message(h, next, WM_LBUTTONDOWN)?;
            button_message(h, next, WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::CategoryReflow;
        }
        Stage::CategoryReflow if s.ctl.snapshot().category == paint::CATEGORIES[1] => {
            let after = chip_row(s.layout(h), s.ctl.snapshot())?;
            let before = &s.smoke_settings.chip_row_before;
            if after[0].w >= before[0].w || after[1].w <= before[1].w || after[1].x >= before[1].x {
                return Err(
                    "Changing categories did not move the original check-width between buttons."
                        .into(),
                );
            }
            button_message(h, after[0], WM_LBUTTONDOWN)?;
            button_message(h, after[0], WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::CategoryRestore;
        }
        Stage::CategoryRestore if s.ctl.snapshot().category == paint::CATEGORIES[0] => {
            if chip_row(s.layout(h), s.ctl.snapshot())? != s.smoke_settings.chip_row_before {
                return Err("Returning to All did not restore the original filter layout.".into());
            }
            s.smoke_settings.filter_reflow_verified = true;
            s.smoke_settings.stage = Stage::Search;
        }
        Stage::Search => {
            if search_smoke::advance(h, s)? {
                s.smoke_settings.exercised = true;
                s.smoke_settings.stage = Stage::Done;
                return Ok(true);
            }
        }
        Stage::Done => return Ok(true),
        _ => {}
    }
    Ok(false)
}

pub(super) unsafe fn record_tab(
    h: HWND,
    s: &mut State,
    sample: Option<Frame>,
    composited: bool,
    paint_started: Instant,
    paint_ended: Instant,
) -> Result<(), String> {
    if s.smoke_settings.stage == Stage::AllSettings {
        return record_all_panes(h, s, sample, composited, paint_ended);
    }
    if s.smoke_settings.stage == Stage::UnprobedSettings {
        let section = s.settings.active;
        let mounted = s.settings_entrance_generation();
        return s
            .smoke_settings
            .cadence
            .current
            .as_mut()
            .ok_or("Settings cadence paint had no pending target.")?
            .record(
                section,
                mounted,
                sample.is_some(),
                composited,
                paint_started,
                paint_ended,
            );
    }
    if s.smoke_settings.stage == Stage::ScrollDown
        && s.settings.scroll > 0
        && s.settings.scroll < s.settings_scroll_target()
    {
        s.smoke_settings.scroll_intermediates += 1;
    }
    if s.smoke_settings.stage == Stage::RapidSettings {
        s.smoke_settings.rapid_panel_paint = if composited {
            sample
                .zip(s.settings_entrance_generation())
                .map(|(frame, generation)| (s.settings.active, generation, frame))
        } else {
            None
        };
        return Ok(());
    }
    if s.smoke_settings.stage != Stage::Appearance || s.settings.active != Section::Appearance {
        return Ok(());
    }
    if expected_reopen() {
        s.smoke_settings.reduced_paint |= sample.is_none() && !composited;
        return Ok(());
    }
    if !is_exercise() || !composited {
        return Ok(());
    }
    let Some(sample) = sample else {
        return Ok(());
    };
    s.smoke_settings.tab_paints += 1;
    let name = if s.smoke_settings.tab_early.is_none() && sample.opacity < 0.86 {
        s.smoke_settings.tab_early = Some(sample.opacity);
        "tab-early.bmp"
    } else if s
        .smoke_settings
        .tab_early
        .is_some_and(|alpha| sample.opacity > alpha + 0.09)
        && sample.opacity > 0.81
        && !s.smoke_settings.tab_late
    {
        s.smoke_settings.tab_late = true;
        "tab-late.bmp"
    } else {
        return Ok(());
    };
    copy_presented(h, s, name)
}

pub(super) unsafe fn record(
    h: HWND,
    s: &mut State,
    l: Layout,
    sample: Frame,
) -> Result<(), String> {
    if !s.smoke_settings.has_started_animation() {
        return Ok(());
    }
    s.smoke_settings.motion_paints += 1;
    let name = if s.smoke_settings.early_alpha.is_none() && sample.opacity < 0.88 {
        s.smoke_settings.early_alpha = Some(sample.opacity);
        "motion-early.bmp"
    } else if s
        .smoke_settings
        .early_alpha
        .is_some_and(|early| sample.opacity > early + 0.08)
        && sample.opacity > 0.83
        && !s.smoke_settings.late
    {
        s.smoke_settings.late = true;
        "motion-late.bmp"
    } else {
        return Ok(());
    };
    crate::visual_evidence::capture(
        h,
        &evidence_dir()?.join(name),
        l.client.w,
        l.client.h,
        |dc| {
            let frame = s.ctl.snapshot();
            crate::motion_surface::composite_enter(
                dc,
                l.client,
                l.motion_body(),
                l.dpi,
                sample,
                s.colors.background,
                |surface| {
                    paint::render(
                        surface,
                        l,
                        l.client,
                        frame,
                        Hit::Nothing,
                        s.colors,
                        "",
                        auth_label(frame),
                        false,
                        false,
                    )
                    .drawn
                },
            )
        },
    )
}

#[cfg(test)]
mod pane_evidence_tests {
    use super::*;

    #[test]
    fn prior_static_paint_does_not_settle_the_new_pane() {
        let mut trial = PaneTrial::new(Section::Account, Some(7));
        assert!(
            !trial
                .accept_present(Section::Appearance, Some(7), None, false, false)
                .unwrap()
        );
        assert_eq!(trial.generation, None);
        let sample = Some(Frame {
            opacity: 0.5,
            offset_x: 0.0,
            offset_y: 6.0,
            scale: 0.995,
        });
        assert!(
            trial
                .accept_present(Section::Account, Some(8), sample, true, false)
                .unwrap()
        );
        assert_eq!(trial.generation, Some(8));
        assert_eq!(trial.active_presentations, 1);
        assert!(
            trial
                .accept_present(Section::Account, Some(8), None, false, false)
                .unwrap()
        );
        trial.settled = Some(vec![0, 1]); // real observer stores these only after checking HWND body pixels
        let error = trial
            .accept_present(Section::Account, Some(8), sample, true, false)
            .unwrap_err();
        assert!(error.contains("restarted after a static presentation"));
        let error = trial
            .accept_present(Section::Account, Some(9), None, false, false)
            .unwrap_err();
        assert!(error.contains("changed the accepted pane generation"));
    }

    #[test]
    fn active_composite_failure_reports_transform_not_restart() {
        let mut trial = PaneTrial::new(Section::Account, Some(7));
        let sample = Some(Frame {
            opacity: 0.999,
            offset_x: 0.0,
            offset_y: 0.012,
            scale: 0.99999,
        });
        let error = trial
            .accept_present(Section::Account, Some(8), sample, false, false)
            .unwrap_err();
        assert!(error.contains("not presented by the compositor"));
        for field in [
            "generation=Some(8)",
            "prior=Some(7)",
            "static_seen=false",
            "opacity=0.999000",
            "offset=(0.000000, 0.012000)",
            "scale=0.999990",
        ] {
            assert!(error.contains(field), "{field} in {error}");
        }
    }

    #[test]
    fn unprobed_cadence_keeps_wall_paint_and_end_intervals_separate_by_mount() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut first = CadenceMount::new(Section::Account, 7, start);
        first
            .record(Section::Appearance, Some(7), false, false, at(1), at(2))
            .unwrap();
        assert!(first.generation.is_none() && first.settled.is_none());
        first
            .record(Section::Account, Some(8), true, true, at(4), at(10))
            .unwrap();
        first
            .record(Section::Account, Some(8), true, true, at(24), at(30))
            .unwrap();
        first
            .record(Section::Account, Some(8), false, false, at(44), at(47))
            .unwrap();
        assert!(
            first
                .record(Section::Account, Some(8), true, true, at(48), at(54))
                .unwrap_err()
                .contains("restarted after a static paint")
        );

        let mut second = CadenceMount::new(Section::Backup, 8, at(500));
        second
            .record(Section::Backup, Some(9), true, true, at(503), at(510))
            .unwrap();
        second
            .record(Section::Backup, Some(9), true, true, at(518), at(526))
            .unwrap();
        second
            .record(Section::Backup, Some(9), false, false, at(544), at(548))
            .unwrap();
        let report = CadenceProof {
            current: None,
            complete: vec![first, second],
        }
        .report();
        assert_eq!(report["mount_count"], 2);
        assert_eq!(report["end_paint_intervals"]["presented_frames"], 4);
        assert_eq!(report["end_paint_intervals"]["interval_samples"], 2);
        assert_eq!(report["end_paint_intervals"]["median_ms"], 18.0);
        assert_eq!(report["end_paint_intervals"]["max_ms"], 20.0);
        assert_eq!(report["active_wm_paint_to_end_paint"]["sample_count"], 4);
        assert_eq!(report["active_wm_paint_to_end_paint"]["median_ms"], 6.5);
        assert_eq!(report["mounts"][1]["first_settled_wm_paint_ms"], 4.0);
    }

    #[test]
    fn unprobed_cadence_cannot_pass_on_static_fallback_or_stale_mount() {
        let at = Instant::now();
        let mut run = CadenceMount::new(Section::Account, 7, at);
        let record = |r: &mut CadenceMount, g, a, c| {
            r.record(
                Section::Account,
                Some(g),
                a,
                c,
                at,
                at + Duration::from_millis(1),
            )
        };
        assert!(
            record(&mut run, 7, true, true)
                .unwrap_err()
                .contains("clicked new pane mount")
        );
        assert!(
            record(&mut run, 8, true, false)
                .unwrap_err()
                .contains("did not present the expected")
        );
        assert!(
            record(&mut run, 8, false, false)
                .unwrap_err()
                .contains("before two actual active presents")
        );
        record(&mut run, 8, true, true).unwrap();
        assert!(
            record(&mut run, 9, true, true)
                .unwrap_err()
                .contains("already accepted mount")
        );
        assert!(run.settled.is_none());
    }

    #[test]
    fn timing_report_uses_intervals_and_not_claimed_monitor_fps() {
        let v = interval_report(
            5,
            &[
                Duration::from_millis(16),
                Duration::from_millis(17),
                Duration::from_millis(32),
                Duration::from_millis(49),
            ],
        );
        assert_eq!(v["presented_frames"], 5);
        assert_eq!(v["interval_samples"], 4);
        assert_eq!(v["median_ms"], 24.5);
        assert_eq!(v["p95_ms"], 49.0);
        assert_eq!(v["max_ms"], 49.0);
        assert_eq!(v["estimated_nominal_16_7ms_slots"], 7);
        assert_eq!(v["estimated_extra_nominal_16_7ms_slots"], 3);
        let empty = interval_report(0, &[]);
        assert!(empty["median_ms"].is_null());
        assert_eq!(empty["interval_samples"], 0);
    }
}
