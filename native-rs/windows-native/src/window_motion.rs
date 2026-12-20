use super::*;
use crate::{
    settings_model::Section,
    settings_panel::{SettingsHit, SettingsLayout},
    widget_motion::{
        DeviceRect, PanelPlacement, ScrollEase, TabContent, TabEntrance, composite_settings,
    },
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};

#[derive(Clone, Copy)]
enum ScrollDrag {
    Drive(i32),
    Settings(i32),
}

#[derive(Default)]
pub(super) struct ContentMotion {
    drive: ScrollEase,
    settings: ScrollEase,
    drag: Option<ScrollDrag>,
    settings_tab: TabEntrance<Section>,
    empty_tab: TabEntrance<Scope>,
    last_scope: Option<Scope>,
    last_path: String,
}

fn wheel_distance(dpi: u32, page: i32) -> i32 {
    let mut lines = 3u32;
    unsafe {
        SystemParametersInfoW(
            SPI_GETWHEELSCROLLLINES,
            0,
            (&mut lines as *mut u32).cast(),
            0,
        )
    };
    if lines == u32::MAX {
        page.max(1)
    } else {
        paint::px(dpi, 48).saturating_mul(lines.min(20) as i32)
    }
}

impl State {
    /// Settings content has a stable desktop sidebar/header/scrollbar; only
    /// the keyed panel inside its card follows the original 450 ms transition.
    pub(super) fn settings_body_rect(l: &SettingsLayout) -> DeviceRect {
        let mut v = l.viewport;
        if let Some(scrollbar) = l.scrollbar() {
            v.w = (scrollbar.track.x - v.x - 1).clamp(0, v.w);
        }
        DeviceRect::new(v.x, v.y, v.w, v.h)
    }

    pub(super) unsafe fn update_content_motion(&mut self, h: HWND) {
        let now = Instant::now();
        let policy = self.motion_policy();
        let s = self.ctl.snapshot();
        let scope = s.scope;
        let path = s.path();
        let changed =
            self.content_motion.last_scope != Some(scope) || self.content_motion.last_path != path;
        if changed {
            self.content_motion.last_scope = Some(scope);
            self.content_motion.last_path = path.to_owned();
            self.scroll = 0;
            self.content_motion
                .drive
                .reset(0, self.layout(h).max_scroll);
            self.settings.scroll = 0;
            self.content_motion.settings.reset(0, 0);
        }
        let on_settings = scope == Scope::Settings;
        let settings = self.settings_layout(h);
        let show_section = on_settings && (!settings.compact || !self.settings.menu);
        self.content_motion.settings_tab.set_page(
            show_section.then_some(self.settings.active),
            now,
            policy,
        );
        let frame = self.ctl.snapshot();
        let empty = frame.ready && frame.catalog_loaded && frame.rows.is_empty() && !on_settings;
        // DriveLayout does not re-mount for ordinary tabs; EmptyState does.
        self.content_motion.empty_tab.set_content(
            (empty && !self.smoke).then_some(scope),
            TabContent::DriveEmpty,
            now,
            policy,
        );
        if self.animation_active(now) {
            SetTimer(h, MOTION_TIMER, crate::motion::FRAME_INTERVAL_MS, None);
        }
    }

    pub(super) fn settings_body_frame(&self) -> Option<crate::motion::Frame> {
        self.content_motion
            .settings_tab
            .frame(Instant::now(), self.motion_policy())
    }

    pub(super) unsafe fn settings_pointer(&self, h: HWND, x: i32, y: i32) -> Option<SettingsHit> {
        let l = self.settings_layout(h);
        let v = Self::settings_body_rect(&l);
        let (x, y) = if v.contains(x, y) {
            if let Some(frame) = self.settings_body_frame() {
                PanelPlacement::new(v, l.dpi, frame)?.to_layout(x, y)?
            } else {
                (x, y)
            }
        } else {
            (x, y)
        };
        l.hit(x, y)
    }

    pub(super) unsafe fn animate_empty(&self, dc: HDC, layout: Layout) -> bool {
        let s = self.ctl.snapshot();
        if !s.rows.is_empty() || self.motion.is_some() || s.scope == Scope::Settings {
            return false;
        }
        let Some(frame) = self
            .content_motion
            .empty_tab
            .frame(Instant::now(), self.motion_policy())
        else {
            return false;
        };
        let list = layout.list;
        let v = DeviceRect::new(list.x, list.y, list.w, list.h);
        composite_settings(dc, v, layout.dpi, frame, self.colors.surface, |target| {
            paint::render(
                target,
                layout,
                layout.client,
                s,
                self.hover,
                self.colors,
                &self.error,
                auth_label(s),
                s.permits("login_qr"),
                false,
            )
            .drawn
        })
    }

    fn animation_active(&self, now: Instant) -> bool {
        let p = self.motion_policy();
        self.motion.as_ref().is_some_and(|m| m.is_active(now, p))
            || self.content_motion.drive.is_active(now, p)
            || self.content_motion.settings.is_active(now, p)
            || self.content_motion.settings_tab.is_active(now, p)
            || self.content_motion.empty_tab.is_active(now, p)
    }

