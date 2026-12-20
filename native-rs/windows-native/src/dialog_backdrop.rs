//! Modal backdrop made only from the app's own client renderer, in memory.
//! Original overlay: upstream src/components/ui/dialog.tsx at 4b381a3.
//! Pinned Tailwind 4.3.5: sm starts at 40rem; blur-sm=8px; blur-md=12px.
#[cfg(windows)]
use crate::theme::Palette;
#[cfg(windows)]
use std::{mem::size_of, ptr::null_mut};
#[cfg(windows)]
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

const MAX_SIDE: i32 = 8192;
const MAX_CLIENT_PIXELS: usize = 8_500_000; // Includes a 3840×2160 client.
const FULL_RES_PIXELS: usize = 2_350_000; // Normal desktop, including 1920×1080.
const INACTIVE_WORK_PIXELS: usize = 300_000;
const INACTIVE_SIGMA_DIP: f64 = 28.0;
const LANE_BITS: u32 = 21;
const LANE_MASK: u64 = (1 << LANE_BITS) - 1;
const LANES: u64 = 1 | (1 << LANE_BITS) | (1 << (2 * LANE_BITS));
const KERNEL_BITS: u32 = 13;
const KERNEL_SCALE: u64 = 1 << KERNEL_BITS;

#[cfg(windows)]
struct Dib {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bits: *mut u32,
    area: usize,
    w: i32,
    h: i32,
}

#[cfg(windows)]
impl Dib {
    fn new(w: i32, h: i32) -> Option<Self> {
        let area = client_area(w, h)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h, // rows run top to bottom, the same as client coordinates
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            // A memory DC only. Never acquire or read a screen/window DC.
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return None;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
                return None;
            }
            let old = SelectObject(dc, bitmap);
            if old.is_null() || old as isize == -1 {
                DeleteObject(bitmap);
                DeleteDC(dc);
                return None;
            }
            Some(Self {
                dc,
                bitmap,
                old,
                bits: bits.cast(),
                area,
                w,
                h,
            })
        }
    }

    // Caller must flush GDI before touching DIB bits after GDI drawing.
    unsafe fn pixels(&self) -> &[u32] {
        unsafe { std::slice::from_raw_parts(self.bits, self.area) }
    }

    unsafe fn pixels_mut(&mut self) -> &mut [u32] {
        unsafe { std::slice::from_raw_parts_mut(self.bits, self.area) }
    }
}

#[cfg(windows)]
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

#[cfg(windows)]
unsafe fn render_client(
    w: i32,
    h: i32,
    background: u32,
    render: impl FnOnce(HDC) -> bool,
) -> Option<Dib> {
    let mut scene = Dib::new(w, h)?;
    // Seed missed/empty regions. Never read a Window DC, an adjacent HWND,
    // an old framebuffer, or an otherwise uninitialized bitmap.
    unsafe { scene.pixels_mut() }.fill(colorref_as_dib(background));
    if !render(scene.dc) || unsafe { GdiFlush() } == 0 {
        return None;
    }
    Some(scene)
}

/// The underlying scene and the finished blur/dim, retained only for the modal.
#[cfg(windows)]
pub(crate) struct Backdrop {
    scene: Dib,
    prepared: Dib,
}

#[cfg(windows)]
impl Backdrop {
    /// Render only this application's client at origin (0, 0). The callback
    /// receives a fresh memory DC, not a desktop/popup or a screen capture.
    ///
    /// Safety: call on the owning UI thread. The callback must not retain or
    /// destroy the DC, change its bitmap, or start painting it asynchronously.
    pub(crate) unsafe fn capture(
        w: i32,
        h: i32,
        dpi: u32,
        palette: Palette,
        render: impl FnOnce(HDC) -> bool,
    ) -> Option<Self> {
        let scene = unsafe { render_client(w, h, palette.background, render) }?;
        let mut prepared = Dib::new(w, h)?;
        let output = unsafe { prepared.pixels_mut() };
        if palette.high_contrast {
            // Preserve Windows' chosen colors, not overlay black or blur.
            output.fill(colorref_as_dib(palette.background));
        } else {
            let source = unsafe { scene.pixels() };
            prepare(
                source,
                output,
                w as usize,
                h as usize,
                blur_sigma(w, dpi),
                palette.dark,
            )?;
        }
        Some(Self { scene, prepared })
    }

