//! Time real queued pointer navigation through a successful native destination WM_PAINT.
//! CI-only, fresh offline fixture. No pixel readbacks, forced paints, or monitor FPS claims.
use super::*;
use crate::{settings_model::Section, settings_panel::SettingsHit};

const ENABLE: &str = "RE_TELEDRIVE_TAB_LATENCY_SYNTHETIC";
const LIMIT: Duration = Duration::from_secs(4);

pub(super) fn fixture_enabled() -> bool {
    matches!(std::env::var(ENABLE).as_deref(), Ok("event" | "polling"))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Route {
    Drive(Scope),
    Settings(Section),
}

impl Route {
    fn key(self) -> &'static str {
        match self {
            Self::Drive(Scope::Drive) => "drive",
            Self::Drive(Scope::Recent) => "recent",
            Self::Drive(Scope::Backups) => "backups",
            Self::Drive(_) => "other-drive-route",
            Self::Settings(section) => section.key(),
        }
    }
    fn surface(self) -> &'static str {
        match self {
            Self::Drive(_) => "drive",
            Self::Settings(_) => "settings",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Paint {
    pub route: Route,
    pub generation: Option<u64>,
    /// BeginPaint damage actually covered the destination pane, not static chrome only.
    pub full_destination: bool,
    pub drawn: bool,
    /// A zero-alpha motion presentation is not yet visible destination content.
    pub visible: bool,
    pub active: bool,
    pub composited: bool,
    pub started: Instant,
    pub ended: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Size {
    Normal,
    Maximized,
}
impl Size {
    fn key(self) -> &'static str {
        match self {
            Self::Normal => "normal",
            Self::Maximized => "maximized",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Ready(Size),
    Running(Size),
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Plan {
    from: Route,
    first: Route,
    interrupt_with: Option<Route>,
}
const DRIVE: Route = Route::Drive(Scope::Drive);
const RECENT: Route = Route::Drive(Scope::Recent);
const BACKUPS: Route = Route::Drive(Scope::Backups);
const ACCOUNT: Route = Route::Settings(Section::Account);
const APPEARANCE: Route = Route::Settings(Section::Appearance);
const LANGUAGE: Route = Route::Settings(Section::Language);
const SECURITY: Route = Route::Settings(Section::Security);
const STORAGE: Route = Route::Settings(Section::Storage);
const PLANS: [Plan; 8] = [
    Plan {
        from: DRIVE,
        first: RECENT,
        interrupt_with: None,
    },
    Plan {
        from: RECENT,
        first: BACKUPS,
        interrupt_with: None,
    },
    Plan {
        from: BACKUPS,
        first: DRIVE,
        interrupt_with: None,
    },
    Plan {
        from: DRIVE,
        first: ACCOUNT,
        interrupt_with: None,
    },
    Plan {
        from: ACCOUNT,
        first: APPEARANCE,
        interrupt_with: None,
    },
    Plan {
        from: APPEARANCE,
        first: LANGUAGE,
        interrupt_with: None,
    },
    Plan {
        from: LANGUAGE,
        first: SECURITY,
        interrupt_with: Some(STORAGE),
    },
    Plan {
        from: STORAGE,
        first: DRIVE,
        interrupt_with: None,
    },
];

#[derive(Clone, Copy, Debug)]
struct First {
    frame: Paint,
}

#[derive(Debug)]
struct Trial {
    source: Route,
    target: Route,
    point: (i32, i32),
    posted_down: Instant,
    posted_up: Instant,
    received_down: Option<Instant>,
    accepted: Option<Instant>,
    old_generation: Option<u64>,
    new_generation: Option<u64>,
    first: Option<First>,
    saw_positive_composite: bool,
    dedicated_interruption_destination: bool,
    superseded_at: Option<Instant>,
    superseded_while_active: bool,
    invisible_paints: usize,
    incomplete_paints: usize,
}

impl Trial {
    fn new(
        source: Route,
        target: Route,
        point: (i32, i32),
        now: Instant,
        final_interrupt: bool,
    ) -> Self {
        Self {
            source,
            target,
            point,
            posted_down: now,
            posted_up: now,
            received_down: None,
            accepted: None,
            old_generation: None,
            new_generation: None,
            first: None,
            saw_positive_composite: false,
            dedicated_interruption_destination: final_interrupt,
            superseded_at: None,
            superseded_while_active: false,
            invisible_paints: 0,
            incomplete_paints: 0,
        }
    }

    fn press(&mut self, at: Instant) -> Result<(), String> {
        if at < self.posted_down || self.received_down.is_some() {
            return Err(format!(
                "Invalid queued WM_LBUTTONDOWN for {:?}.",
                self.target
            ));
        }
        self.received_down = Some(at);
        Ok(())
    }

    fn accept(
        &mut self,
        source: Route,
        hit: Route,
        generation: Option<u64>,
        at: Instant,
    ) -> Result<(), String> {
        if source != self.source
            || hit != self.target
            || self.accepted.is_some()
            || at < self.posted_up
            || self.received_down.is_none_or(|down| down > at)
        {
            return Err(format!(
                "Actual native release did not accept expected {:?} -> {:?}: source={source:?}, hit={hit:?}, down_seen={}.",
                self.source,
                self.target,
                self.received_down.is_some()
            ));
        }
        self.accepted = Some(at);
        self.old_generation = generation;
        Ok(())
    }

    fn supersede(
        &mut self,
        mounted_generation: Option<u64>,
        was_active: bool,
        at: Instant,
    ) -> Result<(), String> {
        if self.accepted.is_none_or(|accept| accept > at) || self.superseded_at.is_some() {
            return Err(
                "Tab latency attempted to supersede an unaccepted or already superseded click."
                    .into(),
            );
        }
        let mounted = mounted_generation
            .filter(|g| self.old_generation != Some(*g))
            .ok_or("Interrupted native Settings click did not establish a distinct generation.")?;
        if self.new_generation.is_some_and(|g| g != mounted) || !was_active {
            return Err("Interrupted native Settings destination was not on its accepted active generation.".into());
        }
        self.new_generation = Some(mounted);
        self.superseded_at = Some(at);
        self.superseded_while_active = true;
        Ok(())
    }

    fn record(&mut self, sample: Paint) -> Result<(), String> {
        let Some(accepted) = self.accepted else {
            return Ok(());
        };
        if sample.route != self.target || sample.started < accepted || self.superseded_at.is_some()
        {
            return Ok(());
        }
        if sample.ended < sample.started {
            return Err("Invalid timing around native destination EndPaint.".into());
        }
        if !sample.drawn || !sample.full_destination {
            self.incomplete_paints += 1;
            return Ok(());
        }
        let new = sample.generation.filter(|generation| self.old_generation != Some(*generation))
            .ok_or_else(|| format!("Successful native {:?} paint did not identify a newly accepted generation (old={:?}, painted={:?}).", self.target, self.old_generation, sample.generation))?;
        if self.new_generation.is_some_and(|seen| seen != new) {
            return Err(format!(
                "Native {:?} changed its accepted generation during a single click.",
                self.target
            ));
        }
        self.new_generation = Some(new);
        if !sample.visible {
            if self.first.is_some() {
                return Err(
                    "Accepted native destination became invisible again on its own generation."
                        .into(),
                );
            }
            self.invisible_paints += 1;
            return Ok(());
        }
        self.saw_positive_composite |= sample.active && sample.composited;
        if self.first.is_none() {
            self.first = Some(First { frame: sample });
        }
        Ok(())
    }

    fn accepted_to_first(&self) -> Option<Duration> {
        self.first?
            .frame
            .ended
            .checked_duration_since(self.accepted?)
    }

    fn report(&self, size: Size) -> serde_json::Value {
        let frame = self.first.as_ref().map(|first| first.frame);
        let ended = frame.map(|paint| paint.ended);
        let elapsed = |from: Option<Instant>, to: Option<Instant>| {
            to.zip(from)
                .and_then(|(b, a)| b.checked_duration_since(a))
                .map(ms)
        };
        serde_json::json!({
            "window": size.key(), "surface": self.target.surface(), "from": self.source.key(), "to": self.target.key(),
            "outcome": match (self.first.is_some(), self.superseded_at.is_some()) {
                (true, true) => "painted_before_superseded", (false, true) => "superseded_without_visible_paint",
                (true, false) => "painted", (false, false) => "not_measured",
            },
            "prior_generation": self.old_generation, "destination_generation": self.new_generation,
            "posted_down_to_message_ms": elapsed(Some(self.posted_down), self.received_down),
            "posted_up_to_accepted_ms": elapsed(Some(self.posted_up), self.accepted),
            "received_down_to_accepted_ms": elapsed(self.received_down, self.accepted),
            "received_down_to_first_end_paint_ms": elapsed(self.received_down, ended),
            "accepted_to_first_end_paint_ms": self.accepted_to_first().map(ms),
            "posted_down_to_first_end_paint_ms": elapsed(Some(self.posted_down), ended),
            "accepted_to_first_paint_start_ms": elapsed(self.accepted, frame.map(|f| f.started)),
            "first_wm_paint_wall_ms": elapsed(frame.map(|f| f.started), ended),
            "first_paint_path": frame.map(|f| match (f.active,f.composited) {
                (true, true) => "animated_composite", (true,false) => "ordinary_fallback", (_,_) => "ordinary_static",
            }),
            "saw_visible_active_composite": self.saw_positive_composite,
            "accepted_to_superseded_ms": elapsed(self.accepted, self.superseded_at),
            "superseded_while_active": self.superseded_while_active,
            "invisible_destination_paints_before_first": self.invisible_paints,
            "incomplete_destination_paints": self.incomplete_paints,
        })
    }
}

#[derive(Debug)]
struct Batch {
    prepared_at: Instant,
    geometry: u64,
    active: Option<usize>,
    trials: Vec<Trial>,
}

#[derive(Clone, Copy, Debug)]
struct ClientSize {
    size: Size,
    w: i32,
    h: i32,
    dpi: u32,
}

/// `enabled` is set by the live test runner only after the initial fresh-offline guard.
#[derive(Default)]
pub(super) struct TabLatencySmoke {
    enabled: bool,
    stage: Option<Stage>,
    batch: Option<Batch>,
    plan: usize,
    complete: Vec<(Size, Trial)>,
    sizes: Vec<ClientSize>,
    last_baseline: Option<(u64, Route)>,
    maximize_requested: Option<(u64, Instant)>,
}

impl TabLatencySmoke {
    pub(super) fn measuring(&self) -> bool {
        self.enabled && self.stage != Some(Stage::Done)
    }
    pub(super) fn wants_drive_motion(&self) -> bool {
        self.measuring()
    }
    pub(super) fn phase(&self) -> String {
        format!(
            "{:?}, step {}, accepted={}, expected={:?}",
            self.stage,
            self.plan,
            self.batch.as_ref().and_then(|b| b.active).is_some(),
            self.batch
                .as_ref()
                .and_then(|b| b.trials.last())
                .map(|t| t.target)
        )
    }
    pub(super) fn report(&self) -> serde_json::Value {
        let measures = |size: Option<Size>, surface: Option<&str>| {
            let trials = self.complete.iter().filter(|(sz, t)| {
                size.is_none_or(|v: Size| v == *sz)
                    && surface.is_none_or(|v: &str| v == t.target.surface())
            });
            latencies(trials.filter_map(|(_, t)| t.accepted_to_first()).collect())
        };
        serde_json::json!({
            "verified": self.stage == Some(Stage::Done),
            "kind": "Actual queued pointer WM_LBUTTONDOWN and accepted native WM_LBUTTONUP through first visible, complete destination EndPaint. Synthetic offline empty catalog; no test readbacks or forced paints in the routing sample. This is not DWM scanout, physical display latency or FPS.",
            "window_sizes": self.sizes.iter().map(|s| serde_json::json!({"window":s.size.key(),"client_width":s.w,"client_height":s.h,"dpi":s.dpi})).collect::<Vec<_>>(),
            "accepted_to_first_end_paint": measures(None,None),
            "normal_drive": measures(Some(Size::Normal),Some("drive")),
            "normal_settings": measures(Some(Size::Normal),Some("settings")),
            "maximized_drive": measures(Some(Size::Maximized),Some("drive")),
            "maximized_settings": measures(Some(Size::Maximized),Some("settings")),
            "superseded_without_visible_paint": self.complete.iter().filter(|(_,t)| t.superseded_at.is_some() && t.first.is_none()).count(),
            "trials": self.complete.iter().map(|(size,trial)| trial.report(*size)).collect::<Vec<_>>(),
        })
    }
}

fn ms(value: Duration) -> f64 {
    (value.as_secs_f64() * 1_000_000.0).round() / 1000.0
}

fn latencies(mut sorted: Vec<Duration>) -> serde_json::Value {
    sorted.sort_unstable();
    let n = sorted.len();
    let median = (n > 0).then(|| {
        if n % 2 == 0 {
            (ms(sorted[n / 2 - 1]) + ms(sorted[n / 2])) / 2.0
        } else {
            ms(sorted[n / 2])
        }
    });
    serde_json::json!({"samples":n,"median_ms":median,"p95_ms":(n>0).then(|| ms(sorted[(n*95).div_ceil(100)-1])),"max_ms":sorted.last().copied().map(ms)})
}

fn current_route(s: &State) -> Route {
    let scope = s.ctl.snapshot().scope;
    if scope == Scope::Settings {
        Route::Settings(s.settings.active)
    } else {
        Route::Drive(scope)
    }
}
fn generation_for(s: &State, dest: Route) -> Option<u64> {
    match dest {
        Route::Drive(_) => s.drive_empty_entrance_generation(),
        Route::Settings(_) => s.settings_entrance_generation(),
    }
}

pub(super) fn observe_down(s: &mut State, x: i32, y: i32, at: Instant) -> Result<(), String> {
    if let Some(batch) = s.smoke_tab_latency.batch.as_mut()
        && let Some(trial) = batch
            .trials
            .iter_mut()
            .find(|t| t.point == (x, y) && t.received_down.is_none())
    {
        trial.press(at)?;
    }
    Ok(())
}

pub(super) fn observe_drive_release(
    s: &mut State,
    hit: Hit,
    x: i32,
    y: i32,
    at: Instant,
) -> Result<(), String> {
    let dest = match hit {
        Hit::Nav(i) => paint::NAV.get(i).map(|&scope| {
            if scope == Scope::Settings {
                ACCOUNT
            } else {
                Route::Drive(scope)
            }
        }),
        Hit::Settings | Hit::AccountAvatar => Some(ACCOUNT),
        _ => None,
    };
    observe_release(s, dest, x, y, at)
}

pub(super) fn observe_settings_release(
    s: &mut State,
    hit: SettingsHit,
    x: i32,
    y: i32,
    at: Instant,
) -> Result<(), String> {
    let dest = match hit {
        SettingsHit::Navigate(section) => Some(Route::Settings(section)),
        SettingsHit::Back => Some(DRIVE),
        _ => None,
    };
    observe_release(s, dest, x, y, at)
}

fn observe_release(
    s: &mut State,
    hit: Option<Route>,
    x: i32,
    y: i32,
    at: Instant,
) -> Result<(), String> {
    let Some(index) = s.smoke_tab_latency.batch.as_ref().and_then(|b| {
        b.trials
            .iter()
            .position(|t| t.point == (x, y) && t.accepted.is_none())
    }) else {
        return Ok(());
    };
    let source = current_route(s);
    let hit = hit.ok_or("Measured native release expected an ordinary tab when real hit-test resolved something else.")?;
    let generation = generation_for(s, hit);
    let source_generation = generation_for(s, source);
    let source_active = matches!(source, Route::Settings(_)) && s.settings_body_frame().is_some();
    let batch = s
        .smoke_tab_latency
        .batch
        .as_mut()
        .ok_or("Missing native latency batch.")?;
    if batch.geometry != s.geometry_seq || batch.active.is_some_and(|active| index != active + 1) {
        return Err("Native timing input hit a moved window or an out-of-order click.".into());
    }
    batch.trials[index].accept(source, hit, generation, at)?;
    if let Some(previous) = batch.active {
        batch.trials[previous].supersede(source_generation, source_active, at)?;
    } else if index != 0 {
        return Err("Native tab interruption was accepted before its predecessor.".into());
    }
    batch.active = Some(index);
    Ok(())
}

pub(super) fn record_paint(s: &mut State, paint: Paint) -> Result<(), String> {
    let geom = s.geometry_seq;
    let proof = &mut s.smoke_tab_latency;
    if paint.drawn
        && paint.visible
        && paint.full_destination
        && paint.route == DRIVE
        && !paint.active
    {
        proof.last_baseline = Some((geom, paint.route));
    }
    if let Some(batch) = proof.batch.as_mut() {
        if batch.geometry != geom {
            return Err("Actual HWND geometry changed during a measured pointer click.".into());
        }
        if let Some(active) = batch.active {
            if paint.drawn
                && paint.visible
                && paint.full_destination
                && batch.trials[..active].iter().any(|t| {
                    t.target == paint.route
                        && t.new_generation == paint.generation
                        && t.superseded_at.is_some_and(|at| paint.started >= at)
                })
            {
                return Err("An abandoned native Settings generation painted after a successor was accepted.".into());
            }
            batch.trials[active].record(paint)?;
        }
    }
    Ok(())
}

unsafe fn nav_rect(h: HWND, s: &State, from: Route, to: Route) -> Result<Rect, String> {
    let rect = match (from, to) {
        (Route::Settings(_), Route::Settings(section)) => s
            .settings_layout(h)
            .targets()
            .iter()
            .find(|t| t.hit == SettingsHit::Navigate(section))
            .map(|t| t.rect),
        (Route::Settings(_), DRIVE) => s
            .settings_layout(h)
            .targets()
            .iter()
            .find(|t| t.hit == SettingsHit::Back)
            .map(|t| t.rect),
        (Route::Drive(_), ACCOUNT) => s.layout(h).hover_rect(Hit::Settings),
        (Route::Drive(_), Route::Drive(scope)) => paint::NAV
            .iter()
            .position(|&nav| nav == scope)
            .and_then(|index| s.layout(h).hover_rect(Hit::Nav(index))),
        _ => None,
    };
    rect.filter(|r| r.w > 0 && r.h > 0)
        .ok_or_else(|| format!("No actual native tab hit target for {from:?} -> {to:?}."))
}

unsafe fn post_click(h: HWND, trial: &mut Trial) -> Result<(), String> {
    let (x, y) = trial.point;
    let coords = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .map(|(x, y)| x as u16 as isize | ((y as u16 as isize) << 16))
        .ok_or("Native latency click lies outside Win32 packed coordinates.")?;
    trial.posted_down = Instant::now();
    if PostMessageW(h, WM_LBUTTONDOWN, 1, coords) == 0 {
        return Err("Could not queue the native tab press.".into());
    }
    trial.posted_up = Instant::now();
    if PostMessageW(h, WM_LBUTTONUP, 0, coords) == 0 {
        return Err("Could not queue the native tab release.".into());
    }
    Ok(())
}

unsafe fn begin(h: HWND, s: &mut State, plan: Plan, now: Instant) -> Result<(), String> {
    let route = current_route(s);
    if route != plan.from {
        return Err(format!(
            "Native latency route started in {route:?}, expected {:?}.",
            plan.from
        ));
    }
    let hit = nav_rect(h, s, plan.from, plan.first)?;
    let center = |r: Rect| (r.x + r.w / 2, r.y + r.h / 2);
    let mut trials = Vec::with_capacity(2);
    trials.push(Trial::new(plan.from, plan.first, center(hit), now, false));
    if let Some(successor) = plan.interrupt_with {
        let rect = nav_rect(h, s, plan.first, successor)?;
        if center(rect) == center(hit) {
            return Err("Interruption requires two distinct real tab controls.".into());
        }
        trials.push(Trial::new(plan.first, successor, center(rect), now, true));
    }
    // Both pairs share the actual window's message queue. Win32 may paint the
    // first one naturally; no extra drawing or waiting on the abandoned click.
    for trial in &mut trials {
        post_click(h, trial)?;
    }
    s.smoke_tab_latency.batch = Some(Batch {
        prepared_at: now,
        geometry: s.geometry_seq,
        active: None,
        trials,
    });
    Ok(())
}

/// Call from the normal outer pump outside GetMessage/BeginPaint and before
/// the monitor's frame-clock bookkeeping. Tests do not invalidate the HWND.
pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let now = Instant::now();
    if s.smoke_tab_latency.stage.is_none() {
        if !s.smoke || s.ctl.snapshot().mode != crate::state::Mode::Offline || !fixture_enabled() {
            return Err(
                "Tab latency requires an explicitly enabled isolated offline smoke.".into(),
            );
        }
        let frame = s.ctl.snapshot();
        if frame.scope != Scope::Drive || frame.path() != "/" || !frame.rows.is_empty() {
            return Err("Tab latency requires the fresh empty ordinary Drive fixture.".into());
        }
        s.smoke_tab_latency.enabled = true;
        s.smoke_tab_latency.stage = Some(Stage::Ready(Size::Normal));
    }
    let Some(stage) = s.smoke_tab_latency.stage else {
        return Ok(false);
    };
    match stage {
        Stage::Ready(size) => {
            let maximized = IsZoomed(h) != 0;
            if size == Size::Normal && maximized {
                return Err("Tab latency expected an actual normal-size HWND first.".into());
            }
            if let Some((prior, requested)) = s.smoke_tab_latency.maximize_requested {
                if now.saturating_duration_since(requested) > LIMIT {
                    return Err(
                        "Native maximize did not produce a new painted Drive client.".into(),
                    );
                }
                if !maximized || s.geometry_seq <= prior {
                    return Ok(false);
                }
            }
            let actual = Some((s.geometry_seq, DRIVE));
            let ordinary_full_drive = s
                .last_full_paint
                .as_ref()
                .is_some_and(|p| p.scope == Scope::Drive && p.geometry == s.geometry_seq);
            if s.smoke_tab_latency.last_baseline != actual && !ordinary_full_drive {
                return Ok(false);
            }
            let l = s.layout(h);
            if l.client.w <= 0 || l.client.h <= 0 {
                return Err("Native tab latency fixture has no visible client.".into());
            }
            if let Some(first) = s.smoke_tab_latency.sizes.first()
                && (l.client.w < first.w
                    || l.client.h < first.h
                    || (l.client.w == first.w && l.client.h == first.h))
            {
                return Err("Native maximize did not enlarge the measured client.".into());
            }
            s.smoke_tab_latency.sizes.push(ClientSize {
                size,
                w: l.client.w,
                h: l.client.h,
                dpi: l.dpi,
            });
            s.smoke_tab_latency.stage = Some(Stage::Running(size));
            begin(h, s, PLANS[0], now)?;
        }
        Stage::Running(size) => {
            let batch = s
                .smoke_tab_latency
                .batch
                .as_ref()
                .ok_or("Missing queued native tab batch.")?;
            if now.saturating_duration_since(batch.prepared_at) > LIMIT {
                return Err(format!(
                    "Native click-to-paint trial timed out: {}, detail={:?}.",
                    s.smoke_tab_latency.phase(),
                    batch.trials
                ));
            }
            let trial = batch
                .trials
                .last()
                .ok_or("Missing final measured tab click.")?;
            if trial.first.is_none() {
                return Ok(false);
            }
            let moving = s.frame_clock.roles() & frame_clock::MOTION != 0;
            if moving {
                return Ok(false);
            }
            if trial.dedicated_interruption_destination && !trial.saw_positive_composite {
                return Err("Latest interrupted Settings destination never presented a visible active generation.".into());
            }
            if current_route(s) != trial.target {
                return Err("Native click-to-paint settled on a different destination.".into());
            }
            let proof = &mut s.smoke_tab_latency;
            let finished = proof
                .batch
                .take()
                .ok_or("Missing completed native tab batch.")?;
            proof
                .complete
                .extend(finished.trials.into_iter().map(|t| (size, t)));
            proof.plan += 1;
            if let Some(&next) = PLANS.get(proof.plan) {
                begin(h, s, next, now)?;
            } else if size == Size::Normal {
                proof.plan = 0;
                proof.stage = Some(Stage::Ready(Size::Maximized));
                proof.maximize_requested = Some((s.geometry_seq, now));
                if PostMessageW(h, WM_SYSCOMMAND, SC_MAXIMIZE as usize, 0) == 0 {
                    return Err(
                        "Could not queue standard native maximize for the second latency pass."
                            .into(),
                    );
                }
            } else {
                proof.stage = Some(Stage::Done);
                eprintln!(
                    "[native-tab-latency] 2 sizes, {} accepted clicks",
                    proof.complete.len()
                );
                return Ok(true);
            }
        }
        Stage::Done => return Ok(true),
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(from: Route, to: Route, old: u64, start: Instant) -> Trial {
        let mut click = Trial::new(from, to, (100, 120), start, false);
        click.press(start + Duration::from_millis(2)).unwrap();
        click
            .accept(from, to, Some(old), start + Duration::from_millis(4))
            .unwrap();
        click
    }
    fn rendered(route: Route, generation: u64, t: Instant) -> Paint {
        Paint {
            route,
            generation: Some(generation),
            full_destination: true,
            drawn: true,
            visible: true,
            active: true,
            composited: true,
            started: t + Duration::from_millis(5),
            ended: t + Duration::from_millis(9),
        }
    }

    #[test]
    fn first_measurable_destination_must_actually_draw_visible_new_content() {
        let at = Instant::now();
        let mut clicked = fixture(DRIVE, RECENT, 7, at);
        clicked.record(rendered(DRIVE, 7, at)).unwrap();
        clicked
            .record(Paint {
                full_destination: false,
                ..rendered(RECENT, 8, at)
            })
            .unwrap();
        clicked
            .record(Paint {
                drawn: false,
                ..rendered(RECENT, 8, at)
            })
            .unwrap();
        clicked
            .record(Paint {
                visible: false,
                ..rendered(RECENT, 8, at)
            })
            .unwrap();
        assert!(clicked.first.is_none());
        assert!(clicked.record(rendered(RECENT, 7, at)).is_err());
        clicked.record(rendered(RECENT, 8, at)).unwrap();
        assert_eq!(clicked.accepted_to_first(), Some(Duration::from_millis(5)));
        assert_eq!(clicked.incomplete_paints, 2);
        assert_eq!(clicked.invisible_paints, 1);
        assert!(clicked.record(rendered(RECENT, 9, at)).is_err());
        let value = clicked.report(Size::Normal);
        assert_eq!(value["received_down_to_first_end_paint_ms"], 7.0);
        assert_eq!(value["accepted_to_first_end_paint_ms"], 5.0);
    }

    #[test]
    fn interrupted_generation_has_no_fabricated_presentation_latency() {
        let at = Instant::now();
        let mut abandoned = fixture(LANGUAGE, SECURITY, 12, at);
        assert!(
            abandoned
                .supersede(Some(12), true, at + Duration::from_millis(8))
                .is_err()
        );
        assert!(
            abandoned
                .supersede(Some(13), false, at + Duration::from_millis(8))
                .is_err()
        );
        abandoned
            .supersede(Some(13), true, at + Duration::from_millis(8))
            .unwrap();
        abandoned.record(rendered(SECURITY, 13, at)).unwrap();
        let r = abandoned.report(Size::Maximized);
        assert_eq!(r["outcome"], "superseded_without_visible_paint");
        assert_eq!(r["destination_generation"], 13);
        assert!(r["accepted_to_first_end_paint_ms"].is_null());
        assert_eq!(r["accepted_to_superseded_ms"], 4.0);
    }

    #[test]
    fn cannot_accept_an_unobserved_or_misrouted_pointer_release() {
        let at = Instant::now();
        let mut click = Trial::new(DRIVE, RECENT, (1, 2), at, false);
        assert!(click.accept(DRIVE, RECENT, Some(1), at).is_err());
        click.press(at).unwrap();
        assert!(click.accept(DRIVE, BACKUPS, Some(1), at).is_err());
        assert!(click.accept(RECENT, RECENT, Some(1), at).is_err());
        click.accept(DRIVE, RECENT, Some(1), at).unwrap();
    }
}
