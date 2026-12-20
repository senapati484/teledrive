//! Motion only for real mounted Settings, the Search EDIT focus, and an
//! accepted Refresh action. These adapters never own a timer or initiate I/O.
use crate::motion::{Effect, Frame, Loop, Policy, Property, ScalarTransition, Transition};
use std::time::{Duration, Instant};

/// Scope/section identity must describe actual mounted content, not a frame or
/// a backend revision. Pass None for an unmounted body, e.g. compact section list.
#[derive(Clone, Copy, Debug)]
pub struct TabEntrance<K> {
    key: Option<K>,
    content: TabContent,
    transition: Option<Transition>,
}

/// The mounted surface's actual upstream effect. A normal Drive route swap
/// intentionally has no blanket content transition; the empty state mounts one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TabContent {
    SettingsSection,
    DriveEmpty,
    #[default]
    Static,
}
pub type SettingsEntrance<K> = TabEntrance<K>;
impl<K> Default for TabEntrance<K> {
    fn default() -> Self {
        Self {
            key: None,
            content: TabContent::Static,
            transition: None,
        }
    }
}
impl<K: Copy + Eq> TabEntrance<K> {
    pub fn set_page(&mut self, key: Option<K>, now: Instant, policy: Policy) -> bool {
        self.set_content(key, TabContent::SettingsSection, now, policy)
    }
    pub fn set_content(
        &mut self,
        key: Option<K>,
        content: TabContent,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let content = if key.is_none() {
            TabContent::Static
        } else {
            content
        };
        if self.key == key && self.content == content {
            if policy == Policy::Reduced {
                self.settle();
            }
            return false;
        }
        self.key = key;
        self.content = content;
        let effect = match content {
            TabContent::SettingsSection => Some(Effect::FadeUp),
            TabContent::DriveEmpty => Some(Effect::Empty),
            TabContent::Static => None,
        };
        self.transition = if policy == Policy::Full {
            effect.map(|e| Transition::enter(e, now))
        } else {
            None
        };
        true
    }
    pub fn frame(&self, now: Instant, policy: Policy) -> Option<Frame> {
        self.transition
            .filter(|t| t.is_active(now, policy))
            .map(|t| t.sample(now, policy))
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.transition.is_some_and(|t| t.is_active(now, policy))
    }
    /// Drop an effect on a policy change without turning the current page into a new mount.
    pub fn settle(&mut self) {
        self.transition = None;
    }
}

/// Two independent native sidebar rows transition color in place. There is
/// no traveling nav pill. Only the latest old/new rows can keep a timer alive.
#[derive(Clone, Copy, Debug)]
pub struct TabHighlight<K> {
    selected: Option<K>,
    incoming: Option<ScalarTransition>,
    outgoing: Option<(K, ScalarTransition)>,
}
impl<K> Default for TabHighlight<K> {
    fn default() -> Self {
        Self {
            selected: None,
            incoming: None,
            outgoing: None,
        }
    }
}
impl<K: Copy + Eq> TabHighlight<K> {
    /// Set the initial tab or reset a different sidebar scope immediately.
    pub fn reset(&mut self, selected: Option<K>) {
        self.selected = selected;
        self.settle();
    }
    pub fn set_selected(&mut self, next: Option<K>, now: Instant, policy: Policy) -> bool {
        if self.selected == next {
            return false;
        }
        let entered = next.map(|k| self.amount(k, now, policy));
        let previous = self.selected.map(|k| (k, self.amount(k, now, policy)));
        self.selected = next;
        self.incoming = entered.map(|a| ScalarTransition::new(a, 1.0, Property::Navigation, now));
        self.outgoing =
            previous.map(|(k, a)| (k, ScalarTransition::new(a, 0.0, Property::Navigation, now)));
        true
    }
    pub fn amount(&self, key: K, now: Instant, policy: Policy) -> f32 {
        if self.selected == Some(key) {
            self.incoming.map_or(1.0, |t| t.sample(now, policy))
        } else if let Some((previous, t)) = self.outgoing
            && previous == key
        {
            t.sample(now, policy)
        } else {
            0.0
        }
    }
    /// Use before/after set_selected to invalidate rows if a third tab displaces the old one.
    pub fn targets(&self) -> [Option<K>; 2] {
        [self.selected, self.outgoing.map(|(k, _)| k)]
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.incoming.is_some_and(|t| t.is_active(now, policy))
            || self.outgoing.is_some_and(|(_, t)| t.is_active(now, policy))
    }
    pub fn settle(&mut self) {
        self.incoming = None;
        self.outgoing = None;
    }
}

