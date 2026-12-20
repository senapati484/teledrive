// SPDX-License-Identifier: GPL-3.0-only
//! The synthetic Windows HWND must retain an inert Create button in Backups.
use super::*;
use crate::state::{Mode, Row, TransferNotice};
use crate::theme::{color, mix};

const LIMIT: Duration = Duration::from_secs(3);
const CLICK_BARRIER: Duration = Duration::from_millis(80);
const POPUP_WATCH: usize = 0x5254_4352;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Begin,
    EnteringBackups,
    ClickingDisabled,
    ReturningToDrive,
    Complete,
}

#[derive(PartialEq, Eq)]
struct Catalog {
    rows: Vec<Row>,
    folders: Vec<Row>,
    usage: u64,
    transfer: Option<(u64, TransferNotice)>,
}
impl Catalog {
    fn fixture(frame: &Snapshot) -> Result<Self, String> {
        // Called before the large scroll seed, on the synthetic profile only.
        if frame.rows.len() > 64 || frame.folders.len() > 64 || frame.selected.len() > 64 {
            return Err(
                "Create smoke requires the small disposable catalog before scroll seeding.".into(),
            );
        }
        Ok(Self {
            rows: frame.rows.clone(),
            folders: frame.folders.clone(),
            usage: frame.usage_bytes,
            transfer: frame.transfer_notice,
        })
    }
}

#[derive(Default)]
pub(super) struct CreateSmoke {
    phase: Phase,
    started: Option<Instant>,
    serial_before: u64,
    phase_at: Option<Instant>,
    anchor: Option<Rect>,
    drive: Option<Catalog>,
    backups: Option<Catalog>,
    backups_selection: Vec<String>,
    popup_watch: Option<PopupWatch>,
    popup_ticks: u8,
    foreground: bool,
    pixels: usize,
    dpi: u32,
    dark: bool,
    click_pairs: u8,
    inert: bool,
    drive_unchanged: bool,
}
impl CreateSmoke {
    pub(super) fn report(&self) -> serde_json::Value {
        let passed = self.phase == Phase::Complete;
        serde_json::json!({
            "status": if passed { "passed" } else { "not_run" },
            "stable_anchor": passed,
            "pixel_checks": self.pixels,
            "backups_click_inert": self.inert,
            "drive_catalog_unchanged": self.drive_unchanged,
            "drive_hit_restored": passed,
            "popup_observation_ticks": self.popup_ticks,
            "owner_foreground_before_click": self.foreground,
            "drive_menu_open_tested": false,
            "queued_button_pairs": self.click_pairs,
            "theme": if self.dark { "dark" } else { "light" },
            "dpi": self.dpi,
        })
    }
    fn next(&mut self, phase: Phase, serial: u64, now: Instant) {
        self.phase = phase;
        self.serial_before = serial;
        self.phase_at = Some(now);
    }
}

#[derive(Clone, Copy, Default)]
struct WatchState {
    owner: usize,
    ticks: u8,
    popup_seen: bool,
}
thread_local! {
    static WATCH: Cell<WatchState> = const { Cell::new(WatchState { owner: 0, ticks: 0, popup_seen: false }) };
}
struct PopupWatch(HWND);
impl PopupWatch {
    unsafe fn arm(owner: HWND) -> Result<Self, String> {
        if WATCH.with(|watch| watch.get().owner != 0) {
            return Err("Create smoke popup observer was already armed.".into());
        }
        WATCH.with(|watch| {
            watch.set(WatchState {
                owner: owner as usize,
                ..Default::default()
            })
        });
        if unsafe { SetTimer(owner, POPUP_WATCH, 25, Some(observe_owned_popup)) } == 0 {
            WATCH.with(|watch| watch.set(WatchState::default()));
            return Err("Could not arm the Create smoke's own-window popup observer.".into());
        }
        Ok(Self(owner))
    }
}
impl Drop for PopupWatch {
    fn drop(&mut self) {
        WATCH.with(|watch| {
            if watch.get().owner == self.0 as usize {
                watch.set(WatchState::default());
                unsafe { KillTimer(self.0, POPUP_WATCH) };
            }
        });
    }
}

