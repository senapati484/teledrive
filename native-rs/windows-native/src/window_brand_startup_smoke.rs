// SPDX-License-Identifier: GPL-3.0-only
//! Read-only evidence on a disposable offline launch of the packaged Win32
//! executable. Deliberately never shows, focuses, repaints or moves the HWND.
use super::*;
use serde_json::{Value, json};
use windows_sys::Win32::{
    Foundation::{COLORREF, SIZE},
    System::{
        LibraryLoader::FindResourceW,
        Threading::{GetStartupInfoW, STARTF_USESHOWWINDOW, STARTUPINFOW},
    },
    UI::HiDpi::GetSystemMetricsForDpi,
};

const GROUP: *const u16 = 101usize as *const u16;
const RT_GROUP_ICON: *const u16 = 14usize as *const u16;
const TITLE: &str = "RE-TeleDrive";
const LIMIT: Duration = Duration::from_secs(6);
const RESTORE_LIMIT: Duration = Duration::from_secs(15);
const STABLE_WINDOW: Duration = Duration::from_millis(175);
const MAX_PIXELS: usize = 512 * 256;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Scenario {
    VisibleFresh,
    VisibleDark,
    VisibleLight,
    AutostartHiddenDark,
    AutostartRestoredDark,
}
impl Scenario {
    pub(super) fn from_environment() -> Result<Option<Self>, String> {
        std::env::var_os("RE_TELEDRIVE_BRAND_STARTUP_SYNTHETIC")
            .map(|word| {
                word.to_str()
                    .and_then(Self::parse)
                    .ok_or_else(|| "Unknown isolated native brand/startup proof scenario.".into())
            })
            .transpose()
    }
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "visible-fresh" => Self::VisibleFresh,
            "visible-dark" => Self::VisibleDark,
            "visible-light" => Self::VisibleLight,
            "autostart-hidden-dark" => Self::AutostartHiddenDark,
            "autostart-restored-dark" => Self::AutostartRestoredDark,
            _ => return None,
        })
    }
    pub(super) const fn wants_autostart(self) -> bool {
        matches!(
            self,
            Self::AutostartHiddenDark | Self::AutostartRestoredDark
        )
    }
    const fn name(self) -> &'static str {
        match self {
            Self::VisibleFresh => "visible-fresh",
            Self::VisibleDark => "visible-dark",
            Self::VisibleLight => "visible-light",
            Self::AutostartHiddenDark => "autostart-hidden-dark",
            Self::AutostartRestoredDark => "autostart-restored-dark",
        }
    }
    const fn saved_start_minimized(self) -> bool {
        !matches!(self, Self::VisibleFresh)
    }
    const fn theme(self) -> Theme {
        match self {
            Self::VisibleDark | Self::AutostartHiddenDark | Self::AutostartRestoredDark => {
                Theme::Dark
            }
            Self::VisibleLight => Theme::Light,
            Self::VisibleFresh => Theme::System,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Shown {
    Hidden,
    Minimized,
    Visible,
}
impl Shown {
    const fn from_flags(visible: bool, iconic: bool) -> Self {
        match (visible, iconic) {
            (_, true) => Self::Minimized,
            (true, false) => Self::Visible,
            (false, false) => Self::Hidden,
        }
    }
}

pub(super) struct BrandStartupSmoke {
    scenario: Scenario,
    started: Instant,
    first_intended: Option<Instant>,
    ever_shown: bool,
    // Same process-owned HWND must survive actual user reactivation.
    hidden_for_reopen: Option<(HWND, Instant)>,
    startup_flags: u32,
    startup_show: u16,
}
impl BrandStartupSmoke {
    pub(super) fn new(scenario: Scenario) -> Self {
        let mut startup = STARTUPINFOW {
            cb: size_of::<STARTUPINFOW>() as u32,
            ..Default::default()
        };
        unsafe { GetStartupInfoW(&mut startup) };
        Self {
            scenario,
            started: Instant::now(),
            first_intended: None,
            ever_shown: false,
            hidden_for_reopen: None,
            startup_flags: startup.dwFlags,
            startup_show: startup.wShowWindow,
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        startup_decided: bool,
        brand_presented: bool,
    ) -> Result<Option<Value>, String> {
        let frame = s.ctl.snapshot();
        if s.smoke || frame.mode != crate::state::Mode::Offline || IsWindow(h) == 0 {
            return Err("Brand/startup proof requires the normal, offline packaged HWND.".into());
        }
        let show = Shown::from_flags(IsWindowVisible(h) != 0, IsIconic(h) != 0);
        self.ever_shown |= show != Shown::Hidden;
        let tray = s
            .desktop
            .tray
            .as_ref()
            .is_some_and(crate::desktop_platform::TrayIcon::is_installed);
        let ready = frame.ready && frame.catalog_loaded && frame.auth == Auth::Ready;
        let awaiting_reopen = self.hidden_for_reopen.is_some();
        if let Some((original, at)) = self.hidden_for_reopen {
            if original != h {
                return Err("Reopen replaced the original process-owned HWND.".into());
            }
            if at.elapsed() >= RESTORE_LIMIT {
                return Err(format!(
                    "Ordinary reopen did not restore the same HWND: visible/iconic={show:?}, completed brand paint={brand_presented}."
                ));
            }
        } else if self.started.elapsed() >= LIMIT {
            return Err(format!(
                "Normal Win32 startup proof timed out: decision={startup_decided}, ready={ready}, visible/iconic={show:?}, completed brand paint={brand_presented}."
            ));
        }
        // The no-tray fallback is not a passing hidden test: the workflow
        // can explicitly report an unavailable notification-area fixture.
        let expected = if self.scenario.wants_autostart() && !awaiting_reopen {
            if startup_decided && (!tray || self.ever_shown) {
                return Err(format!(
                    "Autostart fixture never stayed hidden (installed tray={tray}, visible/iconic={show:?})."
                ));
            }
            Shown::Hidden
        } else {
            Shown::Visible
        };
        if !startup_decided || !ready || show != expected {
            self.first_intended = None;
            return Ok(None);
        }
        if frame.theme != self.scenario.theme()
            || frame.desktop.start_minimized != self.scenario.saved_start_minimized()
        {
            return Err(format!(
                "CI startup profile did not actually load the expected theme ({}) and Start minimized={}.",
                self.scenario.theme().as_str(),
                self.scenario.saved_start_minimized()
            ));
        }
        if read_edit(h, 80) != TITLE {
            return Err("Native HWND caption was not RE-TeleDrive.".into());
        }
        if expected == Shown::Visible
            && (!brand_presented || frame.scope != Scope::Drive || s.ctl.has_pending())
        {
            self.first_intended = None;
            return Ok(None);
        }
        if self
            .first_intended
            .get_or_insert_with(Instant::now)
            .elapsed()
            < STABLE_WINDOW
        {
            return Ok(None);
        }

        if self.scenario == Scenario::AutostartRestoredDark && !awaiting_reopen {
            // The observer never calls ShowWindow or posts an activation.
            // The hosted parent launches the normal, uninstrumented EXE.
            self.hidden_for_reopen = Some((h, Instant::now()));
            self.first_intended = None;
            writeln!(
                std::io::stderr().lock(),
                "Native startup smoke: hidden HWND ready for ordinary reopen"
            )
            .map_err(|_| "Could not signal the hidden native reopen fixture.".to_owned())?;
            return Ok(None);
        }

        let dpi = effective_dpi(h, s.depth);
        let view = WindowDc::open(h)?;
        let (small, big) = verify_window_icons(h, view.0, dpi)?;
        let mut evidence = json!({
            "schema": 1,
            "scenario": self.scenario.name(),
            "status": "passed",
            "ordinary_startup_path": true,
            "auth": "offline_ready",
            "startup_decided": true,
            "saved_start_minimized": frame.desktop.start_minimized,
            "theme": frame.theme.as_str(),
            "painted_theme": if s.colors.dark { "dark" } else { "light" },
            "visible": show == Shown::Visible,
            "minimized": show == Shown::Minimized,
            "tray_installed": tray,
            "visible_or_iconic_sample_observed": self.ever_shown,
            "hidden_before_restore": awaiting_reopen,
            "same_hwnd_after_restore": awaiting_reopen,
            "startup_info_flags": self.startup_flags,
            "startup_info_show_window_code": self.startup_show,
            "startup_info_uses_show_window": self.startup_flags & STARTF_USESHOWWINDOW != 0,
            "dpi": dpi,
            "hwnd_caption": TITLE,
            "hwnd_small_icon_pixels": small,
            "hwnd_big_icon_pixels": big,
        });
        if expected == Shown::Visible {
            let layout = s.layout(h);
            if layout.dpi != dpi
                || s.colors.dark != Palette::for_theme(frame.theme).dark
                || s.colors.high_contrast
            {
                return Err(
                    "Brand fixture did not realize the requested normal Windows theme/DPI.".into(),
                );
            }
            evidence["brand"] = verify_presented_brand(h, s.edit, view.0, layout, frame, s.colors)?;
        }
        Ok(Some(evidence))
    }
}

struct WindowDc(HDC, HWND);
impl WindowDc {
    unsafe fn open(hwnd: HWND) -> Result<Self, String> {
        let dc = GetDC(hwnd);
        if dc.is_null() {
            return Err("Could not inspect the isolated HWND device context.".into());
        }
        Ok(Self(dc, hwnd))
    }
}
impl Drop for WindowDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(self.1, self.0) };
    }
}

