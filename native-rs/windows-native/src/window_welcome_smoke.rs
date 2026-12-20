// SPDX-License-Identifier: GPL-3.0-only
//! Offline-only packaged HWND witness for the first-run local Drive choice.
//! No auth data, external process, access to a profile path or image is stored.
use super::window_welcome::{Hit as WelcomeHit, Page};
use super::*;
use serde_json::{Value, json};
use windows_sys::Win32::Foundation::COLORREF;

const TIMEOUT: Duration = Duration::from_secs(10);
const QUIET_AFTER_DRIVE: Duration = Duration::from_millis(150);
const MAX_PROBE_PIXELS: usize = 512 * 160;

#[derive(Default)]
enum Phase {
    #[default]
    Landing,
    Drive {
        original: HWND,
        landing: Value,
        continued_since: Option<Instant>,
    },
    Done,
}

pub(super) struct WelcomeSmoke {
    started: Instant,
    phase: Phase,
}
impl WelcomeSmoke {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            phase: Phase::Landing,
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        landing_endpaint: bool,
        drive_brand_endpaint: bool,
    ) -> Result<Option<Value>, String> {
        use crate::state::Mode;
        let frame = s.ctl.snapshot();
        let live_auth_permitted = frame.mode.is_telegram()
            || matches!(frame.auth, Auth::Phone | Auth::Code | Auth::Password)
            || frame.permits("login_qr")
            || frame.qr.is_some();
        if s.smoke || frame.mode != Mode::Offline || live_auth_permitted || IsWindow(h) == 0 {
            return Err("Welcome proof requires a normal packaged, offline-only HWND.".into());
        }
        if self.started.elapsed() >= TIMEOUT {
            let phase = match self.phase {
                Phase::Landing => "awaiting actual Welcome paint",
                Phase::Drive { .. } => "awaiting actual continued Drive paint",
                Phase::Done => "already complete",
            };
            return Err(format!(
                "Native Welcome proof timed out ({phase}; ready={}, landing EndPaint={landing_endpaint}, Drive brand EndPaint={drive_brand_endpaint}, last landing client/damage/drawn/controls={:?}).",
                frame.ready && frame.catalog_loaded,
                s.welcome_probe_last_paint
            ));
        }
        if IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || !frame.ready
            || !frame.catalog_loaded
            || frame.auth != Auth::Ready
            || frame.busy
            || s.ctl.has_pending()
        {
            return Ok(None);
        }
        // Reject accidentally running against a populated or external account.
        if frame.scope != Scope::Drive
            || !frame.rows.is_empty()
            || !frame.folders.is_empty()
            || !frame.selected.is_empty()
            || frame.usage_bytes != 0
            || frame.transfer_notice.is_some()
            || frame.breadcrumbs.last().is_none_or(|last| last.path != "/")
        {
            return Err(
                "Welcome proof expected an unchanged empty, isolated local catalog.".into(),
            );
        }
        // This projection is not a sign-in step. The real credential EDIT
        // should not even exist; do not read any text out of an EDIT.
        if !s.welcome.editor_handle().is_null() {
            return Err("An auth EDIT was created on the offline continuation path.".into());
        }

        match &mut self.phase {
            Phase::Landing => {
                if !s.welcome_landing
                    || !s.mode_navigation
                    || !s.welcome_visible()
                    || !s.welcome_model().is_some_and(|m| {
                        m.page == Page::Welcome && !m.busy && m.can_open_offline && m.qr.is_none()
                    })
                {
                    return Err("The disposable offline Welcome panel was not presented.".into());
                }
                if !landing_endpaint
                    || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
                    || GetUpdateRect(h, null_mut(), 0) != 0
                {
                    // Verify the final text palette, not a genuine intermediate
                    // opacity on the neighboring Telegram CTA.
                    return Ok(None);
                }
                if s.edit.is_null() || IsWindowVisible(s.edit) != 0 {
                    return Err("The real Drive Search EDIT was not hidden by Welcome.".into());
                }
                let layout = s
                    .welcome_layout(h)
                    .ok_or("The live Welcome viewport did not realize its layout.")?;
                let mut client = RECT::default();
                if GetClientRect(h, &mut client) == 0 {
                    return Err("Could not obtain the Welcome HWND client bounds.".into());
                }
                let client = Rect::from_win(client);
                let offline = target(&layout, client, WelcomeHit::OpenOffline)?;
                let telegram = target(&layout, client, WelcomeHit::OpenTelegram)?;
                let language = target(&layout, client, WelcomeHit::Language)?;
                if layout.input().is_some()
                    || !separated(offline, telegram)
                    || !separated(offline, language)
                    || offline.y < telegram.bottom()
                    || layout.targets().iter().any(|t| {
                        matches!(
                            t.hit,
                            WelcomeHit::Phone
                                | WelcomeHit::Qr
                                | WelcomeHit::Submit
                                | WelcomeHit::RefreshQr
                                | WelcomeHit::RetrySetup
                        )
                    })
                {
                    return Err("A Welcome target overlaps or exposes a sign-in action.".into());
                }
                let dpi = effective_dpi(h, s.depth);
                if offline.w < paint::px(dpi, 110)
                    || offline.h < paint::px(dpi, 24)
                    || client.w < paint::px(dpi, 450)
                {
                    return Err(
                        "The real local continuation target is clipped or too small.".into(),
                    );
                }
                let lang = s
                    .welcome_model()
                    .ok_or("Missing live Welcome label locale.")?
                    .language;
                let landing = verify_landing(h, client, offline, telegram, s.colors, dpi, lang)?;
                let (x, y) = midpoint(offline);
                post_local_click(h, x, y)?;
                self.phase = Phase::Drive {
                    original: h,
                    landing,
                    continued_since: None,
                };
                Ok(None)
            }
            Phase::Drive {
                original,
                landing,
                continued_since,
            } => {
                if *original != h {
                    return Err("The local Welcome choice replaced the original HWND.".into());
                }
                if !drive_brand_endpaint || s.welcome_visible() || s.welcome_landing {
                    *continued_since = None;
                    return Ok(None);
                }
                let layout = s.layout(h);
                let edit = child_rect(h, s.edit)
                    .filter(|r| *r == layout.edit())
                    .ok_or("Continuing Drive did not lay out its real Search EDIT.")?;
                if IsWindowVisible(s.edit) == 0 || !inside(layout.search, edit) {
                    return Err("Continuing Drive did not expose its real Search EDIT.".into());
                }
                if continued_since.get_or_insert_with(Instant::now).elapsed() < QUIET_AFTER_DRIVE {
                    return Ok(None);
                }
                let brand = verify_drive_header(h, layout, s.colors)?;
                let report = json!({
                    "schema": 1,
                    "status": "passed",
                    "phase": "offline_drive",
                    "ordinary_packaged_launch": true,
                    "same_hwnd": true,
                    "landing_end_paint": true,
                    "continued_drive_end_paint": true,
                    "open_offline_clicks": 1,
                    "auth_edit_visible": false,
                    "search_edit_visible": true,
                    "live_auth_permitted": false,
                    "drive_offline_ready": true,
                    "isolation": "offline_empty_catalog",
                    "catalog_unchanged": true,
                    "theme": if s.colors.dark { "dark" } else { "light" },
                    "dpi": layout.dpi,
                    "landing_pixels": landing,
                    "drive_brand_pixels": brand,
                });
                self.phase = Phase::Done;
                Ok(Some(report))
            }
            Phase::Done => Ok(None),
        }
    }
}