unsafe fn is_owned_popup(owner: HWND, candidate: HWND) -> bool {
    !candidate.is_null()
        && candidate != owner
        && unsafe { IsWindowVisible(candidate) } != 0
        && unsafe { GetWindow(candidate, GW_OWNER) } == owner
        && unsafe { GetWindowThreadProcessId(candidate, null_mut()) }
            == unsafe { GetWindowThreadProcessId(owner, null_mut()) }
}

unsafe extern "system" fn observe_owned_popup(owner: HWND, _: u32, id: usize, _: u32) {
    if id != POPUP_WATCH {
        return;
    }
    WATCH.with(|watch| {
        let mut state = watch.get();
        if state.owner != owner as usize {
            return;
        }
        state.ticks = state.ticks.saturating_add(1);
        // The app's no-activate Drive popup captures the mouse; a real
        // modal dialog can instead be the app owner's last active popup.
        let capture = unsafe { GetCapture() };
        let last = unsafe { GetLastActivePopup(owner) };
        let popup = [capture, last]
            .into_iter()
            .find(|&w| unsafe { is_owned_popup(owner, w) });
        state.popup_seen |= popup.is_some();
        watch.set(state);
        if let Some(w) = popup {
            // Wake a nested popup/modal pump without clicking choices or
            // posting keys. The ownership/thread test stays local to CI.
            unsafe {
                PostMessageW(w, WM_CANCELMODE, 0, 0);
                PostMessageW(w, WM_CLOSE, 0, 0);
            }
        }
    });
}

fn center(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}
unsafe fn pair(h: HWND, r: Rect) -> Result<(), String> {
    let (x, y) = center(r);
    let (x, y) = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .ok_or("Create smoke target was outside native mouse coordinates.")?;
    let l = (x as u16 as isize) | ((y as u16 as isize) << 16);
    if unsafe { PostMessageW(h, WM_LBUTTONDOWN, 1, l) } == 0
        || unsafe { PostMessageW(h, WM_LBUTTONUP, 0, l) } == 0
    {
        return Err("Could not queue a Windows button pair for Create smoke.".into());
    }
    Ok(())
}
unsafe fn click_nav(h: HWND, l: Layout, frame: &Snapshot, scope: Scope) -> Result<(), String> {
    let ix = paint::NAV
        .iter()
        .position(|&v| v == scope)
        .ok_or("No native sidebar route for Create smoke.")?;
    let hit = Hit::Nav(ix);
    let r = l
        .hover_rect(hit)
        .ok_or("Native sidebar route has no rectangle.")?;
    let (x, y) = center(r);
    if r.w <= 0 || r.h <= 0 || l.hit(x, y, frame) != hit {
        return Err(format!(
            "Create smoke could not click the native {scope:?} sidebar route."
        ));
    }
    unsafe { pair(h, r) }
}

fn anchor(l: Layout, frame: &Snapshot, active: bool) -> Result<Rect, String> {
    let face = l
        .hover_rect(Hit::New)
        .ok_or("The Create affordance disappeared from the displayed sidebar.")?;
    let (x, y) = center(face);
    let hit = l.hit(x, y, frame);
    if paint::can_new(frame) != active || hit != if active { Hit::New } else { Hit::Nothing } {
        return Err(format!(
            "Create did not expose the expected {:?} native hit in {:?}: {hit:?}.",
            if active { "active" } else { "disabled" },
            frame.scope
        ));
    }
    Ok(face)
}