pub const SCROLL_EASE_MS: u64 = 180;

/// Native pixel scroll. Widgets use the *displayed* position for paint and
/// hit mapping; only pending wheel/keyboard input accumulates on the target.
/// This is a usability adaptation, not a web layout/animation dependency.
#[derive(Clone, Copy, Debug, Default)]
pub struct ScrollEase {
    from: f64,
    target: f64,
    max: i32,
    began: Option<Instant>,
    duration: Duration,
}
impl ScrollEase {
    pub fn reset(&mut self, pixels: i32, max_px: i32) {
        let max = max_px.max(0);
        let p = f64::from(pixels.clamp(0, max));
        *self = Self {
            from: p,
            target: p,
            max,
            began: None,
            duration: Duration::ZERO,
        };
    }
    /// Immediate bounds update when the owner does not have a frame time.
    /// For a visible/active view, prefer resize to preserve the sampled point.
    pub fn set_bounds(&mut self, max_px: i32) -> bool {
        let max = max_px.max(0);
        if self.max == max {
            return false;
        }
        self.max = max;
        self.from = self.from.min(f64::from(max));
        self.target = self.target.min(f64::from(max));
        if self.from == self.target {
            self.began = None
        }
        true
    }
    /// Update visible bounds without restarting the full easing interval. If
    /// the destination moves, sample the currently visible point and retain
    /// only the old time left. A smaller viewport's maximum is never exceeded.
    pub fn resize(&mut self, max_px: i32, now: Instant, policy: Policy) -> bool {
        let max = max_px.max(0);
        if self.max == max {
            return false;
        }
        let current = self.exact(now, policy).min(f64::from(max));
        let remaining = self.began.map_or(Duration::ZERO, |began| {
            self.duration
                .saturating_sub(now.saturating_duration_since(began))
        });
        let needs_adjustment = self.target > f64::from(max) || self.from > f64::from(max);
        self.set_bounds(max);
        if needs_adjustment {
            if remaining.is_zero() || policy == Policy::Reduced || current == self.target {
                self.settle();
            } else {
                self.from = current;
                self.began = Some(now);
                self.duration = remaining;
            }
        }
        true
    }
    /// WHEEL_DELTA=120, positive is above the current view; keep sub-notch and
    /// fractional-client-pixel input from high-resolution mouse/trackpad devices.
    pub fn wheel(
        &mut self,
        raw_delta: i32,
        pixels_per_notch: i32,
        max_px: i32,
        now: Instant,
        policy: Policy,
    ) -> bool {
        let changed = self.resize(max_px, now, policy);
        let add = -f64::from(raw_delta) * f64::from(pixels_per_notch.max(0)) / 120.0;
        self.relative(add, now, policy) || changed
    }
    /// Physical-pixel PageUp/Down or arrow request, not a wheel notch.
    pub fn by(&mut self, delta_px: i32, max_px: i32, now: Instant, policy: Policy) -> bool {
        let changed = self.resize(max_px, now, policy);
        self.relative(f64::from(delta_px), now, policy) || changed
    }
    /// Absolute Home/End or other navigational scroll command.
    pub fn to(&mut self, position_px: i32, max_px: i32, now: Instant, policy: Policy) -> bool {
        let changed = self.resize(max_px, now, policy);
        self.retarget(f64::from(position_px), now, policy) || changed
    }
    /// Direct pointer/scrollbar travel never lags behind the actual thumb.
    pub fn drag_to(&mut self, position_px: i32, max_px: i32) -> bool {
        let previous = *self;
        self.reset(position_px, max_px);
        previous.max != self.max || previous.target != self.target || previous.began.is_some()
    }
    /// Snap an in-flight position to its bounded target on a policy change.
    pub fn settle(&mut self) {
        self.from = self.target;
        self.began = None;
        self.duration = Duration::ZERO;
    }
    pub fn target(&self) -> i32 {
        self.target.round() as i32
    }
    pub fn position(&self, now: Instant, policy: Policy) -> i32 {
        self.exact(now, policy).round() as i32
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        policy == Policy::Full
            && self
                .began
                .is_some_and(|start| now.saturating_duration_since(start) < self.duration)
            && self.position(now, policy) != self.target()
    }
    fn relative(&mut self, delta: f64, now: Instant, policy: Policy) -> bool {
        if delta == 0.0 {
            return false;
        }
        let current = self.exact(now, policy);
        let remaining = self.target - current;
        // Keep forward acceleration across wheel messages, but never coast
        // farther in the old direction once the user has explicitly reversed.
        let base = if remaining.abs() >= 0.5 && remaining.signum() != delta.signum() {
            current
        } else {
            self.target
        };
        self.retarget(base + delta, now, policy)
    }
    fn retarget(&mut self, target: f64, now: Instant, policy: Policy) -> bool {
        let target = target.clamp(0.0, f64::from(self.max));
        if target == self.target {
            if policy == Policy::Reduced && self.began.is_some() {
                self.settle();
                return true;
            }
            return false;
        }
        let current = self.exact(now, policy);
        self.target = target;
        if policy == Policy::Reduced || current == target {
            self.settle();
        } else {
            self.from = current;
            self.began = Some(now);
            self.duration = Duration::from_millis(SCROLL_EASE_MS);
        }
        true
    }
    fn exact(&self, now: Instant, policy: Policy) -> f64 {
        let Some(start) = self.began.filter(|_| policy == Policy::Full) else {
            return self.target;
        };
        if self.duration.is_zero() {
            return self.target;
        }
        let p = (now.saturating_duration_since(start).as_secs_f64() / self.duration.as_secs_f64())
            .clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - p).powi(3);
        (self.from + (self.target - self.from) * ease).clamp(0.0, f64::from(self.max))
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct FocusMotion {
    focused: bool,
    change: Option<ScalarTransition>,
}
impl FocusMotion {
    /// Use real focus events, not cursor-over or layout completion.
    pub fn set_focused(&mut self, focused: bool, now: Instant, policy: Policy) -> bool {
        if self.focused == focused {
            return false;
        }
        let current = self.amount(now, policy);
        self.focused = focused;
        self.change = Some(ScalarTransition::new(
            current,
            f32::from(self.focused),
            Property::Focus,
            now,
        ));
        true
    }
    pub fn amount(&self, now: Instant, policy: Policy) -> f32 {
        self.change
            .map_or(f32::from(self.focused), |t| t.sample(now, policy))
    }
    pub fn is_active(&self, now: Instant, policy: Policy) -> bool {
        self.change.is_some_and(|t| t.is_active(now, policy))
    }
    pub fn settle(&mut self) {
        self.change = None;
    }
}

/// Exact upstream 1-second rotation only while an accepted action is pending.
/// Caller owns actual action semantics, the visibility check and the timer.
#[derive(Clone, Copy, Debug, Default)]
pub struct RefreshSpin {
    started: Option<Instant>,
}
impl RefreshSpin {
    pub fn set_pending(&mut self, pending: bool, now: Instant) -> bool {
        if self.started.is_some() == pending {
            return false;
        }
        self.started = pending.then_some(now);
        true
    }
    pub fn degrees(&self, now: Instant, policy: Policy) -> f32 {
        self.started.map_or(0.0, |start| {
            Loop::Spin
                .sample(now.saturating_duration_since(start), policy)
                .degrees
        })
    }
    pub fn is_active(&self, policy: Policy) -> bool {
        Loop::Spin.needs_frame(self.started.is_some(), policy)
    }
}

/// Mix two Win32 COLORREF values. No part of the search field should move in
/// response to focus; only accumulated tint changes (focus indicator remains real).
pub fn blend_colorref(from: u32, to: u32, amount: f32) -> u32 {
    let p = if amount.is_finite() {
        amount.clamp(0.0, 1.0)
    } else {
        0.0
    };
    [0, 8, 16].into_iter().fold(0, |out, shift| {
        let a = ((from >> shift) & 0xff) as f32;
        let b = ((to >> shift) & 0xff) as f32;
        out | (((a + (b - a) * p).round() as u32) << shift)
    })
}

/// Current client pixels (not DIPs). Used for a viewport, never the full window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}
impl DeviceRect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn contains(self, x: i32, y: i32) -> bool {
        self.w > 0
            && self.h > 0
            && x >= self.x
            && y >= self.y
            && x < self.x.saturating_add(self.w)
            && y < self.y.saturating_add(self.h)
    }
}
/// Up to 16 MiB of compatible bitmap data for one short-lived transition,
/// excluding GDI metadata. Oversized displays paint their complete static body.
pub const MAX_PANEL_PIXELS: u64 = 4_194_304;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PanelPlacement {
    pub viewport: DeviceRect,
    pub destination: DeviceRect,
    pub alpha: u8,
}
impl PanelPlacement {
    /// Pixel-exact GDI rectangle mapping: apply CSS translation in DIPs and
    /// bounding box scale about the visible settings viewport's center.
    pub fn new(viewport: DeviceRect, dpi: u32, frame: Frame) -> Option<Self> {
        if viewport.w <= 0
            || viewport.h <= 0
            || !frame.opacity.is_finite()
            || !frame.scale.is_finite()
            || !frame.offset_x.is_finite()
            || !frame.offset_y.is_finite()
            || u64::from(viewport.w as u32) * u64::from(viewport.h as u32) > MAX_PANEL_PIXELS
        {
            return None;
        }
        let pixels = f64::from(dpi.clamp(48, 768)) / 96.0;
        let w = (f64::from(viewport.w) * f64::from(frame.scale.clamp(0.01, 1.0))).round() as i32;
        let h = (f64::from(viewport.h) * f64::from(frame.scale.clamp(0.01, 1.0))).round() as i32;
        let w = w.max(1);
        let h = h.max(1);
        let off_x = (f64::from(frame.offset_x) * pixels).round() as i32;
        let off_y = (f64::from(frame.offset_y) * pixels).round() as i32;
        let destination = DeviceRect::new(
            viewport
                .x
                .checked_add((viewport.w - w) / 2)?
                .checked_add(off_x)?,
            viewport
                .y
                .checked_add((viewport.h - h) / 2)?
                .checked_add(off_y)?,
            w,
            h,
        );
        // Prove bounds are valid before a Win32 RECT is formed.
        viewport.x.checked_add(viewport.w)?;
        viewport.y.checked_add(viewport.h)?;
        destination.x.checked_add(destination.w)?;
        destination.y.checked_add(destination.h)?;
        Some(Self {
            viewport,
            destination,
            alpha: (frame.opacity.clamp(0.0, 1.0) * 255.0).round() as u8,
        })
    }
    /// Convert a click on the *drawn* Settings content back to layout pixels.
    /// Clipped and fully transparent content has no pointer hit target.
    pub fn to_layout(self, x: i32, y: i32) -> Option<(i32, i32)> {
        if self.alpha == 0 || !self.viewport.contains(x, y) || !self.destination.contains(x, y) {
            return None;
        }
        let d = self.destination;
        let a = self.viewport;
        let x = i64::from(x - d.x) * i64::from(a.w) / i64::from(d.w);
        let y = i64::from(y - d.y) * i64::from(a.h) / i64::from(d.h);
        Some((
            a.x.checked_add(i32::try_from(x).ok()?)?,
            a.y.checked_add(i32::try_from(y).ok()?)?,
        ))
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rotation {
    c: f32,
    sine: f32,
    dx: f32,
    dy: f32,
}
fn centered_rotation(slot: DeviceRect, degrees: f32) -> Option<Rotation> {
    if slot.w <= 0 || slot.h <= 0 || !degrees.is_finite() {
        return None;
    }
    let d = degrees.rem_euclid(360.0);
    if d == 0.0 {
        return None;
    }
    let (sine, c) = d.to_radians().sin_cos();
    let x = slot.x as f32 + slot.w as f32 / 2.0;
    let y = slot.y as f32 + slot.h as f32 / 2.0;
    Some(Rotation {
        c,
        sine,
        dx: x - c * x + sine * y,
        dy: y - sine * x - c * y,
    })
}

#[cfg(windows)]
mod gdi {
    use super::*;
    use std::{ffi::c_void, ptr::null_mut};
    use windows_sys::Win32::{
        Foundation::{COLORREF, RECT},
        Graphics::Gdi::*,
    };

    impl DeviceRect {
        fn win(self) -> RECT {
            RECT {
                left: self.x,
                top: self.y,
                right: self.x.saturating_add(self.w),
                bottom: self.y.saturating_add(self.h),
            }
        }
    }

    struct Saved {
        dc: HDC,
        state: i32,
    }
    impl Saved {
        fn new(dc: HDC) -> Option<Self> {
            // SAFETY: caller supplies a live DC for the duration of paint.
            let state = unsafe { SaveDC(dc) };
            (state != 0).then_some(Self { dc, state })
        }
    }
    impl Drop for Saved {
        fn drop(&mut self) {
            unsafe { RestoreDC(self.dc, self.state) };
        }
    }

    struct Surface {
        dc: HDC,
        img: HBITMAP,
        old: *mut c_void,
    }
    impl Surface {
        fn new(target: HDC, w: i32, h: i32) -> Option<Self> {
            // SAFETY: validated contiguous dimensions; no bitmap kept beyond this paint.
            let dc = unsafe { CreateCompatibleDC(target) };
            if dc.is_null() {
                return None;
            }
            let img = unsafe { CreateCompatibleBitmap(target, w, h) };
            if img.is_null() {
                unsafe { DeleteDC(dc) };
                return None;
            }
            let old = unsafe { SelectObject(dc, img) };
            if old.is_null() || old as isize == -1 {
                unsafe {
                    DeleteObject(img);
                    DeleteDC(dc);
                }
                return None;
            }
            Some(Self { dc, img, old })
        }
    }
    impl Drop for Surface {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteObject(self.img);
                DeleteDC(self.dc);
            }
        }
    }

