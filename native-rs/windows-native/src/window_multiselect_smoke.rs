// SPDX-License-Identifier: GPL-3.0-only
//! Positive selection regression on the packaged offline HWND. Actor commands
//! only seed the dedicated empty fixture; selections and context go through
//! the application's native pointer/message handlers.
use super::*;
use crate::state::{Mode, Row, TransferNotice};

const ENABLE: &str = "RE_TELEDRIVE_MULTISELECT_SYNTHETIC";
const PROFILE: &str = "synthetic-multiselect-profile";
const FOLDER: &str = "retd-selection-folder";
const FOLDER_PATH: &str = "/retd-selection-folder";
const B: &str = "retd-selection-b.txt";
const C: &str = "retd-selection-c.txt";
const HIDDEN: &str = "retd-selection-hidden.txt";
const BODY: &[u8] = b"Disposable offline RE-TeleDrive selection fixture.\n";
const MAX_STAGE: Duration = Duration::from_secs(5);
const MAX_FIXTURE: Duration = Duration::from_secs(20);
const WATCH_TIMER: usize = 0x5254_534d;
const MK_LBUTTON: WPARAM = 0x0001;
const MK_SHIFT: WPARAM = 0x0004;
const MK_CONTROL: WPARAM = 0x0008;

pub(super) fn enabled() -> bool {
    std::env::var_os(ENABLE).is_some_and(|v| v == "1")
}

