//! Complements the classic Win32 single-line EDIT keyboard behavior.
use windows_sys::Win32::{
    Foundation::{HWND, WPARAM},
    UI::{
        Controls::EM_SETSEL,
        Input::KeyboardAndMouse::{GetFocus, GetKeyState, VK_CONTROL, VK_MENU},
        WindowsAndMessaging::{SendMessageW, WM_CHAR, WM_KEYDOWN},
    },
};

/// Preserve the OS editor/caret/IME path for all ordinary keys. Call only
/// from the child EDIT's keyboard handling, never the owner or a popup.
/// Handle both the Win32 Ctrl+A control character and pretranslated key
/// delivery; the later translated character is consumed as well.
pub(crate) unsafe fn select_all(h: HWND, msg: u32, w: WPARAM) -> bool {
    if h.is_null() || unsafe { GetFocus() } != h {
        return false;
    }
    let control = unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0;
    let alt = unsafe { GetKeyState(i32::from(VK_MENU)) } < 0;
    if !alt
        && ((msg == WM_CHAR && w == 0x01) || (msg == WM_KEYDOWN && w == b'A' as usize && control))
    {
        unsafe {
            SendMessageW(h, EM_SETSEL, 0, -1);
        }
        return true;
    }
    false
}
