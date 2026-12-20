//! Real HWND input, app settings persistence, and a measured native entrance.
//! Opt-in only in offline smoke runs with disposable worker-owned profiles.
use super::*;
use crate::{motion::Frame, settings_model::Section, settings_panel::SettingsHit};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Begin,
    Opening,
    Appearance,
    ScrollDown,
    ScrollUp,
    SaveTheme,
    RapidSettings,
    LeavingCompactSection,
    Returning,
    RapidDrive,
    FilterHeld,
    FilterReleased,
    CategoryReflow,
    CategoryRestore,
    Search,
    Done,
}

#[derive(Default)]
pub(super) struct SettingsSmoke {
    stage: Stage,
    pub exercised: bool,
    pub verified_reopen: bool,
    pub motion_paints: usize,
    pub tab_paints: usize,
    pub scroll_intermediates: usize,
    pub reduced_verified: bool,
    pub rapid_settings_paints: usize,
    pub rapid_drive_paints: usize,
    pub rapid_settings_interruptions: usize,
    pub rapid_drive_interruptions: usize,
    pub rapid_settings_destination_moved: bool,
    pub rapid_drive_destination_moved: bool,
    rapid_panel_paint: Option<(Section, u64, Frame)>,
    rapid_body: Option<BurstBody>,
    rapid_previous_generation: Option<u64>,
    pub filter_press_paints: usize,
    pub filter_release_paints: usize,
    pub filter_reflow_verified: bool,
    rapid_index: usize,
    fixed_chrome: Vec<u32>,
    seen_settings: Option<Section>,
    seen_drive: Option<Scope>,
    chip_before: Vec<u32>,
    chip_rect: Option<Rect>,
    chip_row_before: Vec<Rect>,
    reduced_paint: bool,
    tab_early: Option<f32>,
    tab_late: bool,
    start: Option<Instant>,
    early_alpha: Option<f32>,
    late: bool,
}
struct BurstBody {
    generation: u64,
    alpha: f32,
    pixels: Vec<u32>,
    moved: bool,
}
impl SettingsSmoke {
    pub(super) fn phase(&self) -> String {
        format!("{:?} / rapid index {}", self.stage, self.rapid_index)
    }

    /// Seed resize evidence stays static. Only the separate real HWND route
    /// burst opts into measuring secondary empty-state entrances.
    pub fn permits_drive_empty_motion(&self) -> bool {
        self.stage == Stage::RapidDrive
    }

    pub fn has_started_animation(&self) -> bool {
        self.stage == Stage::Returning
    }
}

pub(super) fn forced_policy() -> Option<crate::motion::Policy> {
    if expected_reopen() {
        Some(crate::motion::Policy::Reduced)
    } else if is_exercise() {
        Some(crate::motion::Policy::Full)
    } else {
        None
    }
}

fn is_exercise() -> bool {
    std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").is_some()
}
fn expected_reopen() -> bool {
    std::env::var_os("RE_TELEDRIVE_EXPECT_DARK_REOPEN").is_some_and(|v| v == "1")
}
fn evidence_dir() -> Result<PathBuf, String> {
    let Some(dir) = std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR").map(PathBuf::from) else {
        return Err("Missing visual smoke output.".into());
    };
    if !dir.is_absolute() || !dir.is_dir() {
        return Err("The visual smoke directory is invalid.".into());
    }
    Ok(dir)
}