    /// Composite Settings only within the body viewport; first paint the
    /// ordinary Settings pass (header/sidebar/fallback). The capture callback
    /// paints with the usual *client-coordinate* layout; the memory DC has
    /// its origin set appropriately. A false result leaves or restores the
    /// static frame, except rare GDI paint failure (caller may repaint normally).
    ///
    /// # Safety
    /// The destination must be a live GDI paint DC for this UI thread; render
    /// must draw synchronously and must not keep or destroy the borrowed DC.
    pub unsafe fn composite_settings(
        target: HDC,
        viewport: DeviceRect,
        dpi: u32,
        frame: Frame,
        background: COLORREF,
        render: impl FnOnce(HDC) -> bool,
    ) -> bool {
        let Some(m) = PanelPlacement::new(viewport, dpi, frame) else {
            return false;
        };
        let (Some(origin_x), Some(origin_y)) = (viewport.x.checked_neg(), viewport.y.checked_neg())
        else {
            return false;
        };
        if target.is_null() || (m.alpha == 255 && m.destination == viewport) {
            return false;
        }
        // The first, completely transparent frame does not justify a bitmap
        // allocation or another rendering of the body that cannot be seen.
        if m.alpha == 0 {
            unsafe {
                let b = CreateSolidBrush(background);
                if b.is_null() {
                    return false;
                }
                let painted = FillRect(target, &viewport.win(), b) != 0;
                DeleteObject(b);
                return painted;
            }
        }
        unsafe {
            let Some(source) = Surface::new(target, viewport.w, viewport.h) else {
                return false;
            };
            // Initialize all source pixels even if the renderer is clipped or empty.
            let b = CreateSolidBrush(background);
            if b.is_null() {
                return false;
            }
            let init = FillRect(
                source.dc,
                &DeviceRect::new(0, 0, viewport.w, viewport.h).win(),
                b,
            );
            DeleteObject(b);
            if init == 0 {
                return false;
            }
            let Some(saved) = Saved::new(source.dc) else {
                return false;
            };
            if SetViewportOrgEx(source.dc, origin_x, origin_y, null_mut()) == 0 {
                return false;
            }
            if !render(source.dc) {
                return false;
            }
            drop(saved); // Source coordinates for AlphaBlend are again bitmap-local.

            let Some(_saved_target) = Saved::new(target) else {
                return false;
            };
            let vp = viewport.win();
            let clip = IntersectClipRect(target, vp.left, vp.top, vp.right, vp.bottom);
            if clip == ERROR as i32 {
                return false;
            }
            if clip == NULLREGION as i32 {
                return true;
            }
            let b = CreateSolidBrush(background);
            if b.is_null() {
                return false;
            }
            let clear = FillRect(target, &vp, b);
            DeleteObject(b);
            if clear == 0 {
                return false;
            }
            let d = m.destination;
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: m.alpha,
                AlphaFormat: 0,
            };
            if GdiAlphaBlend(
                target, d.x, d.y, d.w, d.h, source.dc, 0, 0, viewport.w, viewport.h, blend,
            ) != 0
            {
                return true;
            }
            // No blank modal on unsupported device/scale. Restore the static body if possible.
            BitBlt(
                target, viewport.x, viewport.y, viewport.w, viewport.h, source.dc, 0, 0, SRCCOPY,
            ) != 0
        }
    }

    /// Draw the existing Lucide refresh glyph on its actual hit slot. This
    /// does not rotate controls, focus rings, or hit regions. Falls back to a
    /// static glyph on incompatible DCs; caller doesn't need a second pass.
    ///
    /// # Safety
    /// The supplied DC is borrowed for synchronous drawing only.
    pub unsafe fn draw_refresh_rotated(
        target: HDC,
        slot: DeviceRect,
        degrees: f32,
        draw: impl FnOnce(HDC),
    ) {
        let Some(t) = centered_rotation(slot, degrees) else {
            draw(target);
            return;
        };
        let Some(saved) = Saved::new(target) else {
            draw(target);
            return;
        };
        let xf = XFORM {
            eM11: t.c,
            eM12: t.sine,
            eM21: -t.sine,
            eM22: t.c,
            eDx: t.dx,
            eDy: t.dy,
        };
        // SAFETY: saved state guard restores the caller's GDI context; no DC is retained.
        if unsafe { SetGraphicsMode(target, GM_ADVANCED) } == 0
            || unsafe { ModifyWorldTransform(target, &xf, MWT_LEFTMULTIPLY) } == 0
        {
            drop(saved);
            draw(target);
            return;
        }
        draw(target);
    }
}
#[cfg(windows)]
pub use gdi::{composite_settings, draw_refresh_rotated};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn ms(v: u64) -> Duration {
        Duration::from_millis(v)
    }
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 0.001, "{a} != {b}");
    }

    #[test]
    fn only_real_settings_subpage_mounts_enter() {
        let mut x = SettingsEntrance::default();
        let now = Instant::now();
        assert!(!x.set_page(None, now, Policy::Full));
        assert!(x.set_page(Some(1), now, Policy::Full));
        let a = x.frame(now, Policy::Full).unwrap();
        assert_eq!(a.offset_y, 12.0);
        close(a.scale, 0.99);
        assert!(!x.set_page(Some(1), now + ms(50), Policy::Full));
        let b = x.frame(now + ms(225), Policy::Full).unwrap();
        assert!(b.opacity > 0.95 && b.opacity < 1.0);
        assert!(x.frame(now + ms(450), Policy::Full).is_none());
        assert!(x.set_page(Some(2), now + ms(500), Policy::Full));
        assert_eq!(x.frame(now + ms(500), Policy::Full).unwrap().opacity, 0.0);
        assert!(x.set_page(None, now + ms(501), Policy::Full));
        assert!(!x.is_active(now + ms(501), Policy::Full));
        assert!(x.set_page(Some(3), now + ms(510), Policy::Reduced));
        assert!(x.frame(now + ms(510), Policy::Reduced).is_none());
        assert!(!x.is_active(now + ms(511), Policy::Full));
    }
    #[test]
    fn real_tab_pills_tint_without_inventing_a_route_animation() {
        let now = Instant::now();
        let mut x = TabHighlight::default();
        x.reset(Some(1));
        close(x.amount(1, now, Policy::Full), 1.0);
        assert!(!x.is_active(now, Policy::Full));
        assert!(x.set_selected(Some(2), now, Policy::Full));
        assert_eq!(x.targets(), [Some(2), Some(1)]);
        let p = now + ms(70);
        close(
            x.amount(1, p, Policy::Full) + x.amount(2, p, Policy::Full),
            1.0,
        );
        let in_flight = x.amount(1, p, Policy::Full);
        assert!(x.set_selected(Some(1), p, Policy::Full));
        close(in_flight, x.amount(1, p, Policy::Full));
        close(x.amount(1, p + ms(150), Policy::Full), 1.0);
        assert!(!x.is_active(p + ms(150), Policy::Full));
        assert!(x.set_selected(Some(2), p + ms(200), Policy::Reduced));
        assert!(!x.is_active(p + ms(320), Policy::Reduced));
        let mut tab = TabEntrance::default();
        assert!(tab.set_content(Some(1), TabContent::Static, now, Policy::Full));
        assert!(tab.frame(now, Policy::Full).is_none());
        assert!(tab.set_content(Some(2), TabContent::Static, now, Policy::Full));
        assert!(tab.frame(now, Policy::Full).is_none());
        assert!(tab.set_content(Some(2), TabContent::DriveEmpty, now, Policy::Full));
        assert_eq!(tab.frame(now, Policy::Full).unwrap().offset_y, 8.0);
        assert!(tab.frame(now + ms(350), Policy::Full).is_none());
    }

    #[test]
    fn wheel_accumulates_partial_notches_then_reverses_without_a_jump() {
        let now = Instant::now();
        let mut s = ScrollEase::default();
        s.reset(0, 1000);
        let f = Policy::Full;
        assert!(s.wheel(-30, 144, 1000, now, f));
        assert_eq!(s.target(), 36);
        let next = now + ms(25);
        let actual = s.position(next, f);
        assert!(actual > 0 && actual < 36);
        assert!(s.wheel(-30, 144, 1000, next, f));
        assert_eq!(s.target(), 72);
        assert_eq!(s.position(next, f), actual);
        let rev = now + ms(75);
        let rendered = s.position(rev, f);
        assert!(s.wheel(15, 144, 1000, rev, f));
        assert_eq!(s.position(rev, f), rendered);
        assert!(s.target() < rendered);
        assert!(s.position(rev + ms(20), f) < rendered);
        assert!(!s.is_active(rev + ms(180), f));
        assert_eq!(s.position(rev + ms(180), f), s.target());
    }

    #[test]
    fn scroll_bounds_key_actions_direct_drag_and_reduced_motion() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(10, 1000);
        assert!(s.by(720, 1000, now, f)); // PageDown.
        assert_eq!(s.target(), 730);
        assert!(s.by(720, 1000, now + ms(1), f));
        assert_eq!(s.target(), 1000);
        assert!(s.set_bounds(500));
        assert_eq!(s.target(), 500);
        assert!(s.position(now + ms(75), f) <= 500);
        assert!(s.drag_to(40, 500));
        assert_eq!(s.position(now + ms(76), f), 40);
        assert!(!s.is_active(now + ms(76), f));
        assert!(s.to(-50, 500, now + ms(100), f));
        assert_eq!(s.target(), 0);
        let r = Policy::Reduced;
        assert!(s.to(900, 500, now + ms(105), r)); // End: cap at max, no motion.
        assert_eq!(s.position(now + ms(105), r), 500);
        assert!(!s.is_active(now + ms(105), r));
        assert!(s.wheel(1, 12, 500, now + ms(106), r));
        assert_eq!(s.position(now + ms(106), r), 500);
        for _ in 0..9 {
            s.wheel(1, 12, 500, now + ms(107), r);
        }
        assert_eq!(s.position(now + ms(107), r), 499);
        assert!(s.set_bounds(-1));
        assert_eq!(s.position(now + ms(108), f), 0);
    }

    #[test]
    fn resize_retains_visible_position_when_only_pending_target_is_clamped() {
        let now = Instant::now();
        let f = Policy::Full;
        let mut s = ScrollEase::default();
        s.reset(0, 1000);
        assert!(s.to(1000, 1000, now, f));
        let resized = now + ms(25);
        let visible = s.position(resized, f);
        assert!(visible < 600);
        assert!(s.resize(600, resized, f));
        assert_eq!(s.position(resized, f), visible);
        assert_eq!(s.target(), 600);
        assert_eq!(s.position(now + ms(SCROLL_EASE_MS), f), 600);
        assert!(!s.is_active(now + ms(SCROLL_EASE_MS), f));
    }

    #[test]
    fn focus_uses_actual_edges_and_reverses_without_jumping() {
        let mut x = FocusMotion::default();
        let now = Instant::now();
        assert_eq!(x.amount(now, Policy::Full), 0.0);
        assert!(x.set_focused(true, now, Policy::Full));
        let t = now + ms(90);
        let v = x.amount(t, Policy::Full);
        assert!(v > 0.0 && v < 1.0);
        assert!(!x.set_focused(true, t, Policy::Full));
        assert!(x.set_focused(false, t, Policy::Full));
        close(v, x.amount(t, Policy::Full));
        assert_eq!(x.amount(t + ms(200), Policy::Full), 0.0);
        assert!(!x.is_active(t + ms(200), Policy::Full));
        assert_eq!(blend_colorref(0x101010, 0x303030, 0.5), 0x202020);
        assert_eq!(blend_colorref(0, 0xff80cc, 1.0), 0xff80cc);
        assert!(x.set_focused(true, now + ms(400), Policy::Reduced));
        assert!(!x.is_active(now + ms(520), Policy::Reduced));
        assert_eq!(x.amount(now + ms(520), Policy::Reduced), 1.0);
    }
    #[test]
    fn refresh_loop_depends_on_pending_without_minimum_fake_duration() {
        let mut x = RefreshSpin::default();
        let now = Instant::now();
        assert!(!x.set_pending(false, now));
        assert!(x.set_pending(true, now));
        assert!(!x.set_pending(true, now + ms(100)));
        assert!(x.is_active(Policy::Full));
        close(x.degrees(now + ms(250), Policy::Full), 90.0);
        close(x.degrees(now + ms(1450), Policy::Full), 162.0);
        assert_eq!(x.degrees(now + ms(450), Policy::Reduced), 0.0);
        assert!(!x.is_active(Policy::Reduced));
        assert!(x.set_pending(false, now + ms(455)));
        assert!(!x.is_active(Policy::Full));
        assert_eq!(x.degrees(now + ms(456), Policy::Full), 0.0);
    }
    #[test]
    fn placement_scales_and_clips_at_real_dpi() {
        let rect = DeviceRect::new(220, 65, 800, 500);
        let frame = Frame {
            opacity: 0.5,
            offset_x: 0.0,
            offset_y: 12.0,
            scale: 0.99,
        };
        let m = PanelPlacement::new(rect, 144, frame).unwrap();
        assert_eq!(m.alpha, 128);
        assert_eq!(m.destination, DeviceRect::new(224, 85, 792, 495));
        assert_eq!(m.to_layout(224, 85), Some((220, 65)));
        assert_eq!(m.to_layout(620, 334), Some((620, 316)));
        assert!(m.to_layout(222, 80).is_none());
        assert!(m.to_layout(500, 568).is_none()); // translated beyond viewport's bottom
        let m = PanelPlacement::new(rect, 96, Frame::SHOWN).unwrap();
        assert_eq!(m.destination, rect);
        assert_eq!(m.to_layout(222, 80), Some((222, 80)));
        assert!(
            PanelPlacement::new(rect, 96, Frame::HIDDEN)
                .unwrap()
                .to_layout(222, 80)
                .is_none()
        );
    }
    #[test]
    fn bounded_source_and_centered_rotation() {
        let big = DeviceRect::new(0, 0, 4096, 2160);
        assert!(PanelPlacement::new(big, 96, Frame::SHOWN).is_none());
        assert!(PanelPlacement::new(DeviceRect::new(5, 5, 0, 10), 96, Frame::SHOWN).is_none());
        assert!(
            PanelPlacement::new(DeviceRect::new(i32::MAX, 8, 800, 500), 96, Frame::SHOWN).is_none()
        );
        let slot = DeviceRect::new(80, 40, 40, 40);
        let r = centered_rotation(slot, 90.0).unwrap();
        let point = |x: f32, y: f32| (r.c * x - r.sine * y + r.dx, r.sine * x + r.c * y + r.dy);
        let center = point(100.0, 60.0);
        close(center.0, 100.0);
        close(center.1, 60.0);
        let q = point(100.0, 40.0);
        close(q.0, 120.0);
        close(q.1, 60.0);
        assert!(centered_rotation(slot, 360.0).is_none());
    }
}
