//! Visual window privacy shield, separate from modal dimming and App Lock.
//!
//! Upstream (4b381a309) uses a 28 px filter on its own document root after
//! window blur. Native covers only the same HWND's client, never the desktop,
//! caption, owned popup, or other app. The host must drop this frame when
//! focus returns; it is not a promise about OS snapshots or capture blocking.
use std::{cell::Cell, ptr::null_mut, time::Duration};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{CreateSolidBrush, DeleteObject, FillRect, HDC},
    UI::WindowsAndMessaging::{
        GA_ROOTOWNER, GWL_EXSTYLE, GetAncestor, GetWindowLongPtrW, WS_EX_NOACTIVATE,
    },
};

use crate::{dialog_backdrop::InactiveFrame, motion::privacy_filter_reference, theme::Palette};

pub(super) const OPEN_TIME: Duration = Duration::from_millis(150);

fn opening_opacity(elapsed: Duration) -> u8 {
    // Reuse the original CSS ease-out curve; interpolate *opacity* from an
    // opaque cover to the final blur, never sharpen protected content.
    (255.0 * privacy_filter_reference(elapsed) / 28.0).round() as u8
}

pub(super) struct InactiveBackdrop {
    frame: Option<InactiveFrame>,
    background: u32,
    blend_failed: Cell<bool>,
    w: i32,
    h: i32,
}

impl InactiveBackdrop {
    /// Snapshot only the owner's renderer into a memory DC. When high
    /// contrast is on or no blur can be made, use the system surface color
    /// rather than fall back to painting unfiltered inactive content.
    ///
    /// Safety: call on the owner UI thread. No callback may retain or destroy
    /// the memory DC or copy an external HWND/desktop into it.
    pub(super) unsafe fn capture(
        w: i32,
        h: i32,
        dpi: u32,
        palette: Palette,
        render: impl FnOnce(HDC) -> bool,
    ) -> Option<Self> {
        if w <= 0 || h <= 0 {
            return None;
        }
        Some(Self {
            frame: unsafe { InactiveFrame::capture(w, h, dpi, palette, render) },
            background: palette.background,
            blend_failed: Cell::new(false),
            w,
            h,
        })
    }

    fn fits(&self, rect: RECT) -> bool {
        rect.right.checked_sub(rect.left) == Some(self.w)
            && rect.bottom.checked_sub(rect.top) == Some(self.h)
    }

    /// The host opts in only for non-auth client content and full motion.
    /// High contrast, failed capture/alpha fill, and elapsed effects are static.
    pub(super) fn is_opening(&self, elapsed: Duration, enabled: bool) -> bool {
        enabled && self.frame.is_some() && !self.blend_failed.get() && elapsed < OPEN_TIME
    }

    /// Safety: as for paint(), with optional easing from a solid cover to
    /// the final, already-blurred client. It allocates no sharp buffer and
    /// does not sample existing client/window/desktop pixels.
    pub(super) unsafe fn paint_opening(
        &self,
        dst: HDC,
        rect: RECT,
        elapsed: Duration,
        enabled: bool,
    ) -> bool {
        if !self.fits(rect) {
            return false;
        }
        if let Some(frame) = self.frame.as_ref()
            && self.is_opening(elapsed, enabled)
        {
            let alpha = opening_opacity(elapsed);
            if alpha < 255 {
                let opaque = unsafe { paint_solid(dst, rect, self.background) };
                if opaque && unsafe { frame.blend_over_solid(dst, rect, alpha) } {
                    return true;
                }
                self.blend_failed.set(true);
            }
        }
        // Disabled motion or an unavailable blend presents the complete
        // shield immediately. Never animate on focus return.
        unsafe { self.paint(dst, rect) }
    }

    /// Safety: dst is an owner-thread DC in pixel client coordinates. Never
    /// stretch an old frame onto a new client size; caller can fill solid
    /// while waiting for an updated scene matching the geometry.
    pub(super) unsafe fn paint(&self, dst: HDC, rect: RECT) -> bool {
        if !self.fits(rect) {
            return false;
        }
        self.frame
            .as_ref()
            .is_some_and(|frame| unsafe { frame.paint(dst, rect) })
            || unsafe { paint_solid(dst, rect, self.background) }
    }
}

/// Safety: dst/rect are owned by the currently executing client paint.
pub(super) unsafe fn paint_solid(dst: HDC, rect: RECT, color: u32) -> bool {
    if dst.is_null() || rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }
    let brush = unsafe { CreateSolidBrush(color) };
    if brush.is_null() {
        return false;
    }
    let filled = unsafe { FillRect(dst, &rect, brush) } != 0;
    unsafe { DeleteObject(brush) };
    filled
}

/// Safety: owner and other are current HWNDs from UI-thread notifications or
/// a foreground query. Only ownership metadata is inspected.
pub(super) unsafe fn belongs_to_owner(owner: HWND, other: HWND) -> bool {
    !owner.is_null()
        && !other.is_null()
        && (owner == other || unsafe { GetAncestor(other, GA_ROOTOWNER) } == owner)
}