struct Raster {
    dc: HDC,
    dib: HBITMAP,
    old: HGDIOBJ,
    bytes: *mut u32,
    width: i32,
    height: i32,
    pixels: usize,
}
impl Raster {
    unsafe fn new(dst: HDC, width: i32, height: i32) -> Result<Self, String> {
        let error = || "Could not allocate a bounded native startup probe.".to_owned();
        let pixels = usize::try_from(width)
            .ok()
            .zip(usize::try_from(height).ok())
            .and_then(|(w, h)| w.checked_mul(h))
            .filter(|n| (1..=MAX_PIXELS).contains(n))
            .ok_or_else(error)?;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = CreateCompatibleDC(dst);
        if dc.is_null() {
            return Err(error());
        }
        let mut raster = Self {
            dc,
            dib: null_mut(),
            old: null_mut(),
            bytes: null_mut(),
            width,
            height,
            pixels,
        };
        let mut ptr = null_mut();
        raster.dib = CreateDIBSection(dst, &info, DIB_RGB_COLORS, &mut ptr, null_mut(), 0);
        if raster.dib.is_null() || ptr.is_null() {
            return Err(error());
        }
        raster.bytes = ptr.cast();
        let old = SelectObject(raster.dc, raster.dib);
        if old.is_null() || old as isize == -1 {
            return Err(error());
        }
        raster.old = old;
        Ok(raster)
    }
    unsafe fn clear(&self, background: COLORREF) -> Result<(), String> {
        let brush = CreateSolidBrush(background);
        if brush.is_null() {
            return Err("Could not initialize a native startup probe background.".into());
        }
        let filled = FillRect(
            self.dc,
            &Rect::new(0, 0, self.width, self.height).win(),
            brush,
        );
        DeleteObject(brush);
        if filled == 0 {
            return Err("Could not initialize a native startup probe background.".into());
        }
        Ok(())
    }
    unsafe fn capture(&self, window: HDC, source: Rect) -> Result<(), String> {
        if source.w != self.width
            || source.h != self.height
            || BitBlt(
                self.dc,
                0,
                0,
                self.width,
                self.height,
                window,
                source.x,
                source.y,
                SRCCOPY,
            ) == 0
        {
            return Err("Could not read the isolated, finished native brand region.".into());
        }
        Ok(())
    }
    fn rgb(&self) -> Result<&[u32], String> {
        if unsafe { GdiFlush() } == 0 {
            return Err("Could not synchronize a native startup probe.".into());
        }
        // DIB is live and selected until Drop; matching and reads do not
        // mutate it or trigger HWND painting.
        Ok(unsafe { std::slice::from_raw_parts(self.bytes, self.pixels) })
    }
}
impl Drop for Raster {
    fn drop(&mut self) {
        unsafe {
            if !self.old.is_null() {
                SelectObject(self.dc, self.old);
            }
            if !self.dib.is_null() {
                DeleteObject(self.dib);
            }
            DeleteDC(self.dc);
        }
    }
}
struct PeIcon(HICON);
impl PeIcon {
    unsafe fn load(width: i32, height: i32) -> Result<Self, String> {
        let module = GetModuleHandleW(null());
        if module.is_null() || FindResourceW(module, GROUP, RT_GROUP_ICON).is_null() {
            return Err("Custom group icon #101 is missing from the packaged PE.".into());
        }
        let raw = LoadImageW(module, GROUP, IMAGE_ICON, width, height, LR_DEFAULTCOLOR) as HICON;
        if raw.is_null() {
            return Err("Could not load the custom PE icon reference size.".into());
        }
        Ok(Self(raw))
    }
}
impl Drop for PeIcon {
    fn drop(&mut self) {
        unsafe { DestroyIcon(self.0) };
    }
}
struct ProbeFont(HFONT);
impl Drop for ProbeFont {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}

