// SPDX-License-Identifier: GPL-3.0-only
//! Packaged HWND witnesses for the explicit local Drive choice and safe
//! synthetic ordinary Telegram startup. No credentials, paths or images are read
//! or saved by these witnesses; the auth fixture has no real network.
use super::window_welcome::{Hit as WelcomeHit, Page};
use super::*;
use crate::state::{LoginIssue, LoginStartupCase};
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{COLORREF, GetLastError, GlobalFree, SetLastError},
    System::{
        DataExchange::{
            CloseClipboard, CountClipboardFormats, EmptyClipboard, GetClipboardOwner,
            GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
        },
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        Threading::GetCurrentThreadId,
    },
    UI::{
        Controls::{EM_EMPTYUNDOBUFFER, EM_GETPASSWORDCHAR, EM_GETSEL, EM_SETSEL},
        Input::KeyboardAndMouse::{GetKeyboardState, SetKeyboardState},
    },
};

const TIMEOUT: Duration = Duration::from_secs(10);
const QUIET_AFTER_DRIVE: Duration = Duration::from_millis(150);
const MAX_PROBE_PIXELS: usize = 512 * 160;

#[derive(Default)]
enum Phase {
    #[default]
    Landing,
    Drive {
        original: HWND,
        landing: Value,
        continued_since: Option<Instant>,
    },
    Done,
}

pub(super) struct WelcomeSmoke {
    started: Instant,
    phase: Phase,
}
impl WelcomeSmoke {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            phase: Phase::Landing,
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        landing_endpaint: bool,
        drive_brand_endpaint: bool,
    ) -> Result<Option<Value>, String> {
        use crate::state::Mode;
        let frame = s.ctl.snapshot();
        let live_auth_permitted = frame.mode.is_telegram()
            || matches!(frame.auth, Auth::Phone | Auth::Code | Auth::Password)
            || frame.permits("login_qr")
            || frame.qr.is_some();
        if s.smoke || frame.mode != Mode::Offline || live_auth_permitted || IsWindow(h) == 0 {
            return Err("Welcome proof requires a normal packaged, offline-only HWND.".into());
        }
        if self.started.elapsed() >= TIMEOUT {
            let phase = match self.phase {
                Phase::Landing => "awaiting actual Welcome paint",
                Phase::Drive { .. } => "awaiting actual continued Drive paint",
                Phase::Done => "already complete",
            };
            return Err(format!(
                "Native Welcome proof timed out ({phase}; ready={}, landing EndPaint={landing_endpaint}, Drive brand EndPaint={drive_brand_endpaint}, last landing client/damage/drawn/controls={:?}).",
                frame.ready && frame.catalog_loaded,
                s.welcome_probe_last_paint
            ));
        }
        if IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || !frame.ready
            || !frame.catalog_loaded
            || frame.auth != Auth::Ready
            || frame.busy
            || s.ctl.has_pending()
        {
            return Ok(None);
        }
        // Reject accidentally running against a populated or external account.
        if frame.scope != Scope::Drive
            || !frame.rows.is_empty()
            || !frame.folders.is_empty()
            || !frame.selected.is_empty()
            || frame.usage_bytes != 0
            || frame.transfer_notice.is_some()
            || frame.breadcrumbs.last().is_none_or(|last| last.path != "/")
        {
            return Err(
                "Welcome proof expected an unchanged empty, isolated local catalog.".into(),
            );
        }
        // This projection is not a sign-in step. The real credential EDIT
        // should not even exist; do not read any text out of an EDIT.
        if !s.welcome.editor_handle().is_null() {
            return Err("An auth EDIT was created on the offline continuation path.".into());
        }

        match &mut self.phase {
            Phase::Landing => {
                if !s.welcome_landing
                    || !s.mode_navigation
                    || !s.welcome_visible()
                    || !s.welcome_model().is_some_and(|m| {
                        m.page == Page::Welcome && !m.busy && m.can_open_offline && m.qr.is_none()
                    })
                {
                    return Err("The disposable offline Welcome panel was not presented.".into());
                }
                if !landing_endpaint
                    || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
                    || GetUpdateRect(h, null_mut(), 0) != 0
                {
                    // Verify the final text palette, not a genuine intermediate
                    // opacity on the neighboring Telegram CTA.
                    return Ok(None);
                }
                if s.edit.is_null() || IsWindowVisible(s.edit) != 0 {
                    return Err("The real Drive Search EDIT was not hidden by Welcome.".into());
                }
                let layout = s
                    .welcome_layout(h)
                    .ok_or("The live Welcome viewport did not realize its layout.")?;
                let mut client = RECT::default();
                if GetClientRect(h, &mut client) == 0 {
                    return Err("Could not obtain the Welcome HWND client bounds.".into());
                }
                let client = Rect::from_win(client);
                let offline = target(&layout, client, WelcomeHit::OpenOffline)?;
                let telegram = target(&layout, client, WelcomeHit::OpenTelegram)?;
                let language = target(&layout, client, WelcomeHit::Language)?;
                if layout.input().is_some()
                    || !separated(offline, telegram)
                    || !separated(offline, language)
                    || offline.y < telegram.bottom()
                    || layout.targets().iter().any(|t| {
                        matches!(
                            t.hit,
                            WelcomeHit::Phone
                                | WelcomeHit::Qr
                                | WelcomeHit::Submit
                                | WelcomeHit::RefreshQr
                                | WelcomeHit::RetrySetup
                        )
                    })
                {
                    return Err("A Welcome target overlaps or exposes a sign-in action.".into());
                }
                let dpi = effective_dpi(h, s.depth);
                if offline.w < paint::px(dpi, 110)
                    || offline.h < paint::px(dpi, 24)
                    || client.w < paint::px(dpi, 450)
                {
                    return Err(format!(
                        "The real local continuation target is clipped or too small: {offline:?}, client {client:?}, DPI {dpi}."
                    ));
                }
                let lang = s
                    .welcome_model()
                    .ok_or("Missing live Welcome label locale.")?
                    .language;
                let landing = verify_landing(h, client, offline, telegram, s.colors, dpi, lang)?;
                let (x, y) = midpoint(offline);
                post_local_click(h, x, y)?;
                self.phase = Phase::Drive {
                    original: h,
                    landing,
                    continued_since: None,
                };
                Ok(None)
            }
            Phase::Drive {
                original,
                landing,
                continued_since,
            } => {
                if *original != h {
                    return Err("The local Welcome choice replaced the original HWND.".into());
                }
                if !drive_brand_endpaint || s.welcome_visible() || s.welcome_landing {
                    *continued_since = None;
                    return Ok(None);
                }
                let layout = s.layout(h);
                let edit = child_rect(h, s.edit)
                    .filter(|r| *r == layout.edit())
                    .ok_or("Continuing Drive did not lay out its real Search EDIT.")?;
                if IsWindowVisible(s.edit) == 0 || !inside(layout.search, edit) {
                    return Err("Continuing Drive did not expose its real Search EDIT.".into());
                }
                if continued_since.get_or_insert_with(Instant::now).elapsed() < QUIET_AFTER_DRIVE {
                    return Ok(None);
                }
                let brand = verify_drive_header(h, layout, s.colors)?;
                let report = json!({
                    "schema": 1,
                    "status": "passed",
                    "phase": "offline_drive",
                    "ordinary_packaged_launch": true,
                    "same_hwnd": true,
                    "landing_end_paint": true,
                    "continued_drive_end_paint": true,
                    "open_offline_clicks": 1,
                    "auth_edit_visible": false,
                    "search_edit_visible": true,
                    "live_auth_permitted": false,
                    "drive_offline_ready": true,
                    "isolation": "offline_empty_catalog",
                    "catalog_unchanged": true,
                    "theme": if s.colors.dark { "dark" } else { "light" },
                    "dpi": layout.dpi,
                    "landing_pixels": landing,
                    "drive_brand_pixels": brand,
                });
                self.phase = Phase::Done;
                Ok(Some(report))
            }
            Phase::Done => Ok(None),
        }
    }
}

const LOGIN_TIMEOUT: Duration = Duration::from_secs(35);

const INPUT_WAIT: Duration = Duration::from_millis(75);
const SYNTHETIC_ID_CHARS: [u8; 4] = *b"73x5";
const SYNTHETIC_HASH_CHARS: [u8; 3] = *b"a5b"; // deliberately never 32 chars
const SYNTHETIC_DIGITS: u32 = 3;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ConfigInputStep {
    #[default]
    Begin,
    IdPaint,
    NeedHashFocus,
    HashPaint,
    NextFocus,
    Done,
}

#[derive(Default)]
struct ConfigInputProof {
    step: ConfigInputStep,
    since: Option<Instant>,
    id: Option<HWND>,
    hash: Option<HWND>,
    id_witness: Option<Value>,
    hash_witness: Option<Value>,
    clipboard_unchanged: Option<bool>,
}

impl ConfigInputProof {
    fn step(&mut self, next: ConfigInputStep) {
        self.step = next;
        self.since = Some(Instant::now());
    }

    fn ready_for_probe(&self) -> bool {
        self.since.is_some_and(|time| time.elapsed() >= INPUT_WAIT)
    }

    unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        l: &window_welcome::Layout,
        client: Rect,
        dpi: u32,
    ) -> Result<Option<Value>, String> {
        use window_welcome::InputKind::{TelegramHash, TelegramId};
        let (id, id_view) = verify_config_editor(h, s, l, client, TelegramId, false, true, dpi)?;
        let (hash, hash_view) =
            verify_config_editor(h, s, l, client, TelegramHash, true, false, dpi)?;
        if id == hash || !edit_visual_order(id_view, hash_view) {
            return Err(
                "API ID and API hash did not realize distinct, non-overlapping native EDITs."
                    .into(),
            );
        }
        if *self.id.get_or_insert(id) != id || *self.hash.get_or_insert(hash) != hash {
            return Err("The onboarding configuration unexpectedly replaced a native EDIT during ordinary focus traversal.".into());
        }
        match self.step {
            ConfigInputStep::Begin => {
                if GetWindowTextLengthW(id) != 0 || GetWindowTextLengthW(hash) != 0 {
                    return Err("Disposable API setup started with prefilled field values.".into());
                }
                SetFocus(id);
                if GetFocus() != id {
                    return Err("Could not focus the actual numeric API ID EDIT.".into());
                }
                post_chars(id, &SYNTHETIC_ID_CHARS)?;
                self.step(ConfigInputStep::IdPaint);
            }
            ConfigInputStep::IdPaint if self.ready_for_probe() => {
                if GetFocus() != id || GetWindowTextLengthW(id) != SYNTHETIC_DIGITS as i32 {
                    return Err(
                        "The real numeric API ID EDIT did not reject the synthetic letter.".into(),
                    );
                }
                let mut witness = probe_native_edit(id, id_view, s.colors, dpi)?;
                witness["border_and_hit_geometry"] =
                    probe_field_border(h, l, TelegramId, s.colors)?;
                self.id_witness = Some(witness);
                select_all_focused_edit(id, SYNTHETIC_DIGITS)?;
                // Leave wrapper state untouched; let ordinary key pretranslation
                // deliver Tab from the real input queue in the next UI turn.
                queue_key(id, VK_TAB)?;
                self.step(ConfigInputStep::NeedHashFocus);
            }
            ConfigInputStep::NeedHashFocus if self.ready_for_probe() => {
                if GetFocus() != hash {
                    return Err(
                        "Tab did not move from API ID into the actual API hash EDIT.".into(),
                    );
                }
                post_chars(hash, &SYNTHETIC_HASH_CHARS)?;
                self.step(ConfigInputStep::HashPaint);
            }
            ConfigInputStep::HashPaint if self.ready_for_probe() => {
                let n = SYNTHETIC_HASH_CHARS.len() as u32;
                if GetFocus() != hash || GetWindowTextLengthW(hash) != n as i32 {
                    return Err("The masked API hash EDIT did not retain exactly the intentionally short fixture input.".into());
                }
                let mut witness = probe_native_edit(hash, hash_view, s.colors, dpi)?;
                witness["border_and_hit_geometry"] =
                    probe_field_border(h, l, TelegramHash, s.colors)?;
                self.hash_witness = Some(witness);
                select_all_focused_edit(hash, n)?;
                // Do not open/read the clipboard or log text; the test pushes
                // only a short synthetic string to an authorized isolated EDIT.
                // A broken copy guard changes native sequence metadata.
                let before = GetClipboardSequenceNumber();
                SendMessageW(hash, WM_COPY, 0, 0);
                let after = GetClipboardSequenceNumber();
                if before != after {
                    return Err("The secure API hash EDIT modified clipboard state on Copy.".into());
                }
                self.clipboard_unchanged = (before != 0).then_some(true);
                queue_key(hash, VK_TAB)?;
                self.step(ConfigInputStep::NextFocus);
            }
            ConfigInputStep::NextFocus if self.ready_for_probe() => {
                if GetFocus() != h || s.welcome_focused_control() != Some(WelcomeHit::Submit) {
                    return Err(
                        "Tab did not leave the API hash EDIT for the actual Submit action.".into(),
                    );
                }
                clear_fixture_edit(id)?;
                clear_fixture_edit(hash)?;
                self.step(ConfigInputStep::Done);
            }
            _ => {}
        }
        if self.step != ConfigInputStep::Done {
            return Ok(None);
        }
        let model = s
            .welcome_model()
            .ok_or("The API form disappeared during input verification.")?;
        let mut dpi_layouts = Vec::with_capacity(3);
        for requested in [120, 144, 192] {
            let p = |n| paint::px(requested, n);
            let viewport = Rect::new(0, 0, p(756), p(520));
            let layout = window_welcome::Layout::new(viewport, requested, &model);
            let a = numeric_geometry(&layout, TelegramId)?;
            let b = numeric_geometry(&layout, TelegramHash)?;
            if !inside(viewport, a)
                || !inside(viewport, b)
                || !edit_visual_order(a, b)
                || a.h < p(14)
                || b.h < p(14)
            {
                return Err(format!(
                    "API input layout clipped or overlapped at synthetic DPI {requested}."
                ));
            }
            dpi_layouts.push(requested);
        }
        Ok(Some(json!({
            "distinct_edit_hwnds": true,
            "api_id_numeric_only": true,
            "api_hash_masked": true,
            "numeric_wrong_character_rejected": true,
            "ctrl_a_exact_id_and_hash": true,
            "tab_id_to_hash_to_next": true,
            "hash_copy_sequence_unchanged": self.clipboard_unchanged,
            "synthetic_inputs_cleared": true,
            "actual_dpi": dpi,
            "layout_only_dpi_checks": dpi_layouts,
            "native_id": self.id_witness,
            "native_hash": self.hash_witness,
        })))
    }
}

fn edit_visual_order(first: Rect, second: Rect) -> bool {
    (first.right() < second.x && first.y < second.bottom() && second.y < first.bottom())
        || (first.bottom() < second.y && first.x < second.right() && second.x < first.right())
}

unsafe fn probe_field_border(
    h: HWND,
    layout: &window_welcome::Layout,
    kind: window_welcome::InputKind,
    p: Palette,
) -> Result<Value, String> {
    let field = layout
        .field_border(kind)
        .ok_or("The native API EDIT lacks an enclosing field.")?;
    let viewport = numeric_geometry(layout, kind)?;
    let center_x = field.x + field.w / 2;
    let panel_hit = layout.field_hit(center_x, field.y) == Some(kind)
        && layout.field_hit(center_x, field.bottom() - 1) == Some(kind);
    let boundary = ClientDc::open(h)?;
    let physical = GetPixel(boundary.1, center_x, field.y);
    if !panel_hit
        || !inside(field, viewport)
        || physical == CLR_INVALID
        || rgb_distance(physical, p.border) > 18
    {
        return Err(format!(
            "The native {kind:?} field envelope or actual border ink did not cover its intended physical hit geometry."
        ));
    }
    Ok(json!({"field_size_px": [field.w, field.h], "field_hit_and_painted_border": true}))
}

fn numeric_geometry(
    layout: &window_welcome::Layout,
    kind: window_welcome::InputKind,
) -> Result<Rect, String> {
    let mut fields = layout.inputs().iter().filter(|input| input.kind == kind);
    let first = fields
        .next()
        .ok_or_else(|| format!("Missing actual {kind:?} input geometry."))?;
    if fields.next().is_some() {
        return Err(format!("Duplicate actual {kind:?} native input geometry."));
    }
    Ok(first.rect)
}

unsafe fn verify_config_editor(
    h: HWND,
    s: &State,
    layout: &window_welcome::Layout,
    client: Rect,
    kind: window_welcome::InputKind,
    masked: bool,
    numeric: bool,
    dpi: u32,
) -> Result<(HWND, Rect), String> {
    let wanted = numeric_geometry(layout, kind)?;
    let edit = s.welcome.editor_for(kind);
    let child =
        child_rect(h, edit).ok_or_else(|| format!("No actual native EDIT for {kind:?}."))?;
    let style = GetWindowLongPtrW(edit, GWL_STYLE) as u32;
    let password = SendMessageW(edit, EM_GETPASSWORDCHAR, 0, 0);
    let expected_mask = if masked { 0x2022 } else { 0 };
    if IsWindowVisible(edit) == 0
        || IsWindowEnabled(edit) == 0
        || !inside(client, wanted)
        || !inside(wanted, child)
        || child.h < paint::px(dpi, 14)
        || (style & ES_PASSWORD as u32 != 0) != masked
        || password != expected_mask
        || (style & ES_NUMBER as u32 != 0) != numeric
    {
        return Err(format!(
            "Native {kind:?} EDIT is hidden, disabled, clipped, incorrectly numeric or incorrectly masked: child={child:?}, viewport={wanted:?}, native password-mask code={password:#x}."
        ));
    }
    Ok((edit, child))
}

unsafe fn queue_key(h: HWND, key: u16) -> Result<(), String> {
    if PostMessageW(h, WM_KEYDOWN, key as usize, 1) == 0
        || PostMessageW(h, WM_KEYUP, key as usize, (1u32 | (3 << 30)) as isize) == 0
    {
        return Err("Could not queue the real native onboarding key press and release.".into());
    }
    Ok(())
}

unsafe fn post_chars(h: HWND, chars: &[u8]) -> Result<(), String> {
    if chars
        .iter()
        .any(|ch| PostMessageW(h, WM_CHAR, *ch as usize, 1) == 0)
    {
        return Err("Could not queue isolated native onboarding test input.".into());
    }
    Ok(())
}

struct ThreadKeys([u8; 256]);
impl Drop for ThreadKeys {
    fn drop(&mut self) {
        // SetKeyboardState changes only this UI thread's queue state; no
        // SendInput/global physical keys or changes to user's settings.
        unsafe { SetKeyboardState(self.0.as_ptr()) };
    }
}

unsafe fn select_all_focused_edit(edit: HWND, len: u32) -> Result<(), String> {
    if GetFocus() != edit || len == 0 {
        return Err("Ctrl+A witness lost the known synthetic EDIT focus.".into());
    }
    SendMessageW(edit, EM_SETSEL, len as usize, len as isize);
    let mut prior = [0; 256];
    if GetKeyboardState(prior.as_mut_ptr()) == 0 {
        return Err("Could not read the isolated UI thread's keyboard state.".into());
    }
    let prior = ThreadKeys(prior);
    let mut ctrl = prior.0;
    ctrl[VK_CONTROL as usize] |= 0x80;
    if SetKeyboardState(ctrl.as_ptr()) == 0 {
        return Err("Could not set temporary Ctrl on the isolated UI thread.".into());
    }
    SendMessageW(edit, WM_KEYDOWN, b'A' as usize, 1);
    SendMessageW(edit, WM_KEYUP, b'A' as usize, (1u32 | (3 << 30)) as isize);
    drop(prior);
    let (mut start, mut end) = (u32::MAX, u32::MAX);
    SendMessageW(
        edit,
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    );
    if (start, end) != (0, len) {
        return Err(format!(
            "Ctrl+A did not select the whole {len}-unit synthetic field: selection={start}..{end}."
        ));
    }
    Ok(())
}

unsafe fn clear_fixture_edit(edit: HWND) -> Result<(), String> {
    SetWindowTextW(edit, [0u16].as_ptr());
    SendMessageW(edit, EM_EMPTYUNDOBUFFER, 0, 0);
    if GetWindowTextLengthW(edit) != 0 {
        return Err("The isolated synthetic onboarding input could not be cleared.".into());
    }
    Ok(())
}

unsafe fn probe_native_edit(
    edit: HWND,
    child: Rect,
    p: Palette,
    dpi: u32,
) -> Result<Value, String> {
    let mut gui = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let mut rc = RECT::default();
    if GetGUIThreadInfo(GetCurrentThreadId(), &mut gui) == 0
        || gui.hwndCaret != edit
        || GetClientRect(edit, &mut rc) == 0
    {
        return Err(
            "The focused native configuration EDIT did not produce a real Win32 caret.".into(),
        );
    }
    let client = Rect::from_win(rc);
    let caret = Rect::from_win(gui.rcCaret);
    if !inside(client, caret) || caret.h < paint::px(dpi, 9) || caret.h > child.h {
        return Err(format!(
            "The native configuration caret was clipped: {caret:?}, client={client:?}."
        ));
    }

    let dc = ClientDc::open(edit)?;
    let font = SendMessageW(edit, WM_GETFONT, 0, 0) as HFONT;
    if font.is_null() {
        return Err("The focused native configuration EDIT has no real font.".into());
    }
    let mut actual_font = LOGFONTW::default();
    if GetObjectW(
        font.cast(),
        size_of::<LOGFONTW>() as i32,
        (&mut actual_font as *mut LOGFONTW).cast(),
    ) != size_of::<LOGFONTW>() as i32
    {
        return Err("Could not inspect the actual selected native EDIT font size.".into());
    }
    let old = SelectObject(dc.1, font);
    if old.is_null() || old as isize == -1 {
        return Err("Could not select the actual EDT font for line measurement.".into());
    }
    let mut tm = TEXTMETRICW::default();
    let metrics = GetTextMetricsW(dc.1, &mut tm) != 0;
    SelectObject(dc.1, old);
    if !metrics || tm.tmHeight < paint::px(dpi, 10) || tm.tmHeight > client.h {
        return Err("The native configuration EDIT does not fully fit its text line.".into());
    }

    // Inspect visible synthetic ink only after actual child paints, without
    // preserving or returning any raster. Restrict bounds to text preceding
    // the caret, so a flashing cursor is not mistaken for glyph content.
    let crop = Rect::new(0, 0, caret.x.clamp(0, client.w), client.h);
    if crop.w == 0 || i64::from(crop.w) * i64::from(crop.h) > MAX_PROBE_PIXELS as i64 {
        return Err("The synthetic credentials had no bounded visible EDIT glyph cells.".into());
    }
    UpdateWindow(edit);
    let stage = crate::motion_surface::Surface::new(dc.1, crop)
        .ok_or("Could not allocate bounded native EDIT ink evidence.")?;
    if BitBlt(stage.dc, 0, 0, crop.w, crop.h, dc.1, 0, 0, SRCCOPY) == 0 {
        return Err("Could not sample actual native EDIT glyph coverage.".into());
    }
    let mut ink = 0;
    let (mut first_y, mut last_y) = (crop.bottom(), -1);
    for y in 0..crop.h {
        for x in 0..crop.w {
            let pixel = GetPixel(stage.dc, x, y);
            if pixel == CLR_INVALID {
                return Err("Could not read a synthetic EDIT probe pixel.".into());
            }
            if pixel != p.background && measure_contrast(pixel, p.background) >= 3.0 {
                ink += 1;
                first_y = first_y.min(y);
                last_y = last_y.max(y);
            }
        }
    }
    if ink < 4 || first_y == 0 || last_y >= crop.bottom() - 1 {
        return Err(format!(
            "The native EDIT glyph line contacted/clipped a physical edge: h={}, ink={ink}, vertical={first_y}..{last_y}.",
            crop.h
        ));
    }
    Ok(json!({
        "child_size_px": [client.w, client.h],
        "text_line_height_px": tm.tmHeight,
        "font_height_px": actual_font.lfHeight.unsigned_abs(),
        "native_caret_size_px": [caret.w, caret.h],
        "glyph_ink_pixels": ink,
        "glyph_top_bottom_px": [first_y, last_y],
        "glyphs_inside_vertical_clip": true,
    }))
}