fn inside(outer: Rect, inner: Rect) -> bool {
    inner.w > 0
        && inner.h > 0
        && outer.contains(inner.x, inner.y)
        && outer.contains(inner.right() - 1, inner.bottom() - 1)
}
fn separated(a: Rect, b: Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}
fn midpoint(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}
fn target(l: &window_welcome::Layout, client: Rect, expected: WelcomeHit) -> Result<Rect, String> {
    let mut matches = l.targets().iter().filter(|t| t.hit == expected);
    let r = matches
        .next()
        .ok_or_else(|| format!("Welcome did not have a live {expected:?} target."))?
        .rect;
    if matches.next().is_some()
        || !inside(client, r)
        || l.hit(r.x, r.y) != Some(expected)
        || l.hit(midpoint(r).0, midpoint(r).1) != Some(expected)
        || l.hit(r.right() - 1, r.bottom() - 1) != Some(expected)
    {
        return Err(format!(
            "Welcome target {expected:?} has invalid live geometry."
        ));
    }
    Ok(r)
}

fn point_param(x: i32, y: i32) -> Option<LPARAM> {
    let x = i16::try_from(x).ok()?;
    let y = i16::try_from(y).ok()?;
    Some((x as u16 as isize) | ((y as u16 as isize) << 16))
}

unsafe fn post_local_click(h: HWND, x: i32, y: i32) -> Result<(), String> {
    let packed = point_param(x, y).ok_or("Local continuation is outside native coordinates.")?;
    if PostMessageW(h, WM_LBUTTONDOWN, 1, packed) == 0
        || PostMessageW(h, WM_LBUTTONUP, 0, packed) == 0
    {
        return Err("Could not queue the real local continuation click pair.".into());
    }
    Ok(())
}

