// SPDX-License-Identifier: GPL-3.0-only
//! A signed-identity regression for the native Create button and actual New
//! popup. Synthetic snapshots only: no controller/session, filesystem, remote
//! permission request or confirmation, profile, account, or network is opened.
#![cfg(test)]

use super::{
    NewMenu,
    drive_popup::{self, PopupKind, PopupProof, PopupRow},
    new_menu_entries,
};
use crate::{
    icons::Icon,
    motion::Policy,
    paint::{self, Hit, Layout, Rect},
    state::{Auth, Capabilities, Language, Mode, Scope, Snapshot, StorageSummary},
    theme::{self, Palette, color},
};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
    sync::{Once, mpsc},
    thread,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::WM_MOUSELEAVE,
        Input::KeyboardAndMouse::{
            GetCapture, SetActiveWindow, VK_DOWN, VK_END, VK_ESCAPE, VK_RETURN,
        },
        WindowsAndMessaging::*,
    },
};

const SIGNED_CHANNEL: i64 = -1_123_456_789_012;
const CLASS: &str = "RETeleDriveCreateConsentSyntheticOwner";

fn ready(mode: Mode, channel_id: Option<Value>, create_folder: bool, upload: bool) -> Snapshot {
    let mut frame = Snapshot::starting(mode);
    frame.ready = true;
    frame.auth = Auth::Ready;
    frame.catalog_loaded = true;
    frame.busy = false;
    frame.language = Language::Russian;
    frame.capabilities = Capabilities {
        create_folder,
        upload,
        ..Default::default()
    };
    frame.storage_summary = StorageSummary::from_native(&json!({
        "ready": true,
        "totalBytes": 0,
        "fileCount": 0,
        "folderCount": 0,
        "trashedCount": 0,
        "channelId": channel_id,
    }));
    frame
}

fn signed() -> Value {
    Value::String(SIGNED_CHANNEL.to_string())
}