    /// Present the saved client frame in a same-size destination RECT.
    /// At opacity 0 the original is copied, at 1 the prepared frame is
    /// copied. Intermediate frames blend between those two, not with any
    /// previous modal paint. Resize/DPI/theme changes need a fresh snapshot.
    ///
    /// Safety: `dst` must be a valid same-thread Win32 painting DC in
    /// client pixel coordinates. GDI clipping is honored; this writes
    /// nowhere outside `rect`.
    pub(crate) unsafe fn paint(&self, dst: HDC, rect: RECT, opacity: f32) -> bool {
        let (w, h) = (self.scene.w, self.scene.h);
        if dst.is_null()
            || rect.right.checked_sub(rect.left) != Some(w)
            || rect.bottom.checked_sub(rect.top) != Some(h)
            || !opacity.is_finite()
        {
            return false;
        }
        let alpha = (opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        unsafe {
            if RectVisible(dst, &rect) == 0 {
                return true;
            }
            let copy = |src: HDC| BitBlt(dst, rect.left, rect.top, w, h, src, 0, 0, SRCCOPY) != 0;
            if alpha == 255 {
                return copy(self.prepared.dc);
            }
            if !copy(self.scene.dc) {
                return false;
            }
            if alpha == 0 {
                return true;
            }
            // Both buffers are opaque; DIB alpha read from GDI is undefined.
            // Let GDI premultiply using only this explicit constant alpha.
            GdiAlphaBlend(
                dst,
                rect.left,
                rect.top,
                w,
                h,
                self.prepared.dc,
                0,
                0,
                w,
                h,
                BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: alpha,
                    AlphaFormat: 0,
                },
            ) != 0
        }
    }
}

/// The window privacy shield retains only the coarse, blurred surface, not
/// a second full-size (or sharp) client image. Unlike modal overlays it does
/// not dim the source. Only the host can choose when this image is shown.
#[cfg(windows)]
pub(crate) struct InactiveFrame {
    pixels: Dib,
    w: i32,
    h: i32,
}

#[cfg(windows)]
impl InactiveFrame {
    /// Safety: the render callback receives only an owned memory DC. It must
    /// finish on the calling UI thread without retaining or destroying it.
    pub(crate) unsafe fn capture(
        w: i32,
        h: i32,
        dpi: u32,
        palette: Palette,
        render: impl FnOnce(HDC) -> bool,
    ) -> Option<Self> {
        if palette.high_contrast {
            return None;
        }
        let scene = unsafe { render_client(w, h, palette.background, render) }?;
        let sigma = inactive_sigma(dpi);
        let (width, height) = (w as usize, h as usize);
        let step = inactive_scale(width, height, sigma);
        let (cw, ch) = (width.div_ceil(step), height.div_ceil(step));
        let blurred = blurred_pixels(unsafe { scene.pixels() }, width, height, step, sigma)?;
        drop(scene);
        let mut pixels = Dib::new(cw as i32, ch as i32)?;
        for (output, value) in unsafe { pixels.pixels_mut() }.iter_mut().zip(blurred) {
            *output = dim(value, 255);
        }
        Some(Self { pixels, w, h })
    }