    pub(super) unsafe fn animation_pulse(&mut self, h: HWND) {
        let now = Instant::now();
        let p = self.motion_policy();
        let drive = self.layout(h);
        if self.ctl.snapshot().scope == Scope::Settings {
            let l = self.settings_layout(h);
            self.content_motion.settings.resize(l.max_scroll, now, p);
            self.settings.scroll = self.content_motion.settings.position(now, p);
        } else {
            self.content_motion.drive.resize(drive.max_scroll, now, p);
            self.scroll = self.content_motion.drive.position(now, p);
        }
        if !self.motion.as_ref().is_some_and(|m| m.is_active(now, p)) {
            self.motion = None;
        }
        self.invalidate(h);
        if !self.animation_active(now) {
            KillTimer(h, MOTION_TIMER);
        }
    }

    pub(super) unsafe fn wheel_input(&mut self, h: HWND, raw_delta: i32) {
        let now = Instant::now();
        let policy = self.motion_policy();
        if self.ctl.snapshot().scope == Scope::Settings {
            let l = self.settings_layout(h);
            self.content_motion.settings.wheel(
                raw_delta,
                wheel_distance(l.dpi, l.viewport.h),
                l.max_scroll,
                now,
                policy,
            );
        } else {
            let l = self.layout(h);
            self.content_motion.drive.wheel(
                raw_delta,
                wheel_distance(l.dpi, l.list.h),
                l.max_scroll,
                now,
                policy,
            );
        }
        self.animation_pulse(h);
        if self.animation_active(now) {
            SetTimer(h, MOTION_TIMER, crate::motion::FRAME_INTERVAL_MS, None);
        }
    }

    pub(super) fn settings_scroll_pending(&self) -> bool {
        self.content_motion
            .settings
            .is_active(Instant::now(), self.motion_policy())
    }

    pub(super) fn settings_scroll_target(&self) -> i32 {
        self.content_motion.settings.target()
    }

    pub(super) fn reset_settings_scroll(&mut self) {
        self.settings.scroll = 0;
        self.content_motion.settings.reset(0, 0);
    }

    pub(super) unsafe fn scroll_delta(&mut self, h: HWND, delta: i32) {
        let now = Instant::now();
        let policy = self.motion_policy();
        if self.ctl.snapshot().scope == Scope::Settings {
            let l = self.settings_layout(h);
            self.content_motion
                .settings
                .by(delta, l.max_scroll, now, policy);
        } else {
            let l = self.layout(h);
            self.content_motion
                .drive
                .by(delta, l.max_scroll, now, policy);
        }
        self.animation_pulse(h);
        if self.animation_active(now) {
            SetTimer(h, MOTION_TIMER, crate::motion::FRAME_INTERVAL_MS, None);
        }
    }

    pub(super) unsafe fn scrollbar_down(&mut self, h: HWND, x: i32, y: i32) -> bool {
        let drag = if self.ctl.snapshot().scope == Scope::Settings {
            let l = self.settings_layout(h);
            let Some(bar) = l.scrollbar().filter(|b| b.track.contains(x, y)) else {
                return false;
            };
            ScrollDrag::Settings(if bar.thumb.contains(x, y) {
                y - bar.thumb.y
            } else {
                bar.thumb.h / 2
            })
        } else {
            let l = self.layout(h);
            let Some(bar) = l.scrollbar().filter(|b| b.track.contains(x, y)) else {
                return false;
            };
            ScrollDrag::Drive(if bar.thumb.contains(x, y) {
                y - bar.thumb.y
            } else {
                bar.thumb.h / 2
            })
        };
        self.content_motion.drag = Some(drag);
        SetCapture(h);
        self.scrollbar_drag(h, y)
    }

    pub(super) unsafe fn scrollbar_drag(&mut self, h: HWND, y: i32) -> bool {
        match self.content_motion.drag {
            Some(ScrollDrag::Drive(grip)) => {
                let l = self.layout(h);
                if let Some(bar) = l.scrollbar() {
                    self.content_motion
                        .drive
                        .drag_to(bar.offset_at(y, grip), l.max_scroll);
                    self.scroll = self
                        .content_motion
                        .drive
                        .position(Instant::now(), self.motion_policy());
                }
            }
            Some(ScrollDrag::Settings(grip)) => {
                let l = self.settings_layout(h);
                if let Some(bar) = l.scrollbar() {
                    self.content_motion
                        .settings
                        .drag_to(bar.offset_at(y, grip), l.max_scroll);
                    self.settings.scroll = self
                        .content_motion
                        .settings
                        .position(Instant::now(), self.motion_policy());
                }
            }
            None => return false,
        }
        self.invalidate(h);
        true
    }

    pub(super) fn scrollbar_cancel(&mut self) -> bool {
        self.content_motion.drag.take().is_some()
    }
}

pub(super) unsafe fn release_scroll_capture(h: HWND) {
    if GetCapture() == h {
        ReleaseCapture();
    }
}