unsafe fn click(h: HWND, r: Rect) -> Result<(), String> {
    button_message(h, r, WM_LBUTTONUP)
}
unsafe fn button_message(h: HWND, r: Rect, message: u32) -> Result<(), String> {
    let x = r.x + r.w / 2;
    let y = r.y + r.h / 2;
    let position = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .ok_or("The settings smoke target is outside native mouse coordinates.")?;
    let packed = (position.0 as u16 as isize) | ((position.1 as u16 as isize) << 16);
    if PostMessageW(
        h,
        message,
        if message == WM_LBUTTONDOWN { 1 } else { 0 },
        packed,
    ) == 0
    {
        return Err("Could not send the settings smoke click.".into());
    }
    Ok(())
}
unsafe fn click_panel(h: HWND, s: &State, hit: SettingsHit) -> Result<(), String> {
    let l = s.settings_layout(h);
    let wanted = l
        .targets()
        .iter()
        .find(|target| target.hit == hit)
        .ok_or_else(|| format!("Settings smoke target missing: {hit:?}."))?;
    click(h, wanted.rect)
}
const RAPID_SECTIONS: [Section; 4] = [
    Section::Network,
    Section::General,
    Section::Backup,
    Section::Appearance,
];
const RAPID_DRIVE: [Scope; 4] = [Scope::Recent, Scope::Starred, Scope::Archived, Scope::Drive];

/// Sample the actual presented client HWND immediately after EndPaint.
/// Only sample fixed non-input chrome, never the desktop or other windows.
unsafe fn header_pixels(h: HWND, dpi: u32) -> Result<Vec<u32>, String> {
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not sample the Win32 client's fixed header.".into());
    }
    let p = |v| paint::px(dpi, v);
    let mut colors = Vec::with_capacity(256);
    for y in (17..48).step_by(3) {
        for x in (75..191).step_by(4) {
            colors.push(GetPixel(dc, p(x), p(y)));
        }
    }
    ReleaseDC(h, dc);
    if colors.contains(&u32::MAX) || colors.iter().all(|px| *px == colors[0]) {
        return Err("The presented fixed header was blank or could not be read.".into());
    }
    Ok(colors)
}
unsafe fn chip_pixels(h: HWND, rect: Rect) -> Result<Vec<u32>, String> {
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not read the rendered filter button.".into());
    }
    let points = [
        rect.y + rect.h / 4,
        rect.y + rect.h / 2,
        rect.y + rect.h * 3 / 4,
    ];
    let mut result = Vec::new();
    for y in points {
        for x in rect.x..rect.right() {
            result.push(GetPixel(dc, x, y));
        }
    }
    ReleaseDC(h, dc);
    if result.is_empty() || result.contains(&u32::MAX) {
        return Err("The actual filter pixels were unavailable.".into());
    }
    Ok(result)
}

unsafe fn copy_presented(h: HWND, s: &State, name: &str) -> Result<(), String> {
    let r = s.layout(h).client;
    crate::visual_evidence::capture(h, &evidence_dir()?.join(name), r.w, r.h, |dest| {
        let dc = GetDC(h);
        if dc.is_null() {
            return false;
        }
        let ok = BitBlt(dest, 0, 0, r.w, r.h, dc, 0, 0, SRCCOPY) != 0;
        ReleaseDC(h, dc);
        ok
    })
}

/// A bounded sample of actual displayed body pixels, after a completed
/// EndPaint (never a re-render used as evidence). The panel-specific crop
/// surrounds its label/icon rather than sampling white expanse or chrome.
unsafe fn burst_pixels(h: HWND, rect: Rect) -> Result<Vec<u32>, String> {
    if rect.w < 4 || rect.h < 4 {
        return Err("Rapid motion has no visible pane to sample.".into());
    }
    GdiFlush();
    let dc = GetDC(h);
    if dc.is_null() {
        return Err("Could not read the presented rapid-motion body.".into());
    }
    let mut pixels = Vec::with_capacity(576);
    let xstep = (rect.w / 24).max(1) as usize;
    let ystep = (rect.h / 22).max(1) as usize;
    for y in (rect.y..rect.bottom()).step_by(ystep) {
        for x in (rect.x..rect.right()).step_by(xstep) {
            pixels.push(GetPixel(dc, x, y));
        }
    }
    ReleaseDC(h, dc);
    if pixels.contains(&u32::MAX) || pixels.iter().all(|&p| p == 0x00ff_ffff) {
        return Err("Rapid motion sampled unavailable pixels or an all-white body.".into());
    }
    Ok(pixels)
}