    /// Blend the already-filtered image over an *opaque* owned client fill.
    /// There is no sharp frame and no per-pixel alpha from another surface.
    ///
    /// Safety: the same contract as paint(); the caller has already filled
    /// every destination pixel covered by the current paint's clip.
    pub(crate) unsafe fn blend_over_solid(&self, dc: HDC, rect: RECT, opacity: u8) -> bool {
        if opacity == 255 {
            return unsafe { self.paint(dc, rect) };
        }
        if dc.is_null()
            || rect.right.checked_sub(rect.left) != Some(self.w)
            || rect.bottom.checked_sub(rect.top) != Some(self.h)
        {
            return false;
        }
        if opacity == 0 {
            return true;
        }
        unsafe {
            RectVisible(dc, &rect) == 0
                || GdiAlphaBlend(
                    dc,
                    rect.left,
                    rect.top,
                    self.w,
                    self.h,
                    self.pixels.dc,
                    0,
                    0,
                    self.pixels.w,
                    self.pixels.h,
                    BLENDFUNCTION {
                        BlendOp: AC_SRC_OVER as u8,
                        BlendFlags: 0,
                        SourceConstantAlpha: opacity,
                        AlphaFormat: 0,
                    },
                ) != 0
        }
    }

    /// Safety: same-thread client painting DC. The caller's existing clip is
    /// preserved; no raster operation addresses outside the supplied rect.
    pub(crate) unsafe fn paint(&self, dc: HDC, rect: RECT) -> bool {
        if dc.is_null()
            || rect.right.checked_sub(rect.left) != Some(self.w)
            || rect.bottom.checked_sub(rect.top) != Some(self.h)
        {
            return false;
        }
        unsafe {
            if RectVisible(dc, &rect) == 0 {
                return true;
            }
            let saved = SaveDC(dc);
            if saved == 0 {
                return false;
            }
            let ok = SetStretchBltMode(dc, HALFTONE as i32) != 0
                && SetBrushOrgEx(dc, rect.left, rect.top, null_mut()) != 0
                && StretchBlt(
                    dc,
                    rect.left,
                    rect.top,
                    self.w,
                    self.h,
                    self.pixels.dc,
                    0,
                    0,
                    self.pixels.w,
                    self.pixels.h,
                    SRCCOPY,
                ) != 0;
            RestoreDC(dc, saved);
            ok
        }
    }
}

fn inactive_sigma(dpi: u32) -> f64 {
    let dpi = if dpi == 0 { 96 } else { dpi.clamp(48, 768) };
    INACTIVE_SIGMA_DIP * f64::from(dpi) / 96.0
}

fn inactive_scale(w: usize, h: usize, sigma: f64) -> usize {
    // For an occasional loss of focus, stay within a short bounded paint,
    // even at 4K. At standard DPI, at least seven coarse samples per sigma
    // remain for the full 1080p client using the 4× step below.
    let mut step = 2;
    while w.div_ceil(step) * h.div_ceil(step) > INACTIVE_WORK_PIXELS || sigma / (step as f64) > 16.0
    {
        step *= 2;
    }
    step
}

fn client_area(w: i32, h: i32) -> Option<usize> {
    if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
        return None;
    }
    let area = (w as usize).checked_mul(h as usize)?;
    (area <= MAX_CLIENT_PIXELS).then_some(area)
}

fn colorref_as_dib(p: u32) -> u32 {
    let [red, green, blue, _] = p.to_le_bytes();
    u32::from_le_bytes([blue, green, red, 255])
}

fn blur_sigma(w: i32, dpi: u32) -> f64 {
    let dpi = if dpi == 0 { 96 } else { dpi.clamp(48, 768) };
    // Compare the exact logical viewport width before scaling sigma to pixels.
    let dip = if i64::from(w) * 96 >= i64::from(dpi) * 640 {
        12
    } else {
        8
    };
    f64::from(dip) * f64::from(dpi) / 96.0
}

fn work_scale(w: usize, h: usize, sigma: f64) -> usize {
    let mut step = 1;
    while w.div_ceil(step) * h.div_ceil(step) > FULL_RES_PIXELS || sigma / (step as f64) > 48.0 {
        step *= 2;
    }
    step
}

fn zeroed(len: usize) -> Option<Vec<u64>> {
    let mut v = Vec::new();
    v.try_reserve_exact(len).ok()?;
    v.resize(len, 0);
    Some(v)
}