/// A NULL destination can be reported when Windows switches to another app.
/// Local EDITs, owned dialogs and non-activating popups are not app blur.
/// Safety: owner is the main HWND; next is WM_ACTIVATE's destination HWND.
pub(super) unsafe fn externally_inactive(owner: HWND, next: HWND) -> bool {
    if owner.is_null() || unsafe { belongs_to_owner(owner, next) } {
        return false;
    }
    if next.is_null() {
        return true;
    }
    unsafe { GetWindowLongPtrW(next, GWL_EXSTYLE) as u32 & WS_EX_NOACTIVATE == 0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::wide;
    use std::ptr::null;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_CHILD, WS_POPUP,
    };

    #[test]
    fn opening_uses_original_ease_out_150ms_and_ends_exactly() {
        assert_eq!(opening_opacity(Duration::ZERO), 0);
        assert!((170..=180).contains(&opening_opacity(OPEN_TIME / 2)));
        assert_eq!(opening_opacity(OPEN_TIME), 255);
        assert_eq!(opening_opacity(OPEN_TIME * 2), 255);
        let values: Vec<_> = (0..=150)
            .map(|ms| opening_opacity(Duration::from_millis(ms)))
            .collect();
        assert!(values.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn actual_memory_dc_opens_from_opaque_to_blurred_without_sharp_or_stale_pixels() {
        use crate::theme::color;
        use windows_sys::Win32::Graphics::Gdi::*;
        struct Surface(HDC, HBITMAP, HGDIOBJ);
        impl Drop for Surface {
            fn drop(&mut self) {
                unsafe {
                    SelectObject(self.0, self.2);
                    DeleteObject(self.1);
                    DeleteDC(self.0);
                }
            }
        }
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        let area = rect(1, 1, 241, 41);
        let middle = (120, 16);
        let pale = color(0xffffff);
        let paper = color(0x101010);
        let guard = color(0xca4288);
        let p = Palette {
            background: paper,
            ..Palette::standard(true)
        };
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: 242,
                    biHeight: -42,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null());
            let surface = Surface(dc, bitmap, SelectObject(dc, bitmap));
            assert_ne!(surface.2 as isize, -1);
            assert!(!surface.2.is_null());
            let frame = InactiveBackdrop::capture(240, 40, 96, p, |d| {
                paint_solid(d, rect(0, 0, 120, 40), 0)
                    && paint_solid(d, rect(120, 0, 240, 40), pale)
            })
            .unwrap();
            let read = || GetPixel(dc, middle.0, middle.1);
            assert!(paint_solid(dc, rect(0, 0, 242, 42), guard));
            assert!(frame.is_opening(Duration::ZERO, true));
            assert!(!frame.is_opening(Duration::ZERO, false));
            assert!(frame.paint_opening(dc, area, Duration::ZERO, true));
            assert_eq!(read(), paper);
            assert!(frame.paint_opening(dc, area, OPEN_TIME / 2, true));
            let partial = read() & 255;
            assert!(frame.paint_opening(dc, area, OPEN_TIME, true));
            let settled = read() & 255;
            assert!(!frame.is_opening(OPEN_TIME, true));
            assert!((90..150).contains(&settled));
            assert!((paper & 255) < partial && partial < settled);
            assert_eq!(GetPixel(dc, 0, 0), guard);
            assert_eq!(GetPixel(dc, 241, 41), guard);
            assert!(!frame.paint_opening(dc, rect(1, 1, 240, 41), OPEN_TIME / 2, true));
            assert_eq!(read() & 255, settled);
            assert!(frame.paint_opening(dc, area, Duration::ZERO, false));
            assert_eq!(read() & 255, settled);
            let high_contrast = Palette {
                high_contrast: true,
                ..p
            };
            let fallback = InactiveBackdrop::capture(240, 40, 96, high_contrast, |_| {
                panic!("high contrast never renders a blurred frame")
            })
            .unwrap();
            assert!(!fallback.is_opening(Duration::ZERO, true));
            assert!(fallback.paint_opening(dc, area, Duration::ZERO, true));
            assert_eq!(read(), paper);
        }
    }

    #[test]
    fn real_hwnd_ownership_separates_external_switch_from_child_dialog_and_popup() {
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        // Hidden windows only, all created by this test on its UI thread.
        let create = |style, ext, owner| {
            let h = unsafe {
                CreateWindowExW(
                    ext,
                    wide("STATIC").as_ptr(),
                    null(),
                    style,
                    0,
                    0,
                    64,
                    64,
                    owner,
                    null_mut(),
                    null_mut(),
                    null(),
                )
            };
            assert!(!h.is_null());
            Window(h)
        };
        let owner = create(WS_POPUP, 0, null_mut());
        let edit = create(WS_CHILD, 0, owner.0);
        let modal = create(WS_POPUP, 0, owner.0);
        let non_activating = create(WS_POPUP, WS_EX_NOACTIVATE, null_mut());
        let external = create(WS_POPUP, 0, null_mut());
        unsafe {
            for own in [owner.0, edit.0, modal.0] {
                assert!(belongs_to_owner(owner.0, own));
                assert!(!externally_inactive(owner.0, own));
            }
            assert!(!externally_inactive(owner.0, non_activating.0));
            assert!(externally_inactive(owner.0, external.0));
            assert!(externally_inactive(owner.0, null_mut()));
            assert!(!externally_inactive(null_mut(), external.0));
        }
    }
}