fn burst_frame(
    smoke: &mut SettingsSmoke,
    generation: u64,
    sample: Frame,
    pixels: Vec<u32>,
) -> Result<bool, String> {
    if smoke
        .rapid_previous_generation
        .is_some_and(|prior| generation <= prior)
    {
        return Err("A previous mount was presented as the latest rapid destination.".into());
    }
    if pixels.iter().all(|px| *px == pixels[0]) || !(0.06..0.995).contains(&sample.opacity) {
        // The entering body's initial zero alpha can legitimately be all
        // sheet color. It cannot count as presentation evidence.
        return Ok(false);
    }
    match &mut smoke.rapid_body {
        Some(pane) if pane.generation == generation => {
            if sample.opacity > pane.alpha + 0.015 && pane.pixels != pixels {
                pane.moved = true;
            }
        }
        Some(_) => {
            return Err("Rapid motion accepted an unrequested extra pane generation.".into());
        }
        slot => {
            *slot = Some(BurstBody {
                generation,
                alpha: sample.opacity,
                pixels,
                moved: false,
            })
        }
    }
    Ok(true)
}

pub(super) unsafe fn record_presented(
    h: HWND,
    s: &mut State,
    empty_sample: Option<Frame>,
) -> Result<(), String> {
    match s.smoke_settings.stage {
        Stage::FilterHeld | Stage::FilterReleased => {
            let expected = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing stable filter rectangle.")?;
            let layout = s.layout(h);
            if layout.filter_press_rect(Hit::Category(0)) != Some(expected)
                || layout.hit(
                    expected.x + expected.w / 2,
                    expected.y + expected.h / 2,
                    s.ctl.snapshot(),
                ) != Hit::Category(0)
            {
                return Err("Animating the chip changed its fixed hit rectangle.".into());
            }
            if let Some((Hit::Category(0), scale)) = s.filter_press_frame()
                && (0.952..0.997).contains(&scale)
                && chip_pixels(h, expected)? != s.smoke_settings.chip_before
            {
                if s.smoke_settings.stage == Stage::FilterHeld {
                    if s.smoke_settings.filter_press_paints == 0 {
                        copy_presented(h, s, "filter-pressed.bmp")?;
                    }
                    s.smoke_settings.filter_press_paints += 1;
                } else {
                    s.smoke_settings.filter_release_paints += 1;
                }
            }
            return Ok(());
        }
        Stage::RapidSettings | Stage::RapidDrive => {}
        _ => return Ok(()),
    }
    if header_pixels(h, s.layout(h).dpi)? != s.smoke_settings.fixed_chrome {
        return Err("Fixed header pixels changed during rapid tab navigation.".into());
    }
    if s.smoke_settings.stage == Stage::RapidSettings {
        let Some((section, generation, sample)) = s.smoke_settings.rapid_panel_paint.take() else {
            return Ok(());
        };
        if s.settings.active != section || s.settings_entrance_generation() != Some(generation) {
            return Err("The Settings paint did not belong to the accepted section.".into());
        }
        if RAPID_SECTIONS.get(s.smoke_settings.rapid_index) != Some(&section) {
            return Ok(());
        }
        let l = s.settings_layout(h);
        let v = State::settings_body_rect(&l);
        let inset = paint::px(l.dpi, 8);
        let region = Rect::new(
            v.x + inset,
            v.y + inset,
            (v.w - inset * 2).min(paint::px(l.dpi, 450)),
            (v.h - inset * 2).min(paint::px(l.dpi, 170)),
        );
        if burst_frame(
            &mut s.smoke_settings,
            generation,
            sample,
            burst_pixels(h, region)?,
        )? {
            s.smoke_settings.rapid_settings_paints += 1;
            s.smoke_settings.seen_settings = Some(section);
        }
    } else {
        if s.motion_frame().is_some() {
            return Err("Ordinary sidebar navigation restarted the whole Drive outlet.".into());
        }
        let scope = s.ctl.snapshot().scope;
        if RAPID_DRIVE.get(s.smoke_settings.rapid_index) != Some(&scope) {
            return Ok(());
        }
        let Some(sample) = empty_sample else {
            return Ok(());
        };
        let generation = s
            .drive_empty_entrance_generation()
            .ok_or("An animated Drive empty-state paint had no accepted mount.")?;
        let l = s.layout(h);
        let list = l.list;
        let width = list.w.min(l.p(350));
        let height = list.h.min(l.p(180));
        let region = Rect::new(
            list.x + (list.w - width) / 2,
            list.y + (list.h - height) / 2,
            width,
            height,
        );
        if burst_frame(
            &mut s.smoke_settings,
            generation,
            sample,
            burst_pixels(h, region)?,
        )? {
            s.smoke_settings.rapid_drive_paints += 1;
            s.smoke_settings.seen_drive = Some(scope);
        }
    }
    Ok(())
}