fn presented(s: &State, l: Layout) -> bool {
    s.last_full_paint.is_some_and(|p| {
        // The actor can publish the new route after WM_PAINT has already
        // flushed a queued repaint of the old one at this exact geometry.
        p.scope == s.ctl.snapshot().scope
            && p.serial > s.smoke_create.serial_before
            && p.geometry == s.geometry_seq
            && p.client == l.client
            && p.dpi == l.dpi
            && p.cleared
    })
}
unsafe fn repaint(h: HWND) -> Result<(), String> {
    if unsafe { InvalidateRect(h, null(), 0) } == 0 {
        return Err("Could not schedule the Create smoke's full client presentation.".into());
    }
    Ok(())
}

unsafe fn backdrop_pixels(h: HWND, l: Layout, face: Rect, p: Palette) -> Result<usize, String> {
    let (cx, cy) = center(face);
    let samples = [
        (cx, face.bottom() - l.p(6)),         // opaque rounded fill
        (cx, face.bottom() + l.p(4)),         // surrounding sidebar
        (face.x + l.p(20) + l.p(28) / 2, cy), // muted blue junction
    ];
    let fill = if p.high_contrast {
        p.surface
    } else if p.dark {
        color(0x141518)
    } else {
        color(0xffffff)
    };
    let disabled_ink = if p.high_contrast {
        p.secondary_text
    } else {
        mix(fill, color(0x4285f4), 49)
    };
    for &(x, y) in &samples {
        let mut screen = POINT { x, y };
        if !l.client.contains(x, y)
            || unsafe { ClientToScreen(h, &mut screen) } == 0
            || unsafe { WindowFromPoint(screen) } != h
        {
            return Err("Create smoke could not sample its own visible sidebar.".into());
        }
    }
    let dc = unsafe { GetDC(h) };
    if dc.is_null() {
        return Err("Create smoke could not read the live HWND client.".into());
    }
    unsafe { GdiFlush() };
    let actual = samples.map(|(x, y)| unsafe { GetPixel(dc, x, y) });
    let want = [fill, p.background, disabled_ink].map(|ink| unsafe { GetNearestColor(dc, ink) });
    unsafe { ReleaseDC(h, dc) };
    if actual.contains(&u32::MAX) || actual != want || actual[0] == actual[1] {
        return Err(format!(
            "Backups Create was not visibly painted with its disabled colors at {} DPI: actual={actual:06X?}, expected={want:06X?}.",
            l.dpi
        ));
    }
    Ok(samples.len())
}