const fn dib_rgb(color: COLORREF) -> u32 {
    (color & 0x00ff00) | ((color & 0xff) << 16) | ((color >> 16) & 0xff)
}
fn variants(bg: COLORREF, reference: &[u32], actual: &[u32]) -> (usize, usize) {
    let mut ink = 0;
    let mut mismatch = reference.len().abs_diff(actual.len());
    let clear = dib_rgb(bg);
    for (&expected, &observed) in reference.iter().zip(actual) {
        let expected = expected & 0x00ff_ffff;
        ink += usize::from(expected != clear);
        mismatch += usize::from(observed & 0x00ff_ffff != expected);
    }
    (ink, mismatch)
}
unsafe fn check(
    bg: COLORREF,
    reference: &Raster,
    actual: &Raster,
    what: &str,
) -> Result<usize, String> {
    let (ink, mismatch) = variants(bg, reference.rgb()?, actual.rgb()?);
    if ink < 12 || mismatch != 0 {
        return Err(format!(
            "{what} did not match painted native RGB: {mismatch} differing pixels, {ink} non-background reference pixels, box {}×{}.",
            reference.width, reference.height
        ));
    }
    Ok(ink)
}
unsafe fn draw_icon(target: &Raster, icon: HICON, background: COLORREF) -> Result<(), String> {
    target.clear(background)?;
    if icon.is_null()
        || DrawIconEx(
            target.dc,
            0,
            0,
            icon,
            target.width,
            target.height,
            0,
            null_mut(),
            DI_NORMAL | DI_NOMIRROR,
        ) == 0
    {
        return Err("Native icon could not draw into the probe raster.".into());
    }
    Ok(())
}
unsafe fn verify_window_icons(h: HWND, dc: HDC, dpi: u32) -> Result<(usize, usize), String> {
    let mut evidence = [0; 2];
    for (i, (kind, cx, cy, nominal)) in [
        (ICON_SMALL, SM_CXSMICON, SM_CYSMICON, 16),
        (ICON_BIG, SM_CXICON, SM_CYICON, 32),
    ]
    .into_iter()
    .enumerate()
    {
        let dim = |index| {
            let size = GetSystemMetricsForDpi(index, dpi);
            if (1..=256).contains(&size) {
                size
            } else {
                (i64::from(nominal) * i64::from(dpi) / 96).clamp(1, 256) as i32
            }
        };
        let (w, hgt) = (dim(cx), dim(cy));
        let actual = Raster::new(dc, w, hgt)?;
        let reference = Raster::new(dc, w, hgt)?;
        let embedded = PeIcon::load(w, hgt)?;
        let installed = SendMessageW(h, WM_GETICON, kind as usize, dpi as isize) as HICON;
        // The real WM_GETICON result is Windows-owned by this app. Never free it.
        // Colorful opaque and transparent source evidence; the clean backdrop
        // is exactly the same for both independent DrawIconEx operations.
        let bg = 0x0017_2b54;
        draw_icon(&reference, embedded.0, bg)?;
        draw_icon(&actual, installed, bg)?;
        evidence[i] = check(bg, &reference, &actual, "The live HWND's PE icon")?;
    }
    Ok((evidence[0], evidence[1]))
}