fn dedicated_profile() -> bool {
    let mut args = std::env::args_os();
    args.any(|v| v == "--profile")
        && args.next().is_some_and(|v| {
            let path = PathBuf::from(v);
            path.is_absolute() && path.file_name().is_some_and(|name| name == PROFILE)
        })
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Step {
    #[default]
    Start,
    FolderSeeded,
    InsideSeedFolder,
    HiddenSeeded,
    RootReturned,
    FilesSeeded,
    SetList,
    RenderList,
    Select(usize),
    SelectPaint(usize),
    Context,
    KeyboardContext,
    ContextPaint,
    VerifyHidden,
    HiddenPaint,
    VerifyRoot,
    RootPaint,
    Done,
}

#[derive(Clone, Copy, Debug)]
struct Gesture {
    index: usize,
    check: bool,
    modifiers: WPARAM,
    expected: u8,
}

const GESTURES: [Gesture; 8] = [
    row(0, 0, 0b001),
    row(1, 0, 0b011),
    row(2, 0, 0b111),
    row(2, 0, 0b011),
    row(1, 0, 0b001),
    row(2, MK_SHIFT, 0b110),
    row(0, MK_CONTROL | MK_SHIFT, 0b111),
    Gesture {
        index: 1,
        check: true,
        modifiers: MK_SHIFT,
        expected: 0b101,
    },
];

const fn row(index: usize, modifiers: WPARAM, expected: u8) -> Gesture {
    Gesture {
        index,
        check: false,
        modifiers,
        expected,
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Geometry {
    client: Rect,
    sheet: Rect,
    list: Rect,
    row_boxes: [Rect; 3],
    menus: [Rect; 3],
    check_all: Rect,
    dpi: u32,
    scroll: i32,
}

impl Geometry {
    fn read(l: Layout, frame: &Snapshot) -> Result<Self, String> {
        if l.grid || frame.rows.len() != 3 || l.scroll != 0 {
            return Err("Selection smoke requires three root rows in the unmoved List.".into());
        }
        let row_boxes = [l.cell(0), l.cell(1), l.cell(2)];
        let (Some(left), Some(middle), Some(right)) = (
            l.hover_rect(Hit::RowMenu(0)),
            l.hover_rect(Hit::RowMenu(1)),
            l.hover_rect(Hit::RowMenu(2)),
        ) else {
            return Err("A synthetic List row lost its native file menu.".into());
        };
        let check_all = l
            .hover_rect(Hit::CheckAll)
            .ok_or("The synthetic List lost its header checkbox.")?;
        for (i, (r, menu)) in row_boxes.into_iter().zip([left, middle, right]).enumerate() {
            let center_y = r.y + r.h / 2;
            let center_x = r.x + r.w / 2;
            let check_x = r.x + l.p(24);
            let menu_x = menu.x + menu.w / 2;
            if l.hit(center_x, center_y, frame) != Hit::Cell(i)
                || l.hit(check_x, center_y, frame) != Hit::Check(i)
                || l.hit(menu_x, center_y, frame) != Hit::RowMenu(i)
            {
                return Err(format!(
                    "Synthetic List row {i} does not retain its native body, checkbox and menu hits."
                ));
            }
        }
        if l.hit(
            check_all.x + check_all.w / 2,
            check_all.y + check_all.h / 2,
            frame,
        ) != Hit::CheckAll
        {
            return Err("The List header checkbox was obscured.".into());
        }
        Ok(Self {
            client: l.client,
            sheet: l.sheet,
            list: l.list,
            row_boxes,
            menus: [left, middle, right],
            check_all,
            dpi: l.dpi,
            scroll: l.scroll,
        })
    }
}

#[derive(PartialEq, Eq)]
struct Catalog {
    root: Vec<Row>,
    folders: Vec<Row>,
    used: u64,
    transfer: Option<(u64, TransferNotice)>,
}

impl Catalog {
    fn capture(frame: &Snapshot) -> Self {
        Self {
            root: frame.rows.clone(),
            folders: frame.folders.clone(),
            used: frame.usage_bytes,
            transfer: frame.transfer_notice,
        }
    }
    fn selected_mask(&self, frame: &Snapshot) -> Result<u8, String> {
        mask(&self.root, &frame.selected)
    }
}

fn mask(rows: &[Row], selected: &[String]) -> Result<u8, String> {
    let mut bits = 0u8;
    for id in selected {
        let i = rows
            .iter()
            .take(3)
            .position(|row| &row.id == id)
            .ok_or("The List selected an ID outside its three visible fixture rows.")?;
        let bit = 1 << i;
        if bits & bit != 0 {
            return Err("The List emitted a repeated selected ID.".into());
        }
        bits |= bit;
    }
    Ok(bits)
}

#[derive(Default)]
pub(super) struct MultiselectSmoke {
    step: Step,
    started: Option<Instant>,
    stage: Option<Instant>,
    serial: u64,
    source: Option<tempfile::TempDir>,
    hidden: Option<Row>,
    root: Option<Catalog>,
    geometry: Option<Geometry>,
    watch: Option<ContextWatch>,
    passed_clicks: usize,
    posted_pairs: usize,
    pixels: usize,
    context_opened: bool,
    keyboard_context_opened: bool,
    context_selection_preserved: bool,
    hidden_unchanged: bool,
}

impl MultiselectSmoke {
    fn transition(&mut self, step: Step, serial: u64, now: Instant) {
        self.step = step;
        self.stage = Some(now);
        self.serial = serial;
    }

    pub(super) fn report(&self) -> serde_json::Value {
        serde_json::json!({
            "status": if self.step == Step::Done { "passed" } else { "not_run" },
            "plain_clicks_accumulate": self.passed_clicks >= 3,
            "repeat_removes_only_target": self.passed_clicks >= 5,
            "shift_exact_range": self.passed_clicks >= 6,
            "ctrl_shift_additive": self.passed_clicks >= 7,
            "checkbox_toggle": self.passed_clicks >= 8,
            "stable_row_layout": self.step == Step::Done,
            "row_pixel_checks": self.pixels,
            "context_popup_opened": self.context_opened,
            "keyboard_context_popup_opened": self.keyboard_context_opened,
            "context_escape_preserved_selection": self.context_selection_preserved,
            "hidden_item_unchanged": self.hidden_unchanged,
            "queued_button_pairs": self.posted_pairs,
        })
    }
}

#[derive(Clone, Copy, Default)]
struct ContextProof {
    owner: usize,
    popup: usize,
    escape_posted: bool,
}
thread_local! {
    static CONTEXT_PROOF: Cell<ContextProof> = Cell::new(ContextProof::default());
}

struct ContextWatch(HWND);

impl ContextWatch {
    unsafe fn arm(h: HWND) -> Result<Self, String> {
        let busy = CONTEXT_PROOF.with(|slot| slot.get().owner != 0);
        if busy {
            return Err("A synthetic file context observer is already running.".into());
        }
        CONTEXT_PROOF.with(|slot| {
            slot.set(ContextProof {
                owner: h as usize,
                ..Default::default()
            });
        });
        if unsafe { SetTimer(h, WATCH_TIMER, 25, Some(observe_context)) } == 0 {
            CONTEXT_PROOF.with(|slot| slot.set(ContextProof::default()));
            return Err("Could not arm the native selected-row context observer.".into());
        }
        Ok(Self(h))
    }
}

impl Drop for ContextWatch {
    fn drop(&mut self) {
        CONTEXT_PROOF.with(|slot| {
            if slot.get().owner == self.0 as usize {
                slot.set(ContextProof::default());
                unsafe { KillTimer(self.0, WATCH_TIMER) };
            }
        });
    }
}

unsafe extern "system" fn observe_context(owner: HWND, _: u32, id: usize, _: u32) {
    if id != WATCH_TIMER {
        return;
    }
    CONTEXT_PROOF.with(|slot| {
        let mut proof = slot.get();
        if proof.owner != owner as usize || proof.escape_posted {
            return;
        }
        let popup = unsafe { GetCapture() };
        if popup.is_null() || popup == owner || unsafe { !is_exact_popup(owner, popup) } {
            return;
        }
        proof.popup = popup as usize;
        // Goes through the popup's actual nested message loop. It only
        // dismisses the verified owned test view; no file action is invoked.
        proof.escape_posted =
            unsafe { PostMessageW(popup, WM_KEYDOWN, WPARAM::from(VK_ESCAPE), 1) } != 0;
        slot.set(proof);
    });
}

unsafe fn is_exact_popup(owner: HWND, popup: HWND) -> bool {
    let mut class = [0u16; 40];
    let len = unsafe { GetClassNameW(popup, class.as_mut_ptr(), class.len() as i32) };
    len > 0
        && class[..len as usize]
            .iter()
            .copied()
            .eq("RETeleDriveNative.DrivePopup".encode_utf16())
        && unsafe {
            IsWindowVisible(popup) != 0
                && GetWindow(popup, GW_OWNER) == owner
                && GetWindowThreadProcessId(popup, null_mut())
                    == GetWindowThreadProcessId(owner, null_mut())
        }
}

fn client_lparam(x: i32, y: i32) -> Result<LPARAM, String> {
    let (x, y) = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .ok_or("Selection smoke point is outside native mouse coordinates.")?;
    Ok((x as u16 as isize) | ((y as u16 as isize) << 16))
}

unsafe fn mouse_pair(h: HWND, x: i32, y: i32, modifiers: WPARAM) -> Result<(), String> {
    let point = client_lparam(x, y)?;
    if unsafe {
        PostMessageW(h, WM_LBUTTONDOWN, MK_LBUTTON | modifiers, point) == 0
            || PostMessageW(h, WM_LBUTTONUP, modifiers, point) == 0
    } {
        return Err("Could not queue the selection smoke's native mouse pair.".into());
    }
    Ok(())
}

unsafe fn post_selection(h: HWND, l: Layout, s: &State, gesture: Gesture) -> Result<(), String> {
    let r = l.cell(gesture.index);
    let x = r.x + if gesture.check { l.p(24) } else { r.w / 2 };
    let y = r.y + r.h / 2;
    let target = if gesture.check {
        Hit::Check(gesture.index)
    } else {
        Hit::Cell(gesture.index)
    };
    if unsafe { s.content_hit(h, x, y) } != target {
        return Err("A rendered row did not map to its actual HWND hit.".into());
    }
    unsafe { mouse_pair(h, x, y, gesture.modifiers) }
}

unsafe fn row_pixels(h: HWND, s: &State, l: Layout, selected: u8) -> Result<usize, String> {
    let mut probes = [(0, 0, 0); 3];
    for (i, probe) in probes.iter_mut().enumerate() {
        let r = l.cell(i);
        // A clean portion of the actually painted row, away from the real
        // checkmark/text, divider, scrollbar, and rounded perimeter.
        let (x, y) = (r.x + l.p(7), r.y + l.p(11));
        let mut screen = POINT { x, y };
        if !l.list.contains(x, y)
            || unsafe { ClientToScreen(h, &mut screen) } == 0
            || unsafe { WindowFromPoint(screen) } != h
        {
            return Err("Selection smoke could not sample its own visible table.".into());
        }
        let ink = if selected & (1 << i) != 0 {
            s.colors.selected_row()
        } else if matches!(s.hover, Hit::Cell(n) | Hit::Check(n) | Hit::RowMenu(n) if n == i) {
            s.colors.muted
        } else {
            s.colors.surface
        };
        *probe = (x, y, ink);
    }
    let dc = unsafe { GetDC(h) };
    if dc.is_null() {
        return Err("Selection smoke could not read its own Win32 paint.".into());
    }
    unsafe { GdiFlush() };
    let actual = probes.map(|(x, y, _)| unsafe { GetPixel(dc, x, y) });
    let wanted = probes.map(|(_, _, c)| unsafe { GetNearestColor(dc, c) });
    unsafe { ReleaseDC(h, dc) };
    if actual.contains(&u32::MAX) || actual != wanted {
        return Err(format!(
            "List selection did not paint the expected three rows: mask={selected:03b}, actual={actual:06X?}, expected={wanted:06X?}."
        ));
    }
    Ok(probes.len())
}

fn freshly_painted(s: &State, l: Layout) -> bool {
    s.last_full_paint.is_some_and(|p| {
        p.scope == Scope::Drive
            && p.serial > s.smoke_multiselect.serial
            && p.geometry == s.geometry_seq
            && p.client == l.client
            && p.dpi == l.dpi
            && p.cleared
    })
}

unsafe fn repaint(h: HWND) -> Result<(), String> {
    if unsafe { InvalidateRect(h, null(), 0) } == 0 {
        return Err("Could not schedule a full selection fixture paint.".into());
    }
    Ok(())
}

fn ordinary_root(frame: &Snapshot) -> bool {
    frame.scope == Scope::Drive && frame.path() == "/" && frame.query.is_empty()
}

fn source_names(source: &tempfile::TempDir, names: &[&str]) -> Vec<PathBuf> {
    names.iter().map(|name| source.path().join(name)).collect()
}

fn folder_fixture(r: &Row) -> bool {
    r.name == FOLDER && r.path == FOLDER_PATH && r.is_dir && r.size == 0 && unmodified(r)
}

fn file_fixture(r: &Row, leaf: &str, parent: &str) -> bool {
    // Row::from_file keeps the parent path for a file and the complete
    // path only for a directory. Name and exact parent are separate checks.
    r.name == leaf && r.path == parent && !r.is_dir && r.size == BODY.len() as u64 && unmodified(r)
}

fn unmodified(r: &Row) -> bool {
    !r.id.is_empty() && !r.archived && !r.trashed && !r.starred
}

fn same_root(s: &State, layout: Layout) -> Result<(), String> {
    let m = &s.smoke_multiselect;
    let frame = s.ctl.snapshot();
    if !ordinary_root(frame)
        || m.root.as_ref() != Some(&Catalog::capture(frame))
        || m.geometry.as_ref() != Some(&Geometry::read(layout, frame)?)
    {
        return Err("Changing selection moved the List or altered its file/folder data.".into());
    }
    Ok(())
}

/// Drive the exact production window from its outer smoke loop. The only
/// fixture seeding uses documented offline actor actions, not catalog edits.
pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let now = Instant::now();
    let frame = s.ctl.snapshot();
    let layout = unsafe { s.layout(h) };
    let m = &s.smoke_multiselect;
    let step = m.step;
    let serial = s.paint_seq;
    if !s.smoke || !enabled() || frame.mode != Mode::Offline {
        return Err("Selection smoke called outside its packaged offline fixture.".into());
    }
    if m.started
        .is_some_and(|t| now.saturating_duration_since(t) > MAX_FIXTURE)
        || m.stage
            .is_some_and(|t| now.saturating_duration_since(t) > MAX_STAGE)
    {
        return Err(format!(
            "Native selection smoke timed out in {step:?}; rows={}, selections={}, paint={serial}, expected after {}.",
            frame.rows.len(),
            frame.selected.len(),
            m.serial,
        ));
    }
    match step {
        Step::Start => {
            if !dedicated_profile()
                || !ordinary_root(frame)
                || !frame.rows.is_empty()
                || !frame.folders.is_empty()
                || !frame.selected.is_empty()
                || frame.usage_bytes != 0
                || !frame.permits("create_folder")
                || !frame.permits("upload")
            {
                return Err(
                    "Selection smoke requires its named, empty, disposable offline profile.".into(),
                );
            }
            let source = tempfile::Builder::new()
                .prefix("retd-native-selection-")
                .tempdir()
                .map_err(|_| "Could not create the disposable selection source folder.")?;
            for file in source_names(&source, &[B, C, HIDDEN]) {
                std::fs::write(file, BODY).map_err(|_| "Could not seed synthetic text bytes.")?;
            }
            s.smoke_multiselect.source = Some(source);
            s.smoke_multiselect.started = Some(now);
            s.smoke_multiselect
                .transition(Step::FolderSeeded, serial, now);
            unsafe { s.dispatch(h, Action::CreateFolder(FOLDER.into())) };
        }
        Step::FolderSeeded => {
            if frame.rows.is_empty() {
                return Ok(false);
            }
            let [folder] = frame.rows.as_slice() else {
                return Err("The new disposable profile produced unexpected fixture rows.".into());
            };
            if !ordinary_root(frame) || !folder_fixture(folder) {
                return Err("The actor did not seed the named ordinary offline folder.".into());
            }
            let id = folder.id.clone();
            s.smoke_multiselect
                .transition(Step::InsideSeedFolder, serial, now);
            unsafe { s.dispatch(h, Action::Open(id)) };
        }
        Step::InsideSeedFolder => {
            if frame.path() != FOLDER_PATH {
                return Ok(false);
            }
            if !frame.rows.is_empty() {
                return Err("The new offline folder unexpectedly contained data.".into());
            }
            let paths = source_names(
                m.source.as_ref().ok_or("Missing disposable sources.")?,
                &[HIDDEN],
            );
            s.smoke_multiselect
                .transition(Step::HiddenSeeded, serial, now);
            unsafe { s.dispatch(h, Action::Upload(paths)) };
        }
        Step::HiddenSeeded => {
            if frame.rows.is_empty() {
                return Ok(false);
            }
            let [hidden] = frame.rows.as_slice() else {
                return Err("The actor did not seed exactly one nested text file.".into());
            };
            if frame.path() != FOLDER_PATH || !file_fixture(hidden, HIDDEN, FOLDER_PATH) {
                return Err("The hidden fixture must be a real nested offline text file.".into());
            }
            s.smoke_multiselect.hidden = Some(hidden.clone());
            s.smoke_multiselect
                .transition(Step::RootReturned, serial, now);
            unsafe { s.dispatch(h, Action::Breadcrumb(0)) };
        }
        Step::RootReturned => {
            if !ordinary_root(frame) {
                return Ok(false);
            }
            let paths = source_names(
                m.source.as_ref().ok_or("Missing disposable sources.")?,
                &[B, C],
            );
            s.smoke_multiselect
                .transition(Step::FilesSeeded, serial, now);
            unsafe { s.dispatch(h, Action::Upload(paths)) };
        }
        Step::FilesSeeded => {
            if frame.rows.len() < 3 {
                return Ok(false);
            }
            let [a, b, c] = frame.rows.as_slice() else {
                return Err("Expected only one visible folder and two visible files.".into());
            };
            if !ordinary_root(frame)
                || !folder_fixture(a)
                || !file_fixture(b, B, "/")
                || !file_fixture(c, C, "/")
                || !frame.selected.is_empty()
                || frame
                    .rows
                    .iter()
                    .any(|r| m.hidden.as_ref().is_some_and(|f| r.id == f.id))
            {
                return Err(
                    "The root List did not show the exact three disposable entries.".into(),
                );
            }
            let grid = frame.grid;
            s.smoke_multiselect.transition(Step::SetList, serial, now);
            if grid {
                unsafe { s.dispatch(h, Action::SetGrid(false)) };
            } else {
                unsafe { repaint(h)? };
            }
        }
        Step::SetList => {
            if layout.grid {
                return Ok(false);
            }
            // Start the paint barrier only after the actor published the
            // requested view. A previous view may have painted at this DPI.
            s.smoke_multiselect
                .transition(Step::RenderList, serial, now);
            unsafe { repaint(h)? };
        }
        Step::RenderList => {
            if !freshly_painted(s, layout) {
                return Ok(false);
            }
            let geometry = Geometry::read(layout, frame)?;
            let root = Catalog::capture(frame);
            let pixels = unsafe { row_pixels(h, s, layout, 0)? };
            unsafe { post_selection(h, layout, s, GESTURES[0])? };
            let m = &mut s.smoke_multiselect;
            m.source.take(); // all source reads have finished
            m.geometry = Some(geometry);
            m.root = Some(root);
            m.pixels = pixels;
            m.posted_pairs += 1;
            m.transition(Step::Select(0), serial, now);
        }
        Step::Select(i) => {
            let expected = GESTURES[i].expected;
            if m.root
                .as_ref()
                .ok_or("Missing the baseline List.")?
                .selected_mask(frame)?
                != expected
            {
                return Ok(false);
            }
            same_root(s, layout)?;
            s.smoke_multiselect
                .transition(Step::SelectPaint(i), serial, now);
            unsafe { repaint(h)? };
        }
        Step::SelectPaint(i) => {
            if !freshly_painted(s, layout) {
                return Ok(false);
            }
            same_root(s, layout)?;
            let expected = GESTURES[i].expected;
            if m.root
                .as_ref()
                .ok_or("Missing the baseline List.")?
                .selected_mask(frame)?
                != expected
            {
                return Err("The selected set changed again before it was painted.".into());
            }
            let pixels = unsafe { row_pixels(h, s, layout, expected)? };
            let next = i + 1;
            let next_step = if let Some(gesture) = GESTURES.get(next) {
                unsafe { post_selection(h, layout, s, *gesture)? };
                s.smoke_multiselect.posted_pairs += 1;
                Step::Select(next)
            } else {
                let face = layout.cell(2);
                let (x, y) = (face.x + face.w / 2, face.y + face.h / 2);
                if unsafe { s.content_hit(h, x, y) } != Hit::Cell(2)
                    || unsafe { GetForegroundWindow() } != h
                {
                    return Err("The selected file is not a usable native context target.".into());
                }
                let mut pt = POINT { x, y };
                if unsafe { ClientToScreen(h, &mut pt) } == 0 {
                    return Err("Could not map the selected file context target to screen.".into());
                }
                s.smoke_multiselect.watch = Some(unsafe { ContextWatch::arm(h)? });
                if unsafe {
                    PostMessageW(h, WM_CONTEXTMENU, h as usize, client_lparam(pt.x, pt.y)?)
                } == 0
                {
                    return Err("Could not queue the selected file's native context menu.".into());
                }
                Step::Context
            };
            let m = &mut s.smoke_multiselect;
            m.passed_clicks = next;
            m.pixels += pixels;
            m.transition(next_step, serial, now);
        }
        Step::Context => {
            let proof = CONTEXT_PROOF.with(Cell::get);
            if !proof.escape_posted || unsafe { IsWindow(proof.popup as HWND) } != 0 {
                return Ok(false);
            }
            s.smoke_multiselect.watch.take();
            s.smoke_multiselect.context_opened = true;
            // The context-menu key sends (-1,-1), regardless of pointer location.
            // SAFETY: only the disposable owner receives this non-mutating menu
            // request; its observer dismisses the actual owned popup with Escape.
            s.smoke_multiselect.watch = Some(unsafe { ContextWatch::arm(h)? });
            if unsafe { PostMessageW(h, WM_CONTEXTMENU, h as usize, -1) } == 0 {
                return Err("Could not queue the keyboard selection menu.".into());
            }
            s.smoke_multiselect.transition(Step::KeyboardContext, serial, now);
        }
        Step::KeyboardContext => {
            let proof = CONTEXT_PROOF.with(Cell::get);
            if !proof.escape_posted || unsafe { IsWindow(proof.popup as HWND) } != 0 {
                return Ok(false);
            }
            s.smoke_multiselect.watch.take();
            s.smoke_multiselect.keyboard_context_opened = true;
            s.smoke_multiselect
                .transition(Step::ContextPaint, serial, now);
            unsafe { repaint(h)? };
        }
        Step::ContextPaint => {
            if !freshly_painted(s, layout) {
                return Ok(false);
            }
            let selected = m
                .root
                .as_ref()
                .ok_or("Missing the baseline List.")?
                .selected_mask(frame)?;
            same_root(s, layout)?;
            if selected != GESTURES[GESTURES.len() - 1].expected
                || unsafe { !GetCapture().is_null() }
            {
                return Err(
                    "Closing the native multi-file context menu changed the selection.".into(),
                );
            }
            let pixels = unsafe { row_pixels(h, s, layout, selected)? };
            let face = layout.cell(0);
            let (x, y) = (face.x + face.w / 2, face.y + face.h / 2);
            if unsafe { s.content_hit(h, x, y) } != Hit::Cell(0) {
                return Err(
                    "Could not open the real folder to recheck its hidden counterpart.".into(),
                );
            }
            let p = client_lparam(x, y)?;
            unsafe { mouse_pair(h, x, y, 0)? };
            if unsafe {
                PostMessageW(h, WM_LBUTTONDBLCLK, MK_LBUTTON, p) == 0
                    || PostMessageW(h, WM_LBUTTONUP, 0, p) == 0
            } {
                return Err(
                    "Could not queue the native double-click for the hidden-item check.".into(),
                );
            }
            let m = &mut s.smoke_multiselect;
            m.context_selection_preserved = true;
            m.pixels += pixels;
            m.posted_pairs += 2;
            m.transition(Step::VerifyHidden, serial, now);
        }
        Step::VerifyHidden => {
            if frame.path() != FOLDER_PATH {
                return Ok(false);
            }
            s.smoke_multiselect
                .transition(Step::HiddenPaint, serial, now);
            unsafe { repaint(h)? };
        }
        Step::HiddenPaint => {
            if frame.path() != FOLDER_PATH || !freshly_painted(s, layout) {
                return Ok(false);
            }
            let [hidden] = frame.rows.as_slice() else {
                return Err("The nested fixture changed during root-row selection.".into());
            };
            if Some(hidden) != m.hidden.as_ref() || !frame.selected.is_empty() {
                return Err(
                    "A hidden file or its selection changed during root List context.".into(),
                );
            }
            let r = layout
                .hover_rect(Hit::Bread(0))
                .ok_or("Could not return to the native root breadcrumb.")?;
            // hover_rect(Bread) is the whole breadcrumb region, not the first
            // segment. Pick near the left edge and validate the actual WndProc hit.
            let (x, y) = (r.x + layout.p(10), r.y + r.h / 2);
            if unsafe { s.content_hit(h, x, y) } != Hit::Bread(0) {
                return Err("The root breadcrumb was not clickable after the nested check.".into());
            }
            unsafe { mouse_pair(h, x, y, 0)? };
            let m = &mut s.smoke_multiselect;
            m.hidden_unchanged = true;
            m.posted_pairs += 1;
            m.transition(Step::VerifyRoot, serial, now);
        }
        Step::VerifyRoot => {
            if !ordinary_root(frame) {
                return Ok(false);
            }
            s.smoke_multiselect.transition(Step::RootPaint, serial, now);
            unsafe { repaint(h)? };
        }
        Step::RootPaint => {
            if !freshly_painted(s, layout) {
                return Ok(false);
            }
            same_root(s, layout)?;
            if !frame.selected.is_empty() {
                return Err(
                    "A hidden/root selection leaked across native folder navigation.".into(),
                );
            }
            let pixels = unsafe { row_pixels(h, s, layout, 0)? };
            let m = &mut s.smoke_multiselect;
            m.pixels += pixels;
            m.transition(Step::Done, serial, now);
            return Ok(true);
        }
        Step::Done => return Ok(true),
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_masks_distinguish_additive_repeats_range_and_checkbox() {
        assert_eq!(GESTURES.map(|g| g.expected), [1, 3, 7, 3, 1, 6, 7, 5]);
        assert_eq!(GESTURES[5].modifiers, MK_SHIFT);
        assert_eq!(GESTURES[6].modifiers, MK_SHIFT | MK_CONTROL);
        assert!(GESTURES[7].check);
        assert_eq!(GESTURES[7].modifiers, MK_SHIFT);
        for pair in GESTURES.windows(2) {
            assert_ne!(pair[0].expected, pair[1].expected);
        }
    }

    #[test]
    fn file_witness_requires_the_exact_separate_leaf_and_parent() {
        let mut witness = Row {
            id: "synthetic".into(),
            name: HIDDEN.into(),
            path: FOLDER_PATH.into(),
            mime: "text/plain".into(),
            is_dir: false,
            starred: false,
            archived: false,
            trashed: false,
            size: BODY.len() as u64,
            modified: 0,
        };
        assert!(file_fixture(&witness, HIDDEN, FOLDER_PATH));
        assert!(!file_fixture(&witness, HIDDEN, "/"));
        assert!(!file_fixture(&witness, B, FOLDER_PATH));
        witness.path = format!("{FOLDER_PATH}/{HIDDEN}");
        assert!(!file_fixture(&witness, HIDDEN, FOLDER_PATH));
        witness.path = FOLDER_PATH.into();
        witness.is_dir = true;
        assert!(!file_fixture(&witness, HIDDEN, FOLDER_PATH));
    }

    #[test]
    fn mask_requires_distinct_visible_item_ids() {
        let rows: Vec<_> = ["a", "b", "c"]
            .map(|id| Row {
                id: id.into(),
                name: id.into(),
                path: format!("/{id}"),
                mime: "text/plain".into(),
                is_dir: false,
                starred: false,
                archived: false,
                trashed: false,
                size: 1,
                modified: 0,
            })
            .into();
        assert_eq!(mask(&rows, &["a".into(), "c".into()]), Ok(0b101));
        assert!(mask(&rows, &["a".into(), "a".into()]).is_err());
        assert!(mask(&rows, &["hidden".into()]).is_err());
    }
}