struct ClientDc(HWND, HDC);
impl ClientDc {
    unsafe fn open(h: HWND) -> Result<Self, String> {
        let dc = GetDC(h);
        (!dc.is_null())
            .then_some(Self(h, dc))
            .ok_or_else(|| "Could not read the finished Welcome client.".into())
    }
}
impl Drop for ClientDc {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { ReleaseDC(self.0, self.1) };
        }
    }
}

fn measure_contrast(a: COLORREF, b: COLORREF) -> f64 {
    fn light(c: COLORREF) -> f64 {
        let srgb = |shift: u32| {
            let c = f64::from((c >> shift) & 0xff) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * srgb(0) + 0.7152 * srgb(8) + 0.0722 * srgb(16)
    }
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const MIN_CONTRAST: f64 = 3.0;
const CHANNELS: [u32; 3] = [0, 8, 16];

#[derive(Default)]
struct MeasuredRegion {
    samples: usize,
    base_matches: usize,
    foreground: usize,
    reference_ink: usize,
    overlap: usize,
    ink_matches: usize,
    readable: usize,
    color_contrast: f64,
    reference_contrast: f64,
    strongest_pixel: COLORREF,
    nearest: Option<(u32, COLORREF)>,
    histogram: [usize; 8],
}

fn channel(c: COLORREF, shift: u32) -> f64 {
    f64::from((c >> shift) & 255)
}

fn rgb_distance(a: COLORREF, b: COLORREF) -> u32 {
    CHANNELS
        .into_iter()
        .map(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255))
        .sum()
}

fn hex(c: COLORREF) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        c & 255,
        (c >> 8) & 255,
        (c >> 16) & 255
    )
}

/// An antialiased glyph is a partial step from its matte to the ink color.
/// Require the intended direction but tolerate gamma/rounding across channels.
fn ink_axis(pixel: COLORREF, background: COLORREF, ink: COLORREF) -> Option<f64> {
    let d = CHANNELS.map(|shift| channel(ink, shift) - channel(background, shift));
    let v = CHANNELS.map(|shift| channel(pixel, shift) - channel(background, shift));
    let norm: f64 = d.into_iter().map(|v| v * v).sum();
    if norm == 0.0 {
        return None;
    }
    let t = d.into_iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / norm;
    let residual = d
        .into_iter()
        .zip(v)
        .map(|(a, b)| (b - a * t).abs())
        .sum::<f64>();
    ((0.025..=1.055).contains(&t) && residual <= 26.0).then_some(t)
}

impl MeasuredRegion {
    fn observe(&mut self, actual: COLORREF, expected: COLORREF, base: COLORREF, ideal: COLORREF) {
        self.samples += 1;
        self.base_matches += usize::from(actual == base);
        // Ignore negligible anti-alias tail, not a missing or materially
        // wrong glyph. These spatial masks are generated independently.
        let actual_glyph = rgb_distance(actual, base) >= 8;
        let reference_glyph = rgb_distance(expected, base) >= 8;
        self.foreground += usize::from(actual_glyph);
        self.reference_ink += usize::from(reference_glyph);
        if reference_glyph {
            self.reference_contrast = self
                .reference_contrast
                .max(measure_contrast(expected, base));
        }
        if actual_glyph {
            let distance = rgb_distance(actual, ideal);
            if self.nearest.is_none_or(|(best, _)| distance < best) {
                self.nearest = Some((distance, actual));
            }
        }
        if !actual_glyph || !reference_glyph {
            return;
        }
        self.overlap += 1;
        if let Some(alpha) = ink_axis(actual, base, ideal) {
            self.ink_matches += 1;
            let contrast = measure_contrast(actual, base);
            self.readable += usize::from(contrast >= MIN_CONTRAST);
            self.histogram[((alpha * 8.0) as usize).min(7)] += 1;
            if contrast > self.color_contrast {
                self.color_contrast = contrast;
                self.strongest_pixel = actual;
            }
        }
    }

    fn passes(&self) -> bool {
        self.base_matches >= self.samples / 3
            && self.reference_ink >= 12
            && self.overlap * 10 >= self.reference_ink * 8
            && self.overlap * 10 >= self.foreground * 8
            && self.ink_matches * 10 >= self.overlap * 8
            && self.readable >= 3
            && self.color_contrast >= MIN_CONTRAST
    }

