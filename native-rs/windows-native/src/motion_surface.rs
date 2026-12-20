//! Bounded offscreen GDI surfaces. The destination receives only complete pixels.
use crate::{motion::Frame, paint::Rect};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{COLORREF, POINT, RECT},
    Graphics::Gdi::*,
};

const MAX_CLIENT_PIXELS: i64 = 16_777_216; // up to 64 MiB at 32 bits per pixel

fn valid_rect(rect: Rect) -> bool {
    rect.w > 0
        && rect.h > 0
        && rect.x.checked_add(rect.w).is_some()
        && rect.y.checked_add(rect.h).is_some()
}

pub(crate) struct Surface {
    pub(crate) dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}
impl Surface {
    /// A client-coordinate DC backed by just `extent`. Callers must paint
    /// every source pixel before publishing it, or fill the unused area.
    pub(crate) unsafe fn new(target: HDC, extent: Rect) -> Option<Self> {
        if target.is_null()
            || !valid_rect(extent)
            || i64::from(extent.w) * i64::from(extent.h) > MAX_CLIENT_PIXELS
        {
            return None;
        }
        let (x, y) = (extent.x.checked_neg()?, extent.y.checked_neg()?);
        unsafe {
            let dc = CreateCompatibleDC(target);
            if dc.is_null() {
                return None;
            }
            let bitmap = CreateCompatibleBitmap(target, extent.w, extent.h);
            if bitmap.is_null() {
                DeleteDC(dc);
                return None;
            }
            let previous = SelectObject(dc, bitmap);
            if previous.is_null() || previous as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            let stage = Self {
                dc,
                bitmap,
                previous,
            };
            (SetViewportOrgEx(dc, x, y, null_mut()) != 0).then_some(stage)
        }
    }

