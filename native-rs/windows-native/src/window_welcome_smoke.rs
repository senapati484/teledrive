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
                if !landing_endpaint {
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
                let landing = verify_landing(h, client, offline, telegram, s.colors, dpi)?;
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

struct MeasuredRegion {
    samples: usize,
    base_matches: usize,
    ink_matches: usize,
    color_contrast: f64,
}
impl MeasuredRegion {
    fn report(&self) -> Value {
        json!({
            "samples": self.samples,
            "background_samples": self.base_matches,
            "ink_samples": self.ink_matches,
            "sampled_color_contrast": self.color_contrast,
        })
    }
}

fn rgb_distance(a: COLORREF, b: COLORREF) -> u32 {
    [0, 8, 16]
        .into_iter()
        .map(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255))
        .sum()
}

unsafe fn scan(
    dc: HDC,
    r: Rect,
    background: COLORREF,
    ideal_ink: COLORREF,
    label: &str,
) -> Result<MeasuredRegion, String> {
    if r.w <= 0 || r.h <= 0 || i64::from(r.w) * i64::from(r.h) > MAX_PROBE_PIXELS as i64 {
        return Err(format!("Unexpected native evidence extent for {label}."));
    }
    let stage = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate bounded local pixels for {label}."))?;
    if BitBlt(stage.dc, r.x, r.y, r.w, r.h, dc, r.x, r.y, SRCCOPY) == 0 {
        return Err(format!(
            "Could not copy the real completed pixels for {label}."
        ));
    }

    // Sampling is untimed and applies only to a bounded in-process GDI copy
    // of our completed client. Do not save the copy or sample the desktop.
    let (mut samples, mut base_matches, mut ink_matches) = (0, 0, 0);
    let mut strongest = 0.0f64;
    let mut nearest = u32::MAX;
    for y in (r.y..r.bottom()).step_by(2) {
        for x in (r.x..r.right()).step_by(2) {
            let pixel = GetPixel(stage.dc, x, y);
            if pixel == CLR_INVALID {
                return Err(format!("A completed {label} pixel is not readable."));
            }
            samples += 1;
            if pixel == background {
                base_matches += 1;
            }
            let distance = rgb_distance(pixel, ideal_ink);
            if distance <= 18 && pixel != background {
                ink_matches += 1;
                if distance <= nearest {
                    nearest = distance;
                    strongest = measure_contrast(pixel, background);
                }
            }
        }
    }
    // Actual ink still needs to be legible, not blank or decorative color.
    if base_matches < samples / 3 || ink_matches < 3 || strongest < 3.0 {
        return Err(format!(
            "{label} failed actual paint/contrast: samples={samples}, background={base_matches}, ink={ink_matches}, contrast={strongest:.2}."
        ));
    }
    Ok(MeasuredRegion {
        samples,
        base_matches,
        ink_matches,
        color_contrast: strongest,
    })
}

unsafe fn verify_landing(
    h: HWND,
    client: Rect,
    offline: Rect,
    telegram: Rect,
    p: Palette,
    dpi: u32,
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
    let offline_pixels = scan(view.1, offline, base, p.primary, "Local Drive link")?;
    let button_area = telegram.inset(paint::px(dpi, 14), paint::px(dpi, 4));
    let telegram_pixels = scan(
        view.1,
        button_area,
        p.primary,
        p.primary_text,
        "Telegram button",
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
    let title = scan(view.1, title, p.background, p.text, "Continued Drive title")?;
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
}
