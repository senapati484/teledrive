//! Native physical-pixel coverage. Only small vector masks/corners are
//! oversampled; the window, text layout, and thumbnails are never upscaled.
use std::{cell::RefCell, collections::VecDeque, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{COLORREF, POINT, RECT},
    Graphics::Gdi::*,
};

pub const SAMPLE: i32 = 4;
const MAX_SIDE: i32 = 384;
const CACHE: usize = 160;
thread_local! {
    static ICONS: RefCell<VecDeque<(u64, Vec<u8>)>> = const { RefCell::new(VecDeque::new()) };
    static CORNERS: RefCell<VecDeque<(i32, Vec<u8>)>> = const { RefCell::new(VecDeque::new()) };
}

struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    pixels: *mut u8,
    len: usize,
}
impl Dib {
    unsafe fn new(target: HDC, w: i32, h: i32) -> Option<Self> {
        if w <= 0 || h <= 0 || w > MAX_SIDE || h > MAX_SIDE {
            return None;
        }
        let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
        let dc = unsafe { CreateCompatibleDC(target) };
        if dc.is_null() {
            return None;
        }
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = null_mut();
        let bitmap =
            unsafe { CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0) };
        if bitmap.is_null() || pixels.is_null() {
            if !bitmap.is_null() {
                unsafe { DeleteObject(bitmap) };
            }
            unsafe { DeleteDC(dc) };
            return None;
        }
        let old = unsafe { SelectObject(dc, bitmap) };
        if old.is_null() || old as isize == -1 {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            old,
            pixels: pixels.cast(),
            len,
        })
    }
    unsafe fn bytes(&mut self) -> &mut [u8] {
        unsafe { std::slice::from_raw_parts_mut(self.pixels, self.len) }
    }
}
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

fn multiply(c: u8, a: u8) -> u8 {
    ((u16::from(c) * u16::from(a) + 127) / 255) as u8
}
fn mix_mask(pixels: &[u8], w: i32, h: i32) -> Vec<u8> {
    let n = SAMPLE as usize;
    let w = w as usize;
    let h = h as usize;
    let stride = w * n * 4;
    let total = (n * n) as u32;
    let mut output = vec![0; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut accum = 0u32;
            for sy in 0..n {
                for sx in 0..n {
                    accum += u32::from(pixels[(y * n + sy) * stride + (x * n + sx) * 4]);
                }
            }
            output[y * w + x] = ((accum + total / 2) / total) as u8;
        }
    }
    output
}

fn intersect(a: RECT, b: RECT) -> Option<RECT> {
    let r = RECT {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    };
    (r.left < r.right && r.top < r.bottom).then_some(r)
}

/// GDI's clip box is logical, including a backing buffer's viewport origin.
/// Complex clip holes remain enforced by GDI. On common memory DCs also
/// clamp explicitly to the selected bitmap (no assumption that its (0,0)
/// is logical client (0,0), or that it covers the entire client).
unsafe fn drawable_clip(target: HDC) -> Result<Option<RECT>, ()> {
    let mut rect = RECT::default();
    match unsafe { GetClipBox(target, &mut rect) } {
        RGN_ERROR => return Err(()),
        n if n == NULLREGION as i32 => return Ok(None),
        _ => {}
    }
    if unsafe {
        GetObjectType(target) == OBJ_MEMDC as u32
            && GetGraphicsMode(target) == GM_COMPATIBLE
            && GetMapMode(target) == MM_TEXT
    } {
        let mut bitmap = BITMAP::default();
        let object = unsafe { GetCurrentObject(target, OBJ_BITMAP as u32) };
        let size = size_of::<BITMAP>() as i32;
        if !object.is_null()
            && unsafe { GetObjectW(object, size, (&mut bitmap as *mut BITMAP).cast()) } == size
        {
            let mut bounds = [
                POINT { x: 0, y: 0 },
                POINT {
                    x: bitmap.bmWidth,
                    y: bitmap.bmHeight.saturating_abs(),
                },
            ];
            if unsafe { DPtoLP(target, bounds.as_mut_ptr(), 2) } != 0 {
                return Ok(intersect(
                    rect,
                    RECT {
                        left: bounds[0].x,
                        top: bounds[0].y,
                        right: bounds[1].x,
                        bottom: bounds[1].y,
                    },
                ));
            }
        }
    }
    Ok((rect.left < rect.right && rect.top < rect.bottom).then_some(rect))
}

