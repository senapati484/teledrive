//! Active redraws use output vblank, a compositor heartbeat, or software timing.
use super::*;
use std::{
    mem::size_of,
    sync::{Arc, Mutex},
    thread,
};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, FreeLibrary, HANDLE, HMODULE, LUID, STATUS_GRAPHICS_PRESENT_OCCLUDED,
        WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
    },
    Graphics::Gdi::{
        CreateDCW, DEVMODEW, DeleteDC, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW,
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFOEXW, MonitorFromWindow,
    },
    System::{
        LibraryLoader::{
            GetModuleHandleW, GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
        },
        Threading::{
            CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, CancelWaitableTimer, CreateEventW,
            CreateWaitableTimerExW, INFINITE, ResetEvent, SetEvent, SetWaitableTimerEx,
            TIMER_MODIFY_STATE, WaitForSingleObject,
        },
    },
};

pub(super) const MOTION: u8 = 1;
pub(super) const SEARCH: u8 = 2;
const DEFAULT_INTERVAL: Duration = Duration::from_nanos(16_666_667);
const OUTPUT_SETTLE: Duration = Duration::from_millis(65);
const UI_WATCHDOG: Duration = Duration::from_millis(650);
const COMPOSITOR_WAIT_MS: u32 = 250;
const COMPOSITOR_RETRY: Duration = Duration::from_secs(5);
const WAIT_ACCESS: u32 = 0x0010_0000; // SYNCHRONIZE
type DeviceName = [u16; 32];

pub(super) enum Wake {
    Message,
    Frame,
    Actor,
    ActivateWindow,
    Quit,
    Failed,
}