unsafe fn drive_switch(h: HWND, s: &State, scope: Scope) -> Result<(), String> {
    let i = paint::NAV
        .iter()
        .position(|&candidate| candidate == scope)
        .ok_or("Rapid Drive smoke target was absent from the rail.")?;
    let rect = s
        .layout(h)
        .hover_rect(Hit::Nav(i))
        .ok_or("Rapid Drive smoke target had no rectangle.")?;
    click(h, rect)
}

fn chip_row(layout: Layout, snapshot: &Snapshot) -> Result<Vec<Rect>, String> {
    paint::CATEGORIES
        .iter()
        .enumerate()
        .map(|(i, _)| {
            let hit = Hit::Category(i);
            let r = layout
                .filter_press_rect(hit)
                .ok_or("File category did not fit at desktop size.")?;
            if layout.hit(r.x + r.w / 2, r.y + r.h / 2, snapshot) != hit {
                return Err("A reflowed button's painted center has the wrong hit target.".into());
            }
            Ok(r)
        })
        .collect()
}

// Called after both real resize and repaint evidence and outside the default
// move/size loop. It posts actual mouse/key messages, never invokes setters.
pub(super) unsafe fn advance(h: HWND, s: &mut State) -> Result<bool, String> {
    let reopen = expected_reopen();
    if !is_exercise() && !reopen {
        return Ok(true);
    }
    if reopen {
        if s.ctl.snapshot().theme != Theme::Dark {
            return Err("The second Windows process did not read the persisted dark theme.".into());
        }
        s.smoke_settings.verified_reopen = true;
    }
    if s.ctl.has_pending() {
        return Ok(false);
    }
    let frame = s.ctl.snapshot();
    match s.smoke_settings.stage {
        Stage::Begin => {
            let l = s.layout(h);
            let rect = l
                .hover_rect(Hit::Settings)
                .ok_or("Drive settings gear is missing.")?;
            click(h, rect)?;
            s.smoke_settings.stage = Stage::Opening;
        }
        Stage::Opening if frame.scope == Scope::Settings && s.settings_body_frame().is_none() => {
            click_panel(h, s, SettingsHit::Navigate(Section::Appearance))?;
            s.smoke_settings.stage = Stage::Appearance;
        }
        Stage::Appearance if s.settings.active == Section::Appearance => {
            if reopen {
                if s.settings_body_frame().is_some() {
                    return Err("A reduced-motion tab started an animation.".into());
                }
                if s.smoke_settings.reduced_paint {
                    s.smoke_settings.reduced_verified = true;
                    s.smoke_settings.stage = Stage::Done;
                    return Ok(true);
                }
            } else if s.settings_body_frame().is_none() {
                if s.smoke_settings.tab_paints < 2 || !s.smoke_settings.tab_late {
                    return Err(format!(
                        "Settings tab animation was not drawn in two distinct states: {} frames.",
                        s.smoke_settings.tab_paints
                    ));
                }
                if s.settings_layout(h).max_scroll < 20 {
                    return Err(
                        "Cannot exercise wheel scrolling: Appearance unexpectedly fits.".into(),
                    );
                }
                if PostMessageW(h, WM_MOUSEWHEEL, ((-120i16 as u16 as usize) << 16), 0) == 0 {
                    return Err("Could not send the Settings wheel test.".into());
                }
                s.smoke_settings.stage = Stage::ScrollDown;
            }
        }
        Stage::ScrollDown if s.settings.scroll > 0 => {
            if !s.settings_scroll_pending() {
                if s.smoke_settings.scroll_intermediates == 0 {
                    return Err("Settings wheel jumped without any intermediate position.".into());
                }
                if PostMessageW(h, WM_MOUSEWHEEL, (120usize << 16), 0) == 0 {
                    return Err("Could not reverse the Settings wheel test.".into());
                }
                s.smoke_settings.stage = Stage::ScrollUp;
            }
        }
        Stage::ScrollUp if s.settings.scroll == 0 && !s.settings_scroll_pending() => {
            click_panel(h, s, SettingsHit::SetTheme(Theme::Dark))?;
            s.smoke_settings.stage = Stage::SaveTheme;
        }
        Stage::SaveTheme if frame.theme == Theme::Dark => {
            let l = s.layout(h);
            let dc = GetDC(h);
            if dc.is_null() {
                return Ok(false);
            }
            let current = GetPixel(dc, paint::px(l.dpi, 5), paint::px(l.dpi, 5));
            ReleaseDC(h, dc);
            if current != s.colors.background {
                return Ok(false); // wait until WM_PAINT has presented the new theme
            }
            crate::visual_evidence::capture(
                h,
                &evidence_dir()?.join("settings-appearance.bmp"),
                l.client.w,
                l.client.h,
                |dc| {
                    s.paint_settings(h, dc);
                    true
                },
            )?;
            let settings = s.settings_layout(h);
            if settings.compact {
                return Err("Rapid sidebar smoke expected the ordinary desktop layout.".into());
            }
            s.smoke_settings.fixed_chrome = header_pixels(h, l.dpi)?;
            click_panel(h, s, SettingsHit::Navigate(RAPID_SECTIONS[0]))?;
            s.smoke_settings.rapid_index = 0;
            s.smoke_settings.stage = Stage::RapidSettings;
        }
        Stage::RapidSettings
            if s.smoke_settings.seen_settings
                == Some(RAPID_SECTIONS[s.smoke_settings.rapid_index]) =>
        {
            if let Some(&next) = RAPID_SECTIONS.get(s.smoke_settings.rapid_index + 1) {
                if s.settings_body_frame().is_none() {
                    return Err(
                        "The rapid Settings click did not interrupt an active visible pane.".into(),
                    );
                }
                let old = s
                    .smoke_settings
                    .rapid_body
                    .take()
                    .ok_or("Missing prior Settings body pixels.")?;
                s.smoke_settings.rapid_previous_generation = Some(old.generation);
                s.smoke_settings.rapid_settings_interruptions += 1;
                s.smoke_settings.rapid_index += 1;
                s.smoke_settings.seen_settings = None;
                click_panel(h, s, SettingsHit::Navigate(next))?;
                return Ok(false);
            }
            if !s
                .smoke_settings
                .rapid_body
                .as_ref()
                .is_some_and(|p| p.moved)
            {
                if s.settings_body_frame().is_none() {
                    return Err("Latest Settings destination had no two distinct visible intermediate frames.".into());
                }
                return Ok(false);
            }
            s.smoke_settings.rapid_settings_destination_moved = true;
            let settings = s.settings_layout(h);
            let stage = if settings.compact && !s.settings.menu {
                Stage::LeavingCompactSection
            } else {
                Stage::Returning
            };
            if PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as usize, 0) == 0 {
                return Err("Could not return to Drive from Settings.".into());
            }
            s.smoke_settings.stage = stage;
            s.smoke_settings.start = Some(Instant::now());
        }
        Stage::LeavingCompactSection if s.settings.menu => {
            if PostMessageW(h, WM_KEYDOWN, VK_ESCAPE as usize, 0) == 0 {
                return Err("Could not leave compact Settings navigation.".into());
            }
            s.smoke_settings.stage = Stage::Returning;
            s.smoke_settings.start = Some(Instant::now());
        }
        Stage::Returning if frame.scope == Scope::Drive && s.motion.is_none() => {
            let elapsed = s
                .smoke_settings
                .start
                .map(|time| time.elapsed())
                .unwrap_or_default();
            if s.smoke_settings.motion_paints < 2
                || !s.smoke_settings.late
                || elapsed < Duration::from_millis(300)
                || elapsed > Duration::from_secs(3)
            {
                return Err(format!(
                    "Drive entrance proof incomplete: {} frames, {:?}.",
                    s.smoke_settings.motion_paints, elapsed
                ));
            }
            s.smoke_settings.fixed_chrome = header_pixels(h, s.layout(h).dpi)?;
            drive_switch(h, s, RAPID_DRIVE[0])?;
            s.smoke_settings.rapid_index = 0;
            s.smoke_settings.rapid_body = None;
            s.smoke_settings.rapid_previous_generation = None;
            s.smoke_settings.stage = Stage::RapidDrive;
        }
        Stage::RapidDrive
            if s.smoke_settings.seen_drive == Some(RAPID_DRIVE[s.smoke_settings.rapid_index]) =>
        {
            if let Some(&next) = RAPID_DRIVE.get(s.smoke_settings.rapid_index + 1) {
                if !s.has_empty_transition() {
                    return Err(
                        "The rapid Drive click did not interrupt an active visible empty state."
                            .into(),
                    );
                }
                let old = s
                    .smoke_settings
                    .rapid_body
                    .take()
                    .ok_or("Missing prior Drive body pixels.")?;
                s.smoke_settings.rapid_previous_generation = Some(old.generation);
                s.smoke_settings.rapid_drive_interruptions += 1;
                s.smoke_settings.rapid_index += 1;
                s.smoke_settings.seen_drive = None;
                drive_switch(h, s, next)?;
            } else {
                if !s
                    .smoke_settings
                    .rapid_body
                    .as_ref()
                    .is_some_and(|p| p.moved)
                {
                    if !s.has_empty_transition() {
                        return Err("Latest Drive destination had no two distinct visible intermediate frames.".into());
                    }
                    return Ok(false);
                }
                s.smoke_settings.rapid_drive_destination_moved = true;
                let rect = s
                    .layout(h)
                    .filter_press_rect(Hit::Category(0))
                    .ok_or("Drive smoke needs the actual category button.")?;
                s.smoke_settings.chip_rect = Some(rect);
                s.smoke_settings.chip_row_before = chip_row(s.layout(h), s.ctl.snapshot())?;
                s.smoke_settings.chip_before = chip_pixels(h, rect)?;
                copy_presented(h, s, "filter-before.bmp")?;
                button_message(h, rect, WM_LBUTTONDOWN)?;
                s.smoke_settings.stage = Stage::FilterHeld;
            }
        }
        Stage::FilterHeld if s.smoke_settings.filter_press_paints > 0 => {
            let rect = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing filter button for release.")?;
            button_message(h, rect, WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::FilterReleased;
        }
        Stage::FilterReleased
            if s.filter_press_frame().is_none() && s.smoke_settings.filter_release_paints > 0 =>
        {
            let rect = s
                .smoke_settings
                .chip_rect
                .ok_or("Missing released filter button.")?;
            if chip_pixels(h, rect)? != s.smoke_settings.chip_before {
                return Ok(false); // final static present is still queued
            }
            let next = s
                .layout(h)
                .filter_press_rect(Hit::Category(1))
                .ok_or("Missing alternate filter.")?;
            button_message(h, next, WM_LBUTTONDOWN)?;
            button_message(h, next, WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::CategoryReflow;
        }
        Stage::CategoryReflow if s.ctl.snapshot().category == paint::CATEGORIES[1] => {
            let after = chip_row(s.layout(h), s.ctl.snapshot())?;
            let before = &s.smoke_settings.chip_row_before;
            if after[0].w >= before[0].w || after[1].w <= before[1].w || after[1].x >= before[1].x {
                return Err(
                    "Changing categories did not move the original check-width between buttons."
                        .into(),
                );
            }
            button_message(h, after[0], WM_LBUTTONDOWN)?;
            button_message(h, after[0], WM_LBUTTONUP)?;
            s.smoke_settings.stage = Stage::CategoryRestore;
        }
        Stage::CategoryRestore if s.ctl.snapshot().category == paint::CATEGORIES[0] => {
            if chip_row(s.layout(h), s.ctl.snapshot())? != s.smoke_settings.chip_row_before {
                return Err("Returning to All did not restore the original filter layout.".into());
            }
            s.smoke_settings.filter_reflow_verified = true;
            s.smoke_settings.stage = Stage::Search;
        }
        Stage::Search => {
            if search_smoke::advance(h, s)? {
                s.smoke_settings.exercised = true;
                s.smoke_settings.stage = Stage::Done;
                return Ok(true);
            }
        }
        Stage::Done => return Ok(true),
        _ => {}
    }
    Ok(false)
}

pub(super) unsafe fn record_tab(
    h: HWND,
    s: &mut State,
    sample: Option<Frame>,
    composited: bool,
) -> Result<(), String> {
    if s.smoke_settings.stage == Stage::ScrollDown
        && s.settings.scroll > 0
        && s.settings.scroll < s.settings_scroll_target()
    {
        s.smoke_settings.scroll_intermediates += 1;
    }
    if s.smoke_settings.stage == Stage::RapidSettings {
        s.smoke_settings.rapid_panel_paint = if composited {
            sample
                .zip(s.settings_entrance_generation())
                .map(|(frame, generation)| (s.settings.active, generation, frame))
        } else {
            None
        };
        return Ok(());
    }
    if s.smoke_settings.stage != Stage::Appearance || s.settings.active != Section::Appearance {
        return Ok(());
    }
    if expected_reopen() {
        s.smoke_settings.reduced_paint |= sample.is_none() && !composited;
        return Ok(());
    }
    if !is_exercise() || !composited {
        return Ok(());
    }
    let Some(sample) = sample else {
        return Ok(());
    };
    s.smoke_settings.tab_paints += 1;
    let name = if s.smoke_settings.tab_early.is_none() && sample.opacity < 0.86 {
        s.smoke_settings.tab_early = Some(sample.opacity);
        "tab-early.bmp"
    } else if s
        .smoke_settings
        .tab_early
        .is_some_and(|alpha| sample.opacity > alpha + 0.09)
        && sample.opacity > 0.81
        && !s.smoke_settings.tab_late
    {
        s.smoke_settings.tab_late = true;
        "tab-late.bmp"
    } else {
        return Ok(());
    };
    let l = s.layout(h);
    crate::visual_evidence::capture(
        h,
        &evidence_dir()?.join(name),
        l.client.w,
        l.client.h,
        |dc| s.paint_settings_frame(h, dc, Some(sample)),
    )
}

pub(super) unsafe fn record(
    h: HWND,
    s: &mut State,
    l: Layout,
    sample: Frame,
) -> Result<(), String> {
    if !s.smoke_settings.has_started_animation() {
        return Ok(());
    }
    s.smoke_settings.motion_paints += 1;
    let name = if s.smoke_settings.early_alpha.is_none() && sample.opacity < 0.88 {
        s.smoke_settings.early_alpha = Some(sample.opacity);
        "motion-early.bmp"
    } else if s
        .smoke_settings
        .early_alpha
        .is_some_and(|early| sample.opacity > early + 0.08)
        && sample.opacity > 0.83
        && !s.smoke_settings.late
    {
        s.smoke_settings.late = true;
        "motion-late.bmp"
    } else {
        return Ok(());
    };
    crate::visual_evidence::capture(
        h,
        &evidence_dir()?.join(name),
        l.client.w,
        l.client.h,
        |dc| {
            let frame = s.ctl.snapshot();
            crate::motion_surface::composite_enter(
                dc,
                l.client,
                l.motion_body(),
                l.dpi,
                sample,
                s.colors.background,
                |surface| {
                    paint::render(
                        surface,
                        l,
                        l.client,
                        frame,
                        Hit::Nothing,
                        s.colors,
                        "",
                        auth_label(frame),
                        false,
                        false,
                    )
                    .drawn
                },
            )
        },
    )
}