    /// Transfer only completed pixels, respecting the destination's own
    /// clip (BeginPaint's dirty region and any child exclusions).
    pub(crate) unsafe fn copy_to(&self, target: HDC, r: Rect) -> bool {
        unsafe { BitBlt(target, r.x, r.y, r.w, r.h, self.dc, r.x, r.y, SRCCOPY) != 0 }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

pub(crate) unsafe fn fill(target: HDC, rect: Rect, color: COLORREF) -> bool {
    unsafe {
        let brush = CreateSolidBrush(color);
        if brush.is_null() {
            return false;
        }
        let painted = FillRect(target, &rect.win(), brush) != 0;
        DeleteObject(brush);
        painted
    }
}

pub(crate) unsafe fn blend(
    target: HDC,
    dest: Rect,
    source: &Surface,
    region: Rect,
    alpha: u8,
) -> bool {
    let operation = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: alpha,
        AlphaFormat: 0,
    };
    unsafe {
        GdiAlphaBlend(
            target, dest.x, dest.y, dest.w, dest.h, source.dc, region.x, region.y, region.w,
            region.h, operation,
        ) != 0
    }
}

/// Intersect the current DC clip with a bounded, vertically sorted set of
/// non-overlapping physical-pixel bands expressed in client coordinates.
/// One immutable GDI region, no per-row handles and no bitmap alpha writes.
pub(crate) unsafe fn intersect_pixel_bands(
    target: HDC,
    bands: impl Iterator<Item = Rect>,
) -> Option<bool> {
    // Native Settings rounds at most 64 pixels per corner. One full middle
    // band and one scanline for each opaque row at the top and bottom.
    const MAX_BANDS: usize = 129;
    #[repr(C)]
    struct Data {
        header: RGNDATAHEADER,
        rects: [RECT; MAX_BANDS],
    }
    let mut data = Data {
        header: RGNDATAHEADER::default(),
        rects: [RECT::default(); MAX_BANDS],
    };
    let mut origin = [POINT { x: 0, y: 0 }, POINT { x: 1, y: 1 }];
    // ExtSelectClipRgn consumes device pixels; support the ordinary client
    // origin or a translated backing DC, not an arbitrary scaled context.
    if unsafe { LPtoDP(target, origin.as_mut_ptr(), 2) } == 0
        || origin[1].x.checked_sub(origin[0].x) != Some(1)
        || origin[1].y.checked_sub(origin[0].y) != Some(1)
    {
        return None;
    }
    let mut len = 0usize;
    let mut bounds = RECT::default();
    for band in bands.filter(|r| r.w > 0 && r.h > 0) {
        let left = band.x.checked_add(origin[0].x)?;
        let top = band.y.checked_add(origin[0].y)?;
        let right = left.checked_add(band.w)?;
        let bottom = top.checked_add(band.h)?;
        let r = RECT {
            left,
            top,
            right,
            bottom,
        };
        if len == 0 {
            bounds = r;
        } else {
            bounds.left = bounds.left.min(left);
            bounds.right = bounds.right.max(right);
            bounds.bottom = bounds.bottom.max(bottom);
            let prev = &mut data.rects[len - 1];
            if prev.left == left && prev.right == right && prev.bottom == top {
                prev.bottom = bottom;
                continue;
            }
        }
        *data.rects.get_mut(len)? = r;
        len += 1;
    }
    if len == 0 {
        return Some(false);
    }
    let entries = (len * size_of::<RECT>()) as u32;
    data.header = RGNDATAHEADER {
        dwSize: size_of::<RGNDATAHEADER>() as u32,
        iType: RDH_RECTANGLES,
        nCount: len as u32,
        nRgnSize: entries,
        rcBound: bounds,
    };
    unsafe {
        let region = ExtCreateRegion(
            null(),
            data.header.dwSize + entries,
            (&data as *const Data).cast(),
        );
        if region.is_null() {
            return None;
        }
        let result = ExtSelectClipRgn(target, region, RGN_AND);
        DeleteObject(region);
        (result != RGN_ERROR).then_some(result > NULLREGION as i32)
    }
}

/// Draw the complete client rectangle through a private backing buffer and
/// publish it by one clipped SRCCOPY afterwards. On invalid extent, capture
/// failure, or unsupported GDI, return false for one ordinary static draw.
/// No background erase or alternate frame is written to the paint DC.
///
/// # Safety
/// `target` must be valid on this UI thread. `render` must synchronously
/// paint the entire requested rectangle using client-space coordinates and
/// must not retain the borrowed DC. On false its partial work is discarded.
pub unsafe fn buffered_frame(target: HDC, client: Rect, render: impl FnOnce(HDC) -> bool) -> bool {
    unsafe {
        let Some(stage) = Surface::new(target, client) else {
            return false;
        };
        if !render(stage.dc) {
            return false;
        }
        stage.copy_to(target, client)
    }
}

/// One window-owned scratch bitmap for a burst of active paints. Caches
/// allocation, never pixels: each call paints and commits a complete new
/// frame. A static frame, output change or failure drops the backing store.
#[derive(Default)]
pub(crate) struct MotionBackBuffer {
    stage: Option<(Rect, usize, Surface)>,
}

impl MotionBackBuffer {
    pub(crate) fn clear(&mut self) {
        self.stage = None;
    }

    /// # Safety
    /// Same contract as `buffered_frame`. `output` identifies the current
    /// display; the owner clears the cache when its display mode changes.
    pub(crate) unsafe fn paint(
        &mut self,
        target: HDC,
        client: Rect,
        output: usize,
        moving: bool,
        render: impl FnOnce(HDC) -> bool,
    ) -> bool {
        unsafe {
            if !moving {
                let old = self.stage.take();
                if let Some((extent, monitor, stage)) = old
                    && extent == client
                    && monitor == output
                {
                    return Self::draw(&stage, target, client, render);
                }
                return buffered_frame(target, client, render);
            }
            if self
                .stage
                .as_ref()
                .is_none_or(|(extent, monitor, _)| *extent != client || *monitor != output)
            {
                self.clear(); // Never retain two window-sized buffers.
                self.stage = Surface::new(target, client).map(|s| (client, output, s));
            }
            let good = self
                .stage
                .as_ref()
                .is_some_and(|(_, _, stage)| Self::draw(stage, target, client, render));
            if !good {
                self.clear();
            }
            good
        }
    }

