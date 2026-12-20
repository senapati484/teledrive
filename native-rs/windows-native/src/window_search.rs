// SPDX-License-Identifier: GPL-3.0-only
//! Reentrant color reflection for the standard Win32 search EDIT.
//!
//! This belongs to the UI thread's window data, outside its RefCell<State>.
//! WM_CTLCOLOREDIT is synchronous and can arrive while SetFocus, layout, a
//! font update, or a nested modal loop already owns that application state.

#[path = "window_search_suggestion_state.rs"]
mod suggestion_state;
pub(crate) use suggestion_state::{
    SEARCH_QUERY_LIMIT, SuggestionPick, SuggestionRequest, SuggestionState, SuggestionView,
};

use crate::theme::{Palette, color, mix};
use std::{
    cell::{Cell, RefCell},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::{
        CreateSolidBrush, DC_BRUSH, DeleteObject, GetStockObject, HBRUSH, HDC, InvalidateRect,
        OPAQUE, SetBkColor, SetBkMode, SetDCBrushColor, SetTextColor,
    },
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{
            GetFocus, TME_LEAVE, TME_QUERY, TRACKMOUSEEVENT, TrackMouseEvent,
        },
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GetCursorPos, GetParent, GetWindowRect, IsWindow, IsWindowVisible, PostMessageW,
            WM_APP, WM_KILLFOCUS, WM_MOUSEMOVE, WM_NCDESTROY, WM_SETFOCUS,
        },
    },
};

/// A paint-only notification from the EDIT. LPARAM is the registered HWND.
pub(crate) const SEARCH_EDIT_CHANGED: u32 = WM_APP + 0x6a;
const SUBCLASS: usize = 0x5254_4453;
const BRUSH_CACHE_LIMIT: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SearchVisual {
    Idle,
    Hovered,
    Focused,
}
impl SearchVisual {
    const ALL: [Self; 3] = [Self::Idle, Self::Hovered, Self::Focused];
    const fn index(self) -> usize {
        match self {
            Self::Idle => 0,
            Self::Hovered => 1,
            Self::Focused => 2,
        }
    }
}

/// Shared by native EDIT and its owner-drawn search pill, so interior colors
/// do not diverge when the caret is focused or the mouse moves over the edit.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SearchTone {
    pub(crate) fill: COLORREF,
    pub(crate) border: COLORREF,
    pub(crate) ring: Option<COLORREF>,
    pub(crate) text: COLORREF,
}
impl SearchTone {
    pub(crate) fn for_palette(p: Palette, visual: SearchVisual) -> Self {
        let focused = visual == SearchVisual::Focused;
        let painted = crate::paint::search_palette(
            p,
            if focused { 100 } else { 0 },
            visual == SearchVisual::Hovered,
        );
        let ring = focused.then(|| {
            if p.high_contrast {
                p.primary
            } else if p.dark {
                mix(p.background, color(0x8ab4f8), 20)
            } else {
                mix(p.background, color(0x0b57d0), 15)
            }
        });
        Self {
            fill: painted.fill,
            border: painted.border,
            ring,
            text: p.text,
        }
    }
}

#[derive(Clone, Copy)]
struct ColorSlot {
    tone: SearchTone,
    brush: HBRUSH,
}

pub(crate) struct SearchEditColors {
    edit: Cell<HWND>,
    owner: Cell<HWND>,
    parent_hovered: Cell<bool>,
    slots: Cell<[ColorSlot; 3]>,
    // Brushes returned to the Win32 EDIT remain alive until the window's
    // data is dropped; theme changes do not delete a brush an outer native
    // call may still be about to select into its DC.
    owned: RefCell<Vec<(COLORREF, HBRUSH)>>,
}
impl Default for SearchEditColors {
    fn default() -> Self {
        Self::new()
    }
}
impl SearchEditColors {
    pub(crate) fn new() -> Self {
        let palette = Palette::standard(false);
        let make_empty = |visual| ColorSlot {
            tone: SearchTone::for_palette(palette, visual),
            brush: null_mut(),
        };
        let search = Self {
            edit: Cell::new(null_mut()),
            owner: Cell::new(null_mut()),
            parent_hovered: Cell::new(false),
            slots: Cell::new(SearchVisual::ALL.map(make_empty)),
            owned: RefCell::new(Vec::new()),
        };
        search.set_palette(palette);
        search
    }

