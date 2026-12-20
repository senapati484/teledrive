// SPDX-License-Identifier: GPL-3.0-only
//! The synthetic Windows HWND must keep Backups Create inert and commit a
//! real local folder from the Drive toolbar once that route is restored.
use super::*;
use crate::state::{Auth, Mode, Row, TransferNotice};
use crate::theme::{color, mix};

const LIMIT: Duration = Duration::from_secs(3);
const FOLDER_LIMIT: Duration = Duration::from_secs(6);
const CLICK_BARRIER: Duration = Duration::from_millis(80);
const POPUP_WATCH: usize = 0x5254_4352;
const FOLDER_EDIT: i32 = 100;
const FOLDER_NAME: &str = "__retd-native-create-smoke__";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Begin,
    EnteringBackups,
    ClickingDisabled,
    ReturningToDrive,
    EditingDriveFolder,
    WaitingForCommittedFolder,
    ConfirmingCommittedPaint,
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

    fn created_folder_only(&self, frame: &Snapshot) -> Result<bool, String> {
        let mut actual = Self::fixture(frame)?;
        let folder_path = format!("/{FOLDER_NAME}");
        let found: Vec<_> = actual
            .rows
            .iter()
            .filter(|row| row.name == FOLDER_NAME)
            .collect();
        if found.is_empty() && actual == *self {
            return Ok(false);
        }
        let [row] = found.as_slice() else {
            return Err("Root Drive did not project exactly one new synthetic folder.".into());
        };
        if row.id.is_empty()
            || row.path != folder_path
            || !row.is_dir
            || row.size != 0
            || row.trashed
            || row.archived
            || row.starred
            || self
                .rows
                .iter()
                .chain(&self.folders)
                .any(|old| old.id == row.id)
            || actual
                .folders
                .iter()
                .filter(|folder| *folder == *row)
                .count()
                != 1
        {
            return Err(
                "The projected item was not the new ordinary root folder in both actor views."
                    .into(),
            );
        }
        let id = row.id.clone();
        actual.rows.retain(|row| row.id != id);
        actual.folders.retain(|row| row.id != id);
        if actual != *self {
            return Err(
                "Creating the reserved folder unexpectedly changed other local catalog data."
                    .into(),
            );
        }
        Ok(true)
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
    folder_dialog_observed: bool,
    folder_blank_disabled: bool,
    local_folder_committed: bool,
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
            "drive_folder_dialog_observed": self.folder_dialog_observed,
            "drive_folder_blank_disabled": self.folder_blank_disabled,
            "local_folder_committed": self.local_folder_committed,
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
    folder: Option<FolderWatch>,
}
#[derive(Clone, Copy)]
struct FolderWatch {
    title: &'static str,
    deadline: Instant,
    dialog: usize,
    input_started: bool,
    blank_disabled: bool,
    submitted: bool,
    failure: Option<&'static str>,
}
thread_local! {
    static WATCH: Cell<WatchState> = const { Cell::new(WatchState { owner: 0, ticks: 0, popup_seen: false, folder: None }) };
}
struct PopupWatch(HWND);
impl PopupWatch {
    unsafe fn arm(owner: HWND) -> Result<Self, String> {
        unsafe { Self::arm_watch(owner, None) }
    }
    unsafe fn arm_folder(owner: HWND, lang: Language, now: Instant) -> Result<Self, String> {
        unsafe {
            Self::arm_watch(
                owner,
                Some(FolderWatch {
                    title: lang.text("New folder", "Новая папка"),
                    deadline: now + FOLDER_LIMIT,
                    dialog: 0,
                    input_started: false,
                    blank_disabled: false,
                    submitted: false,
                    failure: None,
                }),
            )
        }
    }
    unsafe fn arm_watch(owner: HWND, folder: Option<FolderWatch>) -> Result<Self, String> {
        if WATCH.with(|watch| watch.get().owner != 0) {
            return Err("Create smoke popup observer was already armed.".into());
        }
        WATCH.with(|watch| {
            watch.set(WatchState {
                owner: owner as usize,
                folder,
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

unsafe fn class_is(hwnd: HWND, expected: &str) -> bool {
    let mut class = [0u16; 32];
    let used = unsafe { GetClassNameW(hwnd, class.as_mut_ptr(), class.len() as i32) };
    used > 0 && String::from_utf16_lossy(&class[..used as usize]).eq_ignore_ascii_case(expected)
}

unsafe fn is_new_folder(owner: HWND, dialog: HWND, exact_title: &str) -> bool {
    unsafe {
        is_owned_popup(owner, dialog)
            && class_is(dialog, "#32770")
            && read_edit(dialog, 96) == exact_title
    }
}

unsafe fn folder_child(dialog: HWND, child: HWND, id: i32, class: &str) -> bool {
    !child.is_null()
        && unsafe {
            GetParent(child) == dialog
                && GetDlgCtrlID(child) == id
                && GetWindowThreadProcessId(child, null_mut())
                    == GetWindowThreadProcessId(dialog, null_mut())
                && class_is(child, class)
        }
}

unsafe fn drive_folder_probe(owner: HWND, watch: &Cell<WatchState>, mut state: WatchState) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetActiveWindow;
    let Some(mut folder) = state.folder else {
        return;
    };
    if folder.failure.is_some() {
        return;
    }
    if folder.submitted
        && folder.dialog != 0
        && unsafe { IsWindow(folder.dialog as HWND) == 0 && IsWindowEnabled(owner) != 0 }
    {
        return; // The outer test will now check the actual actor publication.
    }
    let candidate = [unsafe { GetLastActivePopup(owner) }, unsafe {
        GetActiveWindow()
    }]
    .into_iter()
    .find(|&w| unsafe { is_new_folder(owner, w, folder.title) });
    let exact = candidate.or_else(|| {
        (folder.dialog != 0)
            .then_some(folder.dialog as HWND)
            .filter(|&w| unsafe { is_new_folder(owner, w, folder.title) })
    });
    state.folder = Some(folder);
    watch.set(state);
    let observed = state;
    let fail = |mut folder: FolderWatch, reason, exact| {
        folder.failure = Some(reason);
        watch.set(WatchState {
            folder: Some(folder),
            ..observed
        });
        // Only the exact owned synthetic form is touched, never another
        // HWND merely because it happened to be visible or foreground.
        if let Some(dialog) = exact {
            unsafe { PostMessageW(dialog, WM_CLOSE, 0, 0) };
        }
    };
    if Instant::now() >= folder.deadline {
        fail(
            folder,
            "Create smoke timed out waiting for its native New folder dialog to submit and close.",
            exact,
        );
        return;
    }
    if folder.input_started {
        return;
    }
    let Some(dialog) = exact else { return };
    folder.dialog = dialog as usize;
    state.folder = Some(folder);
    watch.set(state);
    let edit = unsafe { GetDlgItem(dialog, FOLDER_EDIT) };
    let create = unsafe { GetDlgItem(dialog, IDOK) };
    if !unsafe {
        folder_child(dialog, edit, FOLDER_EDIT, "Edit")
            && folder_child(dialog, create, IDOK, "Button")
    } || unsafe {
        IsWindowVisible(edit) == 0
            || IsWindowVisible(create) == 0
            || IsWindowEnabled(edit) == 0
            || IsWindowEnabled(owner) != 0
    } {
        return; // entrance animation may still hide the real child controls
    }
    if unsafe { GetActiveWindow() } != dialog {
        return; // BM_CLICK is only reliable on its real active dialog
    }
    let blank = unsafe { GetWindowTextLengthW(edit) == 0 && IsWindowEnabled(create) == 0 };
    if !blank {
        fail(
            folder,
            "The newly opened New folder EDIT was not blank with Create disabled.",
            Some(dialog),
        );
        return;
    }
    folder.blank_disabled = true;
    folder.input_started = true;
    state.folder = Some(folder);
    watch.set(state);
    let input = wide(FOLDER_NAME);
    if unsafe { SetWindowTextW(edit, input.as_ptr()) } == 0
        || unsafe { read_edit(edit, 64) != FOLDER_NAME || IsWindowEnabled(create) == 0 }
    {
        fail(
            folder,
            "The real folder EDIT did not enable its Create button after the synthetic draft.",
            Some(dialog),
        );
        return;
    }
    // Dispatch a real BUTTON click (BN_CLICKED/IDOK); do not call the modal
    // procedure, storage, or actor directly or post a forged WM_COMMAND.
    if unsafe { PostMessageW(create, BM_CLICK, 0, 0) } == 0 {
        fail(
            folder,
            "Could not queue the visible New folder button's native click.",
            Some(dialog),
        );
        return;
    }
    folder.submitted = true;
    watch.set(WatchState {
        folder: Some(folder),
        ..state
    });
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
        if state.folder.is_some() {
            unsafe { drive_folder_probe(owner, watch, state) };
            return;
        }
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
        || !std::env::var_os("RE_TELEDRIVE_CREATE_SYNTHETIC").is_some_and(|v| v == "1")
    {
        return Err("Create smoke was called outside the disposable offline run.".into());
    }
    let now = Instant::now();
    let phase = s.smoke_create.phase;
    if phase == Phase::Complete {
        return Ok(true);
    }
    let folder_stage = matches!(
        phase,
        Phase::EditingDriveFolder
            | Phase::WaitingForCommittedFolder
            | Phase::ConfirmingCommittedPaint
    );
    let (since, limit) = if folder_stage {
        (s.smoke_create.phase_at, FOLDER_LIMIT)
    } else {
        (s.smoke_create.started, LIMIT)
    };
    if since.is_some_and(|t| now.saturating_duration_since(t) > limit) {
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
            if frame
                .rows
                .iter()
                .chain(&frame.folders)
                .any(|row| row.name == FOLDER_NAME)
            {
                return Err("The reserved Create-smoke folder already exists; this run did not use a fresh fixture.".into());
            }
            if frame.auth != Auth::Ready
                || !frame.ready
                || !frame.catalog_loaded
                || frame.busy
                || !frame.permits("create_folder")
            {
                return Err("The disposable Drive was not ready to create a local folder.".into());
            }
            let toolbar = l
                .hover_rect(Hit::NewFolderDialog)
                .ok_or("The real New folder toolbar button has no native hit rectangle.")?;
            let (x, y) = center(toolbar);
            if toolbar.w <= 0 || toolbar.h <= 0 || l.hit(x, y, frame) != Hit::NewFolderDialog {
                return Err(
                    "The actual toolbar's New folder button lost its enabled input hit.".into(),
                );
            }
            s.smoke_create.popup_watch =
                Some(unsafe { PopupWatch::arm_folder(h, frame.language, now)? });
            if let Err(error) = unsafe { pair(h, toolbar) } {
                s.smoke_create.popup_watch.take();
                return Err(error);
            }
            s.smoke_create.click_pairs += 1;
            s.smoke_create.next(Phase::EditingDriveFolder, serial, now);
        }
        Phase::EditingDriveFolder => {
            let folder = WATCH
                .with(Cell::get)
                .folder
                .ok_or("The disposable New folder observer was lost.")?;
            if let Some(error) = folder.failure {
                s.smoke_create.popup_watch.take();
                return Err(error.into());
            }
            if !folder.submitted
                || folder.dialog == 0
                || unsafe { IsWindow(folder.dialog as HWND) != 0 || IsWindowEnabled(h) == 0 }
            {
                return Ok(false);
            }
            s.smoke_create.folder_dialog_observed = true;
            s.smoke_create.folder_blank_disabled = folder.blank_disabled;
            s.smoke_create.popup_watch.take();
            s.smoke_create
                .next(Phase::WaitingForCommittedFolder, serial, now);
            unsafe { repaint(h)? };
        }
        Phase::WaitingForCommittedFolder | Phase::ConfirmingCommittedPaint => {
            if frame.scope != Scope::Drive
                || frame.path() != "/"
                || frame.auth != Auth::Ready
                || !frame.ready
                || !frame.catalog_loaded
            {
                return Err("The Drive root stopped being the ready offline target after the New folder dialog.".into());
            }
            if frame.busy || s.ctl.has_pending() {
                return Ok(false);
            }
            if !s.error.is_empty() {
                return Err(format!(
                    "The real New folder form could not commit to the disposable Drive: {}",
                    s.error
                ));
            }
            let baseline = s
                .smoke_create
                .drive
                .as_ref()
                .ok_or("Missing the initial Drive catalog.")?;
            if !baseline.created_folder_only(frame)? {
                return Ok(false);
            }
            if phase == Phase::WaitingForCommittedFolder {
                // Start the paint barrier only after observing publication
                // by the real actor, not from a pre-commit modal repaint.
                s.smoke_create
                    .next(Phase::ConfirmingCommittedPaint, serial, now);
                unsafe { repaint(h)? };
            } else if presented(s, l) {
                s.smoke_create.local_folder_committed = true;
                s.smoke_create.next(Phase::Complete, serial, now);
                return Ok(true);
            }
        }
        Phase::Complete => return Ok(true),
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str, name: &str, path: &str, folder: bool) -> Row {
        Row {
            id: id.into(),
            name: name.into(),
            path: path.into(),
            is_dir: folder,
            size: if folder { 0 } else { 123 },
            modified: 1,
            mime: if folder {
                "inode/directory"
            } else {
                "text/plain"
            }
            .into(),
            starred: false,
            archived: false,
            trashed: false,
        }
    }

    #[test]
    fn commit_requires_one_real_new_root_folder_in_both_views_and_no_other_changes() {
        let mut frame = Snapshot::starting(Mode::Offline);
        frame.rows.push(row("baseline", "sample.txt", "/", false));
        frame.usage_bytes = 123;
        let before = Catalog::fixture(&frame).unwrap();
        assert!(!before.created_folder_only(&frame).unwrap());
        let new = row("new", FOLDER_NAME, &format!("/{FOLDER_NAME}"), true);
        frame.rows.insert(0, new.clone());
        assert!(before.created_folder_only(&frame).is_err());
        frame.folders.push(new.clone());
        assert!(before.created_folder_only(&frame).unwrap());
        frame.rows[0].path = format!("/unexpected/{FOLDER_NAME}");
        assert!(before.created_folder_only(&frame).is_err());
        frame.rows[0] = new.clone();
        frame.rows[1].name = "unrelated change".into();
        assert!(before.created_folder_only(&frame).is_err());
        frame.rows[1].name = "sample.txt".into();
        frame.rows.push(new);
        assert!(before.created_folder_only(&frame).is_err());
    }
}