unsafe fn blend(
    target: HDC,
    clip: RECT,
    tile: RECT,
    color: COLORREF,
    sample: impl Fn(usize, usize) -> u8,
) -> bool {
    let Some(crop) = intersect(tile, clip) else {
        return true; // wholly outside this dirty backing bitmap
    };
    let (w, h) = (crop.right - crop.left, crop.bottom - crop.top);
    let (sx, sy) = (
        (crop.left - tile.left) as usize,
        (crop.top - tile.top) as usize,
    );
    let Some(mut out) = (unsafe { Dib::new(target, w, h) }) else {
        return false;
    };
    let [r, g, b, _] = color.to_le_bytes();
    // Both destination and source extent shrink by the same pixel amounts.
    // The bitmap stores the original mask samples, not a scaled sub-image.
    for (v, row) in unsafe { out.bytes() }
        .chunks_exact_mut(w as usize * 4)
        .enumerate()
    {
        for (u, pixel) in row.chunks_exact_mut(4).enumerate() {
            let a = sample(sx + u, sy + v);
            pixel.copy_from_slice(&[multiply(b, a), multiply(g, a), multiply(r, a), a]);
        }
    }
    let mode = BLENDFUNCTION {
        BlendOp: AC_SRC_OVER as u8,
        BlendFlags: 0,
        SourceConstantAlpha: 255,
        AlphaFormat: AC_SRC_ALPHA as u8,
    };
    unsafe { GdiAlphaBlend(target, crop.left, crop.top, w, h, out.dc, 0, 0, w, h, mode) != 0 }
}

/// Rasterize an icon with exact subpixel position into a small coverage cache.
/// The callback is raw GDI in 4x device coordinates and paints solid white.
pub unsafe fn icon_mask(
    target: HDC,
    key: u64,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    color: COLORREF,
    draw: impl FnOnce(HDC),
) -> bool {
    if w <= 0 || h <= 0 || w > MAX_SIDE / SAMPLE || h > MAX_SIDE / SAMPLE {
        return false;
    }
    let (Some(right), Some(bottom)) = (x.checked_add(w), y.checked_add(h)) else {
        return false;
    };
    let tile = RECT {
        left: x,
        top: y,
        right,
        bottom,
    };
    let clip = match unsafe { drawable_clip(target) } {
        Ok(Some(clip)) if intersect(tile, clip).is_some() => clip,
        Ok(_) => return true,
        Err(()) => return false,
    };
    let paint =
        |mask: &[u8]| unsafe { blend(target, clip, tile, color, |x, y| mask[y * w as usize + x]) };
    ICONS.with(|cells| {
        let Ok(mut entries) = cells.try_borrow_mut() else {
            return false;
        };
        if let Some(i) = entries.iter().position(|(k, _)| *k == key) {
            if let Some((k, mask)) = entries.remove(i) {
                let ok = paint(&mask);
                entries.push_back((k, mask));
                return ok;
            }
        }
        let Some(mut source) = (unsafe { Dib::new(target, w * SAMPLE, h * SAMPLE) }) else {
            return false;
        };
        unsafe { source.bytes() }.fill(0);
        draw(source.dc);
        if unsafe { GdiFlush() } == 0 {
            return false;
        }
        let mask = mix_mask(unsafe { source.bytes() }, w, h);
        if !mask.iter().any(|p| *p != 0) {
            return false;
        }
        let ok = paint(&mask);
        if ok {
            if entries.len() >= CACHE {
                entries.pop_front();
            }
            entries.push_back((key, mask));
        }
        ok
    })
}
fn corner(radius: i32) -> Vec<u8> {
    let mut a = Vec::with_capacity((radius * radius) as usize);
    let steps = SAMPLE * SAMPLE;
    let doubled = SAMPLE * 2;
    let limit = radius * doubled;
    for y in 0..radius {
        for x in 0..radius {
            let mut covered = 0;
            for dy in 0..SAMPLE {
                for dx in 0..SAMPLE {
                    let i = limit - (x * doubled + dx * 2 + 1);
                    let j = limit - (y * doubled + dy * 2 + 1);
                    covered += i32::from(i * i + j * j <= limit * limit);
                }
            }
            a.push(((covered * 255 + steps / 2) / steps) as u8);
        }
    }
    a
}
unsafe fn fill(target: HDC, r: RECT, c: COLORREF) -> bool {
    if r.left >= r.right || r.top >= r.bottom {
        return true;
    }
    let h = unsafe { CreateSolidBrush(c) };
    if h.is_null() {
        return false;
    }
    let ok = unsafe { FillRect(target, &r, h) != 0 };
    unsafe { DeleteObject(h) };
    ok
}
unsafe fn rounded_fill(target: HDC, clip: RECT, r: RECT, radius: i32, c: COLORREF) -> bool {
    let Some(visible) = intersect(r, clip) else {
        return true;
    };
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    if w <= 0 || h <= 0 {
        return true;
    }
    let a = radius.min(w / 2).min(h / 2).clamp(0, 64);
    if a <= 1 {
        return unsafe { fill(target, visible, c) };
    }
    let strips = [
        RECT {
            left: r.left + a,
            top: r.top,
            right: r.right - a,
            bottom: r.bottom,
        },
        RECT {
            left: r.left,
            top: r.top + a,
            right: r.left + a,
            bottom: r.bottom - a,
        },
        RECT {
            left: r.right - a,
            top: r.top + a,
            right: r.right,
            bottom: r.bottom - a,
        },
    ];
    if !strips
        .into_iter()
        .filter_map(|strip| intersect(strip, visible))
        .all(|strip| unsafe { fill(target, strip, c) })
    {
        return false;
    }
    CORNERS.with(|entries| {
        let Ok(mut entries) = entries.try_borrow_mut() else {
            return false;
        };
        if !entries.iter().any(|(r, _)| *r == a) {
            if entries.len() >= 24 {
                entries.pop_front();
            }
            entries.push_back((a, corner(a)));
        }
        let mask = &entries
            .iter()
            .find(|(r, _)| *r == a)
            .expect("existing corner")
            .1;
        let n = a as usize;
        [(false, false), (true, false), (false, true), (true, true)]
            .into_iter()
            .all(|(flip_x, flip_y)| {
                let x = if flip_x { r.right - a } else { r.left };
                let y = if flip_y { r.bottom - a } else { r.top };
                let tile = RECT {
                    left: x,
                    top: y,
                    right: x + a,
                    bottom: y + a,
                };
                unsafe {
                    blend(target, visible, tile, c, |u, v| {
                        let sx = if flip_x { n - 1 - u } else { u };
                        let sy = if flip_y { n - 1 - v } else { v };
                        mask[sy * n + sx]
                    })
                }
            })
    })
}