    unsafe fn draw(
        stage: &Surface,
        target: HDC,
        client: Rect,
        render: impl FnOnce(HDC) -> bool,
    ) -> bool {
        unsafe {
            let saved = SaveDC(stage.dc);
            if saved == 0 {
                return false;
            }
            let complete = render(stage.dc);
            // Isolate a frame's mutable GDI state (including font and clip)
            // before publishing or reusing the DC for the next pane.
            RestoreDC(stage.dc, saved) != 0 && complete && stage.copy_to(target, client)
        }
    }
}

pub fn shift(frame: Frame, dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    (
        (frame.offset_x * scale).round() as i32,
        (frame.offset_y * scale).round() as i32,
    )
}

fn encloses(client: Rect, body: Rect) -> bool {
    valid_rect(client)
        && valid_rect(body)
        && body.x >= client.x
        && body.y >= client.y
        && body.x + body.w <= client.x + client.w
        && body.y + body.h <= client.y + client.h
}

/// Drive's true route mount: only the supplied outlet rectangle moves, and
/// all chrome is copied as-is from the same captured frame. Failure must not
/// expose an intermediate clear or a half-updated client.
///
/// # Safety
/// Same requirements as `buffered_frame`.
pub unsafe fn composite_enter(
    target: HDC,
    client: Rect,
    body: Rect,
    dpi: u32,
    frame: Frame,
    background: COLORREF,
    render: impl FnOnce(HDC) -> bool,
) -> bool {
    if !encloses(client, body)
        || !frame.opacity.is_finite()
        || !frame.offset_x.is_finite()
        || !frame.offset_y.is_finite()
    {
        return false;
    }
    let alpha = (frame.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (dx, dy) = shift(frame, dpi);
    if alpha == 255 && dx == 0 && dy == 0 {
        return unsafe { buffered_frame(target, client, render) };
    }
    let (Some(x), Some(y)) = (body.x.checked_add(dx), body.y.checked_add(dy)) else {
        return false;
    };
    let dest = Rect::new(x, y, body.w, body.h);
    if !valid_rect(dest) {
        return false;
    }

    unsafe {
        let Some(source) = Surface::new(target, client) else {
            return false;
        };
        if !render(source.dc) {
            return false;
        }
        buffered_frame(target, client, |stage| {
            if !source.copy_to(stage, client) {
                return false;
            }
            let saved = SaveDC(stage);
            if saved == 0 {
                return false;
            }
            let b = body.win();
            let ok = IntersectClipRect(stage, b.left, b.top, b.right, b.bottom) > NULLREGION as i32
                && fill(stage, body, background)
                && (alpha == 0 || blend(stage, dest, &source, body, alpha));
            // Restore the memory DC's full clip before the final SRCCOPY.
            RestoreDC(stage, saved) != 0 && ok
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const OLD: COLORREF = 0x3320b0;
    pub(crate) const CHROME: COLORREF = 0x40a570;
    pub(crate) const BODY: COLORREF = 0xe06030;
    pub(crate) const BACK: COLORREF = 0x101820;

    /// Memory-only 32-bit target, no HWND, desktop, display driver, or user.
    pub(crate) struct Pixels {
        pub(crate) dc: HDC,
        bitmap: HBITMAP,
        previous: HGDIOBJ,
    }
    impl Pixels {
        pub(crate) fn new(w: i32, h: i32) -> Self {
            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..BITMAPINFOHEADER::default()
            };
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                assert!(!dc.is_null());
                let mut bits = null_mut();
                let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
                assert!(!bitmap.is_null());
                let previous = SelectObject(dc, bitmap);
                assert!(!previous.is_null() && previous as isize != -1);
                assert!(fill(dc, Rect::new(0, 0, w, h), OLD));
                Self {
                    dc,
                    bitmap,
                    previous,
                }
            }
        }
        pub(crate) fn pixel(&self, x: i32, y: i32) -> COLORREF {
            unsafe { GetPixel(self.dc, x, y) }
        }
    }
    impl Drop for Pixels {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.previous);
                DeleteObject(self.bitmap);
                DeleteDC(self.dc);
            }
        }
    }

