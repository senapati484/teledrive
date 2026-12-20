//! Physical-pointer and presented pixels, only on the designated CI fixture.
use super::*;
use crate::window_search::{SearchTone, SearchVisual};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Inactive,
    Idle,
    Child,
    Pill,
    Left,
    Blur,
    Done,
}

#[derive(Default)]
pub(crate) struct HoverProof {
    phase: Phase,
    started: Option<Instant>,
    saved_pointer: Option<POINT>,
    expected_pointer: Option<POINT>,
    painted: bool,
    rest_exterior: Vec<u32>,
    idle_fill: Option<u32>,
}

impl HoverProof {
    fn restore_pointer(&mut self) {
        let (Some(saved), Some(test)) = (self.saved_pointer.take(), self.expected_pointer.take())
        else {
            return;
        };
        let mut actual = POINT::default();
        unsafe {
            // Respect independent cursor movement. Never click or inject input
            // into another HWND. At most restore its pre-test location.
            if GetCursorPos(&mut actual) != 0 && (actual.x, actual.y) == (test.x, test.y) {
                SetCursorPos(saved.x, saved.y);
            }
        }
    }
}

impl Drop for HoverProof {
    fn drop(&mut self) {
        self.restore_pointer();
    }
}

pub(super) fn enabled(s: &State) -> bool {
    s.smoke
        && s.ctl.snapshot().mode == crate::state::Mode::Offline
        && std::env::var_os("RE_TELEDRIVE_SEARCH_SYNTHETIC").is_some_and(|v| v == "1")
        && std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").is_some()
}

unsafe fn phase(h: HWND, s: &mut State, next: Phase) -> Result<(), String> {
    let l = s.layout(h);
    let edit = l.edit();
    let r = l.search;
    if edit.w < l.p(72) || edit.h < l.p(16) || r.h < l.p(35) {
        return Err("Search hover proof needs the laid-out native editor.".into());
    }
    let mut point = match next {
        Phase::Child => POINT {
            x: edit.x + edit.w / 2,
            y: edit.y + edit.h / 2,
        },
        // Between the 20 DIP glyph and the edit's left edge at 48 DIP.
        Phase::Pill => POINT {
            x: r.x + l.p(42),
            y: r.y + r.h / 2,
        },
        _ => {
            let (x, y) = [
                (l.client.x + l.p(4), l.client.y + l.p(4)),
                (l.client.right() - l.p(4), l.client.y + l.p(3)),
                (l.client.right() - l.p(4), l.client.bottom() - l.p(4)),
            ]
            .into_iter()
            .find(|&(x, y)| {
                l.client.contains(x, y) && l.hit(x, y, s.ctl.snapshot()) == Hit::Nothing
            })
            .ok_or("No inert spot in the application HWND for Search hover proof.")?;
            POINT { x, y }
        }
    };
    if ClientToScreen(h, &mut point) == 0 || SetCursorPos(point.x, point.y) == 0 {
        return Err(
            "Hosted runner could not move the physical pointer on its input desktop.".into(),
        );
    }
    let proof = &mut s.smoke_search.hover_proof;
    proof.phase = next;
    proof.started = Some(Instant::now());
    proof.expected_pointer = Some(point);
    proof.painted = false;
    InvalidateRect(h, null(), 0);
    Ok(())
}

pub(super) unsafe fn begin(h: HWND, s: &mut State) -> Result<(), String> {
    let mut p = POINT::default();
    if !enabled(s) || GetCursorPos(&mut p) == 0 {
        return Err("Search hover proof was not running on a designated input desktop.".into());
    }
    let mut proof = HoverProof::default();
    proof.saved_pointer = Some(p);
    s.smoke_search.hover_proof = proof;
    phase(h, s, Phase::Idle)
}

pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let v = &s.smoke_search.hover_proof;
    if !v.painted {
        if v.started
            .is_some_and(|t| t.elapsed() > Duration::from_secs(3))
        {
            return Err(format!(
                "Search hover proof could not verify a visible physical pointer crossing in {:?}; no posted-message substitute.",
                v.phase
            ));
        }
        return Ok(false);
    }
    match v.phase {
        Phase::Idle => phase(h, s, Phase::Child)?,
        Phase::Child => phase(h, s, Phase::Pill)?,
        Phase::Pill => phase(h, s, Phase::Left)?,
        Phase::Left => return Ok(true), // Keep real cursor outside through the focus/blur test.
        Phase::Blur => {
            let light = s.smoke_search.light;
            let proof = &mut s.smoke_search.hover_proof;
            proof.phase = Phase::Done;
            proof.restore_pointer();
            if light {
                s.smoke_search.hover_light_verified = true;
            } else {
                s.smoke_search.hover_dark_verified = true;
            }
            eprintln!("[search-hover-smoke] child, pill, leave and blur verified (light={light})");
            return Ok(true);
        }
        Phase::Done => return Ok(true),
        Phase::Inactive => {}
    }
    Ok(false)
}

pub(super) unsafe fn begin_blur(h: HWND, s: &mut State) -> Result<(), String> {
    if s.smoke_search.hover_proof.phase != Phase::Left {
        return Err("Search blur started before the two real hover crossings.".into());
    }
    phase(h, s, Phase::Blur)
}