#[derive(Clone, Copy, Debug)]
struct Job {
    generation: u64,
    device: Option<DeviceName>,
    start_at: Instant,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Notice {
    Blank(Option<u32>, AdapterRoute),
    Compositor,
    Fault(Option<u32>, NativeDiagnostic),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NativeSource {
    Output,
    Compositor,
}
impl NativeSource {
    fn source(self) -> Source {
        match self {
            Self::Output => Source::OutputVBlank,
            Self::Compositor => Source::CompositorClock,
        }
    }
    fn stage(self, output: &'static str, compositor: &'static str) -> NativeDiagnostic {
        NativeDiagnostic::stage(match self {
            Self::Output => output,
            Self::Compositor => compositor,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct NativeDiagnostic {
    stage: &'static str,
    status: Option<u32>,
}
impl NativeDiagnostic {
    const fn stage(stage: &'static str) -> Self {
        Self {
            stage,
            status: None,
        }
    }
    const fn status(stage: &'static str, status: i32) -> Self {
        Self {
            stage,
            status: Some(status as u32),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AdapterRoute {
    GdiDisplayName,
    DisplayDc,
}
impl AdapterRoute {
    fn diagnostic(self) -> NativeDiagnostic {
        NativeDiagnostic::stage(match self {
            Self::GdiDisplayName => "output_from_gdi_display_name",
            Self::DisplayDc => "output_from_display_dc",
        })
    }
}

#[derive(Default)]
struct Slot {
    generation: u64,
    job: Option<Job>,
    permit: bool,
    notice: Option<Notice>,
    closed: bool,
}
impl Slot {
    fn select(&mut self, request: Option<(Option<DeviceName>, Instant)>) {
        self.generation = self.generation.wrapping_add(1);
        self.job = request.map(|(device, start_at)| Job {
            generation: self.generation,
            device,
            start_at,
        });
        self.permit = self.job.is_some();
        self.notice = None;
    }
    fn arm(&mut self) -> bool {
        if self.closed || self.job.is_none() || self.permit || self.notice.is_some() {
            return false;
        }
        self.permit = true;
        true
    }
    fn publish(&mut self, generation: u64, value: Notice) -> bool {
        if self.closed || self.generation != generation || !self.permit || self.notice.is_some() {
            return false;
        }
        self.permit = false;
        self.notice = Some(value);
        true
    }
    fn close(&mut self) {
        self.closed = true;
        self.select(None);
    }
}

// A real process-local HANDLE. The integer preserves the raw value while
// Arc keeps its allocation live through every worker/user/kernel wait.
struct OwnedHandle(usize);
impl OwnedHandle {
    fn new(raw: HANDLE) -> Option<Self> {
        (!raw.is_null()).then(|| Self(raw as usize))
    }
    fn raw(&self) -> HANDLE {
        self.0 as HANDLE
    }
    fn event(manual: bool) -> Option<Self> {
        Self::new(unsafe { CreateEventW(null(), i32::from(manual), 0, null()) })
    }
    fn timer(flags: u32) -> Option<Self> {
        Self::new(unsafe {
            CreateWaitableTimerExW(null(), null(), flags, WAIT_ACCESS | TIMER_MODIFY_STATE)
        })
    }
}
impl Drop for OwnedHandle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.raw()) };
    }
}

/// Auto-reset, coalescing notice for the worker's published UI mailbox.
pub(super) struct ActorWake(Arc<OwnedHandle>);
impl ActorWake {
    pub(super) fn new() -> Option<Self> {
        OwnedHandle::event(false).map(|handle| Self(Arc::new(handle)))
    }
    fn raw(&self) -> HANDLE {
        self.0.raw()
    }
    pub(super) fn callback(&self) -> Arc<dyn Fn() + Send + Sync> {
        let event = Arc::clone(&self.0);
        Arc::new(move || {
            // Worker posts to its owned kernel event, never a recyclable HWND.
            unsafe { SetEvent(event.raw()) };
        })
    }
}

fn relative_due(deadline: Instant) -> i64 {
    let ns = deadline
        .saturating_duration_since(Instant::now())
        .as_nanos();
    -(ns.div_ceil(100).clamp(1, i64::MAX as u128) as i64)
}
fn set_deadline(timer: HANDLE, deadline: Instant) -> bool {
    let units = relative_due(deadline);
    unsafe { SetWaitableTimerEx(timer, &units, 0, None, null(), null(), 0) != 0 }
}
fn ceil_millis(delay: Duration) -> u32 {
    delay
        .as_nanos()
        .div_ceil(1_000_000)
        .min(u128::from(INFINITE - 1)) as u32
}

struct Worker {
    command: OwnedHandle, // manual reset: also cancels the active native wait
    ready: OwnedHandle,   // automatic reset: one outstanding redraw notice
    slot: Mutex<Slot>,
}
impl Worker {
    fn start(source: NativeSource) -> Option<Arc<Self>> {
        let worker = Arc::new(Self {
            command: OwnedHandle::event(true)?,
            ready: OwnedHandle::event(false)?,
            slot: Mutex::new(Slot::default()),
        });
        let child = Arc::clone(&worker);
        // Never join on the UI thread. Closing signals the supported kernel
        // cancellation object; the worker still owns all its adapter/events
        // until it returns, even if a broken display driver stalls.
        thread::Builder::new()
            .name(match source {
                NativeSource::Output => "re-teledrive-output-vblank".into(),
                NativeSource::Compositor => "re-teledrive-compositor-clock".into(),
            })
            .spawn(move || child.run(source))
            .ok()?;
        Some(worker)
    }
    fn lock(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }
    fn select(&self, request: Option<(Option<DeviceName>, Instant)>) {
        let mut slot = self.lock();
        slot.select(request);
        // Serialize publication and native event reset with the generation
        // switch so a stale monitor event cannot queue a frame.
        unsafe {
            ResetEvent(self.ready.raw());
            SetEvent(self.command.raw());
        }
    }
    fn arm(&self) {
        let mut slot = self.lock();
        if slot.arm() {
            unsafe { SetEvent(self.command.raw()) };
        }
    }
    fn take(&self) -> Option<Notice> {
        self.lock().notice.take()
    }
    fn close(&self) {
        let mut slot = self.lock();
        slot.close();
        unsafe {
            ResetEvent(self.ready.raw());
            SetEvent(self.command.raw());
        }
    }
    fn publish(&self, job: Job, value: Notice) {
        let mut slot = self.lock();
        if slot.publish(job.generation, value) {
            unsafe { SetEvent(self.ready.raw()) };
        }
    }
    fn run(&self, source: NativeSource) {
        let mut backend = match source {
            NativeSource::Output => Backend::Output {
                api: KmtApi::load(),
                adapter: None,
                hz: None,
            },
            NativeSource::Compositor => Backend::Compositor(CompositorClock::load()),
        };
        let mut current = None;
        let mut last_frame: Option<Instant> = None;
        loop {
            let (selected, permit) = {
                let slot = self.lock();
                if slot.closed {
                    return;
                }
                // Clear while holding the slot: later UI writes can't have
                // their cancellation edge erased by this reset.
                unsafe { ResetEvent(self.command.raw()) };
                (slot.job, slot.permit)
            };
            if current != selected.map(|job| job.generation) {
                current = selected.map(|job| job.generation);
                backend.reset();
                last_frame = None;
            }
            let Some(job) = selected.filter(|_| permit) else {
                if unsafe { WaitForSingleObject(self.command.raw(), INFINITE) } != WAIT_OBJECT_0 {
                    return;
                }
                continue;
            };
            let settle = job.start_at.saturating_duration_since(Instant::now());
            if !settle.is_zero() {
                let result =
                    unsafe { WaitForSingleObject(self.command.raw(), ceil_millis(settle)) };
                if !matches!(result, WAIT_TIMEOUT | WAIT_OBJECT_0) {
                    return;
                }
                continue;
            }
            let Some(value) = backend.wait(job.device.as_ref(), self.command.raw()) else {
                continue;
            };
            let value = match value {
                Notice::Fault(..) => value,
                Notice::Blank(..) | Notice::Compositor => {
                    let now = Instant::now();
                    // Unsupported/virtual drivers sometimes report instant success.
                    // Avoid spin without treating a missed or coalesced slot as a fault.
                    if last_frame.is_some_and(|last| {
                        now.saturating_duration_since(last) < Duration::from_micros(250)
                    }) {
                        Notice::Fault(
                            backend.hz(),
                            source.stage(
                                "implausibly_fast_vblank",
                                "implausibly_fast_compositor_clock",
                            ),
                        )
                    } else {
                        last_frame = Some(now);
                        value
                    }
                }
            };
            self.publish(job, value);
        }
    }
}

// WDK d3dkmthk.h: a D3DKMT_HANDLE and VidPnSourceId are u32;
// each D3DKMT_PTR_TYPE in the wait array is a HANDLE on Windows x64/Arm64.
#[repr(C)]
struct OpenAdapterFromGdiDisplayName {
    device_name: DeviceName,
    handle: u32,
    luid: LUID,
    source: u32,
}
#[repr(C)]
struct OpenAdapterFromHdc {
    dc: HDC,
    handle: u32,
    luid: LUID,
    source: u32,
}
#[repr(C)]
struct CloseAdapter {
    handle: u32,
}
#[repr(C)]
struct WaitVBlank {
    handle: u32,
    device: u32,
    source: u32,
    count: u32,
    objects: [HANDLE; 8],
}
type OpenFromName = unsafe extern "system" fn(*mut OpenAdapterFromGdiDisplayName) -> i32;
type OpenFromHdc = unsafe extern "system" fn(*mut OpenAdapterFromHdc) -> i32;
type Close = unsafe extern "system" fn(*const CloseAdapter) -> i32;
type Wait = unsafe extern "system" fn(*const WaitVBlank) -> i32;
#[derive(Clone, Copy)]
struct KmtApi {
    named: Option<OpenFromName>,
    hdc: Option<OpenFromHdc>,
    close: Close,
    wait: Wait,
}
impl KmtApi {
    fn load() -> Result<Self, NativeDiagnostic> {
        // Win32 GDI is already statically imported by this app. No dynamic
        // DLL search path, and no uncancellable WaitForVBlank fallback.
        let gdi = unsafe { GetModuleHandleW(crate::theme::wide("gdi32.dll").as_ptr()) };
        if gdi.is_null() {
            return Err(NativeDiagnostic::stage("gdi_module_missing"));
        }
        unsafe {
            let named = GetProcAddress(gdi, c"D3DKMTOpenAdapterFromGdiDisplayName".as_ptr().cast())
                .map(|entry| std::mem::transmute::<_, OpenFromName>(entry));
            let hdc = GetProcAddress(gdi, c"D3DKMTOpenAdapterFromHdc".as_ptr().cast())
                .map(|entry| std::mem::transmute::<_, OpenFromHdc>(entry));
            if named.is_none() && hdc.is_none() {
                return Err(NativeDiagnostic::stage("adapter_entry_missing"));
            }
            let close = GetProcAddress(gdi, c"D3DKMTCloseAdapter".as_ptr().cast())
                .ok_or(NativeDiagnostic::stage("close_adapter_entry_missing"))?;
            let wait = GetProcAddress(gdi, c"D3DKMTWaitForVerticalBlankEvent2".as_ptr().cast())
                .ok_or(NativeDiagnostic::stage("cancellable_vblank_entry_missing"))?;
            Ok(Self {
                named,
                hdc,
                close: std::mem::transmute::<_, Close>(close),
                wait: std::mem::transmute::<_, Wait>(wait),
            })
        }
    }

    fn open(self, device: &DeviceName) -> Result<Adapter, NativeDiagnostic> {
        let named = self.named.map(|open| self.open_named(device, open));
        finish_open(named, || {
            self.hdc.map(|open| {
                // Only for the chosen display, with the documented display
                // driver argument. Never request the primary/virtual desktop DC.
                let display = crate::theme::wide("DISPLAY");
                let dc = unsafe { CreateDCW(display.as_ptr(), device.as_ptr(), null(), null()) };
                if dc.is_null() {
                    return Err(NativeDiagnostic::stage("create_display_dc"));
                }
                let mut query = OpenAdapterFromHdc {
                    dc,
                    handle: 0,
                    luid: LUID::default(),
                    source: 0,
                };
                let status = unsafe { open(&mut query) };
                unsafe { DeleteDC(dc) };
                self.adapter(status, query.handle, query.source, AdapterRoute::DisplayDc)
            })
        })
    }

    fn open_named(
        self,
        device: &DeviceName,
        open: OpenFromName,
    ) -> Result<Adapter, NativeDiagnostic> {
        // MONITORINFOEXW.szDevice was copied from the actual output, not
        // guessed from the primary monitor or a driver description.
        let mut query = OpenAdapterFromGdiDisplayName {
            device_name: *device,
            handle: 0,
            luid: LUID::default(),
            source: 0,
        };
        let status = unsafe { open(&mut query) };
        self.adapter(
            status,
            query.handle,
            query.source,
            AdapterRoute::GdiDisplayName,
        )
    }

    fn adapter(
        self,
        status: i32,
        handle: u32,
        source: u32,
        route: AdapterRoute,
    ) -> Result<Adapter, NativeDiagnostic> {
        let stage = match route {
            AdapterRoute::GdiDisplayName => "open_gdi_display_name",
            AdapterRoute::DisplayDc => "open_display_dc",
        };
        if status != 0 {
            return Err(NativeDiagnostic::status(stage, status));
        }
        if handle == 0 {
            return Err(NativeDiagnostic::stage(match route {
                AdapterRoute::GdiDisplayName => "empty_gdi_display_adapter",
                AdapterRoute::DisplayDc => "empty_display_dc_adapter",
            }));
        }
        Ok(Adapter {
            api: self,
            handle,
            source,
            route,
        })
    }
}

fn finish_open<T>(
    named: Option<Result<T, NativeDiagnostic>>,
    hdc: impl FnOnce() -> Option<Result<T, NativeDiagnostic>>,
) -> Result<T, NativeDiagnostic> {
    match named {
        Some(Ok(adapter)) => Ok(adapter), // known real output; don't create any DC
        Some(Err(named)) => {
            // Keep the authoritative named-route failure if both routes
            // fail. A successful compatibility route still overrides it.
            if let Some(Ok(adapter)) = hdc() {
                Ok(adapter)
            } else {
                Err(named)
            }
        }
        None => hdc().unwrap_or(Err(NativeDiagnostic::stage("adapter_entry_missing"))),
    }
}

struct Adapter {
    api: KmtApi,
    handle: u32,
    source: u32,
    route: AdapterRoute,
}
enum VBlank {
    Signal,
    Changed,
    Fault(i32),
}
impl Adapter {
    fn wait(&self, command: HANDLE) -> VBlank {
        let mut objects = [null_mut(); 8];
        objects[0] = command;
        let request = WaitVBlank {
            handle: self.handle,
            device: 0, // the display device is optional when an adapter was supplied
            source: self.source,
            count: 1,
            objects,
        };
        match unsafe { (self.api.wait)(&request) } {
            0 => VBlank::Signal,             // STATUS_WAIT_0
            1 => VBlank::Changed,            // STATUS_WAIT_1: our cancellation/retarget event
            status => VBlank::Fault(status), // unsupported, disconnected, or other driver error
        }
    }
}
impl Drop for Adapter {
    fn drop(&mut self) {
        unsafe {
            (self.api.close)(&CloseAdapter {
                handle: self.handle,
            })
        };
    }
}

type WaitForCompositorClock = unsafe extern "system" fn(u32, *const HANDLE, u32) -> u32;

struct SystemLibrary(HMODULE);
impl Drop for SystemLibrary {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

struct CompositorClock {
    // Keep the HMODULE reference alive until the worker has returned from wait.
    _library: SystemLibrary,
    wait: WaitForCompositorClock,
}
impl CompositorClock {
    fn load() -> Result<Self, NativeDiagnostic> {
        // This Windows 11 export is optional. System32-only loading keeps the
        // executable/AppDir, PATH and current-directory search out of the path.
        let name = crate::theme::wide("dcomp.dll");
        let module =
            unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            return Err(NativeDiagnostic::stage("compositor_module_missing"));
        }
        let library = SystemLibrary(module);
        let entry = unsafe {
            GetProcAddress(
                module,
                c"DCompositionWaitForCompositorClock".as_ptr().cast(),
            )
        }
        .ok_or(NativeDiagnostic::stage("compositor_entry_missing"))?;
        Ok(Self {
            _library: library,
            // dcomp.h: DWORD WINAPI (UINT count, const HANDLE *, DWORD timeout).
            wait: unsafe { std::mem::transmute::<_, WaitForCompositorClock>(entry) },
        })
    }

    fn wait(&self, command: HANDLE) -> Option<Notice> {
        let status = unsafe { (self.wait)(1, &command, COMPOSITOR_WAIT_MS) };
        compositor_result(status, || {
            (unsafe { WaitForSingleObject(command, 0) }) == WAIT_OBJECT_0
        })
    }
}

fn compositor_result(status: u32, command_signalled: impl FnOnce() -> bool) -> Option<Notice> {
    // Microsoft's clock sample uses WAIT_OBJECT_0 + count for the compositor,
    // WAIT_OBJECT_0 for our sole command HANDLE. An unexplained zero must not
    // spin if a driver ever reports generic success rather than a wait index.
    Some(if status == WAIT_OBJECT_0 + 1 {
        Notice::Compositor
    } else if status == WAIT_OBJECT_0 && command_signalled() {
        return None;
    } else {
        let stage = match status {
            WAIT_OBJECT_0 => "compositor_unexpected_command",
            WAIT_TIMEOUT => "compositor_wait_timeout",
            n if n == STATUS_GRAPHICS_PRESENT_OCCLUDED as u32 => "compositor_display_occluded",
            _ => "wait_compositor_clock",
        };
        Notice::Fault(None, NativeDiagnostic::status(stage, status as i32))
    })
}

enum Backend {
    Output {
        api: Result<KmtApi, NativeDiagnostic>,
        adapter: Option<Adapter>,
        hz: Option<u32>,
    },
    Compositor(Result<CompositorClock, NativeDiagnostic>),
}
impl Backend {
    fn reset(&mut self) {
        if let Self::Output { adapter, hz, .. } = self {
            *adapter = None;
            *hz = None;
        }
    }
    fn hz(&self) -> Option<u32> {
        match self {
            Self::Output { hz, .. } => *hz,
            // The system compositor heartbeat is not the nominal mode of
            // whichever monitor the GDI HWND is on.
            Self::Compositor(_) => None,
        }
    }
    fn wait(&mut self, device: Option<&DeviceName>, command: HANDLE) -> Option<Notice> {
        match self {
            Self::Output { api, adapter, hz } => {
                if adapter.is_none() {
                    let Some(device) = device else {
                        return Some(Notice::Fault(
                            None,
                            NativeDiagnostic::stage("monitor_device_unavailable"),
                        ));
                    };
                    *hz = output_refresh(device);
                    match api.and_then(|api| api.open(device)) {
                        Ok(opened) => *adapter = Some(opened),
                        Err(reason) => return Some(Notice::Fault(*hz, reason)),
                    }
                }
                // A new target may have been set during the driver call.
                if unsafe { WaitForSingleObject(command, 0) } == WAIT_OBJECT_0 {
                    return None;
                }
                let connection = adapter.as_ref()?;
                match connection.wait(command) {
                    VBlank::Signal => Some(Notice::Blank(*hz, connection.route)),
                    VBlank::Changed => None,
                    VBlank::Fault(status) => Some(Notice::Fault(
                        *hz,
                        NativeDiagnostic::status("wait_vblank", status),
                    )),
                }
            }
            Self::Compositor(Ok(clock)) => clock.wait(command),
            Self::Compositor(Err(reason)) => Some(Notice::Fault(None, *reason)),
        }
    }
}

fn monitor_device(monitor: HMONITOR) -> Option<DeviceName> {
    if monitor.is_null() {
        return None;
    }
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    (unsafe { GetMonitorInfoW(monitor, &mut info.monitorInfo) } != 0
        && info.szDevice[0] != 0
        && info.szDevice.contains(&0))
    .then_some(info.szDevice)
}
fn output_refresh(device: &DeviceName) -> Option<u32> {
    let mut mode = DEVMODEW {
        dmSize: size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    if unsafe { EnumDisplaySettingsW(device.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode) } == 0 {
        return None;
    }
    nominal_hz(mode.dmDisplayFrequency)
}
fn nominal_hz(hz: u32) -> Option<u32> {
    (2..=1000).contains(&hz).then_some(hz)
}
fn interval(hz: Option<u32>) -> Duration {
    hz.map_or(DEFAULT_INTERVAL, |hz| {
        Duration::from_nanos(1_000_000_000 / u64::from(hz))
    })
}
fn visible(owner: HWND) -> bool {
    unsafe { IsWindowVisible(owner) != 0 && IsIconic(owner) == 0 }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    OutputVBlank,
    CompositorClock,
    HighResolutionWaitable,
    WindowTimer,
}
impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::OutputVBlank => "output_vblank",
            Self::CompositorClock => "compositor_clock",
            Self::HighResolutionWaitable => "high_resolution_waitable",
            Self::WindowTimer => "window_timer_fallback",
        }
    }
}
#[derive(Clone, Copy, Default)]
struct Evidence {
    latest: Option<(Source, Option<u32>)>,
    vblank_frames: u64,
    compositor_wakes: u64,
}
impl Evidence {
    fn record(&mut self, source: Source, hz: Option<u32>) {
        self.latest = Some((source, hz));
        if source == Source::OutputVBlank {
            self.vblank_frames = self.vblank_frames.saturating_add(1);
        }
        if source == Source::CompositorClock {
            self.compositor_wakes = self.compositor_wakes.saturating_add(1);
        }
    }
}

#[derive(Clone, Copy)]
struct Rejection {
    monitor: HMONITOR,
    reason: NativeDiagnostic,
    retry_at: Option<Instant>,
}
impl Rejection {
    fn screening(self, monitor: HMONITOR, now: Instant) -> Option<NativeDiagnostic> {
        (monitor == self.monitor && self.retry_at.is_none_or(|retry_at| now < retry_at))
            .then_some(self.reason)
    }
}

pub(super) struct FrameClock {
    timer: Option<OwnedHandle>,
    high_resolution_enabled: Cell<bool>,
    message_only: Cell<bool>,
    due: Cell<Option<Instant>>,
    roles: Cell<u8>,
    timer_fallback: Cell<bool>,
    output_worker: std::cell::OnceCell<Arc<Worker>>,
    compositor_worker: std::cell::OnceCell<Arc<Worker>>,
    monitor: Cell<HMONITOR>,
    output_rejected: Cell<Option<Rejection>>,
    compositor_rejected: Cell<Option<Rejection>>,
    nominal: Cell<Option<u32>>,
    nominal_monitor: Cell<HMONITOR>,
    native: Cell<Option<NativeSource>>,
    requested: Cell<Option<NativeSource>>,
    prefer_message: Cell<bool>,
    watchdog: Cell<Option<Instant>>,
    evidence: Cell<Evidence>,
    native_diagnostic: Cell<Option<NativeDiagnostic>>,
    output_diagnostic: Cell<Option<NativeDiagnostic>>,
}
impl FrameClock {
    pub(super) fn new() -> Self {
        let timer = OwnedHandle::timer(CREATE_WAITABLE_TIMER_HIGH_RESOLUTION);
        Self {
            high_resolution_enabled: Cell::new(timer.is_some()),
            message_only: Cell::new(false),
            timer,
            due: Cell::new(None),
            roles: Cell::new(0),
            timer_fallback: Cell::new(false),
            output_worker: std::cell::OnceCell::new(),
            compositor_worker: std::cell::OnceCell::new(),
            monitor: Cell::new(null_mut()),
            output_rejected: Cell::new(None),
            compositor_rejected: Cell::new(None),
            nominal: Cell::new(None),
            nominal_monitor: Cell::new(null_mut()),
            native: Cell::new(None),
            requested: Cell::new(None),
            prefer_message: Cell::new(false),
            watchdog: Cell::new(None),
            evidence: Cell::new(Evidence::default()),
            native_diagnostic: Cell::new(None),
            output_diagnostic: Cell::new(None),
        }
    }

    pub(super) fn roles(&self) -> u8 {
        self.roles.get()
    }

    fn source(&self) -> Source {
        if let Some(native) = self.native.get() {
            native.source()
        } else if self.high_resolution_enabled.get() {
            Source::HighResolutionWaitable
        } else {
            Source::WindowTimer
        }
    }

    pub(super) fn mode(&self) -> &'static str {
        self.source().name()
    }

    /// Nominal desktop mode, not a measurement of actual display or paint cadence.
    pub(super) fn refresh_hz(&self) -> Option<u32> {
        self.nominal.get()
    }

    /// Evidence is kept separately from the active source: stopping an output
    /// must not turn an earlier output signal into a fictional fallback.
    pub(super) fn evidence_mode(&self) -> Option<&'static str> {
        self.evidence.get().latest.map(|(source, _)| source.name())
    }
    pub(super) fn evidence_refresh_hz(&self) -> Option<u32> {
        self.evidence.get().latest.and_then(|(_, hz)| hz)
    }
    pub(super) fn vblank_frames(&self) -> u64 {
        self.evidence.get().vblank_frames
    }
    /// Compositor heartbeats are not per-monitor vblanks or proof of display.
    pub(super) fn compositor_wakes(&self) -> u64 {
        self.evidence.get().compositor_wakes
    }
    /// Last observed output route or fallback reason; never contains output
    /// names, machine identifiers or driver paths. Kept across stop for smoke.
    pub(super) fn native_diagnostic(&self) -> Option<(&'static str, Option<u32>)> {
        self.native_diagnostic.get().map(|d| (d.stage, d.status))
    }
    /// Keeps the KMT route or failure even when a later compositor probe wins.
    pub(super) fn output_diagnostic(&self) -> Option<(&'static str, Option<u32>)> {
        self.output_diagnostic.get().map(|d| (d.stage, d.status))
    }

    fn record(&self, source: Source) {
        let mut evidence = self.evidence.get();
        evidence.record(source, self.nominal.get());
        self.evidence.set(evidence);
    }

    /// A posted WM_TIMER may outlive KillTimer during an output handoff.
    pub(super) fn uses_window_timer(&self) -> bool {
        self.timer_fallback.get()
    }
    pub(super) fn record_window_timer(&self) {
        if self.uses_window_timer() {
            self.record(Source::WindowTimer);
        }
    }

    fn remember_rate(&self, rate: Option<u32>) {
        self.nominal.set(rate);
        self.nominal_monitor.set(self.monitor.get());
    }

    fn timer_handle(&self) -> Option<HANDLE> {
        self.timer
            .as_ref()
            .filter(|_| self.high_resolution_enabled.get())
            .map(OwnedHandle::raw)
    }
    fn program(&self, deadline: Instant) -> bool {
        let Some(timer) = self.timer_handle() else {
            return false;
        };
        if set_deadline(timer, deadline) {
            self.due.set(Some(deadline));
            true
        } else {
            self.disable_high_resolution();
            false
        }
    }
    fn disable_high_resolution(&self) {
        self.due.set(None);
        // Keep the failed timer handle alive through any nested message
        // dispatch until the outer message wait has returned.
        self.high_resolution_enabled.set(false);
    }
    fn stop_software(&self, owner: HWND) {
        if self.due.take().is_some()
            && let Some(timer) = self.timer_handle()
        {
            unsafe { CancelWaitableTimer(timer) };
        }
        if self.timer_fallback.replace(false) {
            unsafe { KillTimer(owner, MOTION_TIMER) };
        }
    }
    fn start_fallback(&self, owner: HWND) -> bool {
        if !self.timer_fallback.get() {
            let delay = ceil_millis(interval(self.nominal.get())).max(10);
            self.timer_fallback
                .set(unsafe { SetTimer(owner, MOTION_TIMER, delay, None) != 0 });
        }
        self.timer_fallback.get()
    }
    fn start_software(&self, owner: HWND) -> bool {
        self.due.get().is_some()
            || self.timer_fallback.get()
            || self.program(Instant::now() + interval(self.nominal.get()))
            || self.start_fallback(owner)
    }
    fn cancel_native(&self) {
        self.native.set(None);
        self.watchdog.set(None);
        if let Some(worker) = self
            .requested
            .take()
            .and_then(|source| self.worker(source).get())
        {
            worker.select(None);
        }
    }
    fn worker(&self, source: NativeSource) -> &std::cell::OnceCell<Arc<Worker>> {
        match source {
            NativeSource::Output => &self.output_worker,
            NativeSource::Compositor => &self.compositor_worker,
        }
    }
    fn reject_native(&self, owner: HWND, source: NativeSource, reason: NativeDiagnostic) -> bool {
        self.native_diagnostic.set(Some(reason));
        self.cancel_native();
        match source {
            NativeSource::Output => {
                self.output_diagnostic.set(Some(reason));
                self.output_rejected.set(Some(Rejection {
                    monitor: self.monitor.get(),
                    reason,
                    retry_at: None,
                }));
                // If the output thread itself hung in its driver, its
                // cancellation cannot delay the independent compositor wait.
                self.start_compositor(Duration::ZERO);
            }
            NativeSource::Compositor => self.reject_compositor(reason),
        }
        // Keep an already armed software deadline rather than defer the first
        // frame (or reset its phase) while checking native availability.
        self.start_software(owner) || self.requested.get().is_some()
    }
    fn reject_compositor(&self, reason: NativeDiagnostic) {
        self.native_diagnostic.set(Some(reason));
        self.compositor_rejected.set(Some(Rejection {
            monitor: self.monitor.get(),
            reason,
            // Wake again only on a future active burst/monitor change, not
            // from a periodic retry while idle. Older OS export failures
            // stay cached in the worker itself.
            retry_at: Some(Instant::now() + COMPOSITOR_RETRY),
        }));
    }
    fn start_compositor(&self, delay: Duration) {
        if let Some(reason) = self
            .compositor_rejected
            .get()
            .and_then(|failure| failure.screening(self.monitor.get(), Instant::now()))
        {
            self.native_diagnostic.set(Some(reason));
        } else if let Err(reason) = self.start_native(NativeSource::Compositor, None, delay) {
            self.reject_compositor(reason);
        }
    }
    fn start_native(
        &self,
        source: NativeSource,
        device: Option<DeviceName>,
        delay: Duration,
    ) -> Result<(), NativeDiagnostic> {
        let access = self.worker(source);
        let worker = access
            .get()
            .cloned()
            .or_else(|| {
                let worker = Worker::start(source)?;
                access.set(Arc::clone(&worker)).ok()?;
                Some(worker)
            })
            .ok_or(source.stage("output_worker_unavailable", "compositor_worker_unavailable"))?;
        let start = Instant::now() + delay;
        worker.select(Some((device, start)));
        self.requested.set(Some(source));
        self.watchdog.set(Some(start + UI_WATCHDOG));
        Ok(())
    }

    pub(super) fn output_changed(&self, owner: HWND, force: bool) {
        if self.message_only.get() {
            if self.roles.get() != 0 && visible(owner) {
                self.start_fallback(owner);
            } else {
                self.suspend(owner);
            }
            return;
        }
        if force {
            self.output_rejected.set(None);
            self.compositor_rejected.set(None);
        }
        if self.roles.get() == 0 || !visible(owner) {
            self.suspend(owner);
            if force {
                self.remember_rate(None);
            }
            return;
        }
        let current = unsafe { MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST) };
        let previous = self.monitor.replace(current);
        if current == previous
            && !force
            && (!current.is_null()
                || self.requested.get().is_some()
                || self.due.get().is_some()
                || self.timer_fallback.get())
        {
            if self.watchdog.get().is_none() {
                self.start_software(owner);
            }
            return;
        }
        self.cancel_native();
        self.stop_software(owner);
        if force || self.nominal_monitor.get() != current {
            self.remember_rate(None);
            self.output_diagnostic.set(None);
        }
        let delay = if previous.is_null() && !force {
            Duration::ZERO
        } else {
            OUTPUT_SETTLE
        };
        let prior = self
            .output_rejected
            .get()
            .and_then(|failure| failure.screening(current, Instant::now()));
        let primary = match prior {
            Some(reason) => Err(reason),
            None => monitor_device(current)
                .ok_or(NativeDiagnostic::stage("monitor_device_unavailable"))
                .and_then(|device| self.start_native(NativeSource::Output, Some(device), delay)),
        };
        if let Err(reason) = primary {
            self.output_diagnostic.set(Some(reason));
            self.native_diagnostic.set(Some(reason));
            self.start_compositor(delay);
        }
        self.start_software(owner);
    }

