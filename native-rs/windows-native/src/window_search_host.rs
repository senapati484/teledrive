// SPDX-License-Identifier: GPL-3.0-only
//! Wires the native EDIT to the profile actor and the non-activating overlay.
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetDoubleClickTime;

pub(super) fn synthetic_suggestions_enabled() -> bool {
    std::env::var_os("RE_TELEDRIVE_SEARCH_SYNTHETIC").is_some_and(|value| value == "1")
}

pub(super) struct Freshness {
    start: Instant,
    from: f32,
    to: f32,
}
impl Freshness {
    fn sample(&self, now: Instant, reduced: bool) -> f32 {
        if reduced {
            self.to
        } else {
            search_popup::freshness_at(
                now.saturating_duration_since(self.start),
                self.from,
                self.to,
            )
        }
    }
    fn animating(&self, now: Instant) -> bool {
        self.from != self.to
            && now.saturating_duration_since(self.start) < Duration::from_millis(150)
    }
}

impl State {
    fn can_show_suggestions(&self) -> bool {
        let frame = self.ctl.snapshot();
        !self.closing && frame.ready && frame.catalog_loaded && frame.scope != Scope::Settings
    }

    pub(super) fn suggestions_reduced(&self) -> bool {
        self.colors.high_contrast || self.motion_policy() == crate::motion::Policy::Reduced
    }

    pub(super) unsafe fn sync_search_input(&mut self, hwnd: HWND) {
        let now = Instant::now();
        let popup_before = self.search_suggestions.view(now).is_some();
        let (focused, text) = if self.can_show_suggestions()
            && !self.edit.is_null()
            && IsWindowVisible(self.edit) != 0
        {
            let text = if GetWindowTextLengthW(self.edit) <= 256 {
                read_edit(self.edit, 256)
            } else {
                String::new()
            };
            (GetFocus() == self.edit, text)
        } else {
            (false, String::new())
        };
        let visual =
            self.search_suggestions.focus(focused, now) | self.search_suggestions.edit(&text, now);
        if visual {
            self.suggestion_hover = None;
            if popup_before || self.search_suggestions.view(now).is_some() {
                self.invalidate(hwnd);
            }
        }
        self.advance_suggestions(hwnd, now);
    }

    pub(super) unsafe fn dismiss_suggestions(&mut self, hwnd: HWND) {
        let now = Instant::now();
        if self.search_suggestions.dismiss(now) || self.suggestion_hover.take().is_some() {
            self.suggestion_hover = None;
            self.invalidate(hwnd);
        }
        self.advance_suggestions(hwnd, now);
    }

    pub(super) unsafe fn advance_suggestions(&mut self, hwnd: HWND, now: Instant) {
        let mut redraw = self.search_suggestions.tick(now);
        if let Some(q) = self.search_suggestions.take_due(now) {
            let query_pending = q.query.is_some();
            if self
                .ctl
                .request_search_suggestions(q.serial, q.query.clone())
            {
                self.suggestion_wait = query_pending.then_some((q.serial, now));
            } else if self.can_show_suggestions() {
                self.search_suggestions.retry(q, now);
            }
        }
        if let Some(response) = self.ctl.take_search_suggestions() {
            if self
                .suggestion_wait
                .is_some_and(|(serial, _)| serial == response.serial)
            {
                self.suggestion_wait = None;
            }
            if self
                .search_suggestions
                .accept(response.serial, response.rows, now)
            {
                self.suggestion_hover = None;
                redraw = true;
            }
        }
        // An SDK connection or a suspended worker must not leave a 60Hz timer
        // running forever. Later changes and normal actor pulses still poll.
        if self.suggestion_wait.is_some_and(|(_, started)| {
            now.saturating_duration_since(started) >= Duration::from_secs(8)
        }) {
            self.suggestion_wait = None;
        }
        let reduced = self.suggestions_reduced();
        if let Some(view) = self.search_suggestions.view(now) {
            let to = if view.stale { 0.6 } else { 1.0 };
            if self
                .suggestion_freshness
                .as_ref()
                .is_none_or(|old| old.to != to)
            {
                let from = self
                    .suggestion_freshness
                    .as_ref()
                    .map_or(to, |old| old.sample(now, reduced));
                self.suggestion_freshness = Some(Freshness {
                    start: now,
                    from,
                    to,
                });
                redraw = true;
            }
        } else {
            self.suggestion_freshness = None;
        }
        let animating = self.can_show_suggestions()
            && !reduced
            && self.search_suggestions.view(now).is_some_and(|state| {
                now.saturating_duration_since(state.since) < search_popup::ENTRANCE
                    || self
                        .suggestion_freshness
                        .as_ref()
                        .is_some_and(|f| f.animating(now))
            });
        // Include one final paint on the first tick at/after the end. The last
        // frame before it can still be at slightly less than full opacity.
        let was_animating = std::mem::replace(&mut self.suggestion_animating, animating);
        if redraw || animating || (was_animating && self.search_suggestions.view(now).is_some()) {
            self.invalidate(hwnd);
        }
        let needs_timer = !self.closing
            && (animating
                || self.suggestion_wait.is_some()
                || self.search_suggestions.next_deadline().is_some());
        if needs_timer || self.suggestion_timer {
            self.suggestion_timer = self.frame_clock.set(hwnd, frame_clock::SEARCH, needs_timer);
            if needs_timer && !self.suggestion_timer {
                SetTimer(hwnd, PULSE, 75, None);
            }
        }
    }