const LANGUAGE_WATCHDOG: usize = 0x5245_4c57;
const LANGUAGE_LIMIT: Duration = Duration::from_secs(4);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum PopupTrialMode {
    Pointer,
    Keyboard,
}

struct PopupTrial {
    mode: PopupTrialMode,
    owner: HWND,
    popup: HWND,
    anchor: Rect,
    dpi: u32,
    selected: usize,
    current: Option<usize>,
    initial_hover: Option<usize>,
    fired: Instant,
    saw_intermediate_pose: bool,
    saved_pointer: Option<(POINT, POINT)>,
    result: Option<Result<Value, String>>,
}

impl PopupTrial {
    unsafe fn restore_pointer(&mut self) {
        if let Some((original, synthetic)) = self.saved_pointer.take() {
            let mut actual = POINT::default();
            if GetCursorPos(&mut actual) != 0 && (actual.x, actual.y) == (synthetic.x, synthetic.y)
            {
                SetCursorPos(original.x, original.y);
            }
        }
    }
}
impl Drop for PopupTrial {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.owner, LANGUAGE_WATCHDOG);
            self.restore_pointer();
        }
    }
}
thread_local! {
    static LANGUAGE_TRIAL: RefCell<Option<PopupTrial>> = const { RefCell::new(None) };
}

unsafe extern "system" fn language_watchdog(owner: HWND, _: u32, id: usize, _: u32) {
    if id != LANGUAGE_WATCHDOG {
        return;
    }
    LANGUAGE_TRIAL.with(|trial| {
        let Ok(mut item) = trial.try_borrow_mut() else { return; };
        let Some(item) = item.as_mut().filter(|item| item.owner == owner) else { return; };
        if item.result.is_none() && item.fired.elapsed() >= LANGUAGE_LIMIT {
            item.result = Some(Err(format!(
                "Live native language popup {:?} did not complete (opened={}, hover/keyboard target={:?}, actual intermediate pose={}).",
                item.mode, !item.popup.is_null(), item.current, item.saw_intermediate_pose
            )));
            if !item.popup.is_null() && IsWindow(item.popup) != 0 {
                PostMessageW(item.popup, WM_CANCELMODE, 0, 0);
            }
        }
    });
}

#[derive(Default)]
struct LanguagePopupProof {
    mouse: Option<Value>,
    keyboard: Option<Value>,
    armed: bool,
    initial: Option<Language>,
    chosen: Option<Language>,
}
impl LanguagePopupProof {
    unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        layout: &window_welcome::Layout,
        client: Rect,
        dpi: u32,
    ) -> Result<Option<Value>, String> {
        let lang = s
            .welcome_model()
            .ok_or("Native language chooser lost its owner panel.")?
            .language;
        let initial = *self.initial.get_or_insert(lang);
        if self.armed {
            let result = LANGUAGE_TRIAL.with(|stored| {
                let mut stored = stored.borrow_mut();
                if stored.as_ref().is_none_or(|t| t.result.is_some()) {
                    stored.take().and_then(|mut t| t.result.take())
                } else {
                    None
                }
            });
            let Some(result) = result else {
                return Ok(None);
            };
            self.armed = false;
            if self.mouse.is_none() {
                if lang != initial {
                    return Err(
                        "Escape in the real language popup unexpectedly changed the locale.".into(),
                    );
                }
                self.mouse = Some(result?);
            } else {
                let result = result?;
                let chosen = result["target_language_index"]
                    .as_u64()
                    .and_then(|i| Language::ALL.get(i as usize))
                    .copied()
                    .ok_or("Could not identify the real keyboard-selected language.")?;
                if lang != chosen || lang == initial {
                    return Err("The real language popup keyboard selection did not update the native login locale.".into());
                }
                self.chosen = Some(chosen);
                self.keyboard = Some(result);
                // The modal did close; allow the actual owner re-layout and
                // post-modal paint to reach the ordinary loop before probing
                // the final independent literal in this selected language.
                return Ok(None);
            }
        }

        if let Some(chosen) = self.chosen {
            if GetUpdateRect(h, null_mut(), 0) != 0 {
                return Ok(None);
            }
            return Ok(Some(json!({
                "mouse_open_hover_escape": self.mouse,
                "keyboard_open_move_select": self.keyboard,
                "initial_language": initial.as_str(),
                "applied_language": chosen.as_str(),
                "native_locale_applied": true,
                "shared_sort_popup": true,
            })));
        }

        let control = target(layout, client, WelcomeHit::Language)?;
        let mode = if self.mouse.is_none() {
            PopupTrialMode::Pointer
        } else {
            PopupTrialMode::Keyboard
        };
        if GetForegroundWindow() != h {
            SetForegroundWindow(h);
            if GetForegroundWindow() != h {
                return Err(
                    "The isolated native owner was not foreground for the real language menu."
                        .into(),
                );
            }
        }
        if mode == PopupTrialMode::Keyboard
            && (GetFocus() != h || s.welcome_focused_control() != Some(WelcomeHit::Language))
        {
            return Err("Closing the real language popup did not retain the correct keyboard trigger focus.".into());
        }
        let selected = Language::ALL
            .iter()
            .position(|&l| l == initial)
            .ok_or("The starting native locale is not an enabled menu row.")?;
        let mut tl = POINT {
            x: control.x,
            y: control.y,
        };
        let mut br = POINT {
            x: control.right(),
            y: control.bottom(),
        };
        if ClientToScreen(h, &mut tl) == 0 || ClientToScreen(h, &mut br) == 0 {
            return Err(
                "Could not resolve the actual language trigger on the isolated desktop.".into(),
            );
        }
        let arm = LANGUAGE_TRIAL.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_some() || SetTimer(h, LANGUAGE_WATCHDOG, 50, Some(language_watchdog)) == 0 {
                return false;
            }
            *slot = Some(PopupTrial {
                mode,
                owner: h,
                popup: null_mut(),
                anchor: Rect::new(tl.x, tl.y, br.x - tl.x, br.y - tl.y),
                dpi,
                selected,
                current: None,
                initial_hover: None,
                fired: Instant::now(),
                saw_intermediate_pose: false,
                saved_pointer: None,
                result: None,
            });
            true
        });
        if !arm {
            return Err("Could not arm the isolated native language-popup witness timer.".into());
        }
        self.armed = true;
        let input = if mode == PopupTrialMode::Pointer {
            let (x, y) = midpoint(control);
            post_local_click(h, x, y)
        } else {
            queue_key(h, VK_RETURN)
        };
        if let Err(e) = input {
            LANGUAGE_TRIAL.with(|slot| {
                slot.borrow_mut().take();
            });
            return Err(e);
        }
        Ok(None)
    }
}

fn expected_popup_box(anchor: Rect, work: Rect, dpi: u32) -> Option<Rect> {
    let p = |n| paint::px(dpi, n);
    let border = p(4);
    let available_w = work.w - p(8);
    let available_h = work.h - p(8);
    if available_w < p(90) || available_h < p(40) {
        return None;
    }
    let width = p(192).min(available_w);
    let height = (p(32) * Language::ALL.len() as i32 + 2 * p(4))
        .min(available_h)
        .min(p(540));
    let below = anchor.bottom() + p(4);
    let above = anchor.y - p(4) - height;
    let flip = below + height > work.bottom() - border && above >= work.y + border;
    let x = (anchor.right() - width).clamp(work.x + border, work.right() - border - width);
    let y =
        (if flip { above } else { below }).clamp(work.y + border, work.bottom() - border - height);
    Some(Rect::new(x, y, width, height))
}

/// Called only by the shared modal's genuine successful presentation callback.
/// Runs on its own UI thread; no owner app State borrow or captured edit data.
pub(super) fn observe_active_language_popup(owner: HWND, proof: drive_popup::PopupProof) {
    LANGUAGE_TRIAL.with(|cell| {
        let Ok(mut item) = cell.try_borrow_mut() else {
            return;
        };
        let Some(item) = item
            .as_mut()
            .filter(|x| x.owner == owner && x.result.is_none())
        else {
            return;
        };
        let worked = unsafe { inspect_modal_popup(item, proof) };
        match worked {
            Ok(None) => {}
            Ok(Some(report)) => item.result = Some(Ok(report)),
            Err(error) => {
                item.result = Some(Err(error));
                unsafe {
                    if !item.popup.is_null() && IsWindow(item.popup) != 0 {
                        PostMessageW(item.popup, WM_CANCELMODE, 0, 0);
                    }
                }
            }
        }
    });
}