fn kernel(sigma: f64) -> Vec<u64> {
    // Symmetric, normalized, separable Gaussian. Beyond 3σ has negligible
    // coverage. Keep 13-bit fixed weights; the exact sum preserves flat color.
    let radius = (sigma * 3.0).ceil() as usize;
    let at = |x: usize| (-0.5 * (x as f64 / sigma).powi(2)).exp();
    let total = (1..=radius).map(at).sum::<f64>() * 2.0 + 1.0;
    let mut weights: Vec<u64> = (0..=radius)
        .map(|x| (KERNEL_SCALE as f64 / total * at(x)).round() as u64)
        .collect();
    let wings = weights[1..].iter().sum::<u64>() * 2;
    // Each side receives the same rounding; the center absorbs the residual.
    debug_assert!(wings <= KERNEL_SCALE);
    weights[0] = KERNEL_SCALE - wings;
    weights
}

fn pack_dib(px: u32) -> u64 {
    let [b, g, r, _] = px.to_le_bytes();
    u64::from(b) | u64::from(g) << LANE_BITS | u64::from(r) << (2 * LANE_BITS)
}

fn levels(v: u64) -> [u64; 3] {
    [
        v & LANE_MASK,
        (v >> LANE_BITS) & LANE_MASK,
        v >> (2 * LANE_BITS),
    ]
}

fn pack([b, g, r]: [u64; 3]) -> u64 {
    b | (g << LANE_BITS) | (r << (2 * LANE_BITS))
}

fn round_weights(sum: u64, shift: u32) -> u64 {
    let sum = sum + LANES * (1 << (shift - 1));
    pack(levels(sum).map(|x| x >> shift))
}

// Only plain, disjoint pixel rows enter workers. All GDI/DC operations
// remain on the UI thread before or after this scope. Limit workers and use
// the caller thread for its own chunk, or for any failed worker launch.
fn parallel_rows<T: Send>(
    image: &mut [T],
    stride: usize,
    row_work: impl Fn(usize, &mut [T]) + Sync,
) {
    let workers = (image.len() / 131_072).clamp(
        1,
        std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(6),
    );
    let each = &row_work;
    let run_rows = |first, pixels: &mut [T]| {
        for (i, row) in pixels.chunks_exact_mut(stride).enumerate() {
            each(first + i, row);
        }
    };
    if workers == 1 {
        run_rows(0, image);
        return;
    }
    let rows_per_work = (image.len() / stride).div_ceil(workers);
    let mut parts = image.chunks_mut(rows_per_work * stride);
    let first = parts.next().expect("parallel image is not empty");
    let jobs: Vec<_> = parts.map(std::sync::Mutex::new).collect();
    let run = &run_rows;
    std::thread::scope(|scope| {
        for (i, part) in jobs.iter().enumerate() {
            let worker = move || {
                let mut rows = part.lock().unwrap_or_else(|e| e.into_inner());
                run((i + 1) * rows_per_work, &mut **rows);
            };
            if std::thread::Builder::new()
                .spawn_scoped(scope, worker)
                .is_err()
            {
                worker();
            }
        }
        run_rows(0, first);
    });
}

fn downsample(source: &[u32], dest: &mut [u64], w: usize, h: usize, step: usize) {
    if step == 1 {
        for (out, px) in dest.iter_mut().zip(source) {
            *out = pack_dib(*px);
        }
        return;
    }
    let factor = (step * step) as u64;
    parallel_rows(dest, w.div_ceil(step), |y, row| {
        for (x, out) in row.iter_mut().enumerate() {
            let mut sum = 0;
            for dy in 0..step {
                let y = (y * step + dy).min(h - 1);
                for dx in 0..step {
                    let x = (x * step + dx).min(w - 1);
                    sum += pack_dib(source[y * w + x]);
                }
            }
            *out = pack(levels(sum).map(|x| (x + factor / 2) / factor));
        }
    });
}