    pub(super) unsafe fn suggestion_geometry(
        &self,
        hwnd: HWND,
        now: Instant,
    ) -> Option<search_popup::Geometry> {
        if !self.can_show_suggestions() {
            return None;
        }
        let view = self.search_suggestions.view(now)?;
        let canvas = self.layout(hwnd);
        search_popup::layout(canvas.search, canvas.client, canvas.dpi, view.rows.len())
    }

    /// Outer shape so unresolved/blank-area hits cannot activate the file list
    /// underneath it; row uses the inverse animated transform of this frame.
    pub(super) unsafe fn suggestion_pointer(
        &self,
        hwnd: HWND,
        x: i32,
        y: i32,
        now: Instant,
    ) -> (bool, Option<usize>) {
        let Some(view) = self.search_suggestions.view(now) else {
            return (false, None);
        };
        let Some(geometry) = self.suggestion_geometry(hwnd, now) else {
            return (false, None);
        };
        let age = now.saturating_duration_since(view.since);
        let reduced = self.suggestions_reduced();
        let contains = geometry.visual_outer(age, reduced).contains(x, y);
        let row = geometry
            .visual_hit(x, y, age, reduced)
            .filter(|_| view.interactive && GetFocus() == self.edit);
        (contains, row)
    }

    pub(super) unsafe fn render_suggestions(
        &self,
        hwnd: HWND,
        dc: HDC,
        now: Instant,
    ) -> Option<f32> {
        let view = self.search_suggestions.view(now)?;
        let geometry = self.suggestion_geometry(hwnd, now)?;
        let elapsed = now.saturating_duration_since(view.since);
        let reduced = self.suggestions_reduced();
        let freshness = self
            .suggestion_freshness
            .as_ref()
            .map_or(1.0, |f| f.sample(now, reduced));
        search_popup::render(
            dc,
            geometry,
            view.rows,
            self.ctl.snapshot().language,
            self.colors,
            elapsed,
            reduced,
            freshness,
            self.suggestion_hover.filter(|_| view.interactive),
        )
        .then(|| {
            geometry.visual_opacity(elapsed, reduced)
                * if self.colors.high_contrast {
                    1.0
                } else {
                    freshness
                }
        })
    }

    pub(super) unsafe fn complete_suggestion_pointer(
        &mut self,
        hwnd: HWND,
        x: i32,
        y: i32,
        now: Instant,
    ) {
        let (_, row) = self.suggestion_pointer(hwnd, x, y, now);
        let directory = self
            .search_suggestions
            .view(now)
            .and_then(|view| view.rows.get(row?))
            .is_some_and(|r| r.is_dir);
        let pick = self.search_suggestions.release(row, now);
        self.suggestion_capture = false;
        if GetCapture() == hwnd {
            ReleaseCapture();
        }
        let Some(pick) = pick else {
            return;
        };
        self.suggestion_last_click = Some((now, POINT { x, y }));
        self.dispatch(
            hwnd,
            Action::OpenSearchSuggestion {
                serial: pick.serial,
                id: pick.id,
            },
        );
        if self.error.is_empty() {
            if directory {
                self.scroll = 0;
            }
            self.dismiss_suggestions(hwnd);
            SetWindowTextW(self.edit, wide("").as_ptr());
            SetFocus(hwnd);
        }
    }

    pub(super) unsafe fn follows_suggestion_click(&mut self, x: i32, y: i32, now: Instant) -> bool {
        self.suggestion_last_click
            .take()
            .is_some_and(|(since, point)| {
                now.saturating_duration_since(since)
                    <= Duration::from_millis(u64::from(GetDoubleClickTime()))
                    && (point.x - x).abs() <= GetSystemMetrics(SM_CXDOUBLECLK) / 2
                    && (point.y - y).abs() <= GetSystemMetrics(SM_CYDOUBLECLK) / 2
            })
    }
}
