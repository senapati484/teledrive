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
    LeavingCompactSection,
    Returning,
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
    reduced_paint: bool,
    tab_early: Option<f32>,
    tab_late: bool,
    start: Option<Instant>,
    early_alpha: Option<f32>,
    late: bool,
}
impl SettingsSmoke {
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
    let x = r.x + r.w / 2;
    let y = r.y + r.h / 2;
    let position = i16::try_from(x)
        .ok()
        .zip(i16::try_from(y).ok())
        .ok_or("The settings smoke target is outside native mouse coordinates.")?;
    let packed = (position.0 as u16 as isize) | ((position.1 as u16 as isize) << 16);
    if PostMessageW(h, WM_LBUTTONUP, 0, packed) == 0 {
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
        Stage::Opening if frame.scope == Scope::Settings => {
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
            s.smoke_settings.exercised = true;
            s.smoke_settings.stage = Stage::Done;
            return Ok(true);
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