    /// Register the EDIT before first showing it. The subclass only requests
    /// invalidation, never consumes or synthesizes text/keyboard/IME messages.
    pub(crate) fn set_edit(&self, edit: HWND) {
        if self.edit.get() == edit {
            return;
        }
        self.detach();
        self.parent_hovered.set(false);
        self.edit.set(edit);
        let owner = if edit.is_null() {
            null_mut()
        } else {
            unsafe { GetParent(edit) }
        };
        self.owner.set(owner);
        if !owner.is_null() {
            // Both windows belong to this UI thread; pass only its parent
            // HWND as callback data, not a Rust reference or borrowed State.
            unsafe { SetWindowSubclass(edit, Some(search_edit_proc), SUBCLASS, owner as usize) };
        }
        self.invalidate_edit();
    }

    fn detach(&self) {
        let edit = self.edit.get();
        let owner = self.owner.get();
        if !edit.is_null() && !owner.is_null() {
            unsafe {
                if IsWindow(edit) != 0 && GetParent(edit) == owner {
                    RemoveWindowSubclass(edit, Some(search_edit_proc), SUBCLASS);
                }
            }
        }
    }

    pub(crate) fn set_palette(&self, palette: Palette) {
        let next = SearchVisual::ALL.map(|v| SearchTone::for_palette(palette, v));
        let current = self.slots.get();
        if current.map(|s| s.tone) == next && current.iter().all(|s| !s.brush.is_null()) {
            return;
        }
        let active = {
            // Pure GDI allocation, no SendMessage or HWND mutation happens
            // while this RefCell is borrowed. reply() never borrows it.
            let mut bank = self.owned.borrow_mut();
            next.map(|tone| {
                let brush = if let Some(&(_, b)) = bank.iter().find(|&&(c, _)| c == tone.fill) {
                    b
                } else if bank.len() == BRUSH_CACHE_LIMIT {
                    null_mut()
                } else {
                    let b = unsafe { CreateSolidBrush(tone.fill) };
                    if !b.is_null() {
                        bank.push((tone.fill, b));
                    }
                    b
                };
                ColorSlot { tone, brush }
            })
        };
        self.slots.set(active);
        self.invalidate_edit();
    }

    /// Publisher for the owner-drawn portion (icon and pill padding). The
    /// child edit's rectangular hover is sampled separately.
    pub(crate) fn set_hovered(&self, hovering: bool) -> bool {
        let changed = self.parent_hovered.replace(hovering) != hovering;
        if changed {
            self.invalidate_edit();
        }
        changed
    }

    pub(crate) fn owns(&self, edit: HWND) -> bool {
        !edit.is_null() && self.edit.get() == edit
    }

    pub(crate) fn invalidate_edit(&self) {
        let edit = self.edit.get();
        if !edit.is_null() {
            // Asynchronous invalidation: don't reenter State / wndproc just
            // to repaint a theme transition.
            unsafe { InvalidateRect(edit, null(), 1) };
        }
    }

    pub(crate) fn visual(&self) -> SearchVisual {
        let edit = self.edit.get();
        if !edit.is_null() && unsafe { GetFocus() } == edit {
            SearchVisual::Focused
        } else if self.parent_hovered.get() || cursor_in_edit(edit) {
            SearchVisual::Hovered
        } else {
            SearchVisual::Idle
        }
    }

    pub(crate) fn tone(&self) -> SearchTone {
        self.slots.get()[self.visual().index()].tone
    }

    /// Call before trying to borrow window State. Unknown child controls
    /// still use normal native reflection. HWND and HDC are opaque Win32
    /// handles, not pointers dereferenced by this Rust code.
    pub(crate) fn reply(&self, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
        if !self.owns(l as HWND) || w == 0 {
            return None;
        }
        let dc = w as HDC;
        let slot = self.slots.get()[self.visual().index()];
        unsafe {
            SetBkMode(dc, OPAQUE as i32);
            SetBkColor(dc, slot.tone.fill);
            SetTextColor(dc, slot.tone.text);
            // Resource exhaustion or many OS palette changes still uses an
            // explicitly colored stock brush, never a default white EDIT.
            let brush = if slot.brush.is_null() {
                SetDCBrushColor(dc, slot.tone.fill);
                GetStockObject(DC_BRUSH)
            } else {
                slot.brush
            };
            (!brush.is_null()).then_some(brush as LRESULT)
        }
    }