/// Native round rectangle with optional 1-physical-pixel stroke. Keep the
/// old GDI primitive as fallback if an exceptional device cannot allocate DIBs.
pub unsafe fn rounded_box(
    target: HDC,
    r: RECT,
    radius_px: i32,
    c: COLORREF,
    stroke: Option<COLORREF>,
) -> bool {
    let clip = match unsafe { drawable_clip(target) } {
        Ok(Some(clip)) => clip,
        Ok(None) => return true,
        Err(()) => return false,
    };
    match stroke {
        None => unsafe { rounded_fill(target, clip, r, radius_px, c) },
        Some(stroke) => unsafe {
            rounded_fill(target, clip, r, radius_px, stroke)
                && rounded_fill(
                    target,
                    clip,
                    RECT {
                        left: r.left + 1,
                        top: r.top + 1,
                        right: r.right - 1,
                        bottom: r.bottom - 1,
                    },
                    radius_px.saturating_sub(1),
                    c,
                )
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn masks_only_blend_edge_coverage_and_keep_opaque_centers() {
        let alpha = corner(10);
        assert_eq!(alpha[0], 0);
        assert_eq!(alpha[99], 255);
        assert!(alpha.iter().any(|a| *a > 0 && *a < 255));
        assert_eq!(multiply(180, 128), 90);
    }
    #[test]
    fn native_icon_rounding_produces_real_color_gradations_at_both_scales() {
        unsafe {
            let Some(mut canvas) = Dib::new(null_mut(), 164, 112) else {
                panic!("DIB")
            };
            for (index, radius) in [12, 18].into_iter().enumerate() {
                let x = (index as i32) * 76 + 3;
                let r = RECT {
                    left: x,
                    top: 2,
                    right: x + 70,
                    bottom: 80,
                };
                assert!(rounded_box(canvas.dc, r, radius, 0x00ffffff, None));
            }
            GdiFlush();
            let data = canvas.bytes();
            for x in [3usize, 79] {
                let edge = (2..24)
                    .flat_map(|y| (x..x + 24).map(move |x| (y * 164 + x) * 4))
                    .filter(|i| data[*i] > 0 && data[*i] < 255)
                    .count();
                assert!(edge > 4);
            }
        }
    }
    #[test]
    fn translated_settings_corner_paints_match_full_mask_pixel_for_pixel() {
        use crate::{
            motion_surface::{
                buffered_frame,
                tests::{OLD, Pixels},
            },
            paint::Rect,
        };
        let client = Rect::new(0, 0, 134, 116);
        let shape = Rect::new(12, 10, 106, 92).win();
        for (radius, body, stroke) in [(20, 0x00ffffff, 0x00e1e1e1), (30, 0x000a0a0a, 0x00232323)] {
            let full = Pixels::new(client.w, client.h);
            unsafe {
                assert!(rounded_box(full.dc, shape, radius, body, Some(stroke)));
            }
            let (w, h) = (radius + 4, radius + 3);
            for x in [shape.left + radius / 4, shape.right - radius / 4 - w] {
                for y in [shape.top + radius / 4, shape.bottom - radius / 4 - h] {
                    let dirty = Rect::new(x, y, w, h);
                    let hole = Rect::new(x + w / 2, y + h / 2, 2, 3);
                    let partial = Pixels::new(client.w, client.h);
                    unsafe {
                        assert!(buffered_frame(partial.dc, dirty, |dc| {
                            assert!(fill(dc, dirty.win(), OLD));
                            let clip = drawable_clip(dc).unwrap().unwrap();
                            assert_eq!(
                                (clip.left, clip.top, clip.right, clip.bottom),
                                (dirty.x, dirty.y, dirty.x + dirty.w, dirty.y + dirty.h)
                            );
                            let state = SaveDC(dc);
                            assert_ne!(state, 0);
                            assert!(
                                ExcludeClipRect(
                                    dc,
                                    hole.x,
                                    hole.y,
                                    hole.x + hole.w,
                                    hole.y + hole.h
                                ) > 1
                            );
                            let painted = rounded_box(dc, shape, radius, body, Some(stroke));
                            assert_ne!(RestoreDC(dc, state), 0);
                            painted
                        }));
                    }
                    // The published area contains genuinely partial edge pixels,
                    // not just a filled rectangle, and all other pixels are intact.
                    let mut edge_count = 0;
                    for yy in 0..client.h {
                        for xx in 0..client.w {
                            let expected = if dirty.contains(xx, yy) && !hole.contains(xx, yy) {
                                let uncut = full.pixel(xx, yy);
                                edge_count +=
                                    usize::from(uncut != OLD && uncut != body && uncut != stroke);
                                uncut
                            } else {
                                OLD
                            };
                            assert_eq!(
                                partial.pixel(xx, yy),
                                expected,
                                "radius={radius}, dirty=({x},{y}), pixel=({xx},{yy})"
                            );
                        }
                    }
                    assert!(edge_count > 3);
                }
            }
        }
    }

    #[test]
    fn clipped_icon_uses_unscaled_mask_coordinates_and_skips_disjoint_paint() {
        use crate::{
            motion_surface::{
                buffered_frame,
                tests::{OLD, Pixels},
            },
            paint::Rect,
        };
        let (x, y, w, h) = (29, 17, 25, 23);
        let dirty = Rect::new(x + 7, y + 4, 11, 15);
        let (key, tint) = (u64::MAX - 42, 0x0048a2c7);
        let reference = Pixels::new(70, 56);
        let output = Pixels::new(70, 56);
        unsafe {
            assert!(icon_mask(reference.dc, key, x, y, w, h, tint, |mono| {
                assert!(fill(mono, Rect::new(23, 18, 53, 9).win(), 0x00ffffff));
                assert!(fill(mono, Rect::new(37, 28, 8, 61).win(), 0x00ffffff));
            }));
            assert!(buffered_frame(output.dc, dirty, |dc| {
                assert!(fill(dc, dirty.win(), OLD));
                assert!(icon_mask(dc, key, x, y, w, h, tint, |_| {
                    panic!("reuse the complete mask, with its original coordinates")
                }));
                icon_mask(dc, key - 1, x + 30, y, w, h, tint, |_| {
                    panic!("fully disjoint uncached mask must not be rasterized")
                })
            }));
        }
        assert_ne!(output.pixel(x + 9, y + 7), OLD);
        for yy in y..(y + h) {
            for xx in x..(x + w) {
                let expected = if dirty.contains(xx, yy) {
                    reference.pixel(xx, yy)
                } else {
                    OLD
                };
                assert_eq!(output.pixel(xx, yy), expected, "pixel=({xx},{yy})");
            }
        }
    }

    #[test]
    fn text_has_no_rgb_subpixel_fringes_on_native_physical_surfaces() {
        for dpi in [96, 144] {
            unsafe {
                let mut image = Dib::new(null_mut(), 160, 56).expect("font test DIB");
                image.bytes().fill(0);
                let font = crate::paint::font(dpi, 20, 600);
                assert!(!font.is_null());
                let old = SelectObject(image.dc, font);
                let chars: Vec<u16> = "Ваш диск пуст".encode_utf16().collect();
                SetBkMode(image.dc, TRANSPARENT as i32);
                SetTextColor(image.dc, 0x00ffffff);
                let mut rect = RECT {
                    left: 4,
                    top: 3,
                    right: 159,
                    bottom: 55,
                };
                assert_ne!(
                    DrawTextW(
                        image.dc,
                        chars.as_ptr(),
                        chars.len() as i32,
                        &mut rect,
                        DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS
                    ),
                    0
                );
                GdiFlush();
                let pixels = image.bytes();
                assert!(pixels.chunks_exact(4).any(|p| p[0] > 0));
                assert!(pixels.chunks_exact(4).all(|p| p[0] == p[1] && p[1] == p[2]));
                SelectObject(image.dc, old);
                DeleteObject(font);
            }
        }
    }
}
