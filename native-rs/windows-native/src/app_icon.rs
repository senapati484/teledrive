//! Process-owned HICONs loaded from the user-supplied multi-frame PE resource.
use std::ptr::null_mut;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{BITMAP, DeleteObject, GetObjectW},
    System::LibraryLoader::{FindResourceW, GetModuleHandleW},
    UI::{
        HiDpi::GetSystemMetricsForDpi,
        WindowsAndMessaging::{
            DestroyIcon, GetIconInfo, HICON, ICON_BIG, ICON_SMALL, ICONINFO, IMAGE_ICON,
            LR_DEFAULTCOLOR, LoadImageW, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
            SendMessageW, WM_GETICON, WM_SETICON,
        },
    },
};

const ICON_ID: *const u16 = 101usize as *const u16;
const RT_GROUP_ICON: *const u16 = 14usize as *const u16;

pub(crate) struct Icon(HICON);
impl Icon {
    pub(crate) fn handle(&self) -> HICON {
        self.0
    }
    pub(crate) fn load(dpi: u32, small: bool) -> Option<Self> {
        let (w, h) = size(dpi, small);
        Self::load_size(w, h)
    }
    pub(crate) fn load_exact(size_px: i32) -> Option<Self> {
        (1..=256).contains(&size_px).then_some(())?;
        Self::load_size(size_px, size_px)
    }
    fn load_size(w: i32, h: i32) -> Option<Self> {
        let icon = unsafe {
            let module = GetModuleHandleW(std::ptr::null());
            if module.is_null() {
                return None;
            }
            LoadImageW(module, ICON_ID, IMAGE_ICON, w, h, LR_DEFAULTCOLOR) as HICON
        };
        (!icon.is_null()).then(|| Self(icon))
    }
}
impl Drop for Icon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}

fn size(dpi: u32, small: bool) -> (i32, i32) {
    let (x, y, base) = if small {
        (SM_CXSMICON, SM_CYSMICON, 16)
    } else {
        (SM_CXICON, SM_CYICON, 32)
    };
    let fallback = (i64::from(base) * i64::from(dpi) / 96).clamp(1, 256) as i32;
    let px = |index| match unsafe { GetSystemMetricsForDpi(index, dpi) } {
        v if (1..=256).contains(&v) => v,
        _ => fallback,
    };
    (px(x), px(y))
}

pub(crate) struct WindowIcons {
    small: Icon,
    big: Icon,
}
impl WindowIcons {
    pub(crate) fn load(dpi: u32) -> Option<Self> {
        Some(Self {
            small: Icon::load(dpi, true)?,
            big: Icon::load(dpi, false)?,
        })
    }
    /// The window borrows both HICONs. Keep us alive until the HWND is
    /// destroyed or both icons have been replaced by a new owner instance.
    pub(crate) unsafe fn apply(&self, window: HWND) {
        unsafe {
            SendMessageW(
                window,
                WM_SETICON,
                ICON_SMALL as usize,
                self.small.handle() as isize,
            );
            SendMessageW(
                window,
                WM_SETICON,
                ICON_BIG as usize,
                self.big.handle() as isize,
            );
        }
    }
    pub(crate) unsafe fn verify_window(&self, window: HWND, dpi: u32) -> bool {
        unsafe {
            SendMessageW(window, WM_GETICON, ICON_SMALL as usize, dpi as isize)
                == self.small.handle() as isize
                && SendMessageW(window, WM_GETICON, ICON_BIG as usize, dpi as isize)
                    == self.big.handle() as isize
        }
    }
}

/// The packaged smoke exercises the real resource loader at both scales;
/// GetIconInfo returns temporary bitmaps, retired here on every path.
pub(crate) fn verify_embedded() -> bool {
    fn realized_size(icon: &Icon) -> Option<(i32, i32)> {
        let mut info = ICONINFO::default();
        unsafe {
            if GetIconInfo(icon.handle(), &mut info) == 0 {
                return None;
            }
            let mut bitmap = BITMAP::default();
            let read = !info.hbmColor.is_null()
                && GetObjectW(
                    info.hbmColor,
                    size_of::<BITMAP>() as i32,
                    (&mut bitmap as *mut BITMAP).cast(),
                ) == size_of::<BITMAP>() as i32;
            for h in [info.hbmColor, info.hbmMask] {
                if h != null_mut() {
                    DeleteObject(h);
                }
            }
            (read && bitmap.bmBitsPixel == 32).then_some((bitmap.bmWidth, bitmap.bmHeight))
        }
    }
    unsafe {
        let module = GetModuleHandleW(std::ptr::null());
        if module.is_null() || FindResourceW(module, ICON_ID, RT_GROUP_ICON).is_null() {
            return false;
        }
    }
    [96, 144].into_iter().all(|dpi| {
        [true, false].into_iter().all(|small| {
            Icon::load(dpi, small).as_ref().and_then(realized_size) == Some(size(dpi, small))
        })
    })
}