struct Fixture {
    frame: Snapshot,
    palette: Palette,
    dpi: u32,
    hover: Cell<Hit>,
    pressed: Cell<bool>,
    paired_clicks: Cell<u32>,
    printed: Cell<u32>,
}
impl Fixture {
    fn layout(&self, hwnd: HWND) -> Option<Layout> {
        let client = client(hwnd)?;
        Some(Layout::new(client, self.dpi, &self.frame, 0))
    }
}
fn client(hwnd: HWND) -> Option<Rect> {
    let mut r = RECT::default();
    if unsafe { GetClientRect(hwnd, &mut r) } == 0 {
        return None;
    }
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    (w > 0 && h > 0).then_some(Rect::new(r.left, r.top, w, h))
}
fn from_mouse(p: LPARAM) -> (i32, i32) {
    (
        i32::from(p as u16 as i16),
        i32::from((p >> 16) as u16 as i16),
    )
}
fn mouse_argument(x: i32, y: i32) -> LPARAM {
    (u32::from(x as u16) | (u32::from(y as u16) << 16)) as LPARAM
}
unsafe extern "system" fn owner_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        if msg == WM_NCCREATE {
            if l == 0 {
                return 0;
            }
            let create = &*(l as *const CREATESTRUCTW);
            if create.lpCreateParams.is_null() {
                return 0;
            }
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let fixture = (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Fixture).as_ref();
        if let Some(fixture) = fixture {
            match msg {
                WM_PRINTCLIENT if w != 0 => {
                    if let Some(layout) = fixture.layout(hwnd) {
                        let result = paint::render(
                            w as HDC,
                            layout,
                            layout.client,
                            &fixture.frame,
                            fixture.hover.get(),
                            fixture.palette,
                            "",
                            "",
                            false,
                            false,
                        );
                        if result.drawn {
                            fixture.printed.set(fixture.printed.get() + 1);
                            return 1;
                        }
                    }
                    return 0;
                }
                WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP => {
                    if let Some(layout) = fixture.layout(hwnd) {
                        let (x, y) = from_mouse(l);
                        let hit = layout.hit(x, y, &fixture.frame);
                        match msg {
                            WM_MOUSEMOVE => fixture.hover.set(hit),
                            WM_LBUTTONDOWN => fixture.pressed.set(hit == Hit::New),
                            WM_LBUTTONUP => {
                                if fixture.pressed.replace(false) && hit == Hit::New {
                                    fixture.paired_clicks.set(fixture.paired_clicks.get() + 1);
                                }
                            }
                            _ => {}
                        }
                    }
                    return 0;
                }
                WM_MOUSELEAVE => {
                    fixture.hover.set(Hit::Nothing);
                    return 0;
                }
                WM_NCDESTROY => {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                }
                _ => {}
            }
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

struct Owner {
    hwnd: HWND,
    data: Box<Fixture>,
}
impl Owner {
    fn new(frame: Snapshot, palette: Palette, dpi: u32) -> Self {
        static REGISTER: Once = Once::new();
        let name = theme::wide(CLASS);
        let instance = unsafe { GetModuleHandleW(null()) };
        assert!(!instance.is_null());
        REGISTER.call_once(|| {
            let wc = WNDCLASSW {
                lpfnWndProc: Some(owner_proc),
                hInstance: instance,
                lpszClassName: name.as_ptr(),
                ..Default::default()
            };
            assert_ne!(unsafe { RegisterClassW(&wc) }, 0);
        });
        let data = Box::new(Fixture {
            frame,
            palette,
            dpi,
            hover: Cell::new(Hit::Nothing),
            pressed: Cell::new(false),
            paired_clicks: Cell::new(0),
            printed: Cell::new(0),
        });
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                name.as_ptr(),
                theme::wide("Synthetic Create menu verification").as_ptr(),
                WS_POPUP,
                80,
                80,
                paint::px(dpi, 900),
                paint::px(dpi, 585),
                null_mut(),
                null_mut(),
                instance,
                std::ptr::from_ref(data.as_ref()).cast(),
            )
        };
        assert!(!hwnd.is_null(), "could not create synthetic native owner");
        Self { hwnd, data }
    }

    fn new_rect(&self) -> Rect {
        self.data
            .layout(self.hwnd)
            .unwrap()
            .hover_rect(Hit::New)
            .expect("Create pill should be present in a ready Drive view")
    }
    fn set_pointer(&self) {
        let r = self.new_rect();
        let pos = mouse_argument(r.x + r.w / 2, r.y + r.h / 2);
        unsafe {
            SendMessageW(self.hwnd, WM_MOUSEMOVE, 0, pos);
            SendMessageW(self.hwnd, WM_LBUTTONDOWN, 1, pos);
            SendMessageW(self.hwnd, WM_LBUTTONUP, 0, pos);
        }
    }

    fn draw(&self) -> Raster {
        let client = client(self.hwnd).unwrap();
        let target = Raster::new(client.w, client.h).unwrap();
        let before = self.data.printed.get();
        let status = unsafe {
            SendMessageW(
                self.hwnd,
                WM_PRINTCLIENT,
                target.dc as WPARAM,
                PRF_CLIENT as LPARAM,
            )
        };
        assert_eq!(status, 1, "actual WM_PRINTCLIENT did not render");
        assert_eq!(self.data.printed.get(), before + 1);
        assert_ne!(unsafe { GdiFlush() }, 0);
        target
    }

    fn anchor(&self) -> RECT {
        let r = self.new_rect();
        let mut origin = POINT { x: r.x, y: r.y };
        assert_ne!(unsafe { ClientToScreen(self.hwnd, &mut origin) }, 0);
        RECT {
            left: origin.x,
            top: origin.y,
            right: origin.x + r.w,
            bottom: origin.y + r.h,
        }
    }

    fn activate_isolated(&self) {
        unsafe {
            ShowWindow(self.hwnd, SW_SHOWNORMAL);
            SetActiveWindow(self.hwnd);
            SetForegroundWindow(self.hwnd);
        }
        let deadline = Instant::now() + Duration::from_millis(500);
        loop {
            if unsafe { GetForegroundWindow() == self.hwnd && GetCapture().is_null() } {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "native activation unavailable: Windows did not give the isolated fixture foreground/capture access; this is not a menu-render result"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}
impl Drop for Owner {
    fn drop(&mut self) {
        unsafe {
            DestroyWindow(self.hwnd);
        }
    }
}

struct Raster {
    dc: HDC,
    bitmap: HBITMAP,
    old: HGDIOBJ,
    bytes: *const u8,
    width: i32,
    height: i32,
}
impl Raster {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 2_500_000 {
            return None;
        }
        let config = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let mut bytes = null_mut();
        let bitmap =
            unsafe { CreateDIBSection(dc, &config, DIB_RGB_COLORS, &mut bytes, null_mut(), 0) };
        if bitmap.is_null() || bytes.is_null() {
            unsafe {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(dc);
            }
            return None;
        }
        let old = unsafe { SelectObject(dc, bitmap) };
        if old.is_null() || old as isize == -1 {
            unsafe {
                DeleteObject(bitmap);
                DeleteDC(dc);
            }
            return None;
        }
        Some(Self {
            dc,
            bitmap,
            old,
            bytes: bytes.cast(),
            width,
            height,
        })
    }

    fn pixel(&self, x: i32, y: i32) -> u32 {
        assert!((0..self.width).contains(&x) && (0..self.height).contains(&y));
        let offset = 4 * (y as usize * self.width as usize + x as usize);
        // Top-down 32-bit DIB is tightly packed. GDI was flushed, our
        // output surface is still selected and alive, and coordinates bounded.
        let b = unsafe { std::slice::from_raw_parts(self.bytes.add(offset), 3) };
        u32::from(b[2]) | (u32::from(b[1]) << 8) | (u32::from(b[0]) << 16)
    }
}
impl Drop for Raster {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}

const ARMS: [(i32, i32, u32); 4] = [
    (14, 14, 0x4285f4),
    (19, 14, 0xea4335),
    (14, 19, 0x34a853),
    (9, 14, 0xfbbc05),
];

fn assert_pill(hw: &Owner, hovered: bool, enabled: bool) {
    let surface = hw.draw();
    let r = hw.new_rect();
    let p = |n| paint::px(hw.data.dpi, n);
    let active_hover = enabled && hovered;
    let matte = color(match (hw.data.palette.dark, active_hover) {
        (true, true) => 0x1f2124,
        (true, false) => 0x141518,
        (false, true) => 0xf8fafd,
        (false, false) => 0xffffff,
    });
    assert_eq!(
        surface.pixel(r.x + r.w / 2, r.y + p(10)),
        matte,
        "Create pill background must track the production hover/affordance"
    );
    let x = r.x + p(20);
    let y = r.y + (r.h - p(28)) / 2;
    for (dx, dy, rgb) in ARMS {
        let expected = if enabled {
            color(rgb)
        } else {
            theme::mix(matte, color(rgb), 49)
        };
        assert_eq!(
            surface.pixel(x + p(dx), y + p(dy)),
            expected,
            "Create + arm ({dx},{dy})"
        );
    }
    let mut text = 0;
    for y in r.y + r.h / 2 - p(8)..r.y + r.h / 2 + p(8) {
        for x in r.x + p(63)..r.right() - p(16) {
            text += u32::from(surface.pixel(x, y) != matte);
        }
    }
    assert!(
        text >= 22,
        "actual Create text area contained only {text} glyph pixels"
    );
}

fn consent(frame: &Snapshot) -> [PopupRow<'static>; 1] {
    let NewMenu::Consent(rows) = new_menu_entries(frame) else {
        panic!("signed channel should expose only the synthetic consent preparation row");
    };
    let row = &rows[0];
    assert_eq!(row.id, 0);
    assert_eq!(row.icon, Some(Icon::Lock));
    assert_eq!(row.label, "Повторить проверку…");
    assert!(row.enabled && !row.selected && !row.danger);
    rows
}

fn operations(frame: &Snapshot, expected: [bool; 3]) -> [PopupRow<'static>; 3] {
    let NewMenu::Operations(rows) = new_menu_entries(frame) else {
        panic!("explicit local/write fixture should expose the genuine operations rows");
    };
    let labels = ["Новая папка", "Загрузить файлы", "Загрузить папку"];
    let icons = [Icon::FolderPlus, Icon::Upload, Icon::Folder];
    for (i, row) in rows.iter().enumerate() {
        assert_eq!(
            (row.id, row.label, row.icon, row.enabled),
            (i, labels[i], Some(icons[i]), expected[i])
        );
        assert!(!row.selected && !row.danger);
    }
    rows
}

#[test]
fn signed_ready_readonly_drives_real_create_paint_hover_and_hit_without_authority() {
    let frame = ready(Mode::TelegramReadOnly, Some(signed()), false, false);
    assert_eq!(
        frame.storage_summary.unwrap().channel_id,
        Some(SIGNED_CHANNEL)
    );
    assert!(frame.can_request_native_write());
    assert!(!paint::can_new(&frame));
    assert!(!frame.permits("create_folder") && !frame.permits("upload"));
    assert_eq!(consent(&frame).len(), 1);
    for (palette, dpi) in [
        (Palette::standard(true), 96),
        (Palette::standard(false), 144),
    ] {
        let active = Owner::new(frame.clone(), palette, dpi);
        assert_pill(&active, false, true);
        active.set_pointer();
        assert_eq!(active.data.hover.get(), Hit::New);
        assert_eq!(active.data.paired_clicks.get(), 1);
        assert_pill(&active, true, true);
        unsafe {
            SendMessageW(active.hwnd, WM_MOUSELEAVE, 0, 0);
        }
        assert_pill(&active, false, true);

        let no_channel = ready(Mode::TelegramReadOnly, None, false, false);
        assert_eq!(no_channel.storage_summary.unwrap().channel_id, None);
        assert!(matches!(new_menu_entries(&no_channel), NewMenu::Hidden));
        let disabled = Owner::new(no_channel, palette, dpi);
        disabled.set_pointer();
        assert_ne!(disabled.data.hover.get(), Hit::New);
        assert_eq!(disabled.data.paired_clicks.get(), 0);
        assert_pill(&disabled, true, false);
    }
}

#[test]
fn every_native_create_route_keeps_exact_scope_and_capability_semantics() {
    let unverified = ready(Mode::TelegramReadOnly, Some(json!("invalid")), false, false);
    assert_eq!(unverified.storage_summary.unwrap().channel_id, None);
    let mut pending = ready(Mode::TelegramReadOnly, Some(signed()), false, false);
    pending.catalog_loaded = false;
    let mut busy = ready(Mode::TelegramReadOnly, Some(signed()), false, false);
    busy.busy = true;
    let mut backups = ready(Mode::TelegramReadOnly, Some(signed()), false, false);
    backups.scope = Scope::Backups;
    let mut backup_with_caps = ready(Mode::TelegramWritable, Some(signed()), true, true);
    backup_with_caps.scope = Scope::Backups;
    let empty_writable = ready(Mode::TelegramWritable, Some(signed()), false, false);
    let empty_layout = Rect::new(0, 0, 900, 585);
    for forbidden in [
        unverified,
        pending,
        busy,
        backups,
        backup_with_caps,
        empty_writable,
    ] {
        assert!(!paint::can_new(&forbidden) && !forbidden.can_request_native_write());
        assert!(matches!(new_menu_entries(&forbidden), NewMenu::Hidden));
        let l = Layout::new(empty_layout, 96, &forbidden, 0);
        if let Some(r) = l.hover_rect(Hit::New) {
            assert_ne!(l.hit(r.x + r.w / 2, r.y + r.h / 2, &forbidden), Hit::New);
        }
    }

    let folder = ready(Mode::TelegramWritable, Some(signed()), true, false);
    assert!(paint::can_new(&folder) && !folder.can_request_native_write());
    operations(&folder, [true, false, false]);
    let file = ready(Mode::TelegramWritable, Some(signed()), false, true);
    operations(&file, [false, true, false]);

    let writable = ready(Mode::TelegramWritable, Some(signed()), true, true);
    operations(&writable, [true, true, true]);
    let local = ready(Mode::Offline, None, true, true);
    assert!(paint::can_new(&local) && !local.can_request_native_write());
    operations(&local, [true, true, true]);
}

#[derive(Clone, Copy)]
enum Script {
    Cancel,
    Keyboard { key: u16, row: usize, id: usize },
}
#[derive(Clone, Copy)]
struct PopupWitness {
    owner: HWND,
    surface: HWND,
    body: u32,
    active: u32,
    expected_rows: usize,
    script: Script,
    phase: u8,
    hot_observed: bool,
    failure: Option<&'static str>,
}

thread_local! {
    static POPUP_WITNESS: Cell<Option<PopupWitness>> = const { Cell::new(None) };
}

fn mark_popup(owner: HWND, proof: PopupProof) {
    POPUP_WITNESS.with(|active| {
        let Some(mut witness) = active.get() else {
            return;
        };
        if witness.owner != owner {
            return;
        }
        let Some(pixels) = proof.pixels else {
            return;
        };
        let mut outer = RECT::default();
        let actual = unsafe {
            !proof.hwnd.is_null()
                && IsWindow(proof.hwnd) != 0
                && IsWindowVisible(proof.hwnd) != 0
                && GetWindow(proof.hwnd, GW_OWNER) == owner
                && GetWindowLongPtrW(proof.hwnd, GWL_EXSTYLE) as u32 & WS_EX_LAYERED != 0
                && GetWindowRect(proof.hwnd, &mut outer) != 0
        };
        let panel = proof.panel;
        if !actual
            || proof.animated
            || proof.opacity != 255
            || proof.scale != 1.0
            || proof.dy != 0
            || panel.right <= panel.left
            || panel.bottom <= panel.top
            || outer.left > panel.left
            || outer.top > panel.top
            || outer.right < panel.right
            || outer.bottom < panel.bottom
            || (witness.phase > 0 && witness.surface != proof.hwnd)
        {
            witness.failure = Some("native layered popup geometry/visibility did not match");
        } else if (proof.row_count != witness.expected_rows
            || proof.row_height <= 0
            || proof.selected.is_some()
            || proof.checkmarks != 0)
            || (0..proof.row_count).any(|i| proof.row_rect(i).is_none())
        {
            witness.failure = Some("unexpected rows in the rendered native Create popup");
        } else if pixels.body != witness.body || pixels.rounded_corner_alpha >= 255 {
            witness.failure = Some("native Create popup body/rounded-alpha pixels did not match");
        }
        if witness.failure.is_some() {
            unsafe {
                PostMessageW(owner, WM_KEYDOWN, VK_ESCAPE as WPARAM, 1);
            }
            active.set(Some(witness));
            return;
        }

        witness.surface = proof.hwnd;
        let key = match (witness.phase, witness.script) {
            (0, Script::Cancel) => {
                witness.phase = 2;
                Some(VK_ESCAPE)
            }
            (0, Script::Keyboard { key, .. }) => {
                witness.phase = 1;
                Some(key)
            }
            (1, Script::Keyboard { row, .. }) => {
                if proof.hot != Some(row) || pixels.hot != Some(witness.active) {
                    witness.failure =
                        Some("keyboard navigation did not paint the expected enabled row");
                    Some(VK_ESCAPE)
                } else {
                    witness.hot_observed = true;
                    witness.phase = 2;
                    Some(VK_RETURN)
                }
            }
            _ => None,
        };
        if let Some(key) = key {
            if unsafe { PostMessageW(owner, WM_KEYDOWN, key as WPARAM, 1) } == 0 {
                witness.failure = Some("could not queue native popup key");
            }
        }
        active.set(Some(witness));
    });
}

fn run_native_popup(owner: &Owner, rows: &[PopupRow<'_>], script: Script) {
    owner.activate_isolated();
    let anchor = owner.anchor();
    let p = owner.data.palette;
    assert!(POPUP_WITNESS.with(|s| {
        s.replace(Some(PopupWitness {
            owner: owner.hwnd,
            surface: null_mut(),
            body: p.by_theme(0xffffff, 0x141518),
            active: p.by_theme(0xf1f1f1, 0x1f2124),
            expected_rows: rows.len(),
            script,
            phase: 0,
            hot_observed: false,
            failure: None,
        }))
        .is_none()
    }));

    // If a menu key is unexpectedly lost, end just this owned modal. The
    // watchdog neither changes OS input/focus nor touches another process.
    let (done, stopping) = mpsc::channel();
    let own = owner.hwnd as usize;
    let watchdog = thread::spawn(move || {
        if matches!(
            stopping.recv_timeout(Duration::from_secs(4)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ) {
            unsafe {
                PostMessageW(own as HWND, WM_CLOSE, 0, 0);
            }
            true
        } else {
            false
        }
    });
    let picked = unsafe {
        drive_popup::pick_with_policy(
            owner.hwnd,
            anchor,
            owner.data.dpi,
            p,
            PopupKind::New,
            rows,
            Policy::Reduced,
            Some(mark_popup),
        )
    };
    let _ = done.send(());
    let timed_out = watchdog.join().unwrap();
    let evidence = POPUP_WITNESS
        .with(Cell::take)
        .expect("popup witness was absent");
    assert!(
        !timed_out,
        "native Create popup did not terminate on its own key route"
    );
    assert_eq!(evidence.failure, None);
    assert_eq!(
        evidence.phase, 2,
        "no settled native popup/key transition observed"
    );
    assert!(
        !evidence.surface.is_null(),
        "no genuine Windows layered popup was observed"
    );
    assert_eq!(
        unsafe { IsWindow(evidence.surface) },
        0,
        "popup was not destroyed"
    );
    assert!(
        unsafe { GetCapture().is_null() },
        "popup left native pointer capture active"
    );
    match script {
        Script::Cancel => {
            assert_eq!(picked, None);
            assert!(!evidence.hot_observed);
        }
        Script::Keyboard { id, .. } => {
            assert!(
                evidence.hot_observed,
                "native popup did not repaint keyboard hover"
            );
            assert_eq!(picked, Some(id));
        }
    }
}

#[test]
fn create_consent_and_enabled_operations_run_through_the_genuine_native_popup() {
    {
        let frame = ready(Mode::TelegramReadOnly, Some(signed()), false, false);
        let row = consent(&frame);
        let owner = Owner::new(frame, Palette::standard(true), 96);
        run_native_popup(&owner, &row, Script::Cancel);
        // A synthetic returned row ID is NOT a prepared/approved write.
        run_native_popup(
            &owner,
            &row,
            Script::Keyboard {
                key: VK_DOWN,
                row: 0,
                id: 0,
            },
        );
        assert!(!owner.data.frame.permits("create_folder"));
    }
    {
        let frame = ready(Mode::TelegramWritable, Some(signed()), true, false);
        let rows = operations(&frame, [true, false, false]);
        let owner = Owner::new(frame, Palette::standard(false), 96);
        // End would focus the disabled last operation if it were incorrectly
        // rendered/accepted. The only permitted row is the actual new folder.
        run_native_popup(
            &owner,
            &rows,
            Script::Keyboard {
                key: VK_END,
                row: 0,
                id: 0,
            },
        );
    }
    {
        let frame = ready(Mode::TelegramWritable, Some(signed()), true, true);
        let rows = operations(&frame, [true, true, true]);
        let owner = Owner::new(frame, Palette::standard(true), 96);
        run_native_popup(
            &owner,
            &rows,
            Script::Keyboard {
                key: VK_END,
                row: 2,
                id: 2,
            },
        );
    }
    {
        let frame = ready(Mode::Offline, None, true, true);
        let rows = operations(&frame, [true, true, true]);
        let owner = Owner::new(frame, Palette::standard(true), 96);
        run_native_popup(
            &owner,
            &rows,
            Script::Keyboard {
                key: VK_END,
                row: 2,
                id: 2,
            },
        );
    }
}

#[test]
fn selected_drive_files_have_a_floating_toolbar_and_measured_folder_path() {
    use crate::paint::Bulk;
    use crate::state::{Crumb, Row};
    let mut frame = ready(Mode::TelegramWritable, Some(signed()), true, true);
    frame.grid = false;
    frame.capabilities.download = true;
    frame.capabilities.move_items = true;
    frame.capabilities.trash = true;
    frame.breadcrumbs = vec![
        Crumb {
            name: "Мой диск".into(),
            path: "/".into(),
        },
        Crumb {
            name: "вв".into(),
            path: "/вв".into(),
        },
    ];
    for name in ["Документ.txt", "Фото.png", "Архив.zip"] {
        frame.rows.push(Row {
            id: name.into(),
            name: name.into(),
            path: "/вв".into(),
            is_dir: false,
            size: 4096,
            modified: 1770000000000,
            mime: "application/octet-stream".into(),
            starred: false,
            archived: false,
            trashed: false,
        });
        frame.selected.push(name.into());
    }
    for dpi in [96, 120, 144, 192] {
        let client = Rect::new(0, 0, paint::px(dpi, 1080), paint::px(dpi, 680));
        let l = Layout::new(client, dpi, &frame, 0);
        let bar = l.hover_rect(Hit::SelectionBar).unwrap();
        assert_eq!(client.bottom() - bar.bottom(), l.p(24));
        assert!((bar.x * 2 + bar.w - client.w).abs() <= 1);
        assert_eq!(
            l.hit(bar.x + l.p(32), bar.y + bar.h / 2, &frame),
            Hit::SelectionBar
        );
        for action in [Bulk::Download, Bulk::Move, Bulk::Trash, Bulk::Clear] {
            let hit = Hit::Bulk(action);
            let button = l.hover_rect(hit).unwrap();
            assert_eq!(button.overlap(bar), Some(button));
            let (x, y) = (button.x + button.w / 2, button.y + button.h / 2);
            assert_eq!(l.hit(x, y, &frame), hit);
            let mut busy = frame.clone();
            busy.busy = true;
            if action != Bulk::Clear {
                assert_eq!(l.hit(x, y, &busy), Hit::SelectionBar);
            }
        }
        let mut trash = frame.clone();
        trash.scope = Scope::Trash;
        trash.capabilities.restore = true;
        let trash_view = Layout::new(client, dpi, &trash, 0);
        assert!(trash_view.hover_rect(Hit::Bulk(Bulk::Download)).is_none());
        assert!(trash_view.hover_rect(Hit::Bulk(Bulk::Restore)).is_some());
        let mut clear = frame.clone();
        clear.selected.clear();
        assert!(
            Layout::new(client, dpi, &clear, 0)
                .hover_rect(Hit::SelectionBar)
                .is_none()
        );
    }
    if let Some(dir) = std::env::var_os("RE_TELEDRIVE_FOLDER_MODAL_EVIDENCE_DIR") {
        crate::native_typeface::initialize().unwrap();
        let palette = Palette::standard(true);
        let owner = Owner::new(frame.clone(), palette, 120);
        let client = Rect::new(0, 0, 1350, 850);
        let layout = Layout::new(client, 120, &frame, 0);
        let output = std::path::PathBuf::from(dir).join("drive-selection.bmp");
        crate::visual_evidence::capture(owner.hwnd, &output, client.w, client.h, |dc| {
            // SAFETY: capture owns this memory DC for the entire draw.
            unsafe {
                paint::render(
                    dc,
                    layout,
                    client,
                    &frame,
                    Hit::Nothing,
                    palette,
                    "",
                    "",
                    false,
                    false,
                )
                .drawn
            }
        })
        .unwrap();
    }
}