    pub(super) fn set(&self, owner: HWND, role: u8, active: bool) -> bool {
        let old = self.roles.get();
        let mask = if active { old | role } else { old & !role };
        self.roles.set(mask);
        if mask == 0 {
            self.suspend(owner);
            return false;
        }
        if old == 0 || !visible(owner) {
            self.output_changed(owner, false);
        }
        active && (self.watchdog.get().is_some() || (visible(owner) && self.start_software(owner)))
    }

    fn suspend(&self, owner: HWND) {
        self.cancel_native();
        self.stop_software(owner);
        self.monitor.set(null_mut());
        self.prefer_message.set(false);
    }
    pub(super) fn stop(&self, owner: HWND) {
        self.roles.set(0);
        self.suspend(owner);
    }

    fn accept_native(
        &self,
        owner: HWND,
        source: NativeSource,
        reason: NativeDiagnostic,
        worker: &Worker,
    ) -> Wake {
        self.native_diagnostic.set(Some(reason));
        self.native.set(Some(source));
        self.stop_software(owner);
        self.record(source.source());
        self.prefer_message.set(true);
        if source == NativeSource::Compositor {
            // The slot was just consumed. Let the worker wait for the next
            // heartbeat while GDI renders this frame, not after it returns:
            // painting over a heartbeat need not halve the wake rate. The
            // one-notice slot still coalesces backlog; no catch-up burst.
            self.compositor_rejected.set(None);
            self.watchdog.set(Some(Instant::now() + UI_WATCHDOG));
            worker.arm();
        }
        Wake::Frame
    }