unsafe fn inspect_modal_popup(
    trial: &mut PopupTrial,
    proof: drive_popup::PopupProof,
) -> Result<Option<Value>, String> {
    if proof.hwnd.is_null()
        || proof.hwnd == trial.owner
        || GetWindow(proof.hwnd, GW_OWNER) != trial.owner
        || GetWindowThreadProcessId(proof.hwnd, null_mut()) != GetCurrentThreadId()
    {
        return Err(
            "The language observer did not receive the actual owned native modal popup.".into(),
        );
    }
    if trial.popup.is_null() {
        trial.popup = proof.hwnd;
        trial.initial_hover = proof.hot;
    } else if proof.hwnd != trial.popup {
        return Err("A single language popup presentation unexpectedly changed HWNDs.".into());
    }
    if proof.selected != Some(trial.selected)
        || proof.row_count != Language::ALL.len()
        || proof.checkmarks != 1
        || proof.row_height != paint::px(trial.dpi, 32)
    {
        return Err("The real native language menu did not share Sort rows or the single current-locale check.".into());
    }
    if proof.opacity != 255 || proof.scale != 1.0 || proof.dy != 0 {
        if !proof.animated {
            return Err("The reduced-motion language popup published an animated pose.".into());
        }
        trial.saw_intermediate_pose |= proof.opacity > 0;
        return Ok(None);
    }
    if proof.animated && !trial.saw_intermediate_pose {
        return Err(
            "The animated language popup did not publish a genuine intermediate frame.".into(),
        );
    }
    let anchor = trial.anchor.win();
    let monitor = MonitorFromRect(&anchor, MONITOR_DEFAULTTONEAREST);
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if monitor.is_null() || GetMonitorInfoW(monitor, &mut info) == 0 {
        return Err("Could not verify the language popup seam against its actual monitor.".into());
    }
    let panel = Rect::from_win(proof.panel);
    if expected_popup_box(trial.anchor, Rect::from_win(info.rcWork), trial.dpi) != Some(panel) {
        return Err(format!(
            "Native language popup did not preserve Sort's end-aligned 4-DIP gutter: actual={panel:?}, anchor={:?}.",
            trial.anchor
        ));
    }
    let pixels = proof
        .pixels
        .ok_or("A settled language popup did not provide its actual published surface samples.")?;
    let p = proof.palette;
    let body = if p.high_contrast {
        p.surface
    } else {
        p.by_theme(0xffffff, 0x141518)
    };
    let hover = if p.high_contrast {
        p.active
    } else {
        p.by_theme(0xf1f1f1, 0x1f2124)
    };
    if pixels.body != body || pixels.rounded_corner_alpha >= 255 {
        return Err("The presented language popup did not use the same settled Sort surface and rounded transparency.".into());
    }
    if trial.current.is_none() {
        if trial.initial_hover != Some(trial.selected) {
            return Err(
                "The native language popup did not first focus the existing language.".into(),
            );
        }
        let index = match trial.mode {
            PopupTrialMode::Pointer => (0..proof.row_count)
                .filter(|&i| i != trial.selected)
                .find(|&i| {
                    proof
                        .row_rect(i)
                        .is_some_and(|r| r.bottom - r.top == proof.row_height)
                })
                .ok_or(
                    "No distinct visible language row was available for actual pointer hover.",
                )?,
            PopupTrialMode::Keyboard => (proof.hot.unwrap_or(trial.selected) + 1) % proof.row_count,
        };
        trial.current = Some(index);
        if trial.mode == PopupTrialMode::Pointer {
            let row = Rect::from_win(
                proof
                    .row_rect(index)
                    .ok_or("The hover target row was clipped.")?,
            );
            if !inside(panel, row) {
                return Err(
                    "The requested real hover point was outside the native language popup.".into(),
                );
            }
            let mut saved = POINT::default();
            if GetCursorPos(&mut saved) == 0 {
                return Err(
                    "Could not preserve the isolated pointer before testing language hover.".into(),
                );
            }
            let (x, y) = midpoint(row);
            let hovered = POINT { x, y };
            if SetCursorPos(x, y) == 0 {
                return Err(
                    "Could not move the actual dedicated runner pointer into the language row."
                        .into(),
                );
            }
            trial.saved_pointer = Some((saved, hovered));
        } else {
            queue_key(trial.popup, VK_DOWN)?;
        }
        return Ok(None);
    }
    let index = trial.current.unwrap();
    if proof.hot != Some(index) {
        return Ok(None);
    }
    if proof
        .row_rect(index)
        .is_none_or(|r| !inside(panel, Rect::from_win(r)))
        || pixels.hot != Some(hover)
    {
        return Err("The actual hovered/focused language row did not paint its shared Sort hover style inside the hitbox.".into());
    }
    queue_key(
        trial.popup,
        if trial.mode == PopupTrialMode::Pointer {
            VK_ESCAPE
        } else {
            VK_RETURN
        },
    )?;
    Ok(Some(json!({
        "real_popup_presented": true,
        "menu_width_px": panel.w,
        "row_height_px": proof.row_height,
        "row_count": proof.row_count,
        "selection_check_count": proof.checkmarks,
        "initial_language_index": trial.selected,
        "target_language_index": index,
        "real_sort_anchor_and_hit_seam": true,
        "actual_layer_body_rgb": hex(pixels.body),
        "actual_hover_rgb": hex(hover),
        "rounded_corner_alpha": pixels.rounded_corner_alpha,
        "theme": if p.dark { "dark" } else { "light" },
        "reduced_motion": !proof.animated,
        "intermediate_native_pose_seen": trial.saw_intermediate_pose,
    })))
}

// Fixed fictional values understood by the no-network phone fixture only.
const PHONE_PASTE_FIXTURE: &str = "+1 (202) 555-0107";
const PHONE_TYPED_FIXTURE: &[u8] = b"12025550108";
const PHONE_DIGITS: i32 = 11;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum PhoneStep {
    #[default]
    Initial,
    ClearSelection,
    PrefixBackspace,
    PasteReady,
    PastedPaint,
    FirstCode,
    KeyboardChange,
    FirstPhoneAgain,
    RetypedPaint,
    SecondCode,
    FinalPhone,
}

#[derive(Default)]
struct PhoneFlow {
    step: PhoneStep,
    since: Option<Instant>,
    paint_floor: u64,
    before_code_challenge: u64,
    after_code_challenge: u64,
    first_code_paint: u64,
    second_code_paint: u64,
    first_return_paint: u64,
    key_tabs: usize,
    first_change_action: Option<Value>,
    second_change_action: Option<Value>,
    initial_prefix: Option<Value>,
    after_delete_prefix: Option<Value>,
    after_backspace_prefix: Option<Value>,
    pasted_witness: Option<Value>,
    retyped_witness: Option<Value>,
}

impl PhoneFlow {
    fn step(&mut self, next: PhoneStep) {
        self.step = next;
        self.since = Some(Instant::now());
    }
    fn waited(&self) -> bool {
        self.since.is_some_and(|time| time.elapsed() >= INPUT_WAIT)
    }

    unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        scenario: &str,
        painted: LoginPaint,
    ) -> Result<Option<Value>, String> {
        use window_welcome::InputKind::{Code, Phone};
        let frame = s.ctl.snapshot();
        let Some(model) = s.welcome_model() else {
            return Ok(None);
        };
        if model.page == Page::Connecting
            || frame.auth == Auth::Starting
            || frame.busy
            || s.ctl.has_pending()
            || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
            || GetUpdateRect(h, null_mut(), 0) != 0
        {
            return Ok(None);
        }
        if painted.page != model.page || frame.login_issue.is_some() {
            return Ok(None);
        }
        let layout = s
            .welcome_layout(h)
            .ok_or("Phone fixture did not realize its native viewport.")?;
        let mut client_rect = RECT::default();
        if GetClientRect(h, &mut client_rect) == 0 {
            return Err("Could not inspect the delegated native phone viewport.".into());
        }
        let client = Rect::from_win(client_rect);
        let dpi = effective_dpi(h, s.depth);
        let auth = frame.auth;
        let attempt = frame.login_attempt;
        let challenge = frame.login_challenge;
        let phone = || s.welcome.editor_for(Phone);
        let code = || s.welcome.editor_for(Code);
        let require_empty_phone = || -> Result<HWND, String> {
            let result = phone();
            verify_login_editor(h, result, &layout, Phone, false)?;
            if GetWindowTextLengthW(result) != 0 || !code().is_null() {
                return Err(
                    "Change Phone retained native phone digits or a previous code EDIT.".into(),
                );
            }
            Ok(result)
        };
        let expect_phone = |attempts| {
            attempt == attempts
                && challenge == 0
                && auth == Auth::Phone
                && model.page == Page::Phone
        };
        let expect_code = |attempts| {
            attempt == attempts && challenge != 0 && auth == Auth::Code && model.page == Page::Code
        };
        let pair = |r: Rect| {
            let (x, y) = midpoint(r);
            post_local_click(h, x, y)
        };
        match self.step {
            PhoneStep::Initial if expect_phone(1) => {
                let handle = require_empty_phone()?;
                if GetForegroundWindow() != h {
                    SetForegroundWindow(h);
                }
                SetFocus(handle);
                if GetFocus() != handle {
                    return Err("Could not focus the actual initially blank phone EDIT.".into());
                }
                self.initial_prefix = Some(probe_phone_prefix(h, &layout, client, s.colors, dpi)?);
                post_chars(handle, b"74")?;
                self.step(PhoneStep::ClearSelection);
            }
            PhoneStep::ClearSelection if expect_phone(1) && self.waited() => {
                let handle = phone();
                if GetFocus() != handle || GetWindowTextLengthW(handle) != 2 {
                    return Err(
                        "The native phone EDIT did not accept its two synthetic digits.".into(),
                    );
                }
                select_all_focused_edit(handle, 2)?;
                queue_key(handle, VK_DELETE)?;
                self.step(PhoneStep::PrefixBackspace);
            }
            PhoneStep::PrefixBackspace if expect_phone(1) && self.waited() => {
                let handle = require_empty_phone()?;
                if GetWindowTextLengthW(handle) != 0 {
                    return Err("Ctrl+A/Delete did not clear just the phone EDIT digits.".into());
                }
                self.after_delete_prefix =
                    Some(probe_phone_prefix(h, &layout, client, s.colors, dpi)?);
                // Real EDIT backspace at the start of a blank control cannot
                // remove the plus drawn in the separate parent field.
                if PostMessageW(handle, WM_CHAR, 8, 1) == 0 {
                    return Err("Could not send Backspace to the actual phone EDIT.".into());
                }
                self.step(PhoneStep::PasteReady);
            }
            PhoneStep::PasteReady if expect_phone(1) && self.waited() => {
                let handle = require_empty_phone()?;
                self.after_backspace_prefix =
                    Some(probe_phone_prefix(h, &layout, client, s.colors, dpi)?);
                paste_fictional_phone(h, handle)?;
                self.step(PhoneStep::PastedPaint);
            }
            PhoneStep::PastedPaint if expect_phone(1) && self.waited() => {
                let handle = phone();
                if GetFocus() != handle || GetWindowTextLengthW(handle) != PHONE_DIGITS {
                    return Err("The real phone EDIT did not normalize the formatted synthetic paste into its eleven digits.".into());
                }
                let child = child_rect(h, handle)
                    .ok_or("The synthetic phone EDIT child position is unavailable.")?;
                let mut proof = probe_native_edit(handle, child, s.colors, dpi)?;
                if proof["font_height_px"].as_i64().unwrap_or(0) < i64::from(paint::px(dpi, 17))
                    || proof["text_line_height_px"].as_i64().unwrap_or(0)
                        < i64::from(paint::px(dpi, 17))
                {
                    return Err(format!(
                        "The phone EDIT em size is too small: actual={} px, line={} px, child height={} px, DPI={dpi}.",
                        proof["font_height_px"], proof["text_line_height_px"], child.h,
                    ));
                }
                proof["border_and_hit_geometry"] = probe_field_border(h, &layout, Phone, s.colors)?;
                self.pasted_witness = Some(proof);
                let _ = target(&layout, client, WelcomeHit::Submit)?;
                self.paint_floor = painted.serial;
                queue_key(handle, VK_RETURN)?;
                self.step(PhoneStep::FirstCode);
            }
            PhoneStep::FirstCode
                if expect_code(2) && painted.proves(Page::Code, self.paint_floor) =>
            {
                let handle = code();
                verify_login_editor(h, handle, &layout, Code, false)?;
                if GetWindowTextLengthW(handle) != 0 || !phone().is_null() {
                    return Err(
                        "The first Code page prefilled a code or kept the old phone EDIT.".into(),
                    );
                }
                self.first_change_action = Some(probe_change_phone_action(
                    h, &layout, client, &model, s.colors, dpi,
                )?);
                self.before_code_challenge = challenge;
                self.first_code_paint = painted.serial;
                self.paint_floor = painted.serial;
                SetFocus(handle);
                queue_key(handle, VK_TAB)?;
                self.key_tabs = 1;
                self.step(PhoneStep::KeyboardChange);
            }
            PhoneStep::KeyboardChange if expect_code(2) && self.waited() => {
                if challenge != self.before_code_challenge {
                    return Err(
                        "The first code challenge changed before the actual Change Phone action."
                            .into(),
                    );
                }
                if GetFocus() == h && s.welcome_focused_control() == Some(WelcomeHit::ChangePhone) {
                    queue_key(h, VK_RETURN)?;
                    self.step(PhoneStep::FirstPhoneAgain);
                } else {
                    if self.key_tabs >= layout.targets().len() + 1 {
                        return Err("Native keyboard traversal did not reach the actual Change Phone action.".into());
                    }
                    let focus = GetFocus();
                    if focus != h && focus != code() {
                        return Err("Keyboard traversal escaped the isolated Code panel.".into());
                    }
                    queue_key(focus, VK_TAB)?;
                    self.key_tabs += 1;
                    self.step(PhoneStep::KeyboardChange);
                }
            }
            PhoneStep::FirstPhoneAgain
                if expect_phone(2) && painted.proves(Page::Phone, self.paint_floor) =>
            {
                let handle = require_empty_phone()?;
                self.first_return_paint = painted.serial;
                SetFocus(handle);
                post_chars(handle, PHONE_TYPED_FIXTURE)?;
                self.step(PhoneStep::RetypedPaint);
            }
            PhoneStep::RetypedPaint if expect_phone(2) && self.waited() => {
                let handle = phone();
                if GetFocus() != handle || GetWindowTextLengthW(handle) != PHONE_DIGITS {
                    return Err("The blank Phone panel did not accept a second fictional number through actual typing.".into());
                }
                let child =
                    child_rect(h, handle).ok_or("The second native phone EDIT is missing.")?;
                let mut proof = probe_native_edit(handle, child, s.colors, dpi)?;
                proof["border_and_hit_geometry"] = probe_field_border(h, &layout, Phone, s.colors)?;
                self.retyped_witness = Some(proof);
                self.paint_floor = painted.serial;
                queue_key(handle, VK_RETURN)?;
                self.step(PhoneStep::SecondCode);
            }
            PhoneStep::SecondCode
                if expect_code(3) && painted.proves(Page::Code, self.paint_floor) =>
            {
                if challenge == self.before_code_challenge {
                    return Err("The second Code page re-used the invalidated challenge.".into());
                }
                let handle = code();
                verify_login_editor(h, handle, &layout, Code, false)?;
                if GetWindowTextLengthW(handle) != 0 || !phone().is_null() {
                    return Err(
                        "The second Code pane retained an old response or phone EDIT.".into(),
                    );
                }
                self.after_code_challenge = challenge;
                self.second_code_paint = painted.serial;
                self.paint_floor = painted.serial;
                self.second_change_action = Some(probe_change_phone_action(
                    h, &layout, client, &model, s.colors, dpi,
                )?);
                pair(target(&layout, client, WelcomeHit::ChangePhone)?)?;
                self.step(PhoneStep::FinalPhone);
            }
            PhoneStep::FinalPhone
                if expect_phone(3) && painted.proves(Page::Phone, self.paint_floor) =>
            {
                let _ = require_empty_phone()?;
                let prefix = probe_phone_prefix(h, &layout, client, s.colors, dpi)?;
                let branding = verify_login_paint(
                    h,
                    &layout,
                    client,
                    model.language,
                    Page::Phone,
                    s.colors,
                    dpi,
                )?;
                let scaled = phone_layout_evidence(&model)?;
                let mut phone_flow = json!({
                        "initial_native_edit_empty":true,
                        "separate_prefix_initial":self.initial_prefix,
                        "separate_prefix_after_real_ctrl_a_delete":self.after_delete_prefix,
                        "separate_prefix_after_real_backspace":self.after_backspace_prefix,
                        "separate_prefix_restored":prefix,
                        "actual_scoped_formatted_paste_normalized":true,
                        "actual_second_native_typing_normalized":true,
                        "native_pasted_glyph_caret":self.pasted_witness,
                        "native_retyped_glyph_caret":self.retyped_witness,
                        "keyboard_change_phone":true,
                        "mouse_change_phone":true,
                        "first_change_phone_render":self.first_change_action,
                        "second_change_phone_render":self.second_change_action,
                        "actual_compact_layout":client.h < paint::px(dpi,550) || client.w < paint::px(dpi,440),
                        "actual_client_size_px":[client.w,client.h],
                });
                phone_flow["first_code_challenge_generation"] = json!(self.before_code_challenge);
                phone_flow["second_code_challenge_generation"] = json!(self.after_code_challenge);
                phone_flow["final_code_challenge_invalidated"] = json!(challenge == 0);
                phone_flow["first_code_end_paint"] = json!(self.first_code_paint);
                phone_flow["first_blank_phone_end_paint"] = json!(self.first_return_paint);
                phone_flow["second_code_end_paint"] = json!(self.second_code_paint);
                phone_flow["second_blank_phone_end_paint"] = json!(painted.serial);
                phone_flow["no_code_entered"] = json!(true);
                phone_flow["layout_only_dpi_checks"] = json!(scaled);
                return Ok(Some(json!({
                    "schema":1,
                    "status":"passed",
                    "scenario":scenario,
                    "ordinary_packaged_launch":true,
                    "mode":"telegram_read_only",
                    "transport_boundary":"synthetic_no_network",
                    "production_configuration_gate":false,
                    "same_hwnd":true,
                    "native_end_paint":true,
                    "first_terminal_page":"phone",
                    "typed_issue":"none",
                    "session_authenticated":false,
                    "search_edit_visible":false,
                    "credential_edit_visible":true,
                    "transport_attempts":attempt,
                    "final_paint_serial":painted.serial,
                    "theme":if s.colors.dark {"dark"} else {"light"},
                    "dpi":dpi,
                    "rendered_controls":branding,
                    "phone_flow":phone_flow,
                })));
            }
            _ => {}
        }
        Ok(None)
    }
}

