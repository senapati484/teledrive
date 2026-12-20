//! Process-local high-resolution deadline clock, never a global timer tweak.
use super::*;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, WAIT_FAILED, WAIT_OBJECT_0},
    System::Threading::{
        CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateWaitableTimerExW,
        INFINITE, SetWaitableTimerEx, TIMER_MODIFY_STATE,
    },
};

pub(super) const MOTION: u8 = 1;
pub(super) const SEARCH: u8 = 2;
const INTERVAL: Duration = Duration::from_nanos(16_666_667);
// SYNCHRONIZE: this owner only changes and waits on its own unnamed timer.
const WAIT_ACCESS: u32 = 0x0010_0000;

pub(super) enum Wake {
    Message,
    Frame,
    Quit,
    Failed,
}

pub(super) struct FrameClock {
    timer: Cell<HANDLE>,
    due: Cell<Option<Instant>>,
    roles: Cell<u8>,
    fallback: Cell<bool>,
}
impl FrameClock {
    pub(super) fn new() -> Self {
        let timer = unsafe {
            CreateWaitableTimerExW(
                null(),
                null(),
                CREATE_WAITABLE_TIMER_HIGH_RESOLUTION,
                WAIT_ACCESS | TIMER_MODIFY_STATE,
            )
        };
        Self {
            timer: Cell::new(timer),
            due: Cell::new(None),
            roles: Cell::new(0),
            fallback: Cell::new(false),
        }
    }

    pub(super) fn roles(&self) -> u8 {
        self.roles.get()
    }

    pub(super) fn mode(&self) -> &'static str {
        if !self.timer.get().is_null() {
            "high_resolution_waitable"
        } else {
            "window_timer_fallback"
        }
    }

    fn program(&self, deadline: Instant) -> bool {
        let t = self.timer.get();
        if t.is_null() {
            return false;
        }
        let ns = deadline
            .saturating_duration_since(Instant::now())
            .as_nanos();
        let units = -(ns.div_ceil(100).clamp(1, i64::MAX as u128) as i64);
        let ok = unsafe { SetWaitableTimerEx(t, &units, 0, None, null(), null(), 0) } != 0;
        if ok {
            self.due.set(Some(deadline));
        } else {
            self.disable_high_resolution();
        }
        ok
    }

    fn disable_high_resolution(&self) {
        let t = self.timer.replace(null_mut());
        self.due.set(None);
        if !t.is_null() {
            unsafe { CloseHandle(t) };
        }
    }

    fn start_fallback(&self, owner: HWND) -> bool {
        if !self.fallback.get() {
            self.fallback.set(unsafe {
                SetTimer(owner, MOTION_TIMER, crate::motion::FRAME_INTERVAL_MS, None) != 0
            });
        }
        self.fallback.get()
    }

    pub(super) fn set(&self, owner: HWND, role: u8, active: bool) -> bool {
        let mask = if active {
            self.roles.get() | role
        } else {
            self.roles.get() & !role
        };
        self.roles.set(mask);
        if mask == 0 {
            self.stop(owner);
            return false;
        }
        // Repeated polls/invalidations do not reset an already armed phase.
        if self.due.get().is_some() || self.fallback.get() {
            return active;
        }
        let running = self.program(Instant::now() + INTERVAL) || self.start_fallback(owner);
        active && running
    }

    pub(super) fn stop(&self, owner: HWND) {
        self.roles.set(0);
        if self.due.take().is_some() && !self.timer.get().is_null() {
            unsafe { CancelWaitableTimer(self.timer.get()) };
        }
        if self.fallback.replace(false) {
            unsafe { KillTimer(owner, MOTION_TIMER) };
        }
    }

    /// Wake on either one frame deadline or the normal native message queue.
    /// No frame is dispatched while a native modal owns the outer message loop.
    pub(super) unsafe fn next(&self, owner: HWND, msg: &mut MSG) -> Wake {
        loop {
            if self.due.get().is_none() {
                return match unsafe { GetMessageW(msg, null_mut(), 0, 0) } {
                    -1 => Wake::Failed,
                    0 => Wake::Quit,
                    _ => Wake::Message,
                };
            }
            let timer = self.timer.get();
            match unsafe {
                MsgWaitForMultipleObjectsEx(1, &timer, INFINITE, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
            } {
                WAIT_OBJECT_0 => return Wake::Frame,
                w if w == WAIT_OBJECT_0 + 1 => {
                    if unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                        return if msg.message == WM_QUIT {
                            Wake::Quit
                        } else {
                            Wake::Message
                        };
                    }
                }
                WAIT_FAILED => {
                    self.disable_high_resolution();
                    if !self.start_fallback(owner) {
                        return Wake::Failed;
                    }
                }
                _ => return Wake::Failed,
            }
        }
    }

    pub(super) fn after_present(&self, owner: HWND) {
        if let Some(due) = self.due.get() {
            let next = advance(due, Instant::now());
            if !self.program(next) {
                self.start_fallback(owner);
            }
        }
    }
}
impl Drop for FrameClock {
    fn drop(&mut self) {
        self.disable_high_resolution();
    }
}

impl State {
    pub(super) fn set_motion_clock(&self, h: HWND, active: bool) {
        self.frame_clock.set(h, MOTION, active);
    }
}

fn advance(due: Instant, now: Instant) -> Instant {
    // Skip missed slots instead of issuing catch-up paints. Outside a short
    // bounded phase offset (suspend/modal) reset to the current clock.
    let missed = now.saturating_duration_since(due).as_nanos() / INTERVAL.as_nanos();
    if missed < 120 {
        due + INTERVAL * (missed as u32 + 1)
    } else {
        now + INTERVAL
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadline_preserves_phase_and_never_emits_catch_up_frames() {
        let start = Instant::now();
        assert_eq!(
            advance(start, start + Duration::from_millis(7)),
            start + INTERVAL
        );
        assert_eq!(
            advance(start, start + Duration::from_millis(41)),
            start + INTERVAL * 3
        );
        assert_eq!(
            advance(start, start + Duration::from_secs(30)),
            start + Duration::from_secs(30) + INTERVAL
        );
    }
}