    #[test]
    fn outer_target_stays_unchanged_during_capture_and_on_failure() {
        let target = Pixels::new(12, 12);
        let area = Rect::new(2, 3, 6, 5);
        unsafe {
            assert!(!buffered_frame(target.dc, area, |dc| {
                assert!(fill(dc, area, BODY));
                assert_eq!(target.pixel(4, 5), OLD);
                false
            }));
            assert_eq!(target.pixel(4, 5), OLD);
            assert!(buffered_frame(target.dc, area, |dc| {
                assert!(fill(dc, area, CHROME));
                assert_eq!(target.pixel(4, 5), OLD);
                true
            }));
            assert_eq!(target.pixel(4, 5), CHROME);
            assert_eq!(target.pixel(1, 3), OLD);
            assert_eq!(target.pixel(8, 7), OLD);
            assert!(!buffered_frame(
                target.dc,
                Rect::new(0, 0, 1 << 26, 2),
                |_| { panic!("over-budget capture must not run") }
            ));
        }
    }

    #[test]
    fn motion_back_buffer_reuses_only_matching_geometry_until_settled() {
        let target = Pixels::new(16, 12);
        let extent = Rect::new(1, 2, 12, 8);
        let mut cache = MotionBackBuffer::default();
        unsafe {
            assert!(cache.paint(target.dc, extent, 1, true, |dc| {
                let ok = fill(dc, extent, BODY);
                // The next frame must not inherit even an accidental clip.
                IntersectClipRect(dc, 2, 3, 3, 4);
                ok
            }));
            let matching = cache.stage.as_ref().unwrap().2.dc;
            assert_eq!(target.pixel(10, 8), BODY);
            assert!(cache.paint(target.dc, extent, 1, true, |dc| {
                assert_eq!(dc, matching);
                assert_eq!(target.pixel(10, 8), BODY);
                fill(dc, extent, CHROME)
            }));
            assert_eq!(target.pixel(10, 8), CHROME);
            assert!(!cache.paint(target.dc, extent, 2, true, |dc| {
                assert!(fill(dc, extent, BACK));
                false
            }));
            assert!(cache.stage.is_none());
            assert_eq!(target.pixel(10, 8), CHROME);
            let smaller = Rect::new(2, 3, 5, 5);
            assert!(cache.paint(target.dc, smaller, 2, true, |dc| fill(dc, smaller, BODY)));
            assert_eq!(cache.stage.as_ref().unwrap().0, smaller);
            assert!(cache.paint(target.dc, smaller, 2, false, |dc| fill(dc, smaller, BACK)));
            assert!(cache.stage.is_none());
            assert_eq!(target.pixel(3, 5), BACK);
            assert_eq!(target.pixel(10, 8), CHROME);
            assert_eq!(target.pixel(0, 0), OLD);
        }
    }

    #[test]
    fn drive_publishes_final_body_and_static_chrome_only_after_success() {
        let target = Pixels::new(18, 18);
        let client = Rect::new(0, 0, 18, 18);
        let body = Rect::new(5, 4, 10, 10);
        let frame = Frame {
            offset_y: 2.0,
            ..Frame::SHOWN
        };
        unsafe {
            assert!(!composite_enter(
                target.dc,
                client,
                body,
                96,
                frame,
                BACK,
                |dc| {
                    assert!(fill(dc, client, CHROME));
                    assert_eq!(target.pixel(0, 0), OLD);
                    false
                }
            ));
            assert_eq!(target.pixel(0, 0), OLD);
            assert_eq!(target.pixel(5, 4), OLD);
            assert!(composite_enter(
                target.dc,
                client,
                body,
                96,
                frame,
                BACK,
                |dc| {
                    assert!(fill(dc, client, CHROME));
                    assert!(fill(dc, body, BODY));
                    assert_eq!(target.pixel(0, 0), OLD);
                    assert_eq!(target.pixel(9, 9), OLD);
                    true
                }
            ));
            assert_eq!(target.pixel(2, 2), CHROME);
            assert_eq!(target.pixel(2, 9), CHROME);
            assert_eq!(target.pixel(5, 4), BACK);
            assert_eq!(target.pixel(5, 6), BODY);
            assert_eq!(target.pixel(5, 14), CHROME);
        }
    }
}