    /// Owned handles are retired only after the EDIT and any caller-owned DC
    /// have been torn down. Count native acknowledgements at the point each
    /// handle is released; an identifier may be reused immediately afterward.
    fn release_owned_brushes(&mut self) -> usize {
        self.owned
            .get_mut()
            .drain(..)
            .filter(|(_, brush)| unsafe { DeleteObject(*brush) != 0 })
            .count()
    }
}
impl Drop for SearchEditColors {
    fn drop(&mut self) {
        self.detach();
        let _ = self.release_owned_brushes();
    }
}

fn cursor_in_edit(edit: HWND) -> bool {
    if edit.is_null() || unsafe { IsWindowVisible(edit) } == 0 {
        return false;
    }
    let mut cursor = POINT::default();
    let mut rect = RECT::default();
    // Screen coordinates for both calls. These are read-only handle queries;
    // no WindowFromPoint/WM_NCHITTEST or callback/State reentry is needed.
    let found = unsafe { GetCursorPos(&mut cursor) != 0 && GetWindowRect(edit, &mut rect) != 0 };
    found
        && cursor.x >= rect.left
        && cursor.x < rect.right
        && cursor.y >= rect.top
        && cursor.y < rect.bottom
}

unsafe extern "system" fn search_edit_proc(
    edit: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    parent: usize,
) -> LRESULT {
    let notify = match msg {
        WM_MOUSEMOVE => {
            let mut query = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_QUERY,
                hwndTrack: edit,
                dwHoverTime: 0,
            };
            if unsafe { TrackMouseEvent(&mut query) } == 0
                || query.hwndTrack != edit
                || query.dwFlags & TME_LEAVE == 0
            {
                query = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: edit,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut query) };
                true
            } else {
                false
            }
        }
        WM_MOUSELEAVE | WM_SETFOCUS | WM_KILLFOCUS => true,
        WM_NCDESTROY => {
            unsafe { RemoveWindowSubclass(edit, Some(search_edit_proc), id) };
            false
        }
        _ => false,
    };
    // Forward every native message, including initial focus, IME, selection,
    // keyboard input and destruction, to the real EDIT procedure.
    let result = unsafe { DefSubclassProc(edit, msg, w, l) };
    if notify && parent != 0 && unsafe { IsWindow(edit) } != 0 {
        unsafe { PostMessageW(parent as HWND, SEARCH_EDIT_CHANGED, 0, edit as LPARAM) };
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::wide;
    use windows_sys::Win32::{
        Foundation::HINSTANCE,
        Graphics::Gdi::{
            CreateCompatibleDC, DeleteDC, GetBkColor, GetObjectW, GetTextColor, LOGBRUSH,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Controls::EM_SETSEL,
            Input::KeyboardAndMouse::SetFocus,
            WindowsAndMessaging::{
                CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOHSCROLL,
                GWLP_USERDATA, GetWindowLongPtrW, GetWindowTextW, PRF_CLIENT, PRF_ERASEBKGND,
                RegisterClassW, SW_SHOWNOACTIVATE, SendMessageW, SetWindowLongPtrW, ShowWindow,
                UnregisterClassW, WM_CHAR, WM_CTLCOLOREDIT, WM_NCCREATE, WM_PRINTCLIENT, WNDCLASSW,
                WS_CHILD, WS_POPUP, WS_TABSTOP, WS_VISIBLE,
            },
        },
    };
    struct FixtureState {
        search: SearchEditColors,
        simulated_busy: RefCell<()>,
        replies_while_busy: Cell<u32>,
        fallback_while_busy: Cell<u32>,
    }

    unsafe extern "system" fn owner_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if msg == WM_NCCREATE {
            let record = unsafe { &*(l as *const CREATESTRUCTW) };
            unsafe { SetWindowLongPtrW(h, GWLP_USERDATA, record.lpCreateParams as isize) };
            return 1;
        }
        let data = unsafe { GetWindowLongPtrW(h, GWLP_USERDATA) } as *const FixtureState;
        if msg == WM_NCDESTROY {
            unsafe { SetWindowLongPtrW(h, GWLP_USERDATA, 0) };
        } else if msg == WM_CTLCOLOREDIT && !data.is_null() {
            let state = unsafe { &*data };
            // Same ordering as the production parent; probe the borrow only
            // after the EDIT has its fully specified response.
            if let Some(result) = state.search.reply(w, l) {
                if state.simulated_busy.try_borrow_mut().is_err() {
                    state
                        .replies_while_busy
                        .set(state.replies_while_busy.get() + 1);
                }
                return result;
            }
            if state.simulated_busy.try_borrow_mut().is_err() {
                state
                    .fallback_while_busy
                    .set(state.fallback_while_busy.get() + 1);
            }
        }
        unsafe { DefWindowProcW(h, msg, w, l) }
    }

    struct Windows {
        owner: HWND,
        class: Vec<u16>,
        instance: HINSTANCE,
        dc: HDC,
    }
    impl Drop for Windows {
        fn drop(&mut self) {
            unsafe {
                SetFocus(null_mut());
                if !self.owner.is_null() {
                    DestroyWindow(self.owner);
                }
                if !self.dc.is_null() {
                    DeleteDC(self.dc);
                }
                UnregisterClassW(self.class.as_ptr(), self.instance);
            }
        }
    }

    fn reflected(owner: HWND, dc: HDC, edit: HWND, tone: SearchTone) -> HBRUSH {
        // A genuine user32 synchronous message between windows on this test
        // thread, targeting the real registered EDIT. The DC is memory-only.
        let response =
            unsafe { SendMessageW(owner, WM_CTLCOLOREDIT, dc as WPARAM, edit as LPARAM) } as HBRUSH;
        assert!(!response.is_null());
        let mut info = LOGBRUSH::default();
        assert_eq!(
            unsafe {
                GetObjectW(
                    response,
                    size_of::<LOGBRUSH>() as i32,
                    (&mut info as *mut LOGBRUSH).cast(),
                )
            },
            size_of::<LOGBRUSH>() as i32
        );
        assert_eq!(info.lbColor, tone.fill);
        assert_eq!(unsafe { GetBkColor(dc) }, tone.fill);
        assert_eq!(unsafe { GetTextColor(dc) }, tone.text);
        response
    }

    #[test]
    fn reference_tones_keep_light_white_and_dark_focus_dark() {
        let light = Palette::standard(false);
        let dark = Palette::standard(true);
        assert_eq!(
            SearchTone::for_palette(light, SearchVisual::Idle).fill,
            color(0xedf2fc)
        );
        assert_eq!(
            SearchTone::for_palette(light, SearchVisual::Hovered).fill,
            color(0xe1e8f5)
        );
        assert_eq!(
            SearchTone::for_palette(light, SearchVisual::Focused).fill,
            color(0xffffff)
        );
        assert_eq!(
            SearchTone::for_palette(dark, SearchVisual::Idle).fill,
            dark.secondary
        );
        assert_eq!(
            SearchTone::for_palette(dark, SearchVisual::Focused).fill,
            color(0x111318)
        );
        assert!(
            SearchTone::for_palette(dark, SearchVisual::Focused)
                .ring
                .is_some()
        );
        assert!(
            SearchTone::for_palette(dark, SearchVisual::Idle)
                .ring
                .is_none()
        );
    }

    #[test]
    fn real_edit_reflection_survives_occupied_state_and_preserves_input() {
        let mut data = Box::new(FixtureState {
            search: SearchEditColors::new(),
            simulated_busy: RefCell::new(()),
            replies_while_busy: Cell::new(0),
            fallback_while_busy: Cell::new(0),
        });
        let class = wide("RETeleDrive-SearchEdit-ReflectionTest");
        let instance = unsafe { GetModuleHandleW(null()) };
        let registration = WNDCLASSW {
            lpfnWndProc: Some(owner_proc),
            hInstance: instance,
            lpszClassName: class.as_ptr(),
            ..Default::default()
        };
        assert_ne!(unsafe { RegisterClassW(&registration) }, 0);
        let mut windows = Windows {
            owner: null_mut(),
            class,
            instance,
            dc: null_mut(),
        };
        // Off-screen, ordinary same-thread top level; no screen capture,
        // clipboard, global cursor movement or user profile is involved.
        windows.owner = unsafe {
            CreateWindowExW(
                0,
                windows.class.as_ptr(),
                wide("").as_ptr(),
                WS_POPUP,
                -25_000,
                -25_000,
                130,
                32,
                null_mut(),
                null_mut(),
                instance,
                (&*data as *const FixtureState).cast(),
            )
        };
        assert!(!windows.owner.is_null());
        let edit = unsafe {
            CreateWindowExW(
                0,
                wide("EDIT").as_ptr(),
                wide("").as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                2,
                2,
                104,
                22,
                windows.owner,
                null_mut(),
                instance,
                null(),
            )
        };
        assert!(!edit.is_null());
        windows.dc = unsafe { CreateCompatibleDC(null_mut()) };
        assert!(!windows.dc.is_null());
        data.search.set_edit(edit);
        assert!(data.search.owns(edit));
        assert!(!data.search.owns(windows.owner));
        assert_eq!(
            data.search
                .reply(windows.dc as WPARAM, windows.owner as LPARAM),
            None
        );
        assert_eq!(data.search.reply(0, edit as LPARAM), None);

        let dark = Palette::standard(true);
        let light = Palette::standard(false);
        data.search.set_palette(dark);
        let held = data.simulated_busy.borrow_mut();
        // Before showing/focusing, no edit focus and no cursor can be over it.
        let idle = reflected(
            windows.owner,
            windows.dc,
            edit,
            SearchTone::for_palette(dark, SearchVisual::Idle),
        );
        assert!(data.search.set_hovered(true));
        reflected(
            windows.owner,
            windows.dc,
            edit,
            SearchTone::for_palette(dark, SearchVisual::Hovered),
        );
        data.search.set_hovered(false);
        unsafe {
            ShowWindow(windows.owner, SW_SHOWNOACTIVATE);
            SetFocus(edit);
        }
        assert_eq!(
            unsafe { GetFocus() },
            edit,
            "same-thread synthetic EDIT could not be focused"
        );
        let focused = reflected(
            windows.owner,
            windows.dc,
            edit,
            SearchTone::for_palette(dark, SearchVisual::Focused),
        );
        assert_ne!(idle, focused);
        // Ask the actual EDIT to paint on a disposable memory DC as well.
        unsafe {
            SendMessageW(
                edit,
                WM_PRINTCLIENT,
                windows.dc as WPARAM,
                (PRF_CLIENT | PRF_ERASEBKGND) as LPARAM,
            )
        };
        data.search.set_palette(light);
        reflected(
            windows.owner,
            windows.dc,
            edit,
            SearchTone::for_palette(light, SearchVisual::Focused),
        );
        data.search.set_palette(dark);
        assert_eq!(
            reflected(
                windows.owner,
                windows.dc,
                edit,
                SearchTone::for_palette(dark, SearchVisual::Focused)
            ),
            focused
        );
        assert!(data.replies_while_busy.get() >= 5);
        assert_eq!(data.fallback_while_busy.get(), 0);
        drop(held);

        // The standard EDIT still owns keyboard input and selection; the
        // subclass forwards native messages without inserting or selecting.
        unsafe {
            SendMessageW(edit, WM_CHAR, 'x' as WPARAM, 1);
            SendMessageW(edit, EM_SETSEL, 0, -1);
            SendMessageW(edit, WM_CHAR, 'Ж' as WPARAM, 1);
        }
        let mut text = [0u16; 8];
        let n = unsafe { GetWindowTextW(edit, text.as_mut_ptr(), text.len() as i32) };
        assert_eq!(&text[..n as usize], &['Ж' as u16]);
        unsafe { SetFocus(windows.owner) };
        assert_eq!(data.search.visual(), SearchVisual::Idle);

        let owned = data.search.owned.borrow().len();
        assert!(owned >= 3, "fixture did not allocate the shared brushes");
        // Verify native teardown before asking GDI to release the brushes.
        // Never ask GetObjectType about a released handle: another test can
        // already be using that identifier for a different native object.
        assert_ne!(unsafe { DestroyWindow(windows.owner) }, 0);
        windows.owner = null_mut();
        assert_ne!(unsafe { DeleteDC(windows.dc) }, 0);
        windows.dc = null_mut();
        drop(windows);
        assert_eq!(
            data.search.release_owned_brushes(),
            owned,
            "Windows did not acknowledge deleting every owned Search brush"
        );
    }
}