fn gaussian_horizontal(src: &[u64], dst: &mut [u64], w: usize, weights: &[u64]) {
    parallel_rows(dst, w, |y, row| {
        let old = &src[y * w..(y + 1) * w];
        for (out, x) in row.iter_mut().zip(old) {
            *out = *x * weights[0];
        }
        for (d, &weight) in weights
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, weight)| **weight != 0)
        {
            if d * 2 < w {
                // Fast interior: all three slices are contiguous; no clamp in
                // the hot loop. Each weighted sum packs all three channels.
                for ((out, left), right) in row[d..w - d]
                    .iter_mut()
                    .zip(&old[..w - 2 * d])
                    .zip(&old[2 * d..])
                {
                    *out += (*left + *right) * weight;
                }
                for x in 0..d {
                    row[x] += (old[0] + old[x + d]) * weight;
                }
                for x in w - d..w {
                    row[x] += (old[x - d] + old[w - 1]) * weight;
                }
            } else {
                for (x, out) in row.iter_mut().enumerate() {
                    *out += (old[x.saturating_sub(d)] + old[(x + d).min(w - 1)]) * weight;
                }
            }
        }
        for out in row {
            *out = round_weights(*out, KERNEL_BITS);
        }
    });
}

fn gaussian_vertical(src: &[u64], dst: &mut [u64], w: usize, h: usize, weights: &[u64]) {
    parallel_rows(dst, w, |y, row| {
        let source_row = |y: usize| &src[y * w..(y + 1) * w];
        for (out, x) in row.iter_mut().zip(source_row(y)) {
            *out = *x * weights[0];
        }
        for (d, &weight) in weights
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, weight)| **weight != 0)
        {
            let up = source_row(y.saturating_sub(d));
            let down = source_row((y + d).min(h - 1));
            for ((out, up), down) in row.iter_mut().zip(up).zip(down) {
                *out += (*up + *down) * weight;
            }
        }
        for out in row {
            *out = round_weights(*out, KERNEL_BITS);
        }
    });
}

fn sample_axis(at: usize, step: usize, bound: usize) -> (usize, usize, u64) {
    // Locate a full-resolution pixel center among the coarse pixel centers.
    let coord = (((at as i64 * 2 + 1) * 128) / step as i64 - 128).clamp(0, (bound as i64 - 1) * 256)
        as usize;
    let from = coord / 256;
    (from, (from + 1).min(bound - 1), (coord % 256) as u64)
}

fn lerp(a: u64, b: u64, b_weight: u64) -> u64 {
    round_weights(a * (256 - b_weight) + b * b_weight, 8)
}

fn dim(source: u64, retain: u64) -> u32 {
    let [b, g, r] = levels(source).map(|x| ((x * retain + 127) / 255) as u8);
    u32::from_le_bytes([b, g, r, 255])
}

fn blurred_pixels(src: &[u32], w: usize, h: usize, step: usize, sigma: f64) -> Option<Vec<u64>> {
    if w == 0 || h == 0 || step == 0 || src.len() != w.checked_mul(h)? {
        return None;
    }
    let (cw, ch) = (w.div_ceil(step), h.div_ceil(step));
    let mut input = zeroed(cw.checked_mul(ch)?)?;
    let mut intermediate = zeroed(input.len())?;
    downsample(src, &mut input, w, h, step);
    let weights = kernel(sigma / step as f64);
    gaussian_horizontal(&input, &mut intermediate, cw, &weights);
    gaussian_vertical(&intermediate, &mut input, cw, ch, &weights);
    Some(input)
}