/// Invoked only by the opt-in native smoke pump, before the large scroll
/// fixture. Each phase samples an actual completed WM_PAINT and all queued
/// user actions go through the owning window's real pointer handlers.
pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    if !s.smoke
        || s.ctl.snapshot().mode != Mode::Offline
        || !std::env::var_os("RE_TELEDRIVE_DRIVE_SCROLL_SYNTHETIC").is_some_and(|v| v == "1")
    {
        return Err("Create smoke was called outside the disposable offline run.".into());
    }
    let now = Instant::now();
    let phase = s.smoke_create.phase;
    if phase == Phase::Complete {
        return Ok(true);
    }
    if s.smoke_create
        .started
        .is_some_and(|t| now.saturating_duration_since(t) > LIMIT)
    {
        s.smoke_create.popup_watch.take();
        let last = s
            .last_full_paint
            .map(|p| (p.scope, p.serial, p.geometry, p.dpi, p.cleared));
        return Err(format!(
            "Create smoke timed out in {phase:?}; route={:?}, need paint after serial {} at geometry {}, last paint (scope, serial, geometry, DPI, cleared)={last:?}.",
            s.ctl.snapshot().scope,
            s.smoke_create.serial_before,
            s.geometry_seq,
        ));
    }
    let frame = s.ctl.snapshot();
    let l = unsafe { s.layout(h) };
    let serial = s.paint_seq;
    match phase {
        Phase::Begin => {
            if frame.scope != Scope::Drive || frame.path() != "/" {
                return Err("Create smoke must start in the ordinary Drive root.".into());
            }
            let face = anchor(l, frame, true)?;
            s.smoke_create.anchor = Some(face);
            s.smoke_create.drive = Some(Catalog::fixture(frame)?);
            s.smoke_create.dpi = l.dpi;
            s.smoke_create.dark = s.colors.dark;
            s.smoke_create.started = Some(now);
            unsafe { click_nav(h, l, frame, Scope::Backups)? };
            s.smoke_create.click_pairs += 1;
            s.smoke_create.next(Phase::EnteringBackups, serial, now);
            unsafe { repaint(h)? };
        }
        Phase::EnteringBackups => {
            if frame.scope == Scope::Drive || !presented(s, l) {
                return Ok(false);
            }
            if frame.scope != Scope::Backups || frame.path() != re_teledrive_catalog::BACKUP_ROOT {
                return Err("The Backups navigation did not open its read-only root.".into());
            }
            let face = anchor(l, frame, false)?;
            if Some(face) != s.smoke_create.anchor
                || frame.permits("create_folder")
                || frame.permits("upload")
                || frame.permits("load_file")
            {
                return Err("Backups Create moved or exposed a write capability.".into());
            }
            s.smoke_create.pixels += unsafe { backdrop_pixels(h, l, face, s.colors)? };
            s.smoke_create.backups = Some(Catalog::fixture(frame)?);
            s.smoke_create.backups_selection = frame.selected.clone();
            s.smoke_create.foreground = unsafe { GetForegroundWindow() } == h;
            s.smoke_create.popup_watch = Some(unsafe { PopupWatch::arm(h)? });
            unsafe { pair(h, face)? };
            s.smoke_create.click_pairs += 1;
            s.smoke_create.next(Phase::ClickingDisabled, serial, now);
            unsafe { repaint(h)? };
        }
        Phase::ClickingDisabled => {
            let seen = WATCH.with(Cell::get);
            if seen.popup_seen {
                s.smoke_create.popup_watch.take();
                return Err("Clicking disabled Create opened an unexpected owned popup.".into());
            }
            if seen.ticks < 2
                || !s
                    .smoke_create
                    .phase_at
                    .is_some_and(|t| now.saturating_duration_since(t) >= CLICK_BARRIER)
                || !presented(s, l)
            {
                return Ok(false);
            }
            s.smoke_create.popup_ticks = seen.ticks;
            s.smoke_create.popup_watch.take();
            if frame.scope != Scope::Backups
                || frame.path() != re_teledrive_catalog::BACKUP_ROOT
                || frame.preview.is_some()
                || frame.selected != s.smoke_create.backups_selection
                || s.smoke_create.backups.as_ref() != Some(&Catalog::fixture(frame)?)
            {
                return Err(
                    "Clicking disabled Create changed the Backups route or catalog.".into(),
                );
            }
            let face = anchor(l, frame, false)?;
            if Some(face) != s.smoke_create.anchor {
                return Err("Clicking disabled Create changed the sidebar anchor.".into());
            }
            s.smoke_create.pixels += unsafe { backdrop_pixels(h, l, face, s.colors)? };
            s.smoke_create.inert = true;
            unsafe { click_nav(h, l, frame, Scope::Drive)? };
            s.smoke_create.click_pairs += 1;
            s.smoke_create.next(Phase::ReturningToDrive, serial, now);
            unsafe { repaint(h)? };
        }
        Phase::ReturningToDrive => {
            if frame.scope == Scope::Backups || !presented(s, l) {
                return Ok(false);
            }
            if frame.scope != Scope::Drive
                || frame.path() != "/"
                || s.smoke_create.drive.as_ref() != Some(&Catalog::fixture(frame)?)
            {
                return Err(
                    "Returning from Backups found a change to the ordinary Drive catalog.".into(),
                );
            }
            let face = anchor(l, frame, true)?;
            if Some(face) != s.smoke_create.anchor {
                return Err(
                    "The active Drive Create button did not return to the same anchor.".into(),
                );
            }
            s.smoke_create.drive_unchanged = true;
            s.smoke_create.next(Phase::Complete, serial, now);
            return Ok(true);
        }
        Phase::Complete => return Ok(true),
    }
    Ok(false)
}