    fn report(&self) -> Value {
        json!({
            "samples": self.samples,
            "background_samples": self.base_matches,
            "actual_foreground_samples": self.foreground,
            "reference_glyph_samples": self.reference_ink,
            "glyph_overlap_samples": self.overlap,
            "ink_samples": self.ink_matches,
            "readable_ink_samples": self.readable,
            "sampled_color_contrast": self.color_contrast,
            "reference_color_contrast": self.reference_contrast,
            "strongest_ink_rgb": hex(self.strongest_pixel),
            "nearest_ink_rgb": self.nearest.map(|(_, c)| hex(c)),
            "nearest_ink_endpoint_distance": self.nearest.map(|(d, _)| d),
            "ink_opacity_histogram_8_bins": self.histogram,
        })
    }
}

struct Literal<'a> {
    text: &'a str,
    layout_box: Rect,
    dip: i32,
    weight: i32,
    center: bool,
}

unsafe fn scan(
    dc: HDC,
    r: Rect,
    background: COLORREF,
    ideal_ink: COLORREF,
    label: &str,
    dpi: u32,
    text: Literal<'_>,
) -> Result<MeasuredRegion, String> {
    if r.w <= 0 || r.h <= 0 || i64::from(r.w) * i64::from(r.h) > MAX_PROBE_PIXELS as i64 {
        return Err(format!("Unexpected native evidence extent for {label}."));
    }
    let stage = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate bounded local pixels for {label}."))?;
    let reference = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate an independent glyph reference for {label}."))?;
    if BitBlt(stage.dc, r.x, r.y, r.w, r.h, dc, r.x, r.y, SRCCOPY) == 0
        || !crate::motion_surface::fill(reference.dc, r, background)
    {
        return Err(format!(
            "Could not copy the real completed pixels for {label}."
        ));
    }

    let font = paint::font(dpi, text.dip, text.weight);
    if font.is_null() {
        return Err(format!(
            "Could not allocate the independent label font for {label}."
        ));
    }
    let previous = SelectObject(reference.dc, font);
    if previous.is_null() || previous as isize == -1 {
        DeleteObject(font);
        return Err(format!(
            "Could not select the independent label font for {label}."
        ));
    }
    SetBkMode(reference.dc, TRANSPARENT as i32);
    SetTextColor(reference.dc, ideal_ink);
    let literal = wide(text.text);
    let mut box_rect = text.layout_box.win();
    let drawn = DrawTextW(
        reference.dc,
        literal.as_ptr(),
        (literal.len() - 1) as i32,
        &mut box_rect,
        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | if text.center { DT_CENTER } else { DT_LEFT },
    ) > 0;
    SelectObject(reference.dc, previous);
    DeleteObject(font);
    if !drawn {
        return Err(format!(
            "Could not draw the independent literal for {label}."
        ));
    }

    // Full resolution samples keep thin/odd-row strokes. This is outside
    // timing benchmarks and the private client crop is never written out.
    let mut measured = MeasuredRegion::default();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let pixel = GetPixel(stage.dc, x, y);
            let expected = GetPixel(reference.dc, x, y);
            if pixel == CLR_INVALID || expected == CLR_INVALID {
                return Err(format!("A completed {label} pixel is not readable."));
            }
            measured.observe(pixel, expected, background, ideal_ink);
        }
    }
    if !measured.passes() {
        return Err(format!(
            "{label} failed actual glyph/contrast (base={}, desired ink={}, minimum contrast={MIN_CONTRAST:.1}): {}.",
            hex(background),
            hex(ideal_ink),
            measured.report(),
        ));
    }
    Ok(measured)
}

unsafe fn verify_landing(
    h: HWND,
    client: Rect,
    offline: Rect,
    telegram: Rect,
    p: Palette,
    dpi: u32,
    lang: Language,
) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let base = if p.dark && !p.high_contrast {
        crate::theme::color(0x141517)
    } else {
        p.surface
    };
    let x = client.x + paint::px(dpi, 12);
    let y = client.y + client.h / 2;
    if !client.contains(x, y) || GetPixel(view.1, x, y) != p.background {
        return Err("Welcome did not replace and paint the client background.".into());
    }
    let offline_pixels = scan(
        view.1,
        offline,
        base,
        p.primary,
        "Local Drive link",
        dpi,
        Literal {
            text: lang.text("Open local Drive instead", "Открыть локальный диск"),
            layout_box: offline,
            dip: 12,
            weight: 400,
            center: true,
        },
    )?;
    let button_area = telegram.inset(paint::px(dpi, 14), paint::px(dpi, 4));
    let telegram_pixels = scan(
        view.1,
        button_area,
        p.primary,
        p.primary_text,
        "Telegram button",
        dpi,
        Literal {
            text: lang.text("Continue with Telegram", "Продолжить с Telegram"),
            layout_box: telegram.inset(paint::px(dpi, 7), 0),
            dip: 12,
            weight: 600,
            center: true,
        },
    )?;
    Ok(json!({
        "background_probe_matches": true,
        "offline_link": offline_pixels.report(),
        "telegram_button": telegram_pixels.report(),
        "open_offline_width_px": offline.w,
        "open_offline_height_px": offline.h,
        "targets_non_overlapping": true,
    }))
}