fn contained(outer: Rect, inner: Rect) -> bool {
    inner.w > 0
        && inner.h > 0
        && outer.contains(inner.x, inner.y)
        && outer.contains(inner.right() - 1, inner.bottom() - 1)
}
fn disjoint(a: Rect, b: Rect) -> bool {
    a.w <= 0
        || a.h <= 0
        || b.w <= 0
        || b.h <= 0
        || a.right() <= b.x
        || b.right() <= a.x
        || a.bottom() <= b.y
        || b.bottom() <= a.y
}
fn center(rect: Rect) -> (i32, i32) {
    (rect.x + rect.w / 2, rect.y + rect.h / 2)
}
unsafe fn verify_presented_brand(
    h: HWND,
    edit: HWND,
    dc: HDC,
    layout: Layout,
    frame: &Snapshot,
    palette: Palette,
) -> Result<Value, String> {
    let (icon, title) = layout.header_brand_rects();
    let brand = Rect::new(layout.client.x, layout.client.y, layout.nav, layout.header);
    if !contained(layout.client, brand)
        || !contained(brand, icon)
        || !contained(brand, title)
        || icon.w != layout.p(32)
        || icon.h != layout.p(32)
        || icon.right() >= title.x
    {
        return Err("The sidebar brand icon/title geometry was clipped or overlapped.".into());
    }
    for (rect, expected) in [
        (layout.hover_rect(Hit::New), Hit::New),
        (Some(layout.search), Hit::Search),
        (layout.hover_rect(Hit::Nav(0)), Hit::Nav(0)),
        (layout.hover_rect(Hit::Theme), Hit::Theme),
        (layout.hover_rect(Hit::Settings), Hit::Settings),
        (layout.hover_rect(Hit::AccountAvatar), Hit::AccountAvatar),
    ] {
        let rect = rect.ok_or("An adjacent native brand control is missing.")?;
        let (x, y) = center(rect);
        if !disjoint(brand, rect) || layout.hit(x, y, frame) != expected {
            return Err(format!(
                "Brand geometry overlaps or changes the adjacent {expected:?} hitbox."
            ));
        }
    }
    for rect in [icon, title] {
        for (x, y) in [
            (rect.x, rect.y),
            center(rect),
            (rect.right() - 1, rect.bottom() - 1),
        ] {
            if layout.hit(x, y, frame) != Hit::Brand {
                return Err(
                    "Some of the painted brand no longer routes to the Drive header.".into(),
                );
            }
        }
    }
    let native_edit = child_rect(h, edit)
        .ok_or("Could not locate the actual native Search EDIT beside the brand.")?;
    if IsWindowVisible(edit) == 0
        || native_edit != layout.edit()
        || !disjoint(brand, native_edit)
        || !contained(layout.search, native_edit)
    {
        return Err("The real native Search EDIT overlaps the brand or its own pill.".into());
    }

    // Independently load the raw PE group at the physical sidebar icon size.
    // Compare the entire region, including formerly transparent pixels.
    let want_icon = Raster::new(dc, icon.w, icon.h)?;
    let have_icon = Raster::new(dc, icon.w, icon.h)?;
    let embedded = PeIcon::load(icon.w, icon.h)?;
    draw_icon(&want_icon, embedded.0, palette.background)?;
    have_icon.capture(dc, icon)?;
    let icon_ink = check(
        palette.background,
        &want_icon,
        &have_icon,
        "The presented sidebar PE icon",
    )?;

    // Draw the complete expected literal with no ellipsis in an independent
    // raster. A title measure also proves the renderer's slot can fit it.
    let want_text = Raster::new(dc, title.w, title.h)?;
    let have_text = Raster::new(dc, title.w, title.h)?;
    let title_dip = if layout.nav >= layout.p(256) { 24 } else { 21 };
    let title_font = ProbeFont(paint::font(layout.dpi, title_dip, 600));
    if title_font.0.is_null() {
        return Err("Could not create a reference font for the full RE-TeleDrive title.".into());
    }
    want_text.clear(palette.background)?;
    let old_font = SelectObject(want_text.dc, title_font.0);
    if old_font.is_null() || old_font as isize == -1 {
        return Err("Could not select the reference title font.".into());
    }
    let title_glyphs = wide(TITLE);
    let mut extent = SIZE::default();
    let measured = GetTextExtentPoint32W(
        want_text.dc,
        title_glyphs.as_ptr(),
        TITLE.len() as i32,
        &mut extent,
    ) != 0;
    let mut full = Rect::new(0, 0, title.w, title.h).win();
    SetBkMode(want_text.dc, TRANSPARENT as i32);
    SetTextColor(want_text.dc, palette.text);
    let drew = DrawTextW(
        want_text.dc,
        title_glyphs.as_ptr(),
        TITLE.len() as i32,
        &mut full,
        DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_LEFT,
    ) > 0;
    SelectObject(want_text.dc, old_font);
    if !measured
        || !drew
        || extent.cx <= 0
        || extent.cy <= 0
        || extent.cx >= title.w
        || extent.cy > title.h
    {
        return Err(format!(
            "Complete literal {TITLE} ({}×{} px) does not fit the sidebar title slot ({}×{} px).",
            extent.cx, extent.cy, title.w, title.h
        ));
    }
    have_text.capture(dc, title)?;
    let title_ink = check(
        palette.background,
        &want_text,
        &have_text,
        "The complete presented RE-TeleDrive sidebar title",
    )?;

    Ok(json!({
        "presented_after_end_paint": true,
        "title": TITLE,
        "icon_source": "PE RT_GROUP_ICON #101",
        "icon_pixels_compared": icon.w * icon.h,
        "icon_ink_pixels": icon_ink,
        "title_pixels_compared": title.w * title.h,
        "title_ink_pixels": title_ink,
        "title_available_px": title.w,
        "title_advance_px": extent.cx,
        "adjacent_hitboxes_intact": true,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_scenarios_require_independent_profile_and_launch_conditions() {
        assert_eq!(Scenario::parse("visible-dark "), None);
        let clean = Scenario::parse("visible-fresh").unwrap();
        assert_eq!(clean.theme(), Theme::System);
        assert!(!clean.saved_start_minimized() && !clean.wants_autostart());
        for (case, theme, autostart) in [
            ("visible-dark", Theme::Dark, false),
            ("visible-light", Theme::Light, false),
            ("autostart-hidden-dark", Theme::Dark, true),
            ("autostart-restored-dark", Theme::Dark, true),
        ] {
            let scenario = Scenario::parse(case).unwrap();
            assert_eq!(scenario.name(), case);
            assert_eq!(scenario.theme(), theme);
            assert_eq!(scenario.wants_autostart(), autostart);
            assert!(scenario.saved_start_minimized());
        }
    }

    #[test]
    fn an_iconic_window_even_if_visible_is_not_a_normal_or_background_window() {
        assert_eq!(Shown::from_flags(true, true), Shown::Minimized);
        assert_eq!(Shown::from_flags(false, true), Shown::Minimized);
        assert_eq!(Shown::from_flags(true, false), Shown::Visible);
        assert_eq!(Shown::from_flags(false, false), Shown::Hidden);
    }

    #[test]
    fn bounds_accept_touching_edges_but_never_partial_overlap_or_empty_content() {
        let header = Rect::new(10, 3, 200, 60);
        assert!(contained(header, Rect::new(10, 3, 200, 60)));
        assert!(!contained(header, Rect::new(9, 3, 200, 60)));
        assert!(!contained(header, Rect::new(10, 3, 201, 60)));
        assert!(!contained(header, Rect::new(10, 3, 0, 10)));
        assert!(disjoint(header, Rect::new(210, 3, 100, 60)));
        assert!(!disjoint(header, Rect::new(209, 3, 100, 60)));
    }

    #[test]
    fn rgb_proof_ignores_reserved_byte_but_rejects_changed_color_and_length() {
        let rgb = dib_rgb(0x0017_2b54);
        assert_eq!(rgb, 0x0054_2b17);
        assert_eq!(
            variants(
                0x0017_2b54,
                &[rgb, 0xffffff],
                &[rgb | 0x5500_0000, 0xff00_0000 | 0xffffff]
            ),
            (1, 0)
        );
        assert_eq!(
            variants(0x0017_2b54, &[rgb, 0x00ff_ffff], &[rgb, 0x00fe_ffff, 0]),
            (1, 2)
        );
    }
}