fn prepare(src: &[u32], dst: &mut [u32], w: usize, h: usize, sigma: f64, dark: bool) -> Option<()> {
    if w == 0 || h == 0 || src.len() != w.checked_mul(h)? || dst.len() != src.len() {
        return None;
    }
    let step = work_scale(w, h, sigma);
    let (cw, ch) = (w.div_ceil(step), h.div_ceil(step));
    let input = blurred_pixels(src, w, h, step, sigma)?;
    let retain = if dark { 102 } else { 153 }; // Black at 60%/40%, respectively.
    if step == 1 {
        parallel_rows(dst, w, |y, row| {
            for (out, &px) in row.iter_mut().zip(&input[y * w..(y + 1) * w]) {
                *out = dim(px, retain);
            }
        });
    } else {
        // Only large/extreme-DPI frames use bounded box decimation followed
        // by this bilinear reconstruction, avoiding GDI nearest-neighbor.
        let x_axis: Vec<_> = (0..w).map(|x| sample_axis(x, step, cw)).collect();
        parallel_rows(dst, w, |y, row| {
            let (y0, y1, fy) = sample_axis(y, step, ch);
            for (out, &(x0, x1, fx)) in row.iter_mut().zip(&x_axis) {
                let top = lerp(input[y0 * cw + x0], input[y0 * cw + x1], fx);
                let bottom = lerp(input[y1 * cw + x0], input[y1 * cw + x1], fx);
                *out = dim(lerp(top, bottom, fy), retain);
            }
        });
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white_edge(w: usize, h: usize) -> Vec<u32> {
        (0..w * h)
            .map(|i| if i % w < w / 2 { 0 } else { 0x00ff_ffff })
            .collect()
    }

    #[test]
    fn responsive_sigma_and_large_surface_limit_match_desktop_pixels() {
        assert_eq!(blur_sigma(639, 96), 8.0);
        assert_eq!(blur_sigma(640, 96), 12.0);
        assert_eq!(blur_sigma(959, 144), 12.0);
        assert_eq!(blur_sigma(960, 144), 18.0);
        assert_eq!(blur_sigma(639, 0), 8.0);
        assert_eq!(client_area(3840, 2160), Some(8_294_400));
        assert_eq!(client_area(8192, 8192), None);
        assert_eq!(client_area(0, 14), None);
        assert_eq!(work_scale(1920, 1080, 12.0), 1);
        assert_eq!(work_scale(3840, 2160, 12.0), 2);
        for sigma in [4.0, 8.0, 12.0, 18.0, 24.0, 48.0] {
            let k = kernel(sigma);
            assert_eq!(k[0] + 2 * k[1..].iter().sum::<u64>(), KERNEL_SCALE);
            let sigma_measured = (2.0
                * k.iter()
                    .enumerate()
                    .skip(1)
                    .map(|(r, &weight)| (r * r) as f64 * weight as f64)
                    .sum::<f64>()
                / KERNEL_SCALE as f64)
                .sqrt();
            assert!(
                (sigma_measured / sigma - 1.0).abs() < 0.023,
                "sigma {sigma}: {sigma_measured}"
            );
        }
    }

    #[test]
    fn synthetic_edges_blur_instead_of_merely_dimming_and_never_read_source_alpha() {
        let (w, h) = (128, 97);
        let src = white_edge(w, h);
        let mut dark = vec![0; src.len()];
        let mut light = vec![0; src.len()];
        prepare(&src, &mut dark, w, h, 8.0, true).unwrap();
        prepare(&src, &mut light, w, h, 8.0, false).unwrap();
        for output in [&dark, &light] {
            assert!(output.iter().all(|p| p.to_le_bytes()[3] == 255));
            // Black and white go beyond the filter radius on either side.
            let at = |x| output[49 * w + x] & 255;
            assert_eq!(at(0), 0);
            assert!(at(w / 2 - 5) > 0, "light spreads onto the black side");
            assert!(at(w / 2 + 5) < at(w - 1));
            assert!(at(w / 2 - 1) < at(w / 2));
        }
        assert_eq!(dark[49 * w + w - 1], 0xff66_6666);
        assert_eq!(light[49 * w + w - 1], 0xff99_9999);
        let other_alpha: Vec<_> = src.iter().map(|v| v | 0xff00_0000).collect();
        let mut alternate = vec![0; src.len()];
        prepare(&other_alpha, &mut alternate, w, h, 8.0, true).unwrap();
        assert_eq!(alternate, dark);
    }

    #[test]
    fn narrow_edges_are_clamped_and_large_scale_keeps_flat_rgb() {
        let c = u32::from_le_bytes([61, 123, 222, 191]);
        let want = dim(pack_dib(c), 153);
        for (w, h, sigma) in [(1, 7, 12.0), (5, 1, 8.0), (33, 41, 64.0)] {
            let src = vec![c; w * h];
            let mut dst = vec![0; src.len()];
            prepare(&src, &mut dst, w, h, sigma, false).unwrap();
            assert!(dst.iter().all(|v| *v == want));
        }
        assert_eq!(colorref_as_dib(0x0056_3412), 0xff12_3456);
        assert!(prepare(&[], &mut [], 0, 3, 8.0, false).is_none());
    }

    #[test]
    fn inactive_filter_matches_28_dip_without_modal_dimming_and_bounds_retained_pixels() {
        assert_eq!(inactive_sigma(0), 28.0);
        assert_eq!(inactive_sigma(96), 28.0);
        assert_eq!(inactive_sigma(144), 42.0);
        for (w, h, dpi, expected_step) in [(1920usize, 1080usize, 96, 4), (3840, 2160, 192, 8)] {
            let step = inactive_scale(w, h, inactive_sigma(dpi));
            assert_eq!(step, expected_step);
            assert!(w.div_ceil(step) * h.div_ceil(step) <= INACTIVE_WORK_PIXELS);
        }
        let (w, h) = (256, 32);
        let sigma = inactive_sigma(96);
        let step = inactive_scale(w, h, sigma);
        let width = w.div_ceil(step);
        let src = white_edge(w, h);
        let blurred = blurred_pixels(&src, w, h, step, sigma).unwrap();
        let mid = h.div_ceil(step) / 2 * width;
        let at = |x: usize| dim(blurred[mid + x / step], 255) & 255;
        assert_eq!(at(0), 0);
        assert!(
            (25..60).contains(&at(w / 2 - 28)),
            "blur radius measured near 28 DIP"
        );
        assert!((195..240).contains(&at(w / 2 + 28)));
        assert_eq!(at(w - 1), 255, "no darkening even at the white edge");
    }

    #[cfg(windows)]
    fn fill(dc: HDC, rect: RECT, color: u32) -> bool {
        unsafe {
            let brush = CreateSolidBrush(color);
            if brush.is_null() {
                return false;
            }
            let ok = FillRect(dc, &rect, brush) != 0;
            DeleteObject(brush);
            ok
        }
    }

    #[cfg(windows)]
    fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        }
    }

    #[cfg(windows)]
    #[test]
    fn real_memory_dc_uses_only_seeded_client_pixels_and_preserves_clip() {
        use crate::theme::color;
        const W: i32 = 64;
        const H: i32 = 32;
        let backdrop = unsafe {
            Backdrop::capture(W, H, 96, Palette::standard(false), |dc| {
                fill(dc, rect(0, 0, W, H), color(0x000000))
                    && fill(dc, rect(W / 2, 0, W / 2, H), color(0xffffff))
            })
        }
        .unwrap();
        let dest = Dib::new(W + 2, H + 2).unwrap();
        let marker = color(0xa949b5);
        let placed = rect(1, 1, W, H);
        assert!(fill(dest.dc, rect(0, 0, W + 2, H + 2), marker));
        unsafe {
            let get = |x, y| GetPixel(dest.dc, x, y);
            assert!(!backdrop.paint(dest.dc, rect(1, 1, W - 1, H), 1.0));
            assert!(!backdrop.paint(dest.dc, placed, f32::NAN));
            assert_eq!(get(2, 2), marker);
            assert!(backdrop.paint(dest.dc, placed, 0.0));
            assert_eq!(get(33, 12), color(0xffffff));
            assert_eq!(get(29, 12), color(0x000000));
            assert!(backdrop.paint(dest.dc, placed, 1.0));
            let blur_left = get(29, 12) & 255;
            assert!((10..75).contains(&blur_left));
            assert_eq!(get(W, 12), color(0x999999));
            assert!(backdrop.paint(dest.dc, placed, 0.5));
            let partial = get(29, 12) & 255;
            assert!(
                partial > 0 && partial < blur_left,
                "{partial} vs {blur_left}"
            );
            assert_eq!(get(0, 0), marker);
            assert_eq!(get(W + 1, H + 1), marker);
            let saved = SaveDC(dest.dc);
            assert_ne!(saved, 0);
            assert!(IntersectClipRect(dest.dc, 37, 4, 50, 20) > NULLREGION);
            assert!(backdrop.paint(dest.dc, placed, 0.0));
            assert_ne!(RestoreDC(dest.dc, saved), 0);
            assert_eq!(get(29, 12) & 255, partial);
            assert_eq!(get(40, 12), color(0xffffff));
        }
    }

    #[cfg(windows)]
    #[test]
    fn inactive_native_preview_blurs_only_the_clipped_own_client_and_leaves_flat_colors() {
        use crate::theme::color;
        const W: i32 = 240;
        const H: i32 = 40;
        let outer = Dib::new(W + 2, H + 2).unwrap();
        let marker = color(0xad2570);
        let area = rect(1, 1, W, H);
        let light = color(0xffffff);
        let p = Palette::standard(false);
        unsafe {
            let blur = InactiveFrame::capture(W, H, 96, p, |dc| {
                fill(dc, rect(0, 0, W / 2, H), color(0))
                    && fill(dc, rect(W / 2, 0, W / 2, H), light)
            })
            .unwrap();
            assert!(blur.pixels.area < W as usize * H as usize);
            assert!(fill(outer.dc, rect(0, 0, W + 2, H + 2), marker));
            assert!(!blur.paint(outer.dc, rect(1, 1, W - 1, H)));
            let saved = SaveDC(outer.dc);
            assert_ne!(saved, 0);
            assert!(IntersectClipRect(outer.dc, 3, 4, W - 1, H - 3) > NULLREGION);
            assert!(blur.paint(outer.dc, area));
            assert_ne!(RestoreDC(outer.dc, saved), 0);
            assert_eq!(GetPixel(outer.dc, 2, 12), marker);
            assert_eq!(GetPixel(outer.dc, W - 2, 12), light);
            let at = GetPixel(outer.dc, W / 2 - 8, 12) & 255;
            assert!((60..125).contains(&at));
            assert_eq!(GetPixel(outer.dc, W / 2, H + 1), marker);
            let high_contrast = Palette {
                high_contrast: true,
                ..p
            };
            assert!(
                InactiveFrame::capture(W, H, 96, high_contrast, |_| {
                    panic!("high contrast must not create a blur frame")
                })
                .is_none()
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn high_contrast_uses_the_system_palette_and_rejected_capture_never_leaks() {
        use crate::theme::color;
        let p = Palette {
            high_contrast: true,
            background: color(0x365abc),
            ..Palette::standard(true)
        };
        let base = color(0x3a7e32);
        let area = rect(0, 0, 48, 24);
        let dst = Dib::new(48, 24).unwrap();
        unsafe {
            let invalid = Backdrop::capture(-1, 24, 96, p, |_| panic!("invalid dimensions"));
            assert!(invalid.is_none());
            assert!(Backdrop::capture(48, 24, 96, p, |_| false).is_none());
            let frame = Backdrop::capture(48, 24, 96, p, |dc| fill(dc, area, base)).unwrap();
            assert!(frame.paint(dst.dc, area, 0.0));
            assert_eq!(GetPixel(dst.dc, 12, 12), base);
            assert!(frame.paint(dst.dc, area, 1.0));
            assert_eq!(GetPixel(dst.dc, 12, 12), p.background);
        }
    }
}