    /// A broken waitable device/event is not a reason to close the client.
    /// Keep USER32 messages and low-resolution timing; let PULSE poll the actor.
    unsafe fn message_only(&self, owner: HWND) {
        self.message_only.set(true);
        crate::window_lifecycle::record(crate::window_lifecycle::Event::FrameWaitDegraded);
        self.cancel_native();
        self.stop_software(owner);
        self.disable_high_resolution();
        self.native_diagnostic
            .set(Some(NativeDiagnostic::stage("message_clock_fallback")));
        if self.roles.get() != 0 && visible(owner) {
            self.start_fallback(owner);
        }
        // Wake regular storage polling even if native wait handles have failed.
        unsafe { SetTimer(owner, PULSE, 75, None) };
    }

    fn next_window_message(msg: &mut MSG) -> Wake {
        match unsafe { GetMessageW(msg, null_mut(), 0, 0) } {
            -1 => Wake::Failed,
            0 => Wake::Quit,
            _ => Wake::Message,
        }
    }

    /// Wait for actual output/approximate timing or native messages without
    /// polling. A nested native modal does not consume outer present notices.
    pub(super) unsafe fn next(
        &self,
        owner: HWND,
        msg: &mut MSG,
        actor: Option<&ActorWake>,
        activation: Option<&crate::desktop_activation::Event>,
    ) -> Wake {
        loop {
            if self.message_only.get() {
                return Self::next_window_message(msg);
            }
            if self.prefer_message.replace(false)
                && unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0
            {
                return if msg.message == WM_QUIT {
                    Wake::Quit
                } else {
                    Wake::Message
                };
            }
            let request = self
                .requested
                .get()
                .and_then(|source| self.worker(source).get().map(|worker| (source, worker)));
            let worker = request.map(|(_, worker)| worker);
            let timer = self.timer_handle().filter(|_| self.due.get().is_some());
            if worker.is_none() && timer.is_none() && actor.is_none() && activation.is_none() {
                return Self::next_window_message(msg);
            }
            let mut objects = [null_mut(); 4];
            let mut count = 0;
            if let Some(worker) = worker {
                objects[count] = worker.ready.raw();
                count += 1;
            }
            if let Some(timer) = timer {
                objects[count] = timer;
                count += 1;
            }
            let activation_index = activation.map(|wake| {
                let index = count;
                objects[count] = wake.raw();
                count += 1;
                WAIT_OBJECT_0 + index as u32
            });
            let actor_index = actor.map(|wake| {
                let index = count;
                objects[count] = wake.raw();
                count += 1;
                WAIT_OBJECT_0 + index as u32
            });
            let timeout = self.watchdog.get().map_or(INFINITE, |deadline| {
                ceil_millis(deadline.saturating_duration_since(Instant::now()))
            });
            let wait = if timeout == 0
                && let Some(worker) = worker
            {
                // Give an already queued clock tick first choice. Otherwise the
                // watchdog fires even during a continuous native input queue.
                match unsafe { WaitForSingleObject(worker.ready.raw(), 0) } {
                    WAIT_OBJECT_0 => WAIT_OBJECT_0,
                    _ => WAIT_TIMEOUT,
                }
            } else {
                unsafe {
                    MsgWaitForMultipleObjectsEx(
                        count as u32,
                        objects.as_ptr(),
                        timeout,
                        QS_ALLINPUT,
                        MWMO_INPUTAVAILABLE,
                    )
                }
            };
            match wait {
                WAIT_OBJECT_0 if worker.is_some() => {
                    let Some((source, worker)) = request else {
                        self.message_only(owner);
                        continue;
                    };
                    match worker.take() {
                        Some(Notice::Blank(hz, route)) => {
                            let reason = route.diagnostic();
                            self.output_diagnostic.set(Some(reason));
                            self.remember_rate(hz);
                            return self.accept_native(owner, source, reason, worker);
                        }
                        Some(Notice::Compositor) => {
                            return self.accept_native(
                                owner,
                                source,
                                NativeDiagnostic::stage("compositor_clock"),
                                worker,
                            );
                        }
                        Some(Notice::Fault(hz, reason)) => {
                            if source == NativeSource::Output {
                                self.remember_rate(hz);
                            }
                            if !self.reject_native(owner, source, reason) {
                                self.message_only(owner);
                            }
                        }
                        None => {} // obsolete event already drained by a monitor transition
                    }
                }
                n if activation_index == Some(n) => {
                    self.prefer_message.set(true);
                    return Wake::ActivateWindow;
                }
                n if actor_index == Some(n) => {
                    self.prefer_message.set(true);
                    return Wake::Actor;
                }
                n if n == WAIT_OBJECT_0 + count as u32 => {
                    if unsafe { PeekMessageW(msg, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                        return if msg.message == WM_QUIT {
                            Wake::Quit
                        } else {
                            Wake::Message
                        };
                    }
                }
                n if n < WAIT_OBJECT_0 + count as u32 => {
                    self.record(Source::HighResolutionWaitable);
                    self.prefer_message.set(true);
                    return Wake::Frame;
                }
                WAIT_TIMEOUT if worker.is_some() => {
                    let Some((source, _)) = request else {
                        self.message_only(owner);
                        continue;
                    };
                    let reason = source.stage("output_watchdog", "compositor_watchdog");
                    if !self.reject_native(owner, source, reason) {
                        self.message_only(owner);
                    }
                }
                // A wait failure can originate in any of the handles, not
                // just the currently selected frame clock. Retrying the same
                // complete set here can spin with a permanently failed handle.
                WAIT_FAILED => self.message_only(owner),
                _ => self.message_only(owner),
            }
        }
    }

    pub(super) fn after_present(&self, owner: HWND) {
        if self.roles.get() == 0 || !visible(owner) {
            self.suspend(owner);
            return;
        }
        if let Some(source) = self.native.get() {
            if source == NativeSource::Output
                && let Some(worker) = self.output_worker.get()
            {
                self.watchdog.set(Some(Instant::now() + UI_WATCHDOG));
                worker.arm();
            }
        } else if let Some(due) = self.due.get() {
            let next = advance(due, Instant::now(), interval(self.nominal.get()));
            if !self.program(next) {
                self.start_fallback(owner);
            }
        }
    }
}
impl Drop for FrameClock {
    fn drop(&mut self) {
        for worker in [&self.output_worker, &self.compositor_worker] {
            if let Some(worker) = worker.get() {
                worker.close();
            }
        }
    }
}

impl State {
    pub(super) fn set_motion_clock(&self, h: HWND, active: bool) {
        self.frame_clock.set(h, MOTION, active);
    }
}

fn advance(due: Instant, now: Instant, interval: Duration) -> Instant {
    // Skip missed slots instead of issuing catch-up paints. Outside a short
    // bounded phase offset (suspend/modal) reset to the current clock.
    let missed = now.saturating_duration_since(due).as_nanos() / interval.as_nanos();
    if missed < 120 {
        due + interval * (missed as u32 + 1)
    } else {
        now + interval
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_clock_degradation_keeps_dispatching_on_real_windows_queue() {
        let clock = FrameClock::new();
        let mut msg = MSG::default();
        let marker = WM_APP + 0x213;
        unsafe {
            // Ensure this test thread owns a USER32 queue, then exercise the
            // same path used after the combined wait fails (not a fake HWND).
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            let hwnd = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                10,
                10,
                340,
                220,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!hwnd.is_null());
            assert_ne!(PostMessageW(hwnd, marker, 7, 0), 0);
            clock.message_only(hwnd);
            assert!(clock.message_only.get());
            assert!(clock.timer_handle().is_none());
            assert_eq!(
                clock.native_diagnostic().map(|it| it.0),
                Some("message_clock_fallback")
            );
            loop {
                assert!(matches!(
                    clock.next(hwnd, &mut msg, None, None),
                    Wake::Message
                ));
                if msg.message == marker && msg.hwnd == hwnd {
                    break;
                }
            }
            KillTimer(hwnd, PULSE);
            assert_ne!(DestroyWindow(hwnd), 0);
        }
    }

    #[test]
    fn deadline_preserves_phase_and_never_emits_catch_up_frames() {
        let start = Instant::now();
        for hz in [None, Some(60), Some(144), Some(240)] {
            let beat = interval(hz);
            assert_eq!(advance(start, start + beat / 2, beat), start + beat);
            assert_eq!(advance(start, start + beat * 2, beat), start + beat * 3);
            let resumed = start + Duration::from_secs(30);
            assert_eq!(advance(start, resumed, beat), resumed + beat);
        }
        assert_eq!(interval(Some(144)).as_nanos(), 6_944_444);
        assert_eq!(nominal_hz(0), None);
        assert_eq!(nominal_hz(1), None);
        assert_eq!(nominal_hz(240), Some(240));
    }

    #[test]
    fn one_pending_notice_and_one_permit_until_presented() {
        let now = Instant::now();
        let mut slot = Slot::default();
        assert!(!slot.arm());
        slot.select(Some((Some([10; 32]), now)));
        let job = slot.job.unwrap();
        assert!(!slot.arm());
        assert!(slot.publish(
            job.generation,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName)
        ));
        assert!(!slot.publish(
            job.generation,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName)
        ));
        assert!(!slot.arm());
        assert_eq!(
            slot.notice.take(),
            Some(Notice::Blank(Some(144), AdapterRoute::GdiDisplayName))
        );
        assert!(slot.arm());
        assert!(!slot.arm());
    }

    #[test]
    fn monitor_transfer_debounces_and_drops_old_frames_and_inactive_work() {
        let now = Instant::now();
        let mut slot = Slot::default();
        slot.select(Some((Some([1; 32]), now)));
        let first = slot.job.unwrap();
        assert!(slot.publish(
            first.generation,
            Notice::Blank(Some(60), AdapterRoute::GdiDisplayName)
        ));
        slot.select(Some((Some([2; 32]), now + OUTPUT_SETTLE)));
        let second = slot.job.unwrap();
        assert_ne!(first.device, second.device);
        assert_eq!(second.start_at, now + OUTPUT_SETTLE);
        assert!(slot.notice.is_none());
        assert!(!slot.publish(
            first.generation,
            Notice::Blank(Some(60), AdapterRoute::GdiDisplayName)
        ));
        assert!(slot.publish(
            second.generation,
            Notice::Fault(Some(144), NativeDiagnostic::stage("test_fault"))
        ));
        assert_eq!(
            slot.notice.take(),
            Some(Notice::Fault(
                Some(144),
                NativeDiagnostic::stage("test_fault")
            ))
        );
        slot.select(None);
        assert!(!slot.arm());
        assert!(!slot.publish(
            second.generation,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName)
        ));
        slot.select(Some((Some([2; 32]), now)));
        let resumed = slot.job.unwrap();
        slot.close();
        assert!(!slot.publish(
            resumed.generation,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName)
        ));
        assert!(!slot.arm());
    }

    #[test]
    fn output_and_compositor_evidence_are_distinct_from_each_other_and_software() {
        let mut proof = Evidence::default();
        assert!(proof.latest.is_none());
        proof.record(Source::HighResolutionWaitable, Some(144));
        assert_eq!(proof.vblank_frames, 0);
        proof.record(Source::OutputVBlank, Some(144));
        assert_eq!(proof.vblank_frames, 1);
        assert_eq!(proof.compositor_wakes, 0);
        proof.record(Source::CompositorClock, Some(144));
        proof.record(Source::CompositorClock, Some(144));
        assert_eq!(proof.vblank_frames, 1);
        assert_eq!(proof.compositor_wakes, 2);
        assert_eq!(
            proof.latest.map(|(source, hz)| (source.name(), hz)),
            Some(("compositor_clock", Some(144))), // nominal display mode, not clock cadence
        );
        proof.record(Source::WindowTimer, Some(60));
        assert_eq!(proof.vblank_frames, 1);
        assert_eq!(proof.compositor_wakes, 2);
        assert_eq!(
            proof.latest.map(|(source, hz)| (source.name(), hz)),
            Some(("window_timer_fallback", Some(60))),
        );
    }

    #[test]
    fn dcomposition_wait_index_command_timeout_and_driver_status_are_distinct() {
        let irrelevant = || panic!("only check the command handle if its index returned");
        assert_eq!(
            compositor_result(WAIT_OBJECT_0 + 1, irrelevant),
            Some(Notice::Compositor)
        );
        assert_eq!(compositor_result(WAIT_OBJECT_0, || true), None);
        for (status, stage) in [
            (WAIT_OBJECT_0, "compositor_unexpected_command"),
            (WAIT_TIMEOUT, "compositor_wait_timeout"),
            (
                STATUS_GRAPHICS_PRESENT_OCCLUDED as u32,
                "compositor_display_occluded",
            ),
            (WAIT_FAILED, "wait_compositor_clock"),
            (0xc000_00bbu32, "wait_compositor_clock"),
        ] {
            assert_eq!(
                compositor_result(status, || false),
                Some(Notice::Fault(
                    None,
                    NativeDiagnostic::status(stage, status as i32)
                )),
            );
        }
    }

    #[test]
    fn compositor_wake_can_prearm_one_next_frame_during_paint_but_never_queue_more() {
        let now = Instant::now();
        let mut slot = Slot::default();
        slot.select(Some((None, now)));
        let old = slot.job.unwrap().generation;
        assert!(slot.publish(old, Notice::Compositor));
        assert!(!slot.arm());
        assert_eq!(slot.notice.take(), Some(Notice::Compositor));
        assert!(slot.arm()); // arm before, not after, the following paint
        assert!(slot.publish(old, Notice::Compositor));
        assert!(!slot.arm());
        assert!(!slot.publish(old, Notice::Compositor));
        slot.select(Some((None, now + OUTPUT_SETTLE)));
        assert!(slot.notice.is_none());
        assert!(!slot.publish(old, Notice::Compositor));
        assert!(slot.publish(slot.job.unwrap().generation, Notice::Compositor));
        slot.close();
        assert!(!slot.arm());
        assert!(slot.notice.is_none());
    }

    #[test]
    fn failed_clock_retries_only_on_new_output_or_after_transient_cooldown() {
        let monitor = 1usize as HMONITOR;
        let other = 2usize as HMONITOR;
        let now = Instant::now();
        let reason = NativeDiagnostic::stage("test_failure");
        let permanent = Rejection {
            monitor,
            reason,
            retry_at: None,
        };
        assert_eq!(
            permanent.screening(monitor, now + COMPOSITOR_RETRY),
            Some(reason)
        );
        assert_eq!(permanent.screening(other, now), None);
        let transient = Rejection {
            retry_at: Some(now + COMPOSITOR_RETRY),
            ..permanent
        };
        assert_eq!(transient.screening(monitor, now), Some(reason));
        assert_eq!(transient.screening(other, now), None);
        assert_eq!(transient.screening(monitor, now + COMPOSITOR_RETRY), None);
    }

    #[cfg(windows)]
    #[test]
    fn real_win32_events_cancel_work_and_never_count_backlogged_frames() {
        let worker = Worker {
            command: OwnedHandle::event(true).expect("manual cancel event"),
            ready: OwnedHandle::event(false).expect("auto-reset frame event"),
            slot: Mutex::new(Slot::default()),
        };
        let event = |handle| unsafe { WaitForSingleObject(handle, 0) };
        let command = worker.command.raw();
        let ready = worker.ready.raw();
        assert_eq!(event(command), WAIT_TIMEOUT);
        assert_eq!(event(ready), WAIT_TIMEOUT);
        let now = Instant::now();
        worker.select(Some((Some([1; 32]), now)));
        let first = worker.lock().job.unwrap();
        assert_eq!(event(command), WAIT_OBJECT_0);
        unsafe { ResetEvent(command) };
        worker.publish(
            first,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName),
        );
        worker.publish(
            first,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName),
        );
        assert_eq!(event(ready), WAIT_OBJECT_0);
        assert_eq!(event(ready), WAIT_TIMEOUT);
        assert_eq!(
            worker.take(),
            Some(Notice::Blank(Some(144), AdapterRoute::GdiDisplayName))
        );
        worker.arm();
        assert_eq!(event(command), WAIT_OBJECT_0);
        unsafe { ResetEvent(command) };
        worker.select(Some((Some([2; 32]), now + OUTPUT_SETTLE)));
        assert_eq!(event(command), WAIT_OBJECT_0);
        worker.publish(
            first,
            Notice::Blank(Some(144), AdapterRoute::GdiDisplayName),
        );
        assert_eq!(event(ready), WAIT_TIMEOUT);
        let second = worker.lock().job.unwrap();
        worker.close();
        assert_eq!(event(command), WAIT_OBJECT_0);
        worker.publish(
            second,
            Notice::Blank(Some(60), AdapterRoute::GdiDisplayName),
        );
        assert_eq!(event(ready), WAIT_TIMEOUT);
        assert!(worker.take().is_none());
    }

    #[test]
    fn named_output_uses_the_exact_selected_name_and_vidpn_source() {
        use std::sync::atomic::{AtomicU32, Ordering};
        const CHOSEN: DeviceName = [
            92, 92, 46, 92, 68, 73, 83, 80, 76, 65, 89, 57, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0, 0, 0, 0, 0, 0,
        ]; // synthetic \.\DISPLAY9
        static CLOSED: AtomicU32 = AtomicU32::new(0);
        unsafe extern "system" fn open(query: *mut OpenAdapterFromGdiDisplayName) -> i32 {
            let query = unsafe { &mut *query };
            if query.device_name != CHOSEN {
                return 0xc000000d_u32 as i32; // STATUS_INVALID_PARAMETER
            }
            query.handle = 71;
            query.source = 9;
            0
        }
        unsafe extern "system" fn wait(query: *const WaitVBlank) -> i32 {
            let query = unsafe { &*query };
            if query.handle == 71
                && query.source == 9
                && query.count == 1
                && query.objects[0] as usize == 123
            {
                0
            } else {
                0xc000000d_u32 as i32
            }
        }
        unsafe extern "system" fn close(query: *const CloseAdapter) -> i32 {
            CLOSED.store(unsafe { (*query).handle }, Ordering::Relaxed);
            0
        }
        let api = KmtApi {
            named: Some(open),
            hdc: None,
            close,
            wait,
        };
        let adapter = api
            .open_named(&CHOSEN, open)
            .expect("exact, independent named route");
        assert_eq!(adapter.route, AdapterRoute::GdiDisplayName);
        assert!(matches!(adapter.wait(123usize as HANDLE), VBlank::Signal));
        drop(adapter);
        assert_eq!(CLOSED.load(Ordering::Relaxed), 71);
        assert_eq!(
            api.open_named(&[0; 32], open).err(),
            Some(NativeDiagnostic::status(
                "open_gdi_display_name",
                0xc000000d_u32 as i32
            )),
        );
    }

    #[test]
    fn compatibility_route_is_only_attempted_when_the_named_route_cannot_open() {
        let named_failure =
            NativeDiagnostic::status("open_gdi_display_name", 0xc000000d_u32 as i32);
        let dc_failure = NativeDiagnostic::stage("create_display_dc");
        let value = finish_open(Some(Ok(73)), || {
            panic!("working named route never opens a DC")
        });
        assert_eq!(value, Ok(73));
        assert_eq!(
            finish_open(Some(Err(named_failure)), || Some(Ok(41))),
            Ok(41)
        );
        assert_eq!(finish_open(None, || Some(Ok(41))), Ok(41));
        assert_eq!(
            finish_open(None::<Result<u32, _>>, || Some(Err(dc_failure))),
            Err(dc_failure)
        );
        assert_eq!(
            finish_open(Some(Err(named_failure)), || Some(Err::<u32, _>(dc_failure))),
            Err(named_failure),
        );
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn wdk_x64_and_arm64_abi_matches_exported_structures() {
        assert_eq!(size_of::<OpenAdapterFromGdiDisplayName>(), 80);
        assert_eq!(std::mem::align_of::<OpenAdapterFromGdiDisplayName>(), 4);
        assert_eq!(
            std::mem::offset_of!(OpenAdapterFromGdiDisplayName, device_name),
            0
        );
        assert_eq!(
            std::mem::offset_of!(OpenAdapterFromGdiDisplayName, handle),
            64
        );
        assert_eq!(
            std::mem::offset_of!(OpenAdapterFromGdiDisplayName, luid),
            68
        );
        assert_eq!(
            std::mem::offset_of!(OpenAdapterFromGdiDisplayName, source),
            76
        );
        assert_eq!(size_of::<OpenAdapterFromHdc>(), 24);
        assert_eq!(size_of::<CloseAdapter>(), 4);
        assert_eq!(size_of::<WaitVBlank>(), 80);
        assert_eq!(std::mem::offset_of!(OpenAdapterFromHdc, source), 20);
        assert_eq!(std::mem::offset_of!(WaitVBlank, objects), 16);
    }
}
