//! Native physical-pixel coverage. Only small vector masks/corners are
//! oversampled; the window, text layout, and thumbnails are never upscaled.
use std::{
    cell::RefCell,
    collections::{HashMap, VecDeque},
    hash::Hash,
    ptr::null_mut,
};
use windows_sys::Win32::{
    Foundation::{COLORREF, POINT, RECT},
    Graphics::Gdi::*,
};

pub const SAMPLE: i32 = 4;
const MAX_SIDE: i32 = 384;
const MASK_CACHE_COUNT: usize = 160;
// Bounds retained source bitmaps (and their associated GDI memory DCs) on
// every UI thread. Raster hits never allocate, recolor, or write these pixels.
const RASTER_CACHE_COUNT: usize = 256;
const RASTER_CACHE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct IconKey {
    mask: u64,
    w: i32,
    h: i32,
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Geometry {
    Icon(IconKey),
    Corner { radius: i32, orientation: u8 },
    Shadow { w: i32, radius: i32, spread: i32, end: i8 },
}
impl Geometry {
    fn dimensions(self) -> (i32, i32) {
        match self {
            Self::Icon(icon) => (icon.w, icon.h),
            Self::Corner { radius, .. } => (radius, radius),
            Self::Shadow { w, radius, spread, .. } => (w, 2 * (radius + spread)),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct RasterKey {
    geometry: Geometry,
    rgb: COLORREF,
}
impl RasterKey {
    fn new(geometry: Geometry, color: COLORREF) -> Self {
        Self {
            geometry,
            rgb: color & 0x00ff_ffff,
        }
    }
}

struct Entry<V> {
    value: V,
    bytes: usize,
    last_use: u64,
}
struct Lru<K, V> {
    map: HashMap<K, Entry<V>>,
    clock: u64,
    bytes: usize,
}
impl<K: Copy + Eq + Hash, V> Lru<K, V> {
    fn new() -> Self {
        Self {
            map: HashMap::new(),
            clock: 0,
            bytes: 0,
        }
    }
    fn stamp(&mut self) -> u64 {
        if self.clock == u64::MAX {
            // Serialize by existing order on counter wrap (not merely
            // remove a possibly recent tile due to a numeric discontinuity).
            let mut entries = self.map.values_mut().collect::<Vec<_>>();
            entries.sort_unstable_by_key(|entry| entry.last_use);
            for (index, entry) in entries.into_iter().enumerate() {
                entry.last_use = index as u64;
            }
            self.clock = self.map.len() as u64;
        }
        self.clock += 1;
        self.clock
    }
    fn get(&mut self, key: K) -> Option<&V> {
        let stamp = self.stamp();
        let entry = self.map.get_mut(&key)?;
        entry.last_use = stamp;
        Some(&entry.value)
    }
    fn remove(&mut self, key: K) {
        if let Some(entry) = self.map.remove(&key) {
            self.bytes -= entry.bytes;
        }
    }
    fn insert(&mut self, key: K, value: V, bytes: usize) {
        if bytes > RASTER_CACHE_BYTES {
            return;
        }
        self.remove(key);
        while self.map.len() >= RASTER_CACHE_COUNT || self.bytes > RASTER_CACHE_BYTES - bytes {
            let Some(oldest) = self
                .map
                .iter()
                .min_by_key(|(_, entry)| entry.last_use)
                .map(|(&k, _)| k)
            else {
                break;
            };
            self.remove(oldest);
        }
        let last_use = self.stamp();
        self.map.insert(
            key,
            Entry {
                value,
                bytes,
                last_use,
            },
        );
        self.bytes += bytes;
    }
}
thread_local! {
    static ICONS: RefCell<VecDeque<(IconKey, Vec<u8>)>> = const { RefCell::new(VecDeque::new()) };
    static CORNERS: RefCell<VecDeque<(i32, Vec<u8>)>> = const { RefCell::new(VecDeque::new()) };
    static RASTERS: RefCell<Lru<RasterKey, Dib>> = RefCell::new(Lru::new());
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

#[derive(Clone, Copy)]
struct Crop {
    dst: RECT,
    sx: i32,
    sy: i32,
}
impl Crop {
    fn new(tile: RECT, clip: RECT) -> Option<Self> {
        let dst = intersect(tile, clip)?;
        Some(Self {
            dst,
            sx: dst.left - tile.left,
            sy: dst.top - tile.top,
        })
    }
    fn size(self) -> (i32, i32) {
        (
            self.dst.right - self.dst.left,
            self.dst.bottom - self.dst.top,
        )
    }
    unsafe fn paint(self, target: HDC, source: &Dib, sx: i32, sy: i32) -> bool {
        let (w, h) = self.size();
        let mode = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        // Rectangle clipping bounds work, but complex holes remain enforced
        // by the target DC. Equal source/destination extents never resample.
        unsafe {
            GdiAlphaBlend(
                target,
                self.dst.left,
                self.dst.top,
                w,
                h,
                source.dc,
                sx,
                sy,
                w,
                h,
                mode,
            ) != 0
        }
    }
}

fn colorize(dst: &mut [u8], w: i32, color: COLORREF, sample: impl Fn(usize, usize) -> u8) {
    let [r, g, b, _] = color.to_le_bytes();
    for (v, row) in dst.chunks_exact_mut(w as usize * 4).enumerate() {
        for (u, pixel) in row.chunks_exact_mut(4).enumerate() {
            let a = sample(u, v);
            pixel.copy_from_slice(&[multiply(b, a), multiply(g, a), multiply(r, a), a]);
        }
    }
}

enum Lookup {
    Hit,
    Miss,
    Unavailable,
}
unsafe fn cached_tile(target: HDC, crop: Crop, key: RasterKey) -> Lookup {
    RASTERS
        .try_with(|cell| {
            let Ok(mut cache) = cell.try_borrow_mut() else {
                return Lookup::Unavailable;
            };
            if let Some(source) = cache.get(key) {
                if unsafe { crop.paint(target, source, crop.sx, crop.sy) } {
                    Lookup::Hit
                } else {
                    // A changed display/exceptional device might reject an old
                    // DC. Discard it, and use a new target-compatible crop.
                    cache.remove(key);
                    Lookup::Unavailable
                }
            } else {
                Lookup::Miss
            }
        })
        .unwrap_or(Lookup::Unavailable)
}

unsafe fn new_tile(
    target: HDC,
    crop: Crop,
    key: RasterKey,
    allow_cache: bool,
    sample: impl Fn(usize, usize) -> u8,
) -> bool {
    let (w, h) = crop.size();
    let (full_w, full_h) = key.geometry.dimensions();
    let entire = (crop.sx, crop.sy) == (0, 0) && (w, h) == (full_w, full_h);
    if allow_cache && let Some(mut source) = unsafe { Dib::new(target, full_w, full_h) } {
        colorize(unsafe { source.bytes() }, full_w, key.rgb, &sample);
        if unsafe { crop.paint(target, &source, crop.sx, crop.sy) } {
            let bytes = source.len;
            let _ = RASTERS.try_with(move |cell| {
                if let Ok(mut cache) = cell.try_borrow_mut() {
                    cache.insert(key, source, bytes);
                }
            });
            return true;
        }
        if entire {
            // This source was already equivalent to the target-compatible
            // fallback. Don't repeat the same attempted blend.
            return false;
        }
    }

    // Preserve the original bounded code path for exceptional allocation or
    // device/display changes. A narrow dirty rectangle may still be drawable.
    let Some(mut source) = (unsafe { Dib::new(target, w, h) }) else {
        return false;
    };
    colorize(unsafe { source.bytes() }, w, key.rgb, |u, v| {
        sample(crop.sx as usize + u, crop.sy as usize + v)
    });
    unsafe { crop.paint(target, &source, 0, 0) }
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
    let Some(crop) = (match unsafe { drawable_clip(target) } {
        Ok(Some(clip)) => Crop::new(tile, clip),
        Ok(None) => None,
        Err(()) => return false,
    }) else {
        return true; // wholly outside this dirty backing bitmap
    };
    let mask_key = IconKey { mask: key, w, h };
    let raster_key = RasterKey::new(Geometry::Icon(mask_key), color);
    let allow_cache = match unsafe { cached_tile(target, crop, raster_key) } {
        Lookup::Hit => return true,
        Lookup::Miss => true,
        Lookup::Unavailable => false,
    };
    let paint = |mask: &[u8]| unsafe {
        new_tile(target, crop, raster_key, allow_cache, |x, y| {
            mask[y * w as usize + x]
        })
    };
    ICONS.with(|cells| {
        let Ok(mut entries) = cells.try_borrow_mut() else {
            return false;
        };
        if let Some(i) = entries.iter().position(|(k, _)| *k == mask_key) {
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
            if entries.len() >= MASK_CACHE_COUNT {
                entries.pop_front();
            }
            entries.push_back((mask_key, mask));
        }
        ok
    })
}
/// Cached alpha falloff around a horizontal capsule. Reuse a straight
/// middle strip so the surface stays small even at high display scales.
///
/// # Safety
/// The destination must be a live GDI paint DC on the owning UI thread.
pub(crate) unsafe fn pill_shadow(target: HDC, rect: RECT, spread: i32, offset: i32) {
    let radius = (rect.bottom - rect.top) / 2;
    let half = radius + spread;
    if spread <= 0 || half * 2 > MAX_SIDE {
        return;
    }
    // SAFETY: The caller keeps the DC valid. Each tile is clipped to its bitmap.
    unsafe {
        let Ok(Some(clip)) = drawable_clip(target) else { return };
        let top = rect.top + offset - spread;
        let strip = |left: i32, w: i32, end: i8| {
            let tile = RECT { left, top, right: left + w, bottom: top + 2 * half };
            let Some(crop) = Crop::new(tile, clip) else { return };
            let key = RasterKey::new(Geometry::Shadow { w, radius, spread, end }, 0);
            let cache = match cached_tile(target, crop, key) {
                Lookup::Hit => return,
                Lookup::Miss => true,
                Lookup::Unavailable => false,
            };
            new_tile(target, crop, key, cache, |u, v| {
                let x = match end {
                    -1 => half as f32 - u as f32 - 0.5,
                    1 => u as f32 + 0.5,
                    _ => 0.0,
                };
                let y = v as f32 + 0.5 - half as f32;
                let t = ((half as f32 - x.hypot(y)) / (2.0 * spread as f32)).clamp(0.0, 1.0);
                (64.0 * t * t * (3.0 - 2.0 * t)) as u8
            });
        };
        strip(rect.left - spread, half, -1);
        let mut x = rect.left + radius;
        let end = rect.right - radius;
        while x < end {
            let w = (end - x).min(128);
            strip(x, w, 0);
            x += w;
        }
        strip(end, half, 1);
    }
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
    let mut strips = strips
        .into_iter()
        .filter_map(|strip| intersect(strip, visible));
    if let Some(first) = strips.next() {
        // A shape's straight interior is solid; its three fills can share
        // the same brush, regardless of which strips are inside the clip.
        let brush = unsafe { CreateSolidBrush(c) };
        if brush.is_null() {
            return false;
        }
        let filled = std::iter::once(first)
            .chain(strips)
            .all(|strip| unsafe { FillRect(target, &strip, brush) != 0 });
        unsafe { DeleteObject(brush) };
        if !filled {
            return false;
        }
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
            .enumerate()
            .all(|(orientation, (flip_x, flip_y))| {
                let x = if flip_x { r.right - a } else { r.left };
                let y = if flip_y { r.bottom - a } else { r.top };
                let tile = RECT {
                    left: x,
                    top: y,
                    right: x + a,
                    bottom: y + a,
                };
                let Some(crop) = Crop::new(tile, visible) else {
                    return true;
                };
                let key = RasterKey::new(
                    Geometry::Corner {
                        radius: a,
                        orientation: orientation as u8,
                    },
                    c,
                );
                let allow_cache = match unsafe { cached_tile(target, crop, key) } {
                    Lookup::Hit => return true,
                    Lookup::Miss => true,
                    Lookup::Unavailable => false,
                };
                unsafe {
                    new_tile(target, crop, key, allow_cache, |u, v| {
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
    fn raster_lru_counts_pixels_and_bytes_and_reuses_recent_tiles() {
        let mut count = Lru::new();
        for key in 0..RASTER_CACHE_COUNT {
            count.insert(key, key, 128);
        }
        assert_eq!(count.get(0), Some(&0));
        count.insert(RASTER_CACHE_COUNT, RASTER_CACHE_COUNT, 128);
        assert_eq!(count.map.len(), RASTER_CACHE_COUNT);
        assert_eq!(count.bytes, 128 * RASTER_CACHE_COUNT);
        assert!(count.get(1).is_none());
        assert_eq!(count.get(0), Some(&0));

        let mut bytes = Lru::new();
        let cost = RASTER_CACHE_BYTES / 2;
        bytes.insert(1, "cold", cost);
        bytes.insert(2, "hot", cost);
        assert_eq!(bytes.get(2), Some(&"hot"));
        bytes.insert(3, "new", 64);
        assert!(bytes.get(1).is_none());
        assert_eq!(bytes.get(2), Some(&"hot"));
        assert_eq!(bytes.bytes, cost + 64);
        bytes.insert(2, "replace", 64);
        bytes.insert(4, "oversize", RASTER_CACHE_BYTES + 1);
        assert_eq!(bytes.bytes, 128);
        assert_eq!(bytes.map.len(), 2);
        assert!(bytes.get(4).is_none());
    }

    #[test]
    fn raster_key_distinguishes_coverage_dimensions_tint_and_orientation() {
        let mut tiles = Lru::new();
        let icon = |w, h, color| RasterKey::new(Geometry::Icon(IconKey { mask: 123, w, h }), color);
        let corner = |orientation| {
            RasterKey::new(
                Geometry::Corner {
                    radius: 18,
                    orientation,
                },
                0x005cbcdb,
            )
        };
        tiles.insert(icon(17, 19, 0x005cbcdb), 1, 17 * 19 * 4);
        assert_eq!(tiles.get(icon(17, 19, 0x005cbcdb)), Some(&1));
        assert!(tiles.get(icon(19, 17, 0x005cbcdb)).is_none());
        assert!(tiles.get(icon(17, 19, 0x00ffffff)).is_none());
        for orientation in 0..4 {
            tiles.insert(corner(orientation), orientation + 2, 18 * 18 * 4);
        }
        for orientation in 0..4 {
            assert_eq!(tiles.get(corner(orientation)), Some(&(orientation + 2)));
        }
    }

    #[test]
    fn offset_crop_has_identical_premultiplied_pixels_to_full_tile() {
        for radius in [13, 19] {
            let mask = corner(radius);
            for (flip_x, flip_y) in [(false, false), (true, false), (false, true), (true, true)] {
                for color in [0x00f9e8df, 0x00682f1f] {
                    let n = radius as usize;
                    let sample = |u, v| {
                        let sx = if flip_x { n - 1 - u } else { u };
                        let sy = if flip_y { n - 1 - v } else { v };
                        mask[sy * n + sx]
                    };
                    let mut full = vec![0; n * n * 4];
                    colorize(&mut full, radius, color, sample);
                    let (sx, sy, w, h) = (n / 4, n / 3, n / 2, n / 2);
                    let mut partial = vec![0; w * h * 4];
                    colorize(&mut partial, w as i32, color, |u, v| sample(sx + u, sy + v));
                    for (y, row) in partial.chunks_exact(w * 4).enumerate() {
                        let start = ((sy + y) * n + sx) * 4;
                        assert_eq!(row, &full[start..start + w * 4]);
                    }
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn warmed_gdi_raster_matches_uncached_crop_in_both_palettes_at_96_and_144_dpi() {
        use crate::motion_surface::{
            buffered_frame,
            tests::{OLD, Pixels},
        };
        use crate::paint::Rect;
        for dpi in [96, 144] {
            let w = 24 * dpi / 96;
            let h = 20 * dpi / 96;
            let tile = Rect::new(10, 8, w, h);
            let dirty = Rect::new(15, 12, w / 2, h / 2);
            let hole = Rect::new(dirty.x + 2, dirty.y + 2, 2, 3);
            let full = Crop::new(tile.win(), tile.win()).unwrap();
            let crop = Crop::new(tile.win(), dirty.win()).unwrap();
            for color in [0x004b90db, 0x00eecca8] {
                let key = RasterKey::new(
                    Geometry::Icon(IconKey {
                        mask: u64::MAX - 3,
                        w,
                        h,
                    }),
                    color,
                );
                let warm = Pixels::new(67, 59);
                let output = Pixels::new(67, 59);
                let uncached = Pixels::new(67, 59);
                let asym = |u, v| ((u * 27 + v * 49 + 29) % 255) as u8;
                let active_handle = || {
                    RASTERS
                        .with(|entries| entries.borrow_mut().get(key).map(|source| source.bitmap))
                        .expect("one stored in-use colorized source")
                };
                unsafe {
                    assert!(new_tile(warm.dc, full, key, true, asym));
                    let before = active_handle();
                    assert!(buffered_frame(output.dc, dirty, |dc| {
                        assert!(fill(dc, dirty.win(), OLD));
                        let saved = SaveDC(dc);
                        assert_ne!(saved, 0);
                        assert!(
                            ExcludeClipRect(dc, hole.x, hole.y, hole.x + hole.w, hole.y + hole.h)
                                > 1
                        );
                        let painted = matches!(cached_tile(dc, crop, key), Lookup::Hit);
                        assert_ne!(RestoreDC(dc, saved), 0);
                        painted
                    }));
                    assert_eq!(
                        active_handle(),
                        before,
                        "reuse the same immutable GDI source"
                    );
                    assert!(new_tile(uncached.dc, crop, key, false, asym));
                }
                for y in 0..59 {
                    for x in 0..67 {
                        let expected = if dirty.contains(x, y) && !hole.contains(x, y) {
                            uncached.pixel(x, y)
                        } else {
                            OLD
                        };
                        assert_eq!(
                            output.pixel(x, y),
                            expected,
                            "dpi={dpi} color={color:#08x} at ({x}, {y})"
                        );
                    }
                }
            }
        }
    }

    #[cfg(windows)]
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
    #[cfg(windows)]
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

    #[cfg(windows)]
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

    #[cfg(windows)]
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
