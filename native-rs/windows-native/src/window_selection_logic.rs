//! Translate a queued Win32 Drive pointer message without sampling a later
//! keyboard state. This module never reads the catalog or performs actions.

const MK_SHIFT: usize = 0x0004;
const MK_CONTROL: usize = 0x0008;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PointerIntent {
    Select { toggle: bool, extend: bool },
    Open,
    Ignore,
}

/// Feed exactly the WM_LBUTTONUP / WM_LBUTTONDBLCLK wParam (not the current
/// GetKeyState result). Grid cards and table rows use the same semantics.
/// Host still owns press/drag/capture cancellation, identity and activation.
pub(super) const fn pointer_intent(
    checkbox: bool,
    double_click: bool,
    mouse_wparam: usize,
) -> PointerIntent {
    let ctrl = mouse_wparam & MK_CONTROL != 0;
    let shift = mouse_wparam & MK_SHIFT != 0;
    if double_click {
        // The first button-up has already handled the click. Don't open or
        // toggle twice when continuing a modified selection or using a check.
        return if checkbox || ctrl || shift {
            PointerIntent::Ignore
        } else {
            PointerIntent::Open
        };
    }
    if !checkbox && shift {
        // Keep the native range gesture as an extension of the upstream
        // ordinary additive clicks: Shift replaces, Ctrl+Shift adds.
        PointerIntent::Select {
            toggle: ctrl,
            extend: true,
        }
    } else {
        // Original FileBrowser and fileStore toggle each clicked ID, even
        // without Ctrl. A checkbox is always an isolated toggle.
        PointerIntent::Select {
            toggle: true,
            extend: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    const TOGGLE: PointerIntent = PointerIntent::Select {
        toggle: true,
        extend: false,
    };

    #[test]
    fn plain_clicks_accumulate_and_clicking_the_same_object_removes_only_it() {
        // Simulate the actor's set toggle: two unmodified objects, then repeat
        // the first. Existing actor tests validate real catalog projection.
        let mut selected = BTreeSet::new();
        for (id, check, flags) in [
            ("folder", false, 0),
            ("clip", false, 0),
            ("manual", true, MK_CONTROL | MK_SHIFT),
        ] {
            assert_eq!(pointer_intent(check, false, flags), TOGGLE);
            if !selected.remove(id) {
                selected.insert(id);
            }
        }
        assert_eq!(selected.len(), 3);
        assert_eq!(pointer_intent(false, false, 0), TOGGLE);
        assert!(selected.remove("folder"));
        assert_eq!(selected, BTreeSet::from(["clip", "manual"]));
        assert_eq!(pointer_intent(false, false, MK_CONTROL), TOGGLE);
    }

    #[test]
    fn ranges_come_only_from_the_mouse_message_and_never_from_checkbox_or_button_bits() {
        for (flags, additive) in [(MK_SHIFT, false), (MK_SHIFT | MK_CONTROL, true)] {
            assert_eq!(
                pointer_intent(false, false, flags),
                PointerIntent::Select {
                    toggle: additive,
                    extend: true,
                }
            );
            assert_eq!(pointer_intent(true, false, flags), TOGGLE);
        }
        for other in [0x0001, 0x0002, 0x0010, 0xffff_0000] {
            assert_eq!(pointer_intent(false, false, other), TOGGLE);
        }
    }

    #[test]
    fn only_an_unmodified_row_double_click_opens() {
        // The mouse flags for WM_LBUTTONDBLCLK include MK_LBUTTON, unlike
        // WM_LBUTTONUP. Ignore it, not the actual keyboard modifier bits.
        let left_button = 0x0001;
        assert_eq!(
            pointer_intent(false, true, left_button),
            PointerIntent::Open
        );
        for flags in [MK_SHIFT, MK_CONTROL, MK_SHIFT | MK_CONTROL] {
            assert_eq!(
                pointer_intent(false, true, left_button | flags),
                PointerIntent::Ignore
            );
        }
        assert_eq!(
            pointer_intent(true, true, left_button),
            PointerIntent::Ignore
        );
    }

    #[cfg(windows)]
    #[test]
    fn win32_post_preserves_mouse_modifiers_without_synthesizing_key_state() {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, MSG, PM_REMOVE, PeekMessageW, PostMessageW,
                WM_LBUTTONUP, WS_POPUP,
            },
        };
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let class: Vec<_> = "STATIC".encode_utf16().chain(Some(0)).collect();
        let h = Window(unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                32,
                32,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        });
        assert!(!h.0.is_null());
        for flags in [0, MK_SHIFT, MK_CONTROL, MK_SHIFT | MK_CONTROL] {
            assert_ne!(unsafe { PostMessageW(h.0, WM_LBUTTONUP, flags, 0) }, 0);
            let mut message = MSG::default();
            assert_ne!(
                unsafe { PeekMessageW(&mut message, h.0, WM_LBUTTONUP, WM_LBUTTONUP, PM_REMOVE) },
                0
            );
            assert_eq!(message.hwnd, h.0);
            assert_eq!(message.wParam, flags);
            let expected = if flags & MK_SHIFT == 0 {
                TOGGLE
            } else {
                PointerIntent::Select {
                    toggle: flags & MK_CONTROL != 0,
                    extend: true,
                }
            };
            assert_eq!(pointer_intent(false, false, message.wParam), expected);
        }
    }
}