unsafe fn verify_drive_header(h: HWND, layout: Layout, p: Palette) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let (ico, title) = layout.header_brand_rects();
    if !inside(layout.client, ico) || !inside(layout.client, title) || !separated(ico, title) {
        return Err("The continued Drive did not show a bounded header brand.".into());
    }
    // Full exact HICON/title comparisons are in the separate brand observer.
    // Here verify the actual Drive transition replaced Welcome with title ink.
    let title = scan(
        view.1,
        title,
        p.background,
        p.text,
        "Continued Drive title",
        layout.dpi,
        Literal {
            text: "RE-TeleDrive",
            layout_box: title,
            dip: if layout.nav >= layout.p(256) { 24 } else { 21 },
            weight: 600,
            center: false,
        },
    )?;
    Ok(title.report())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_pair_coordinates_are_exact_and_bounded() {
        let packed = point_param(17, 431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (17, 431));
        let packed = point_param(-17, -431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (-17, -431));
        assert_eq!(point_param(32768, 5), None);
    }

    #[test]
    fn target_bounds_reject_overlap_or_a_clipped_click() {
        let outer = Rect::new(12, 12, 150, 160);
        let a = Rect::new(20, 20, 110, 30);
        assert!(inside(outer, a));
        assert_eq!(midpoint(a), (75, 35));
        assert!(separated(a, Rect::new(20, 50, 110, 30)));
        assert!(!separated(a, Rect::new(20, 49, 110, 30)));
        assert!(!inside(outer, Rect::new(20, 11, 110, 30)));
    }

    #[test]
    fn color_metric_distinguishes_exact_background_from_readable_ink() {
        assert_eq!(rgb_distance(0x123456, 0x123457), 1);
        assert_eq!(measure_contrast(0x000000, 0xffffff), 21.0);
        assert_eq!(measure_contrast(0xabcabc, 0xabcabc), 1.0);
        assert!(measure_contrast(0x141517, 0x2c2d30) < 3.0);
        assert!(measure_contrast(0x141517, 0xa8c7fa) > 3.0);
    }

    fn fixture(actual: impl Fn(usize) -> COLORREF) -> MeasuredRegion {
        let mut observed = MeasuredRegion::default();
        for i in 0..256 {
            let expected = if (100..124).contains(&i) {
                0xd0d0d0
            } else {
                0x101010
            };
            observed.observe(actual(i), expected, 0x101010, 0xffffff);
        }
        observed
    }

    #[test]
    fn admits_adequate_coverage_without_any_near_opaque_font_pixel() {
        let stats = fixture(|i| {
            if (100..124).contains(&i) {
                0xa0a0a0
            } else {
                0x101010
            }
        });
        assert!(stats.passes());
        assert_eq!(stats.overlap, 24);
        assert!(stats.nearest.unwrap().0 > 18);
        assert!(stats.color_contrast >= MIN_CONTRAST);
    }

    #[test]
    fn rejects_matching_but_unreadable_glyphs_and_shifted_decorative_pixels() {
        let dim = fixture(|i| {
            if (100..124).contains(&i) {
                0x333333
            } else {
                0x101010
            }
        });
        assert_eq!(dim.overlap, 24);
        assert_eq!(dim.ink_matches, 24);
        assert_eq!(dim.readable, 0);
        assert!(!dim.passes());

        let shifted = fixture(|i| {
            if (130..154).contains(&i) {
                0xb0b0b0
            } else {
                0x101010
            }
        });
        assert_eq!(shifted.foreground, 24);
        assert_eq!(shifted.overlap, 0);
        assert!(!shifted.passes());

        let wrong_hue = fixture(|i| {
            if (100..124).contains(&i) {
                0x00e0ff
            } else {
                0x101010
            }
        });
        assert_eq!(wrong_hue.overlap, 24);
        assert_eq!(wrong_hue.ink_matches, 0);
        assert!(!wrong_hue.passes());
    }
}