fn prefix_and_digits_separate(prefix: Rect, edit: Rect, border: Rect) -> bool {
    inside(border, prefix)
        && inside(border, edit)
        && prefix.right() < edit.x
        && prefix.y < edit.bottom()
        && edit.y < prefix.bottom()
}

unsafe fn probe_phone_prefix(
    h: HWND,
    layout: &window_welcome::Layout,
    client: Rect,
    p: Palette,
    dpi: u32,
) -> Result<Value, String> {
    use window_welcome::InputKind::Phone;
    let prefix = layout
        .phone_prefix()
        .ok_or("The separate static phone prefix is missing.")?;
    let edit = numeric_geometry(layout, Phone)?;
    let border = layout
        .field_border(Phone)
        .ok_or("The phone prefix lacked its enclosing native field.")?;
    let (x, y) = midpoint(prefix);
    if !inside(client, border)
        || !prefix_and_digits_separate(prefix, edit, border)
        || layout.field_hit(x, y) != Some(Phone)
    {
        return Err(
            "The phone prefix overlaps the editable digits or is outside the actual phone hitbox."
                .into(),
        );
    }
    let view = ClientDc::open(h)?;
    let evidence = scan(
        view.1,
        prefix,
        p.background,
        p.text,
        "Static phone prefix outside native EDIT",
        dpi,
        Literal {
            text: window_welcome::PHONE_PREFIX,
            layout_box: prefix,
            dip: 18,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(json!({
        "literal": window_welcome::PHONE_PREFIX,
        "separate_static_glyph": true,
        "inside_phone_hit_region": true,
        "width_px": prefix.w,
        "height_px": prefix.h,
        "actual_glyph_pixels": evidence.report(),
    }))
}

unsafe fn probe_change_phone_action(
    h: HWND,
    layout: &window_welcome::Layout,
    client: Rect,
    model: &window_welcome::Model<'_>,
    p: Palette,
    dpi: u32,
) -> Result<Value, String> {
    let change = target(layout, client, WelcomeHit::ChangePhone)?;
    let submit = target(layout, client, WelcomeHit::Submit)?;
    if !separated(change, submit) || change.y < submit.bottom() || layout.phone_prefix().is_some() {
        return Err("Change Phone overlaps the actual Code submit or retained the editable phone projection.".into());
    }
    let view = ClientDc::open(h)?;
    let px = |n| paint::px(dpi, n);
    let glyph = scan(
        view.1,
        change.inset(px(14), px(4)),
        login_card_matte(p),
        p.text,
        "Actual Change Phone action",
        dpi,
        Literal {
            text: window_welcome::button_text(WelcomeHit::ChangePhone, model, false),
            layout_box: change.inset(px(7), 0),
            dip: 12,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(
        json!({"actual_action_pixels":glyph.report(),"independent_hitbox":true,"height_px":change.h}),
    )
}

fn phone_layout_evidence(model: &window_welcome::Model<'_>) -> Result<Vec<Value>, String> {
    use window_welcome::InputKind::Phone;
    let mut proofs = Vec::with_capacity(6);
    for dpi in [120, 144, 192] {
        let p = |n| paint::px(dpi, n);
        for (w, h, compact) in [(756, 480, true), (1080, 640, false)] {
            let client = Rect::new(0, 0, p(w), p(h));
            let layout = window_welcome::Layout::new(client, dpi, model);
            let edit = numeric_geometry(&layout, Phone)?;
            let prefix = layout
                .phone_prefix()
                .ok_or("The scaled layout lost its separate phone prefix.")?;
            let border = layout
                .field_border(Phone)
                .ok_or("The scaled phone field is missing.")?;
            let (x, y) = midpoint(prefix);
            if edit.h < p(24)
                || !inside(client, border)
                || !prefix_and_digits_separate(prefix, edit, border)
                || layout.field_hit(x, y) != Some(Phone)
            {
                return Err(format!(
                    "Phone prefix or digits clipped/overlapped in the {dpi} DPI compact={compact} layout."
                ));
            }
            let _ = target(&layout, client, WelcomeHit::Submit)?;
            proofs.push(json!({"dpi":dpi,"compact":compact,"prefix_inside_field":true,"edit_height_px":edit.h}));
        }
    }
    Ok(proofs)
}

struct OpenTestClipboard;
impl Drop for OpenTestClipboard {
    fn drop(&mut self) {
        unsafe { CloseClipboard() };
    }
}
struct FixtureClipboardWrite {
    owner: HWND,
    sequence: u32,
}
impl FixtureClipboardWrite {
    unsafe fn clear_ours(&self) -> bool {
        if OpenClipboard(self.owner) == 0 {
            return false;
        }
        let _close = OpenTestClipboard;
        GetClipboardOwner() == self.owner
            && GetClipboardSequenceNumber() == self.sequence
            && EmptyClipboard() != 0
    }
}
impl Drop for FixtureClipboardWrite {
    fn drop(&mut self) {
        if self.sequence != 0 {
            unsafe { self.clear_ours() };
        }
    }
}

unsafe fn paste_fictional_phone(owner: HWND, edit: HWND) -> Result<(), String> {
    // The mock is allowed to use a completely empty clipboard on the
    // dedicated CI desktop. Never read formats/contents beyond the count,
    // never replace pre-existing content, and remove only our exact version.
    if GetFocus() != edit || OpenClipboard(owner) == 0 {
        return Err("The isolated phone paste fixture could not open an empty clipboard.".into());
    }
    let open = OpenTestClipboard;
    SetLastError(0);
    if CountClipboardFormats() != 0 || GetLastError() != 0 || EmptyClipboard() == 0 {
        return Err("The isolated phone fixture left pre-existing/unavailable clipboard contents untouched.".into());
    }
    let fixture = wide(PHONE_PASTE_FIXTURE);
    let handle = GlobalAlloc(GMEM_MOVEABLE, fixture.len() * size_of::<u16>());
    if handle.is_null() {
        return Err("Could not allocate the synthetic clipboard payload.".into());
    }
    let ptr = GlobalLock(handle).cast::<u16>();
    if ptr.is_null() {
        GlobalFree(handle);
        return Err("Could not access the synthetic clipboard payload.".into());
    }
    std::ptr::copy_nonoverlapping(fixture.as_ptr(), ptr, fixture.len());
    GlobalUnlock(handle);
    const CF_UNICODE_TEXT: u32 = 13;
    if SetClipboardData(CF_UNICODE_TEXT, handle).is_null() {
        GlobalFree(handle);
        return Err("Could not publish the isolated synthetic paste payload.".into());
    }
    drop(open);
    let mut payload = FixtureClipboardWrite {
        owner,
        sequence: GetClipboardSequenceNumber(),
    };
    if payload.sequence == 0 || GetClipboardOwner() != owner {
        return Err("The isolated clipboard ownership changed before the fictional paste.".into());
    }
    SendMessageW(edit, WM_PASTE, 0, 0);
    if !payload.clear_ours() {
        return Err("The isolated clipboard changed during synthetic paste; no other clipboard content was cleared.".into());
    }
    payload.sequence = 0;
    Ok(())
}

const fn login_terminal(case: LoginStartupCase) -> (Page, Auth, Option<LoginIssue>, u64) {
    match case {
        LoginStartupCase::MissingConfigFresh => (
            Page::Unconfigured,
            Auth::Unavailable,
            Some(LoginIssue::MissingConfiguration),
            0,
        ),
        LoginStartupCase::InvalidConfigExistingLocal => (
            Page::Unconfigured,
            Auth::Unavailable,
            Some(LoginIssue::InvalidConfiguration),
            0,
        ),
        LoginStartupCase::TransportFailureRetry => (
            Page::Unavailable,
            Auth::Unavailable,
            Some(LoginIssue::ConnectionUnavailable),
            1,
        ),
        LoginStartupCase::PhoneReady | LoginStartupCase::PhoneReadyDark => {
            (Page::Phone, Auth::Phone, None, 1)
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LoginPaint {
    pub(super) page: Page,
    pub(super) serial: u64,
}

impl LoginPaint {
    fn proves(self, page: Page, after_serial: u64) -> bool {
        self.page == page && self.serial > after_serial
    }
}

struct RetryWitness {
    initial: LoginPaint,
    attempt: u64,
    first_pixels: Value,
    connecting_paint: Option<u64>,
}

pub(super) struct LoginStartupSmoke {
    case: LoginStartupCase,
    started: Instant,
    hwnd: Option<HWND>,
    retry: Option<RetryWitness>,
    config_input: ConfigInputProof,
    language_popup: LanguagePopupProof,
    config_evidence: Option<Value>,
    language_evidence: Option<Value>,
    phone_flow: PhoneFlow,
}

impl LoginStartupSmoke {
    pub(super) fn new(case: LoginStartupCase) -> Self {
        Self {
            case,
            started: Instant::now(),
            hwnd: None,
            retry: None,
            config_input: ConfigInputProof::default(),
            language_popup: LanguagePopupProof::default(),
            config_evidence: None,
            language_evidence: None,
            phone_flow: PhoneFlow::default(),
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        painted: Option<LoginPaint>,
    ) -> Result<Option<Value>, String> {
        use crate::state::Mode;
        let frame = s.ctl.snapshot();
        if s.smoke
            || frame.mode != Mode::TelegramReadOnly
            || !s.mode_navigation
            || s.welcome_landing
            || IsWindow(h) == 0
        {
            return Err("Login startup proof must use the ordinary read-only Telegram choice, not the legacy chooser, a forced mode or a live account.".into());
        }
        if *self.hwnd.get_or_insert(h) != h {
            return Err("The ordinary startup or retry replaced the original Win32 HWND.".into());
        }
        if self.started.elapsed() >= LOGIN_TIMEOUT {
            return Err(format!(
                "Login proof {} timed out: auth={:?}, typed issue={:?}, attempt={}, painted={painted:?}, retry posted={}, phone step={:?}, phone challenge={}.",
                self.case.label(),
                frame.auth,
                frame.login_issue,
                frame.login_attempt,
                self.retry.is_some(),
                self.phone_flow.step,
                frame.login_challenge
            ));
        }
        let phone_case = matches!(
            self.case,
            LoginStartupCase::PhoneReady | LoginStartupCase::PhoneReadyDark
        );
        if frame.ready
            || frame.catalog_loaded
            || frame.qr.is_some()
            || !frame.rows.is_empty()
            || !frame.folders.is_empty()
            || frame.transfer_notice.is_some()
            || !(matches!(frame.auth, Auth::Starting | Auth::Unavailable | Auth::Phone)
                || phone_case && frame.auth == Auth::Code)
        {
            return Err("The isolated login proof unexpectedly exposed account/catalog data or a credential challenge.".into());
        }
        let Some(model) = s.welcome_model() else {
            return Err("Ordinary startup did not remain on the native Telegram panel.".into());
        };
        if model.page == Page::Welcome {
            return Err("Ordinary startup presented the obsolete mode chooser.".into());
        }
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || painted.is_none() {
            return Ok(None);
        }
        if s.edit.is_null() || IsWindowVisible(s.edit) != 0 {
            return Err(
                "The Drive Search EDIT appeared over the real Telegram login panel.".into(),
            );
        }
        let painted = painted.unwrap();
        if phone_case {
            return self.phone_flow.advance(h, s, self.case.label(), painted);
        }

        let (page, auth, issue, first_attempts) = login_terminal(self.case);
        if let Some(retry) = self.retry.as_mut()
            && painted.proves(Page::Connecting, retry.initial.serial)
        {
            retry.connecting_paint = Some(painted.serial);
        }
        let attempts = first_attempts + u64::from(self.retry.is_some());
        if model.page == Page::Connecting
            || frame.auth == Auth::Starting
            || frame.busy
            || s.ctl.has_pending()
            || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
            || GetUpdateRect(h, null_mut(), 0) != 0
        {
            return Ok(None);
        }
        // PostMessage queues each half separately. The observer is also
        // called between down and up, while the first failure is still valid.
        if let Some(retry) = self.retry.as_ref()
            && frame.login_attempt == retry.attempt
            && frame.auth == auth
            && model.page == page
            && frame.login_issue == issue
        {
            return Ok(None);
        }
        if model.page != page
            || frame.auth != auth
            || frame.login_issue != issue
            || frame.login_attempt != attempts
        {
            return Err(format!(
                "Login proof {} expected {page:?}/{auth:?}/{issue:?} with {attempts} credential-free transport starts; observed {:?}/{:?}/{:?}, attempts={}.",
                self.case.label(),
                model.page,
                frame.auth,
                frame.login_issue,
                frame.login_attempt,
            ));
        }
        let after_serial = self.retry.as_ref().map_or(0, |r| r.initial.serial);
        if !painted.proves(page, after_serial) {
            return Ok(None);
        }

        let layout = s
            .welcome_layout(h)
            .ok_or("No actual login viewport geometry was realized.")?;
        let mut client = RECT::default();
        if GetClientRect(h, &mut client) == 0 {
            return Err("Could not read ordinary login client geometry.".into());
        }
        let client = Rect::from_win(client);
        let dpi = effective_dpi(h, s.depth);
        let editor = s.welcome.editor_handle();
        if page == Page::Unconfigured {
            if self.config_evidence.is_none() {
                self.config_evidence = self.config_input.advance(h, s, &layout, client, dpi)?;
                if self.config_evidence.is_none() {
                    return Ok(None);
                }
            }
            if self.language_evidence.is_none() {
                self.language_evidence = self.language_popup.advance(h, s, &layout, client, dpi)?;
                if self.language_evidence.is_none() {
                    return Ok(None);
                }
            }
        }
        let mut reference =
            verify_login_paint(h, &layout, client, model.language, page, s.colors, dpi)?;
        {
            if model.can_qr
                || frame.permits("login_qr")
                || layout.targets().iter().any(|target| {
                    matches!(
                        target.hit,
                        WelcomeHit::Phone
                            | WelcomeHit::Qr
                            | WelcomeHit::RefreshQr
                            | WelcomeHit::OpenTelegram
                    )
                })
            {
                return Err(
                    "A failed ordinary login gave access to a Telegram credential step.".into(),
                );
            }
            let offline = target(&layout, client, WelcomeHit::OpenOffline)?;
            reference["explicit_local_drive_only"] = Value::Bool(true);
            if page == Page::Unconfigured {
                use window_welcome::InputKind::{TelegramHash, TelegramId};
                let (id, _) =
                    verify_config_editor(h, s, &layout, client, TelegramId, false, true, dpi)?;
                let (hash, _) =
                    verify_config_editor(h, s, &layout, client, TelegramHash, true, false, dpi)?;
                if GetWindowTextLengthW(id) != 0 || GetWindowTextLengthW(hash) != 0 {
                    return Err("The isolated configuration fields were not cleared before the final language paint.".into());
                }
                let config = target(&layout, client, WelcomeHit::Submit)?;
                if !separated(config, offline) {
                    return Err("The Telegram configuration target overlaps its explicit Local Drive fallback.".into());
                }
                reference["config_target_visible"] = Value::Bool(true);
                reference["blank_masked_config_edit_visible"] = Value::Bool(true);
                reference["configured_native_input_witness"] =
                    self.config_evidence.clone().unwrap_or(Value::Null);
                reference["native_language_popup_witness"] =
                    self.language_evidence.clone().unwrap_or(Value::Null);
                if self.case == LoginStartupCase::InvalidConfigExistingLocal {
                    use window_welcome::Feedback;
                    if model.feedback != Some(Feedback::InvalidConfiguration) {
                        return Err("The invalid API setup did not show its typed error on the native configuration panel.".into());
                    }
                    let feedback = layout
                        .startup_witness()
                        .feedback
                        .filter(|r| inside(client, *r))
                        .ok_or("The invalid-configuration notice was missing or clipped.")?;
                    let text_rect = feedback.inset(paint::px(dpi, 6), paint::px(dpi, 3));
                    let view = ClientDc::open(h)?;
                    reference["invalid_configuration_notice"] = scan(
                        view.1,
                        text_rect,
                        login_card_matte(s.colors),
                        s.colors.danger,
                        "Invalid Telegram configuration feedback",
                        dpi,
                        Literal {
                            text: Feedback::InvalidConfiguration.text(model.language),
                            layout_box: text_rect,
                            dip: 12,
                            weight: 400,
                            center: false,
                            multiline: true,
                        },
                    )?
                    .report();
                }
            } else if !editor.is_null()
                || layout.input().is_some()
                || layout
                    .targets()
                    .iter()
                    .any(|target| target.hit == WelcomeHit::Submit)
            {
                return Err(
                    "Connection failure exposed a credential EDIT or a configuration submission."
                        .into(),
                );
            }
            if self.case == LoginStartupCase::TransportFailureRetry {
                let retry = target(&layout, client, WelcomeHit::RetryConnection)?;
                if !separated(retry, offline) {
                    return Err(
                        "Connection Retry overlaps its explicit Local Drive fallback.".into(),
                    );
                }
                reference["retry_target_visible"] = Value::Bool(true);
                let view = ClientDc::open(h)?;
                let inset = |dip| paint::px(dpi, dip);
                reference["retry_label_pixels"] = scan(
                    view.1,
                    retry.inset(inset(14), inset(4)),
                    s.colors.primary,
                    s.colors.primary_text,
                    "Connection Retry label",
                    dpi,
                    Literal {
                        text: window_welcome::button_text(
                            WelcomeHit::RetryConnection,
                            &model,
                            false,
                        ),
                        layout_box: retry.inset(inset(7), 0),
                        dip: 12,
                        weight: 600,
                        center: true,
                        multiline: false,
                    },
                )?
                .report();

                if self.retry.is_none() {
                    let (x, y) = midpoint(retry);
                    post_local_click(h, x, y)?;
                    self.retry = Some(RetryWitness {
                        initial: painted,
                        attempt: attempts,
                        first_pixels: reference,
                        connecting_paint: None,
                    });
                    return Ok(None);
                }
            }
        }

        let mut result = json!({
            "schema": 1,
            "status": "passed",
            "scenario": self.case.label(),
            "ordinary_packaged_launch": true,
            "mode": "telegram_read_only",
            "transport_boundary": if first_attempts == 0 { "live_path_no_transport" } else { "synthetic_no_network" },
            "production_configuration_gate": first_attempts == 0,
            "same_hwnd": self.hwnd == Some(h),
            "native_end_paint": true,
            "first_terminal_page": match page {
                Page::Unconfigured => "unconfigured",
                Page::Unavailable => "unavailable",
                Page::Phone => "phone",
                _ => return Err("Unexpected fixture terminal page.".into()),
            },
            "typed_issue": match issue {
                Some(crate::state::LoginIssue::MissingConfiguration) => "missing_configuration",
                Some(crate::state::LoginIssue::InvalidConfiguration) => "invalid_configuration",
                Some(crate::state::LoginIssue::ConnectionUnavailable) => "connection_unavailable",
                None => "none",
                _ => return Err("Unexpected fixture failure class.".into()),
            },
            "session_authenticated": false,
            "search_edit_visible": false,
            "credential_edit_visible": !editor.is_null(),
            "transport_attempts": attempts,
            "final_paint_serial": painted.serial,
            "dpi": dpi,
            "theme": if s.colors.dark { "dark" } else { "light" },
            "rendered_controls": reference,
        });
        if let Some(retry) = self.retry.take() {
            result["retry"] = json!({
                "click_pairs": 1,
                "first_attempt": retry.attempt,
                "second_attempt": attempts,
                "first_failure_paint_serial": retry.initial.serial,
                "connecting_paint_serial": retry.connecting_paint,
                "second_failure_paint_serial": painted.serial,
                "first_failure_controls": retry.first_pixels,
            });
        }
        Ok(Some(result))
    }
}

unsafe fn verify_login_editor(
    h: HWND,
    editor: HWND,
    layout: &window_welcome::Layout,
    kind: window_welcome::InputKind,
    masked: bool,
) -> Result<(), String> {
    let input = layout
        .input()
        .filter(|i| i.kind == kind)
        .ok_or("The native login EDIT was not configured for the expected input kind.")?;
    if editor.is_null()
        || IsWindowVisible(editor) == 0
        || IsWindowEnabled(editor) == 0
        || child_rect(h, editor).is_none_or(|r| !inside(input.rect, r))
        || GetWindowTextLengthW(editor) != 0
        || (GetWindowLongPtrW(editor, GWL_STYLE) as u32 & ES_PASSWORD as u32 != 0) != masked
    {
        return Err("The native login EDIT is not blank, visible, enabled, clipped correctly or masked as requested.".into());
    }
    Ok(())
}

fn login_card_matte(p: Palette) -> COLORREF {
    if p.dark && !p.high_contrast {
        crate::theme::color(0x141517)
    } else {
        p.surface
    }
}

unsafe fn verify_login_paint(
    h: HWND,
    layout: &window_welcome::Layout,
    client: Rect,
    lang: Language,
    page: Page,
    p: Palette,
    dpi: u32,
) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let g = layout.startup_witness();
    for r in [g.brand_icon, g.brand_title, g.title, g.subtitle] {
        if !inside(client, r) {
            return Err("The native Telegram login cropped its authored brand or title.".into());
        }
    }
    if !separated(g.brand_title, g.brand_icon) || g.brand_icon.w != g.brand_icon.h {
        return Err("The native Telegram login overlapped its authored brand.".into());
    }

    let icon = crate::app_icon::Icon::load_exact(g.brand_icon.w)
        .ok_or("Embedded authored application icon unavailable as a login reference.")?;
    let actual = crate::motion_surface::Surface::new(view.1, g.brand_icon)
        .ok_or("Could not read the authored login icon region.")?;
    let expected = crate::motion_surface::Surface::new(view.1, g.brand_icon)
        .ok_or("Could not allocate the independent authored icon reference.")?;
    let r = g.brand_icon;
    if !crate::motion_surface::fill(expected.dc, r, p.background)
        || DrawIconEx(
            expected.dc,
            r.x,
            r.y,
            icon.handle(),
            r.w,
            r.h,
            0,
            null_mut(),
            DI_NORMAL,
        ) == 0
        || BitBlt(actual.dc, r.x, r.y, r.w, r.h, view.1, r.x, r.y, SRCCOPY) == 0
    {
        return Err(
            "Could not compare actual authored login icon with its embedded resource.".into(),
        );
    }
    let (mut icon_ink, mut icon_mismatch) = (0, 0);
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let w = GetPixel(expected.dc, x, y);
            let a = GetPixel(actual.dc, x, y);
            if w == CLR_INVALID || a == CLR_INVALID {
                return Err("An authored login icon pixel was not readable.".into());
            }
            icon_ink += usize::from(w != p.background);
            icon_mismatch += usize::from(a != w);
        }
    }
    if icon_ink < 12 || icon_mismatch != 0 {
        return Err(format!(
            "Authored login icon mismatched its PE resource: {icon_mismatch} pixels changed, {icon_ink} expected ink pixels."
        ));
    }

    let name = scan(
        view.1,
        g.brand_title,
        p.background,
        p.text,
        "Startup product name",
        dpi,
        Literal {
            text: window_welcome::PRODUCT_NAME,
            layout_box: g.brand_title,
            dip: 24,
            weight: 600,
            center: false,
            multiline: false,
        },
    )?;
    let body_bg = login_card_matte(p);
    let title = scan(
        view.1,
        g.title,
        body_bg,
        p.text,
        "Actual Telegram login panel title",
        dpi,
        Literal {
            text: window_welcome::page_copy(page, lang).0,
            layout_box: g.title,
            dip: 18,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(json!({
        "brand": window_welcome::PRODUCT_NAME,
        "brand_icon_source": "embedded PE resource",
        "brand_icon_pixels": r.w * r.h,
        "brand_icon_ink": icon_ink,
        "brand_name_pixels": name.report(),
        "page_title_pixels": title.report(),
    }))
}

fn inside(outer: Rect, inner: Rect) -> bool {
    inner.w > 0
        && inner.h > 0
        && outer.contains(inner.x, inner.y)
        && outer.contains(inner.right() - 1, inner.bottom() - 1)
}
fn separated(a: Rect, b: Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}
fn midpoint(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}
fn target(l: &window_welcome::Layout, client: Rect, expected: WelcomeHit) -> Result<Rect, String> {
    let mut matches = l.targets().iter().filter(|t| t.hit == expected);
    let r = matches
        .next()
        .ok_or_else(|| format!("Welcome did not have a live {expected:?} target."))?
        .rect;
    if matches.next().is_some()
        || !inside(client, r)
        || l.hit(r.x, r.y) != Some(expected)
        || l.hit(midpoint(r).0, midpoint(r).1) != Some(expected)
        || l.hit(r.right() - 1, r.bottom() - 1) != Some(expected)
    {
        return Err(format!(
            "Welcome target {expected:?} has invalid live geometry."
        ));
    }
    Ok(r)
}

fn point_param(x: i32, y: i32) -> Option<LPARAM> {
    let x = i16::try_from(x).ok()?;
    let y = i16::try_from(y).ok()?;
    Some((x as u16 as isize) | ((y as u16 as isize) << 16))
}

unsafe fn post_local_click(h: HWND, x: i32, y: i32) -> Result<(), String> {
    let packed = point_param(x, y).ok_or("Local continuation is outside native coordinates.")?;
    if PostMessageW(h, WM_LBUTTONDOWN, 1, packed) == 0
        || PostMessageW(h, WM_LBUTTONUP, 0, packed) == 0
    {
        return Err("Could not queue the real local continuation click pair.".into());
    }
    Ok(())
}

struct ClientDc(HWND, HDC);
impl ClientDc {
    unsafe fn open(h: HWND) -> Result<Self, String> {
        let dc = GetDC(h);
        (!dc.is_null())
            .then_some(Self(h, dc))
            .ok_or_else(|| "Could not read the finished Welcome client.".into())
    }
}
impl Drop for ClientDc {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { ReleaseDC(self.0, self.1) };
        }
    }
}

fn measure_contrast(a: COLORREF, b: COLORREF) -> f64 {
    fn light(c: COLORREF) -> f64 {
        let srgb = |shift: u32| {
            let c = f64::from((c >> shift) & 0xff) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * srgb(0) + 0.7152 * srgb(8) + 0.0722 * srgb(16)
    }
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const MIN_CONTRAST: f64 = 3.0;
const CHANNELS: [u32; 3] = [0, 8, 16];

#[derive(Default)]
struct MeasuredRegion {
    samples: usize,
    base_matches: usize,
    foreground: usize,
    reference_ink: usize,
    overlap: usize,
    ink_matches: usize,
    readable: usize,
    color_contrast: f64,
    reference_contrast: f64,
    strongest_pixel: COLORREF,
    nearest: Option<(u32, COLORREF)>,
    histogram: [usize; 8],
}

fn channel(c: COLORREF, shift: u32) -> f64 {
    f64::from((c >> shift) & 255)
}

fn rgb_distance(a: COLORREF, b: COLORREF) -> u32 {
    CHANNELS
        .into_iter()
        .map(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255))
        .sum()
}

fn hex(c: COLORREF) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        c & 255,
        (c >> 8) & 255,
        (c >> 16) & 255
    )
}

/// An antialiased glyph is a partial step from its matte to the ink color.
/// Require the intended direction but tolerate gamma/rounding across channels.
fn ink_axis(pixel: COLORREF, background: COLORREF, ink: COLORREF) -> Option<f64> {
    let d = CHANNELS.map(|shift| channel(ink, shift) - channel(background, shift));
    let v = CHANNELS.map(|shift| channel(pixel, shift) - channel(background, shift));
    let norm: f64 = d.into_iter().map(|v| v * v).sum();
    if norm == 0.0 {
        return None;
    }
    let t = d.into_iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / norm;
    let residual = d
        .into_iter()
        .zip(v)
        .map(|(a, b)| (b - a * t).abs())
        .sum::<f64>();
    ((0.025..=1.055).contains(&t) && residual <= 26.0).then_some(t)
}

impl MeasuredRegion {
    fn observe(&mut self, actual: COLORREF, expected: COLORREF, base: COLORREF, ideal: COLORREF) {
        self.samples += 1;
        self.base_matches += usize::from(actual == base);
        // Ignore negligible anti-alias tail, not a missing or materially
        // wrong glyph. These spatial masks are generated independently.
        let actual_glyph = rgb_distance(actual, base) >= 8;
        let reference_glyph = rgb_distance(expected, base) >= 8;
        self.foreground += usize::from(actual_glyph);
        self.reference_ink += usize::from(reference_glyph);
        if reference_glyph {
            self.reference_contrast = self
                .reference_contrast
                .max(measure_contrast(expected, base));
        }
        if actual_glyph {
            let distance = rgb_distance(actual, ideal);
            if self.nearest.is_none_or(|(best, _)| distance < best) {
                self.nearest = Some((distance, actual));
            }
        }
        if !actual_glyph || !reference_glyph {
            return;
        }
        self.overlap += 1;
        if let Some(alpha) = ink_axis(actual, base, ideal) {
            self.ink_matches += 1;
            let contrast = measure_contrast(actual, base);
            self.readable += usize::from(contrast >= MIN_CONTRAST);
            self.histogram[((alpha * 8.0) as usize).min(7)] += 1;
            if contrast > self.color_contrast {
                self.color_contrast = contrast;
                self.strongest_pixel = actual;
            }
        }
    }

    fn passes(&self) -> bool {
        self.base_matches >= self.samples / 3
            && self.reference_ink >= 12
            && self.overlap * 10 >= self.reference_ink * 8
            && self.overlap * 10 >= self.foreground * 8
            && self.ink_matches * 10 >= self.overlap * 8
            && self.readable >= 3
            && self.color_contrast >= MIN_CONTRAST
    }

    fn report(&self) -> Value {
        json!({
            "samples": self.samples,
            "background_samples": self.base_matches,
            "actual_foreground_samples": self.foreground,
            "reference_glyph_samples": self.reference_ink,
            "glyph_overlap_samples": self.overlap,
            "ink_samples": self.ink_matches,
            "readable_ink_samples": self.readable,
            "sampled_color_contrast": self.color_contrast,
            "reference_color_contrast": self.reference_contrast,
            "strongest_ink_rgb": hex(self.strongest_pixel),
            "nearest_ink_rgb": self.nearest.map(|(_, c)| hex(c)),
            "nearest_ink_endpoint_distance": self.nearest.map(|(d, _)| d),
            "ink_opacity_histogram_8_bins": self.histogram,
        })
    }
}

struct Literal<'a> {
    text: &'a str,
    layout_box: Rect,
    dip: i32,
    weight: i32,
    center: bool,
    multiline: bool,
}

unsafe fn scan(
    dc: HDC,
    r: Rect,
    background: COLORREF,
    ideal_ink: COLORREF,
    label: &str,
    dpi: u32,
    text: Literal<'_>,
) -> Result<MeasuredRegion, String> {
    if r.w <= 0 || r.h <= 0 || i64::from(r.w) * i64::from(r.h) > MAX_PROBE_PIXELS as i64 {
        return Err(format!("Unexpected native evidence extent for {label}."));
    }
    let stage = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate bounded local pixels for {label}."))?;
    let reference = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate an independent glyph reference for {label}."))?;
    if BitBlt(stage.dc, r.x, r.y, r.w, r.h, dc, r.x, r.y, SRCCOPY) == 0
        || !crate::motion_surface::fill(reference.dc, r, background)
    {
        return Err(format!(
            "Could not copy the real completed pixels for {label}."
        ));
    }

    let font = paint::font(dpi, text.dip, text.weight);
    if font.is_null() {
        return Err(format!(
            "Could not allocate the independent label font for {label}."
        ));
    }
    let previous = SelectObject(reference.dc, font);
    if previous.is_null() || previous as isize == -1 {
        DeleteObject(font);
        return Err(format!(
            "Could not select the independent label font for {label}."
        ));
    }
    SetBkMode(reference.dc, TRANSPARENT as i32);
    SetTextColor(reference.dc, ideal_ink);
    let literal = wide(text.text);
    let mut box_rect = text.layout_box.win();
    let drawn = DrawTextW(
        reference.dc,
        literal.as_ptr(),
        (literal.len() - 1) as i32,
        &mut box_rect,
        DT_NOPREFIX
            | if text.center { DT_CENTER } else { DT_LEFT }
            | if text.multiline {
                DT_WORDBREAK | DT_EDITCONTROL
            } else {
                DT_SINGLELINE | DT_VCENTER
            },
    ) > 0;
    SelectObject(reference.dc, previous);
    DeleteObject(font);
    if !drawn {
        return Err(format!(
            "Could not draw the independent literal for {label}."
        ));
    }

    // Full resolution samples keep thin/odd-row strokes. This is outside
    // timing benchmarks and the private client crop is never written out.
    let mut measured = MeasuredRegion::default();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let pixel = GetPixel(stage.dc, x, y);
            let expected = GetPixel(reference.dc, x, y);
            if pixel == CLR_INVALID || expected == CLR_INVALID {
                return Err(format!("A completed {label} pixel is not readable."));
            }
            measured.observe(pixel, expected, background, ideal_ink);
        }
    }
    if !measured.passes() {
        return Err(format!(
            "{label} failed actual glyph/contrast (base={}, desired ink={}, minimum contrast={MIN_CONTRAST:.1}): {}.",
            hex(background),
            hex(ideal_ink),
            measured.report(),
        ));
    }
    Ok(measured)
}

unsafe fn verify_landing(
    h: HWND,
    client: Rect,
    offline: Rect,
    telegram: Rect,
    p: Palette,
    dpi: u32,
    lang: Language,
) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let base = if p.dark && !p.high_contrast {
        crate::theme::color(0x141517)
    } else {
        p.surface
    };
    let x = client.x + paint::px(dpi, 12);
    let y = client.y + client.h / 2;
    if !client.contains(x, y) || GetPixel(view.1, x, y) != p.background {
        return Err("Welcome did not replace and paint the client background.".into());
    }
    let offline_pixels = scan(
        view.1,
        offline,
        base,
        p.primary,
        "Local Drive link",
        dpi,
        Literal {
            text: lang.text("Open local Drive instead", "Открыть локальный диск"),
            layout_box: offline,
            dip: 12,
            weight: 400,
            center: true,
            multiline: false,
        },
    )?;
    let button_area = telegram.inset(paint::px(dpi, 14), paint::px(dpi, 4));
    let telegram_pixels = scan(
        view.1,
        button_area,
        p.primary,
        p.primary_text,
        "Telegram button",
        dpi,
        Literal {
            text: lang.text("Continue with Telegram", "Продолжить с Telegram"),
            layout_box: telegram.inset(paint::px(dpi, 7), 0),
            dip: 12,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(json!({
        "background_probe_matches": true,
        "offline_link": offline_pixels.report(),
        "telegram_button": telegram_pixels.report(),
        "open_offline_width_px": offline.w,
        "open_offline_height_px": offline.h,
        "targets_non_overlapping": true,
    }))
}

unsafe fn verify_drive_header(h: HWND, layout: Layout, p: Palette) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let (ico, title) = layout.header_brand_rects();
    if !inside(layout.client, ico) || !inside(layout.client, title) || !separated(ico, title) {
        return Err("The continued Drive did not show a bounded header brand.".into());
    }
    // Full exact HICON/title comparisons are in the separate brand observer.
    // Here verify the actual Drive transition replaced Welcome with title ink.
    let title = scan(
        view.1,
        title,
        p.background,
        p.text,
        "Continued Drive title",
        layout.dpi,
        Literal {
            text: "RE-TeleDrive",
            layout_box: title,
            dip: if layout.nav >= layout.p(256) { 24 } else { 21 },
            weight: 600,
            center: false,
            multiline: false,
        },
    )?;
    Ok(title.report())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_pair_coordinates_are_exact_and_bounded() {
        let packed = point_param(17, 431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (17, 431));
        let packed = point_param(-17, -431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (-17, -431));
        assert_eq!(point_param(32768, 5), None);
    }

    #[test]
    fn target_bounds_reject_overlap_or_a_clipped_click() {
        let outer = Rect::new(12, 12, 150, 160);
        let a = Rect::new(20, 20, 110, 30);
        assert!(inside(outer, a));
        assert_eq!(midpoint(a), (75, 35));
        assert!(separated(a, Rect::new(20, 50, 110, 30)));
        assert!(!separated(a, Rect::new(20, 49, 110, 30)));
        assert!(!inside(outer, Rect::new(20, 11, 110, 30)));
    }

    #[test]
    fn color_metric_distinguishes_exact_background_from_readable_ink() {
        assert_eq!(rgb_distance(0x123456, 0x123457), 1);
        assert_eq!(measure_contrast(0x000000, 0xffffff), 21.0);
        assert_eq!(measure_contrast(0xabcabc, 0xabcabc), 1.0);
        assert!(measure_contrast(0x141517, 0x2c2d30) < 3.0);
        assert!(measure_contrast(0x141517, 0xa8c7fa) > 3.0);
    }

    fn fixture(actual: impl Fn(usize) -> COLORREF) -> MeasuredRegion {
        let mut observed = MeasuredRegion::default();
        for i in 0..256 {
            let expected = if (100..124).contains(&i) {
                0xd0d0d0
            } else {
                0x101010
            };
            observed.observe(actual(i), expected, 0x101010, 0xffffff);
        }
        observed
    }

    #[test]
    fn admits_adequate_coverage_without_any_near_opaque_font_pixel() {
        let stats = fixture(|i| {
            if (100..124).contains(&i) {
                0xa0a0a0
            } else {
                0x101010
            }
        });
        assert!(stats.passes());
        assert_eq!(stats.overlap, 24);
        assert!(stats.nearest.unwrap().0 > 18);
        assert!(stats.color_contrast >= MIN_CONTRAST);
    }

    #[test]
    fn rejects_matching_but_unreadable_glyphs_and_shifted_decorative_pixels() {
        let dim = fixture(|i| {
            if (100..124).contains(&i) {
                0x333333
            } else {
                0x101010
            }
        });
        assert_eq!(dim.overlap, 24);
        assert_eq!(dim.ink_matches, 24);
        assert_eq!(dim.readable, 0);
        assert!(!dim.passes());

        let shifted = fixture(|i| {
            if (130..154).contains(&i) {
                0xb0b0b0
            } else {
                0x101010
            }
        });
        assert_eq!(shifted.foreground, 24);
        assert_eq!(shifted.overlap, 0);
        assert!(!shifted.passes());

        let wrong_hue = fixture(|i| {
            if (100..124).contains(&i) {
                0x00e0ff
            } else {
                0x101010
            }
        });
        assert_eq!(wrong_hue.overlap, 24);
        assert_eq!(wrong_hue.ink_matches, 0);
        assert!(!wrong_hue.passes());
    }

    #[test]
    fn missing_and_invalid_ordinary_launches_are_distinguished_before_transport() {
        use LoginStartupCase::*;
        assert_eq!(
            login_terminal(MissingConfigFresh),
            (
                Page::Unconfigured,
                Auth::Unavailable,
                Some(LoginIssue::MissingConfiguration),
                0
            )
        );
        assert_eq!(
            login_terminal(InvalidConfigExistingLocal),
            (
                Page::Unconfigured,
                Auth::Unavailable,
                Some(LoginIssue::InvalidConfiguration),
                0
            )
        );
        assert_eq!(
            login_terminal(TransportFailureRetry),
            (
                Page::Unavailable,
                Auth::Unavailable,
                Some(LoginIssue::ConnectionUnavailable),
                1
            )
        );
        assert_eq!(
            login_terminal(PhoneReady),
            (Page::Phone, Auth::Phone, None, 1)
        );
    }

    #[test]
    fn terminal_generation_rejects_same_paint_and_connecting_after_retry() {
        let waiting = LoginPaint {
            page: Page::Connecting,
            serial: 9,
        };
        let failure = LoginPaint {
            page: Page::Unavailable,
            serial: 11,
        };
        assert!(waiting.proves(Page::Connecting, 7));
        assert!(!waiting.proves(Page::Unavailable, 7));
        assert!(failure.proves(Page::Unavailable, 9));
        assert!(!failure.proves(Page::Unavailable, 11));
        assert!(!failure.proves(Page::Unavailable, 12));
    }

    #[test]
    fn boxed_fields_accept_normal_stack_or_compact_left_then_right() {
        let id = Rect::new(10, 10, 42, 20);
        assert!(edit_visual_order(id, Rect::new(10, 42, 80, 20)));
        assert!(edit_visual_order(id, Rect::new(60, 10, 80, 20)));
        assert!(!edit_visual_order(id, Rect::new(44, 28, 80, 20)));
        assert!(!edit_visual_order(id, Rect::new(5, 2, 42, 20)));
    }

    #[test]
    fn shared_sort_seam_aligns_right_all_the_way_to_the_work_area() {
        let work = Rect::new(0, 0, 1280, 720);
        let upper = Rect::new(1140, 20, 110, 36);
        assert_eq!(
            expected_popup_box(upper, work, 96),
            Some(Rect::new(1058, 60, 192, 360))
        );
        let lower = Rect::new(1230, 650, 50, 34);
        assert_eq!(
            expected_popup_box(lower, work, 96),
            Some(Rect::new(1084, 286, 192, 360))
        );
        assert!(expected_popup_box(upper, Rect::new(0, 0, 60, 36), 96).is_none());
    }

    #[test]
    fn phone_prefix_must_live_in_same_field_but_not_in_edit_layout() {
        let border = Rect::new(10, 10, 200, 44);
        let prefix = Rect::new(21, 16, 16, 30);
        assert!(prefix_and_digits_separate(
            prefix,
            Rect::new(44, 15, 150, 29),
            border
        ));
        assert!(!prefix_and_digits_separate(
            prefix,
            Rect::new(33, 15, 150, 29),
            border
        ));
        assert!(!prefix_and_digits_separate(
            prefix,
            Rect::new(44, 5, 150, 19),
            border
        ));
    }

    #[test]
    fn both_mock_themes_start_at_phone_before_any_challenge() {
        assert_eq!(
            login_terminal(LoginStartupCase::PhoneReady),
            login_terminal(LoginStartupCase::PhoneReadyDark),
        );
    }
}
