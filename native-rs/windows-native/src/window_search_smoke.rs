//! Actual Win32 EDIT interaction against the disposable packaged profile.
use super::*;
use windows_sys::Win32::UI::Controls::EM_GETSEL;

#[derive(Clone, Copy, Debug, Default)]
enum Stage {
    #[default]
    Start,
    Hover,
    EmptyFocus,
    Input,
    BlurBeforeClick,
    TextFocus,
    ExitFocus,
    BlurPaint,
    LightTheme,
    RestoreDark,
    Done,
}

#[derive(Default)]
pub(super) struct SearchSmoke {
    stage: Stage,
    light: bool,
    pub verified_dark: bool,
    pub verified_light: bool,
    pub hover_dark_verified: bool,
    pub hover_light_verified: bool,
    pub hover_outside_checks: usize,
    hover_proof: hover::HoverProof,
    pub suggestions_dark_verified: bool,
    pub suggestions_light_verified: bool,
    pub suggestions_open_verified: bool,
    pub suggestions_motion_frames: u32,
    popout: suggestions::PopoutSmoke,
}

unsafe fn post(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> Result<(), String> {
    if PostMessageW(hwnd, msg, w, l) == 0 {
        return Err("Could not post real Search smoke input.".into());
    }
    Ok(())
}

unsafe fn click(h: HWND, r: Rect) -> Result<(), String> {
    let x = (r.x + r.w / 2) as i16 as u16;
    let y = (r.y + r.h / 2) as i16 as u16;
    post(h, WM_LBUTTONUP, 0, ((y as isize) << 16) | (x as isize))
}

unsafe fn click_search_icon(h: HWND, state: &State) -> Result<(), String> {
    let l = state.layout(h);
    let r = l.search;
    // This is the parent-pill click, not the native EDIT rectangle. The
    // regression was a select-all in that parent branch.
    click(
        h,
        Rect::new(r.x + paint::px(l.dpi, 8), r.y, paint::px(l.dpi, 24), r.h),
    )
}

unsafe fn click_theme(h: HWND, state: &State) -> Result<(), String> {
    let r = state
        .layout(h)
        .hover_rect(Hit::Theme)
        .ok_or("Search smoke: theme slot unavailable.")?;
    click(h, r)
}

unsafe fn ordinary_search_pixel(state: &State, focused: bool) -> Result<(), String> {
    let edit = state.edit;
    // The state remains borrowed. The actual native EDIT calls the owner's
    // early WM_CTLCOLOREDIT when forced to paint, exactly the former white
    // fallback path. Sampling is confined to one EDIT client pixel.
    InvalidateRect(edit, null(), 1);
    UpdateWindow(edit);
    GdiFlush();
    let mut rect = RECT::default();
    if GetClientRect(edit, &mut rect) == 0 || rect.right < 20 || rect.bottom < 8 {
        return Err("Search smoke: native EDIT was not laid out.".into());
    }
    let dc = GetDC(edit);
    if dc.is_null() {
        return Err("Search smoke: native EDIT had no DC.".into());
    }
    let actual = GetPixel(dc, rect.right - 6, rect.bottom / 2);
    let expected = if focused {
        GetNearestColor(
            dc,
            if state.colors.dark {
                0x0018_1311
            } else {
                0x00ff_ffff
            },
        )
    } else {
        GetNearestColor(dc, state.search_edit.tone().fill)
    };
    ReleaseDC(edit, dc);
    if actual == u32::MAX || actual != expected {
        return Err(format!(
            "Search smoke: EDIT background differs (focused={focused}, dark={}, actual={actual:06x}, expected={expected:06x}).",
            state.colors.dark
        ));
    }
    Ok(())
}

unsafe fn selection(edit: HWND) -> (u32, u32) {
    let mut start = 0u32;
    let mut end = 0u32;
    SendMessageW(
        edit,
        EM_GETSEL,
        (&mut start as *mut u32) as usize,
        (&mut end as *mut u32) as isize,
    );
    (start, end)
}

fn go_basic(s: &mut State, next: Stage) {
    if s.smoke && std::env::var_os("RE_TELEDRIVE_SEARCH_SYNTHETIC").is_some_and(|v| v == "1") {
        eprintln!(
            "[search-edit-smoke {}] {:?} -> {:?}",
            if s.smoke_search.light {
                "light"
            } else {
                "dark"
            },
            s.smoke_search.stage,
            next,
        );
    }
    s.smoke_search.stage = next;
}

pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let stage = s.smoke_search.stage;
    let input = s.edit;
    if input.is_null() || s.ctl.snapshot().scope != Scope::Drive {
        return Err("Search smoke: expected the native Drive editor.".into());
    }
    match stage {
        Stage::Start => {
            SetWindowTextW(input, wide("").as_ptr());
            if hover::enabled(s) {
                hover::begin(h, s)?;
                go_basic(s, Stage::Hover);
            } else {
                ordinary_search_pixel(s, false)?;
                click_search_icon(h, s)?;
                go_basic(s, Stage::EmptyFocus);
            }
        }
        Stage::Hover if hover::advance(h, s)? => {
            ordinary_search_pixel(s, false)?;
            click_search_icon(h, s)?;
            go_basic(s, Stage::EmptyFocus);
        }
        Stage::EmptyFocus if GetFocus() == input => {
            ordinary_search_pixel(s, true)?;
            if selection(input) != (0, 0) {
                return Err("Search smoke: an empty click created a selection.".into());
            }
            post(input, WM_CHAR, b'x' as usize, 1)?;
            go_basic(s, Stage::Input);
        }
        Stage::Input if read_edit(input, 256) == "x" => {
            post(input, WM_KEYDOWN, VK_TAB as usize, 1)?;
            go_basic(s, Stage::BlurBeforeClick);
        }
        Stage::BlurBeforeClick if GetFocus() != input => {
            ordinary_search_pixel(s, false)?;
            click_search_icon(h, s)?;
            go_basic(s, Stage::TextFocus);
        }
        Stage::TextFocus if GetFocus() == input => {
            ordinary_search_pixel(s, true)?;
            if read_edit(input, 256) != "x" || selection(input) != (1, 1) {
                return Err(
                    "Search smoke: an ordinary click changed or selected the existing query."
                        .into(),
                );
            }
            post(input, WM_KEYDOWN, VK_TAB as usize, 1)?;
            go_basic(s, Stage::ExitFocus);
        }
        Stage::ExitFocus if GetFocus() != input => {
            SetWindowTextW(input, wide("").as_ptr());
            if hover::enabled(s) {
                hover::begin_blur(h, s)?;
                go_basic(s, Stage::BlurPaint);
            } else {
                finish_theme(h, s)?;
            }
        }
        Stage::BlurPaint if hover::advance(h, s)? => finish_theme(h, s)?,
        Stage::LightTheme if s.ctl.snapshot().theme == Theme::Light => {
            s.smoke_search.light = true;
            go_basic(s, Stage::Start);
        }
        Stage::RestoreDark if s.ctl.snapshot().theme == Theme::Dark => {
            go_basic(s, Stage::Done);
            return Ok(true);
        }
        Stage::Done => return Ok(true),
        _ => {}
    }
    Ok(false)
}

unsafe fn finish_theme(h: HWND, s: &mut State) -> Result<(), String> {
    if s.smoke_search.light {
        s.smoke_search.verified_light = true;
        click_theme(h, s)?;
        go_basic(s, Stage::RestoreDark);
    } else {
        s.smoke_search.verified_dark = true;
        click_theme(h, s)?;
        go_basic(s, Stage::LightTheme);
    }
    Ok(())
}

#[path = "window_edit_hover_smoke.rs"]
mod hover;
pub(super) use hover::record_edit_hover_presented;

#[path = "window_search_suggestions_smoke.rs"]
mod suggestions;
pub(super) use suggestions::{advance_popout, observe_preview_open, record_suggestions_presented};