unsafe fn edit_pixels(edit: HWND, dpi: u32, expected: u32) -> Result<(u32, Vec<u32>), String> {
    let mut client = RECT::default();
    if GetClientRect(edit, &mut client) == 0 || client.right < paint::px(dpi, 48) {
        return Err("The Search child did not have its actual native rectangle.".into());
    }
    // Causes real, synchronous brush reflection while the owner State borrow
    // is held. The owner's own pixels are sampled without repainting it.
    InvalidateRect(edit, null(), 1);
    UpdateWindow(edit);
    GdiFlush();
    let dc = GetDC(edit);
    if dc.is_null() {
        return Err("Could not read the actual Search EDIT.".into());
    }
    let nearest = GetNearestColor(dc, expected);
    let mut result = Vec::with_capacity(9);
    for x in [6, 12, 19] {
        for y in [-2, 0, 2] {
            result.push(GetPixel(
                dc,
                client.right - paint::px(dpi, x),
                client.bottom / 2 + y,
            ));
        }
    }
    ReleaseDC(edit, dc);
    Ok((nearest, result))
}

unsafe fn owner_pixels(
    h: HWND,
    l: Layout,
    expected: u32,
) -> Result<(u32, Vec<u32>, Vec<u32>), String> {
    let r = l.search;
    let edit = l.edit();
    let center = r.y + r.h / 2;
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not read the actual Search owner client.".into());
    }
    let nearest = GetNearestColor(dc, expected);
    let at = |x, y| GetPixel(dc, x, y);
    let mut fill = Vec::with_capacity(9);
    for x in [39, 42, 45] {
        fill.push(at(r.x + l.p(x), center));
    }
    // Read just outside the EDIT clip but inside the pill; this is the
    // seam that would show a black rectangle even if the child is correct.
    for x in [edit.x + l.p(5), edit.x + edit.w / 2, edit.right() - l.p(5)] {
        fill.push(at(x, edit.y - l.p(2)));
        fill.push(at(x, edit.bottom() + l.p(2)));
    }
    let exterior = vec![
        at(r.x - l.p(8), center),
        at(r.right() + l.p(8), center),
        at(r.x + l.p(38), r.bottom() + l.p(7)),
        at(r.x + r.w / 2, r.bottom() + l.p(7)),
        at(r.right() - l.p(38), r.bottom() + l.p(7)),
    ];
    ReleaseDC(h, dc);
    Ok((nearest, fill, exterior))
}

/// Parent has ended a real WM_PAINT. Probe only the owning HWND and its
/// native EDIT, not other windows or the desktop framebuffer.
pub(in crate::window) unsafe fn record_edit_hover_presented(
    h: HWND,
    s: &mut State,
) -> Result<(), String> {
    if !enabled(s) {
        return Ok(());
    }
    let proof = &s.smoke_search.hover_proof;
    let mode = proof.phase;
    if proof.painted || matches!(mode, Phase::Inactive | Phase::Done) {
        return Ok(());
    }
    let Some(point) = proof.expected_pointer else {
        return Ok(());
    };
    let mut actual = POINT::default();
    if GetCursorPos(&mut actual) == 0
        || (actual.x, actual.y) != (point.x, point.y)
        || WindowFromPoint(actual) != if mode == Phase::Child { s.edit } else { h }
        || GetFocus() == s.edit
    {
        return Ok(()); // unavailable physical crossing is explicitly timed out.
    }
    let hovering = matches!(mode, Phase::Child | Phase::Pill);
    let visual = if hovering {
        SearchVisual::Hovered
    } else {
        SearchVisual::Idle
    };
    if mode == Phase::Blur && s.suggestion_geometry(h, Instant::now()).is_some() {
        return Ok(());
    }
    if read_edit(s.edit, 256) != "" {
        return Err("Search hover needs the actual unblocked empty EDIT.".into());
    }
    let l = s.layout(h);
    let expected = SearchTone::for_palette(s.colors, visual).fill;
    let (child_target, child) = edit_pixels(s.edit, l.dpi, expected)?;
    let (owner_target, parent, exterior) = owner_pixels(h, l, expected)?;
    if child
        .iter()
        .chain(&parent)
        .chain(&exterior)
        .any(|c| *c == u32::MAX)
    {
        return Err("Search hover/blur had unavailable actual HWND pixels.".into());
    }
    if expected != 0 && child.iter().chain(&parent).any(|&x| x == 0) {
        return Err(format!(
            "A black rectangle appeared in the Search editor/owner seam during {mode:?}."
        ));
    }
    let proof = &mut s.smoke_search.hover_proof;
    if !proof.rest_exterior.is_empty() && proof.rest_exterior != exterior {
        return Err(format!(
            "Unrelated owner pixels changed outside the Search pill in {mode:?}."
        ));
    }
    if s.search_edit.visual() != visual
        || child.iter().any(|&v| v != child_target)
        || parent.iter().any(|&v| v != owner_target)
    {
        // Returning from focus can use the real shared color transition.
        // It still must never paint black or alter pixels outside the pill.
        return Ok(());
    }
    if mode == Phase::Idle {
        proof.rest_exterior = exterior;
        proof.idle_fill = Some(child_target);
    } else {
        if hovering && proof.idle_fill == Some(child_target) {
            return Err(
                "An EDIT crossed by the real pointer never changed to its hover fill.".into(),
            );
        }
        s.smoke_search.hover_outside_checks += exterior.len();
    }
    proof.painted = true;
    Ok(())
}
