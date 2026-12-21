// SPDX-License-Identifier: GPL-3.0-only
//! A real native modal that validates proxy links and manual fields. It owns no
//! networking or persistence; only the caller can start Test & Save.
use crate::{
    state::Language,
    theme::{self, Palette},
};
use re_teledrive_native::proxy_config::{ProxyEndpoint, ProxyKind};
use std::{
    cell::Cell,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT, WPARAM},
    Graphics::Gdi::*,
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETMARGINS, EM_SETSEL, SetWindowTheme},
        Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};
use zeroize::Zeroizing;

const EDIT: u16 = 100;
const STATUS: u16 = 101;
const KIND: u16 = 102;
const HOST: u16 = 103;
const PORT: u16 = 104;
const USER: u16 = 105;
const PASS: u16 = 106;
const PASS_LABEL: u16 = 107;
const PASTE: u16 = 108;
const EDITS: [u16; 5] = [EDIT, HOST, PORT, USER, PASS];
const KINDS: [ProxyKind; 4] = [
    ProxyKind::Socks5,
    ProxyKind::Http,
    ProxyKind::Https,
    ProxyKind::MtProto,
];
const COMBO: u16 = 0x0085;
const MAX_INPUT_UNITS: usize = 2048;
const FLAT_EDIT: usize = 1;
// Predefined window class ordinals in a standard DLGTEMPLATE item.
const CLASS_BUTTON: u16 = 0x0080;
const CLASS_EDIT: u16 = 0x0081;
const CLASS_STATIC: u16 = 0x0082;
const STATIC_NO_PREFIX: u32 = 0x0080;

struct Labels {
    notice: &'static str,
    field: &'static str,
    test: &'static str,
    invalid: &'static str,
}
fn labels(language: Language) -> Labels {
    Labels {
        notice: language
            .settings_key("network.linkInput.hint")
            .unwrap_or("SOCKS5, HTTP(S), MTProto"),
        field: language
            .settings_key("network.linkInput.label")
            .unwrap_or("Proxy link"),
        test: language
            .settings_key("network.manual.toggle")
            .unwrap_or("Manual configuration"),
        invalid: language
            .settings_key("network.errors.invalidFields")
            .unwrap_or("Check proxy settings"),
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

struct Template(Vec<u16>);
impl Template {
    fn dword(&mut self, value: u32) {
        self.0.extend([value as u16, (value >> 16) as u16]);
    }
    fn text(&mut self, value: &str) {
        self.0.extend(wide(value));
    }
    fn item(&mut self, style: u32, ex: u32, pos: [u16; 4], id: u16, class: u16, label: &str) {
        if self.0.len() % 2 != 0 {
            self.0.push(0); // Each item's fixed header starts on a DWORD boundary.
        }
        self.dword(style | WS_CHILD | WS_VISIBLE);
        self.dword(ex);
        self.0.extend(pos);
        self.0.extend([id, 0xffff, class]); // Predefined class, no extra data.
        self.text(label);
        self.0.push(0);
    }
    fn label(&mut self, pos: [u16; 4], id: u16, label: &str) {
        self.item(STATIC_NO_PREFIX, 0, pos, id, CLASS_STATIC, label)
    }
    fn finish(mut self) -> Vec<u32> {
        if self.0.len() % 2 != 0 {
            self.0.push(0);
        }
        // Windows/x86-64 and Windows/ARM64 are little-endian. Vec<u32>
        // supplies the alignment required for the complete modal template.
        self.0
            .chunks_exact(2)
            .map(|p| u32::from(p[0]) | (u32::from(p[1]) << 16))
            .collect()
    }
}

fn template(language: Language, copy: &Labels) -> Vec<u32> {
    let mut b = Template(Vec::with_capacity(512));
    b.dword(
        WS_POPUP
            | WS_CAPTION
            | WS_SYSMENU
            | WS_CLIPCHILDREN
            | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32,
    );
    b.dword(WS_EX_CONTROLPARENT);
    // cdit, x, y, cx, cy, no menu, default dialog class.
    b.0.extend([19, 0, 0, 350, 221, 0, 0]);
    b.text(
        language
            .settings_key("network.dialogTitle")
            .unwrap_or("Telegram Proxy Setup"),
    );
    b.0.push(9); // Standard dialog units and Per-Monitor V2 native scaling.
    b.text(crate::native_typeface::ui_family());
    b.label([12, 10, 326, 19], u16::MAX, copy.notice);
    b.label([12, 34, 326, 11], u16::MAX, copy.field);
    b.item(
        WS_TABSTOP | WS_CLIPSIBLINGS | (ES_AUTOHSCROLL | ES_PASSWORD) as u32,
        0,
        [14, 48, 210, 11],
        EDIT,
        CLASS_EDIT,
        "",
    );
    b.item(
        WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        [232, 45, 106, 17],
        PASTE,
        CLASS_BUTTON,
        language
            .settings_key("network.actions.paste")
            .unwrap_or("Paste proxy link"),
    );
    b.label([12, 69, 326, 12], u16::MAX, copy.test);
    b.label(
        [12, 84, 82, 12],
        u16::MAX,
        language
            .settings_key("network.manual.protocol")
            .unwrap_or("Type"),
    );
    b.item(
        WS_TABSTOP | WS_VSCROLL | CBS_DROPDOWNLIST as u32,
        0,
        [12, 98, 80, 80],
        KIND,
        COMBO,
        "",
    );
    for (id, key, x, y, w) in [
        (HOST, "network.manual.host", 102, 84, 166),
        (PORT, "network.manual.port", 278, 84, 60),
        (USER, "network.manual.username", 12, 122, 156),
        (PASS, "network.manual.password", 178, 122, 160),
    ] {
        b.label(
            [x, y, w, 12],
            if id == PASS { PASS_LABEL } else { u16::MAX },
            language.settings_key(key).unwrap_or(key),
        );
        let extra = if id == PASS {
            ES_PASSWORD
        } else if id == PORT {
            ES_NUMBER
        } else {
            0
        };
        b.item(
            WS_TABSTOP | WS_CLIPSIBLINGS | (ES_AUTOHSCROLL | extra) as u32,
            0,
            [x + 2, y + 16, w - 4, 11],
            id,
            CLASS_EDIT,
            "",
        );
    }
    b.label(
        [12, 157, 326, 20],
        u16::MAX,
        language.text(
            "A pasted link takes priority. Only HTTPS encrypts proxy passwords in transit.",
            "Вставленная ссылка имеет приоритет. Для шифрования пароля прокси выберите HTTPS.",
        ),
    );
    b.label([12, 179, 326, 13], STATUS, "");
    let submit = language
        .settings_key("network.actions.testAndSave")
        .unwrap_or("Test & Save Proxy")
        .replace('&', "&&"); // The ampersand is text, not an accelerator.
    b.item(
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        [120, 197, 133, 15],
        IDOK as u16,
        CLASS_BUTTON,
        &submit,
    );
    b.item(
        WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        [260, 197, 78, 15],
        IDCANCEL as u16,
        CLASS_BUTTON,
        language
            .settings_key("storage.recovery.cancel")
            .unwrap_or("Cancel"),
    );
    b.finish()
}

/// The owner paints the field outline. Keep the standard EDIT in charge of
/// text, IME, selection, scrolling and the caret, but never give UxTheme a
/// second, square hot/focus border outside the app's field.
pub(super) unsafe fn flat_edit(edit: HWND) {
    debug_assert!(!edit.is_null());
    let empty = [0u16];
    unsafe {
        SetWindowTheme(edit, empty.as_ptr(), empty.as_ptr());
        SetWindowSubclass(edit, Some(flat_edit_proc), FLAT_EDIT, 0);
    }
}

unsafe extern "system" fn flat_edit_proc(
    edit: HWND,
    message: u32,
    w: WPARAM,
    l: LPARAM,
    id: usize,
    _: usize,
) -> isize {
    match message {
        WM_CHAR | WM_KEYDOWN if unsafe { super::edit_keys::select_all(edit, message, w) } => 0,
        // Both owners paint field chrome. A single-line EDIT fills its
        // own client during its normal paint: suppress a separate erase.
        WM_NCPAINT => 0,
        WM_ERASEBKGND => 1,
        WM_PRINT | WM_PRINTCLIENT => {
            // A supplied DC (print/capture/etc.) does not have the system's
            // usual HWND clip. Never let a child's erase paint outside itself.
            let dc = w as HDC;
            let mut client = RECT::default();
            if dc.is_null() || unsafe { GetClientRect(edit, &mut client) } == 0 {
                return 0;
            }
            let saved = unsafe { SaveDC(dc) };
            if saved == 0 {
                return 0;
            }
            let result = if unsafe {
                IntersectClipRect(dc, client.left, client.top, client.right, client.bottom)
            } > NULLREGION as i32
            {
                unsafe { DefSubclassProc(edit, message, w, l) }
            } else {
                0
            };
            unsafe { RestoreDC(dc, saved) };
            result
        }
        WM_NCDESTROY => {
            unsafe { RemoveWindowSubclass(edit, Some(flat_edit_proc), id) };
            unsafe { DefSubclassProc(edit, message, w, l) }
        }
        _ => unsafe { DefSubclassProc(edit, message, w, l) },
    }
}

pub(super) unsafe fn opaque_control_color(dc: HDC, text: u32, fill: u32, brush: HBRUSH) -> isize {
    unsafe {
        SetTextColor(dc, text);
        SetBkColor(dc, fill);
        SetBkMode(dc, OPAQUE as i32);
        if brush.is_null() {
            SetDCBrushColor(dc, fill);
            GetStockObject(DC_BRUSH) as isize
        } else {
            brush as isize
        }
    }
}

struct Solid(HBRUSH);
impl Solid {
    fn new(color: u32) -> Self {
        Self(unsafe { CreateSolidBrush(color) })
    }
}
impl Drop for Solid {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { DeleteObject(self.0) };
        }
    }
}

struct Dialog {
    initial: Option<String>,
    existing: Option<ProxyEndpoint>,
    language: Language,
    invalid: Vec<u16>,
    result: Cell<Option<ProxyEndpoint>>,
    palette: Palette,
    sheet_brush: Solid,
    field_brush: Solid,
    #[cfg(test)]
    probe: Option<Probe>,
}

impl Dialog {
    fn new(initial: Option<String>, language: Language, palette: Palette) -> Self {
        Self {
            initial,
            existing: None,
            language,
            invalid: wide(labels(language).invalid),
            result: Cell::new(None),
            palette,
            sheet_brush: Solid::new(palette.surface),
            field_brush: Solid::new(palette.background),
            #[cfg(test)]
            probe: None,
        }
    }
}

// Convert the native edit position to the dialog's client coordinates, even
// if the OS has rescaled its controls on a different monitor.
unsafe fn field_rect(hwnd: HWND, edit: HWND) -> Option<RECT> {
    let mut field = RECT::default();
    if edit.is_null() || unsafe { GetWindowRect(edit, &mut field) } == 0 {
        return None;
    }
    let mut pad = RECT {
        right: 2,
        bottom: 2,
        ..Default::default()
    };
    unsafe {
        MapWindowPoints(null_mut(), hwnd, (&mut field as *mut RECT).cast(), 2);
        MapDialogRect(hwnd, &mut pad);
    }
    field.left -= pad.right.max(1);
    field.right += pad.right.max(1);
    field.top -= pad.bottom.max(1);
    field.bottom += pad.bottom.max(1);
    Some(field)
}

unsafe fn draw_surface(hwnd: HWND, dc: HDC, dialog: &Dialog) {
    let mut client = RECT::default();
    let p = dialog.palette;
    unsafe {
        GetClientRect(hwnd, &mut client);
        let brush = opaque_control_color(dc, p.text, p.surface, dialog.sheet_brush.0);
        FillRect(dc, &client, brush as HBRUSH);
        for id in EDITS {
            let edit = GetDlgItem(hwnd, i32::from(id));
            if let Some(field) = field_rect(hwnd, edit) {
                let brush = opaque_control_color(dc, p.text, p.background, dialog.field_brush.0);
                FillRect(dc, &field, brush as HBRUSH);
                SetDCBrushColor(
                    dc,
                    if GetFocus() == edit {
                        p.primary
                    } else {
                        p.border
                    },
                );
                FrameRect(dc, &field, GetStockObject(DC_BRUSH) as HBRUSH);
            }
        }
    }
}

fn parse_utf16(input: &mut [u16], len: usize) -> Option<ProxyEndpoint> {
    if len == 0 || len > MAX_INPUT_UNITS || len > input.len() {
        input.fill(0);
        return None;
    }
    let text = String::from_utf16(&input[..len]);
    input.fill(0);
    let value = text.ok()?;
    let result = ProxyEndpoint::parse(&value).ok();
    // Do not retain/reprint arbitrary pastes possibly containing credentials.
    let mut bytes = value.into_bytes();
    bytes.fill(0);
    result
}

unsafe fn read_edit(edit: HWND) -> Option<ProxyEndpoint> {
    let mut text = [0u16; MAX_INPUT_UNITS + 1];
    let length = unsafe { GetWindowTextLengthW(edit) };
    if length <= 0 || length as usize > MAX_INPUT_UNITS {
        return None;
    }
    let copied = unsafe { GetWindowTextW(edit, text.as_mut_ptr(), text.len() as i32) };
    // A truncated string is not implicitly accepted as a different endpoint.
    if copied != length {
        text.fill(0);
        return None;
    }
    parse_utf16(&mut text, copied as usize)
}

/// # Safety
/// The handle must identify the live proxy dialog on its owning thread.
unsafe fn selected_kind(hwnd: HWND) -> Option<ProxyKind> {
    // SAFETY: the template owns a non-editable protocol combo.
    let idx = unsafe { SendDlgItemMessageW(hwnd, i32::from(KIND), CB_GETCURSEL, 0, 0) };
    KINDS.get(usize::try_from(idx).ok()?).copied()
}

/// # Safety
/// The dialog and its synchronous child controls must still exist.
unsafe fn update_kind(hwnd: HWND, lang: Language) {
    // SAFETY: called from the live modal; the text buffers outlive each synchronous message.
    unsafe {
        let Some(kind) = selected_kind(hwnd) else {
            return;
        };
        let mt = kind == ProxyKind::MtProto;
        EnableWindow(GetDlgItem(hwnd, i32::from(USER)), i32::from(!mt));
        let key = if mt {
            "network.manual.secret"
        } else {
            "network.manual.password"
        };
        SetDlgItemTextW(
            hwnd,
            i32::from(PASS_LABEL),
            wide(lang.settings_key(key).unwrap_or(key)).as_ptr(),
        );
        // Preserve non-standard ports just as the original proxy form does.
        let mut port = [0u16; 7];
        let len = GetDlgItemTextW(hwnd, i32::from(PORT), port.as_mut_ptr(), 7);
        let value = String::from_utf16_lossy(&port[..len as usize]);
        if matches!(value.as_str(), "" | "443" | "1080" | "8080") {
            SetDlgItemTextW(
                hwnd,
                i32::from(PORT),
                wide(&kind.default_port().to_string()).as_ptr(),
            );
        }
        for id in [USER, PASS] {
            SetDlgItemTextW(hwnd, i32::from(id), [0u16].as_ptr());
        }
    }
}

/// # Safety
/// The dialog must own the expected single-line edit controls.
unsafe fn candidate(hwnd: HWND) -> Option<ProxyEndpoint> {
    // SAFETY: each ID comes from this template. Reject overlong and truncated reads.
    let field = |id: u16| unsafe {
        let h = GetDlgItem(hwnd, i32::from(id));
        if h.is_null() {
            return None;
        }
        let n = usize::try_from(GetWindowTextLengthW(h)).ok()?;
        if n > MAX_INPUT_UNITS {
            return None;
        }
        let mut buf = Zeroizing::new(vec![0; n + 1]);
        if GetWindowTextW(h, buf.as_mut_ptr(), i32::try_from(buf.len()).ok()?) as usize != n {
            return None;
        }
        Some(Zeroizing::new(String::from_utf16(&buf[..n]).ok()?))
    };
    // SAFETY: these controls belong to the live modal.
    let link = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
    // SAFETY: read the link only when nonempty; an invalid paste never uses the manual fields.
    if unsafe { GetWindowTextLengthW(link) } > 0 {
        return unsafe { read_edit(link) };
    }
    // SAFETY: the modal and protocol combo remain alive until submission finishes.
    let kind = unsafe { selected_kind(hwnd) }?;
    ProxyEndpoint::manual(
        kind,
        field(HOST)?.trim(),
        field(PORT)?.trim(),
        &field(USER)?,
        &field(PASS)?,
    )
    .ok()
}

unsafe fn finish(hwnd: HWND, result: isize) {
    for id in EDITS {
        // SAFETY: clear owned fields before ending this modal.
        unsafe { SetDlgItemTextW(hwnd, i32::from(id), [0u16].as_ptr()) };
    }
    unsafe { EndDialog(hwnd, result) };
}

unsafe extern "system" fn modal_proc(
    hwnd: HWND,
    message: u32,
    word: WPARAM,
    data: LPARAM,
) -> isize {
    if message == WM_INITDIALOG {
        let dialog = data as *const Dialog;
        if dialog.is_null() {
            unsafe { finish(hwnd, 0) };
            return 1;
        }
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, dialog as isize) };
        let dialog = unsafe { &*dialog };
        let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
        if edit.is_null() {
            unsafe { finish(hwnd, 0) };
            return 1;
        }
        unsafe {
            theme::native_frame(hwnd, dialog.palette.dark);
            for id in EDITS {
                let field = GetDlgItem(hwnd, i32::from(id));
                flat_edit(field);
                SendMessageW(field, EM_SETLIMITTEXT, MAX_INPUT_UNITS + 1, 0);
                SendMessageW(field, EM_SETMARGINS, 3, 0);
            }
            let selected = dialog
                .existing
                .as_ref()
                .map_or(ProxyKind::Socks5, ProxyEndpoint::kind);
            for (idx, kind) in KINDS.iter().enumerate() {
                SendDlgItemMessageW(
                    hwnd,
                    i32::from(KIND),
                    CB_ADDSTRING,
                    0,
                    wide(kind.label()).as_ptr() as LPARAM,
                );
                if *kind == selected {
                    SendDlgItemMessageW(hwnd, i32::from(KIND), CB_SETCURSEL, idx, 0);
                }
            }
            update_kind(hwnd, dialog.language);
            if let Some(ep) = &dialog.existing {
                let port = ep.port().to_string();
                for (id, value) in [
                    (HOST, ep.host()),
                    (PORT, port.as_str()),
                    (USER, ep.username()),
                    (PASS, ep.password()),
                ] {
                    let buf = Zeroizing::new(wide(value));
                    SetDlgItemTextW(hwnd, i32::from(id), buf.as_ptr());
                }
            }
            if let Some(initial) = dialog.initial.as_ref() {
                SetWindowTextW(edit, wide(initial).as_ptr());
            }
            SendMessageW(hwnd, DM_SETDEFID, IDOK as usize, 0);
            SetFocus(edit);
            SendMessageW(edit, EM_SETSEL, 0, -1);
        }
        #[cfg(test)]
        if dialog.probe.is_some() {
            unsafe {
                SetTimer(hwnd, PROBE_TIMER, 2500, None);
                if PostMessageW(hwnd, PROBE, 0, 0) == 0 {
                    finish(hwnd, 0);
                }
            }
        }
        return 0; // Focus was explicitly given to the edit, not a default button.
    }
    if message == WM_NCDESTROY {
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0) };
        return 0;
    }
    let dialog = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Dialog;
    if dialog.is_null() {
        return 0;
    }
    let dialog = unsafe { &*dialog };
    if message == WM_ERASEBKGND {
        return 1;
    }
    if message == WM_PAINT {
        let mut ps = PAINTSTRUCT::default();
        let dc = unsafe { BeginPaint(hwnd, &mut ps) };
        if !dc.is_null() {
            unsafe {
                draw_surface(hwnd, dc, dialog);
                EndPaint(hwnd, &ps);
            }
        }
        return 1;
    }
    if message == WM_CTLCOLOREDIT
        || (message == WM_CTLCOLORSTATIC
            && data as HWND == unsafe { GetDlgItem(hwnd, i32::from(EDIT)) })
    {
        return unsafe {
            opaque_control_color(
                word as HDC,
                dialog.palette.text,
                dialog.palette.background,
                dialog.field_brush.0,
            )
        };
    }
    if matches!(message, WM_CTLCOLORDLG | WM_CTLCOLORSTATIC) {
        return unsafe {
            opaque_control_color(
                word as HDC,
                dialog.palette.text,
                dialog.palette.surface,
                dialog.sheet_brush.0,
            )
        };
    }
    let id = (word & 0xffff) as i32;
    #[cfg(test)]
    if let Some(probe) = &dialog.probe
        && message == WM_COMMAND
        && matches!(id, IDOK | IDCANCEL)
        && (word >> 16) as u32 == BN_CLICKED
        && data != 0
        && unsafe { GetDlgItem(hwnd, id) as isize == data }
    {
        probe
            .commands
            .set(probe.commands.get() | if id == IDOK { 1 } else { 2 });
    }
    if message == WM_CLOSE || (message == WM_COMMAND && id == IDCANCEL) {
        unsafe { finish(hwnd, 0) };
        return 1;
    }
    if message == WM_COMMAND && id == i32::from(KIND) && (word >> 16) as u32 == CBN_SELCHANGE {
        // SAFETY: the combo dispatches synchronously inside its live parent dialog.
        unsafe { update_kind(hwnd, dialog.language) };
        return 1;
    }
    if message == WM_COMMAND && id == i32::from(PASTE) {
        // SAFETY: only an explicit click sends WM_PASTE to the live masked edit.
        // The user can review the draft before any network request or save.
        unsafe {
            let link = GetDlgItem(hwnd, i32::from(EDIT));
            SetFocus(link);
            SendMessageW(link, EM_SETSEL, 0, -1);
            SendMessageW(link, WM_PASTE, 0, 0);
            if GetWindowTextLengthW(link) == 0 {
                let hint = dialog
                    .language
                    .settings_key("network.toasts.clipboardEmpty")
                    .unwrap_or("Paste a proxy link into the field.");
                SetDlgItemTextW(hwnd, i32::from(STATUS), wide(hint).as_ptr());
            }
        }
        return 1;
    }
    if message == WM_COMMAND && id == IDOK {
        let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
        if let Some(endpoint) = unsafe { candidate(hwnd) } {
            dialog.result.set(Some(endpoint));
            unsafe { finish(hwnd, 1) };
        } else {
            unsafe {
                SetDlgItemTextW(hwnd, i32::from(STATUS), dialog.invalid.as_ptr());
                SetFocus(edit);
                SendMessageW(edit, EM_SETSEL, 0, -1);
            }
        }
        return 1;
    }
    if message == WM_COMMAND && EDITS.iter().any(|field| i32::from(*field) == id) {
        let notice = (word >> 16) as u32;
        if notice == EN_CHANGE {
            if id == i32::from(HOST) || id == i32::from(PORT) {
                // SAFETY: do not forward an existing secret to a changed address.
                unsafe { SetDlgItemTextW(hwnd, i32::from(PASS), [0u16].as_ptr()) };
            }
            unsafe { SetDlgItemTextW(hwnd, i32::from(STATUS), [0u16].as_ptr()) };
        } else if matches!(notice, EN_SETFOCUS | EN_KILLFOCUS)
            && let Some(field) = unsafe { field_rect(hwnd, data as HWND) }
        {
            unsafe { InvalidateRect(hwnd, &field, 0) };
        }
        return 1;
    }
    #[cfg(test)]
    if let Some(probe) = &dialog.probe {
        if message == WM_TIMER && word == PROBE_TIMER {
            unsafe { finish(hwnd, 0) };
            return 1;
        }
        if message == PROBE || (message == WM_TIMER && word == PROBE_VISIBLE) {
            if unsafe {
                IsWindowVisible(hwnd) != 0
                    && IsWindowVisible(GetDlgItem(hwnd, i32::from(EDIT))) != 0
            } {
                unsafe {
                    KillTimer(hwnd, PROBE_VISIBLE);
                    exercise_modal(hwnd, dialog, probe);
                }
            } else {
                unsafe { SetTimer(hwnd, PROBE_VISIBLE, 16, None) };
            }
            return 1;
        }
    }
    0 // Default dialog procedure supplies standard Tab, Enter, Esc and close behavior.
}

unsafe fn show(owner: HWND, language: Language, dialog: &Dialog) -> Option<ProxyEndpoint> {
    if owner.is_null() || unsafe { IsWindow(owner) == 0 || IsWindowEnabled(owner) == 0 } {
        return None;
    }
    let module = unsafe { GetModuleHandleW(null()) };
    if module.is_null() {
        return None;
    }
    let data = template(language, &labels(language));
    let result = unsafe {
        DialogBoxIndirectParamW(
            module,
            data.as_ptr().cast(),
            owner,
            Some(modal_proc),
            (dialog as *const Dialog) as isize,
        )
    };
    // The native modal restores the owner's enabled state and default focus
    // handling. Never force foreground focus or enable an already-disabled owner.
    if result == 1 {
        dialog.result.take()
    } else {
        None
    }
}

/// Call on the UI thread. Uses native dialog units; owner/per-monitor DPI are
/// handled by the standard modal rather than scaling HWND text a second time.
pub(super) unsafe fn prompt(
    owner: HWND,
    language: Language,
    existing: Option<&ProxyEndpoint>,
    _dpi: u32,
    palette: Palette,
) -> Option<ProxyEndpoint> {
    let mut dialog = Dialog::new(None, language, palette);
    dialog.existing = existing.cloned();
    unsafe { show(owner, language, &dialog) }
}

#[cfg(test)]
const PROBE: u32 = WM_APP + 319;
#[cfg(test)]
const PROBE_TIMER: usize = 2;
#[cfg(test)]
const PROBE_VISIBLE: usize = 3;
#[cfg(test)]
#[derive(Clone, Copy)]
enum Script {
    Cancel,
    Submit,
    Reject,
    Manual,
}
#[cfg(test)]
struct Probe {
    owner: HWND,
    script: Script,
    disabled: Cell<bool>,
    prefilled: Cell<bool>,
    rejected: Cell<bool>,
    manual_state: Cell<bool>,
    commands: Cell<u8>,
    hover: std::cell::RefCell<Option<Result<(), String>>>,
}
#[cfg(test)]
unsafe fn exercise_modal(hwnd: HWND, dialog: &Dialog, probe: &Probe) {
    let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
    probe
        .disabled
        .set(unsafe { IsWindowEnabled(probe.owner) == 0 });
    probe.prefilled.set(
        unsafe { read_edit(edit) }.is_some_and(|value| value.url() == "socks5://127.0.0.1:1080"),
    );
    let hover = unsafe {
        probe_native_edit_hover(
            hwnd,
            edit,
            GetDlgItem(hwnd, IDCANCEL),
            dialog.palette.background,
        )
    };
    probe.hover.replace(Some(hover));
    let click = |id| unsafe {
        windows_sys::Win32::UI::Input::KeyboardAndMouse::SetActiveWindow(hwnd);
        let button = GetDlgItem(hwnd, id);
        if !button.is_null() {
            SendMessageW(button, BM_CLICK, 0, 0);
        }
    };
    match probe.script {
        Script::Cancel => click(IDCANCEL),
        Script::Manual => {
            // SAFETY: this runs synchronously on the owning dialog thread. All
            // fields and temporary NUL-terminated strings live through each call.
            let set = |id: u16, text: &str| unsafe {
                SetDlgItemTextW(hwnd, i32::from(id), wide(text).as_ptr())
            };
            // SAFETY: the combo and modal stay alive until the final button click.
            let select = |index| unsafe {
                let combo = GetDlgItem(hwnd, i32::from(KIND));
                SendMessageW(combo, CB_SETCURSEL, index, 0);
                SendMessageW(
                    hwnd,
                    WM_COMMAND,
                    usize::from(KIND) | ((CBN_SELCHANGE as usize) << 16),
                    combo as LPARAM,
                );
            };
            set(EDIT, "");
            set(HOST, "proxy.example");
            set(USER, "demo");
            set(PASS, "fixture");
            set(PORT, "1234");
            // SAFETY: all queried controls belong to the still-open test modal.
            let cleared = unsafe { GetWindowTextLengthW(GetDlgItem(hwnd, i32::from(PASS))) == 0 };
            select(3);
            // SAFETY: the script has not submitted or destroyed its dialog.
            let mt = unsafe {
                IsWindowEnabled(GetDlgItem(hwnd, i32::from(USER))) == 0
                    && GetWindowTextLengthW(GetDlgItem(hwnd, i32::from(USER))) == 0
                    && candidate(hwnd).is_none()
            };
            set(PASS, "00112233445566778899aabbccddeeff");
            // SAFETY: candidate only reads the live synthetic controls.
            let valid = unsafe { candidate(hwnd) }
                .is_some_and(|ep| ep.kind() == ProxyKind::MtProto && ep.port() == 1234);
            set(PORT, "443");
            select(1);
            // SAFETY: the fields still belong to this dialog on its owner thread.
            let http = unsafe {
                IsWindowEnabled(GetDlgItem(hwnd, i32::from(USER))) != 0
                    && GetWindowTextLengthW(GetDlgItem(hwnd, i32::from(PASS))) == 0
                    && candidate(hwnd)
                        .is_some_and(|ep| ep.kind() == ProxyKind::Http && ep.port() == 8080)
            };
            select(2);
            set(USER, "demo");
            set(PASS, "fixture");
            set(EDIT, "not-a-link");
            // SAFETY: read without submitting, so a failure cannot close the modal.
            let rejects_paste = unsafe { candidate(hwnd) }.is_none();
            set(EDIT, "");
            probe
                .manual_state
                .set(cleared && mt && valid && http && rejects_paste);
            click(IDOK);
        }
        Script::Submit => {
            let link = wide("tg://socks?server=127.0.0.1&port=1081");
            unsafe { SetWindowTextW(edit, link.as_ptr()) };
            click(IDOK);
        }
        Script::Reject => {
            let invalid = wide("tg://socks?server=127.0.0.1&port=1081&secret=not-an-endpoint");
            unsafe { SetWindowTextW(edit, invalid.as_ptr()) };
            click(IDOK);
            let status = unsafe { GetDlgItem(hwnd, i32::from(STATUS)) };
            probe
                .rejected
                .set(unsafe { GetWindowTextLengthW(status) > 0 });
            click(IDCANCEL);
        }
    }
}

/// Send pointer messages through the genuine HWND, not a fake edit model. Its
/// caller-supplied DIB must keep the guard pixels around the control intact;
/// sample its actual brush while both blurred (hover) and keyboard-focused.
#[cfg(test)]
pub(super) unsafe fn probe_native_edit_hover(
    owner: HWND,
    edit: HWND,
    blur_target: HWND,
    expected: u32,
) -> Result<(), String> {
    let mut bounds = RECT::default();
    if unsafe {
        IsWindowVisible(edit) == 0
            || GetClientRect(edit, &mut bounds) == 0
            || GetWindowLongPtrW(edit, GWL_STYLE) as u32 & WS_BORDER != 0
            || GetWindowLongPtrW(edit, GWL_EXSTYLE) as u32 & WS_EX_CLIENTEDGE != 0
    } {
        return Err("EDIT hidden/invalid or still owns a system border".into());
    }
    let (w, h) = (bounds.right, bounds.bottom);
    if w < 16 || h < 8 || w > 4096 || h > 256 {
        return Err(format!("unexpected bounded EDIT client: {w}×{h}"));
    }
    const GUARD: i32 = 3;
    let sentinel = theme::color(0x29538a);
    let mut header = BITMAPINFO::default();
    header.bmiHeader.biSize = core::mem::size_of::<BITMAPINFOHEADER>() as u32;
    header.bmiHeader.biWidth = w + 2 * GUARD;
    header.bmiHeader.biHeight = -(h + 2 * GUARD);
    header.bmiHeader.biPlanes = 1;
    header.bmiHeader.biBitCount = 32;
    let dc = unsafe { CreateCompatibleDC(null_mut()) };
    if dc.is_null() {
        return Err("memory DC unavailable".into());
    }
    let mut bits = null_mut();
    let bitmap = unsafe { CreateDIBSection(dc, &header, DIB_RGB_COLORS, &mut bits, null_mut(), 0) };
    if bitmap.is_null() {
        unsafe { DeleteDC(dc) };
        return Err("synthetic app-owned DIB unavailable".into());
    }
    let old = unsafe { SelectObject(dc, bitmap) };
    let check = (|| {
        use windows_sys::Win32::UI::{
            Controls::{WM_MOUSEHOVER, WM_MOUSELEAVE},
            Input::KeyboardAndMouse::SetActiveWindow,
        };
        unsafe { SetActiveWindow(owner) };
        for (name, focused) in [("hover", false), ("focused-hover", true), ("leave", false)] {
            unsafe { SetFocus(if focused { edit } else { blur_target }) };
            if (unsafe { GetFocus() } == edit) != focused {
                return Err(format!("{name}: native focus did not move"));
            }
            let at = ((h / 2) << 16 | (w / 2)) as isize;
            unsafe {
                if name == "leave" {
                    SendMessageW(edit, WM_MOUSELEAVE, 0, 0);
                } else {
                    SendMessageW(edit, WM_MOUSEMOVE, 0, at);
                    SendMessageW(edit, WM_MOUSEHOVER, 0, at);
                }
                RedrawWindow(edit, null(), null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
            }
            for message in [WM_PRINT, WM_PRINTCLIENT] {
                let flags = PRF_CLIENT | PRF_ERASEBKGND | PRF_NONCLIENT;
                unsafe {
                    SetViewportOrgEx(dc, 0, 0, null_mut());
                    SetDCBrushColor(dc, sentinel);
                    FillRect(
                        dc,
                        &RECT {
                            left: 0,
                            top: 0,
                            right: w + 2 * GUARD,
                            bottom: h + 2 * GUARD,
                        },
                        GetStockObject(DC_BRUSH) as HBRUSH,
                    );
                    SetViewportOrgEx(dc, GUARD, GUARD, null_mut());
                    SendMessageW(edit, message, dc as usize, flags as isize);
                    SetViewportOrgEx(dc, 0, 0, null_mut());
                }
                // Every strip, including those directly adjacent to the edit,
                // must remain untouched (not merely a single distant corner).
                for y in 0..h + 2 * GUARD {
                    for x in 0..w + 2 * GUARD {
                        if !(GUARD..GUARD + w).contains(&x) || !(GUARD..GUARD + h).contains(&y) {
                            let pixel = unsafe { GetPixel(dc, x, y) };
                            if pixel != sentinel {
                                return Err(format!(
                                    "{name}/{message:#x}: paint escaped at {x},{y}: {pixel:#08x}"
                                ));
                            }
                        }
                    }
                }
                // The actual control painted a non-text sample near the
                // right edge, well away from short synthetic draft text.
                let pixel = unsafe { GetPixel(dc, w + GUARD - 2, h / 2 + GUARD) };
                if pixel != expected {
                    return Err(format!(
                        "{name}/{message:#x}: field color {pixel:#08x}, expected {expected:#08x}"
                    ));
                }
            }
        }
        Ok(())
    })();
    unsafe {
        SelectObject(dc, old);
        DeleteDC(dc);
        DeleteObject(bitmap);
        SetFocus(edit);
    }
    check?;
    unsafe { probe_native_edit_select_all(edit) }
}

/// Both proxy and folder dialogs use this probe on their actual visible EDIT
/// controls. Only the disposable test text/focus is touched, never the clipboard.
#[cfg(test)]
unsafe fn probe_native_edit_select_all(edit: HWND) -> Result<(), String> {
    use windows_sys::Win32::UI::{Controls::EM_GETSEL, Input::KeyboardAndMouse::VK_END};
    if unsafe { GetFocus() } != edit {
        return Err("Could not focus the native EDIT before testing Ctrl+A".into());
    }
    // Folder opens blank; proxy may already contain a synthetic endpoint.
    let blank = unsafe { GetWindowTextLengthW(edit) } == 0;
    if blank && unsafe { SetWindowTextW(edit, wide("Новая папка").as_ptr()) } == 0 {
        return Err("Could not seed a disposable EDIT draft".into());
    }
    let len = unsafe { GetWindowTextLengthW(edit) } as u32;
    let selection = || {
        let (mut start, mut end) = (0u32, 0u32);
        unsafe {
            SendMessageW(
                edit,
                EM_GETSEL,
                (&mut start as *mut u32) as WPARAM,
                (&mut end as *mut u32) as LPARAM,
            );
        }
        (start, end)
    };
    unsafe { SendMessageW(edit, WM_KEYDOWN, usize::from(VK_END), 1) };
    let before = selection();
    unsafe { SendMessageW(edit, WM_CHAR, 0x01, 1) };
    let after = selection();
    let same_len = unsafe { GetWindowTextLengthW(edit) } as u32 == len;
    if blank {
        // Restore the original blank state before the caller checks its
        // real Enter/Escape handling or captures the settled layout.
        unsafe { SetWindowTextW(edit, [0u16].as_ptr()) };
    }
    if len == 0 || before != (len, len) || after != (0, len) || !same_len {
        return Err(format!(
            "Ctrl+A did not preserve and select the full native EDIT range: before={before:?}, after={after:?}, length={len}"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_link_is_not_a_dialog_output() {
        for invalid in [
            "",
            "http://127.0.0.1:0",
            "\r\nsocks5://127.0.0.1:1080",
            "socks5://placeholder@127.0.0.1:1080",
            "https://t.me/socks?server=127.0.0.1&port=1080&secret=not-an-endpoint",
        ] {
            let mut chars = wide(invalid);
            let len = chars.len() - 1;
            assert!(parse_utf16(&mut chars, len).is_none());
            assert!(chars.iter().all(|&unit| unit == 0));
        }
        let mut chars = vec![1; MAX_INPUT_UNITS + 1];
        assert!(parse_utf16(&mut chars, MAX_INPUT_UNITS + 1).is_none());
        assert!(chars.iter().all(|&unit| unit == 0));
    }

    #[test]
    fn every_language_uses_a_well_formed_native_edit_and_buttons_template() {
        let read_text = |words: &[u16], at: &mut usize| {
            while words[*at] != 0 {
                *at += 1;
            }
            *at += 1;
        };
        for language in Language::ALL {
            let data = template(language, &labels(language));
            let words: Vec<u16> = data
                .into_iter()
                .flat_map(|word| [word as u16, (word >> 16) as u16])
                .collect();
            assert_eq!(words[4], 19);
            assert_eq!(&words[9..11], &[0, 0]);
            let mut at = 11;
            read_text(&words, &mut at);
            assert_eq!(words[at], 9);
            at += 1;
            read_text(&words, &mut at);
            let mut tab_ids = Vec::new();
            for _ in 0..words[4] {
                at = (at + 1) & !1;
                let style = u32::from(words[at]) | (u32::from(words[at + 1]) << 16);
                let id = words[at + 8];
                assert_ne!(style & WS_CHILD, 0);
                assert_ne!(style & WS_VISIBLE, 0);
                assert_eq!(words[at + 9], 0xffff);
                let class = words[at + 10];
                if style & WS_TABSTOP != 0 {
                    tab_ids.push(id);
                    assert!(matches!(class, CLASS_BUTTON | CLASS_EDIT | COMBO));
                }
                if matches!(id, EDIT | PASS) {
                    assert_ne!(style & ES_PASSWORD as u32, 0);
                }
                if id == EDIT {
                    let ex = u32::from(words[at + 2]) | (u32::from(words[at + 3]) << 16);
                    assert_eq!(class, CLASS_EDIT);
                    assert_eq!(style & (ES_MULTILINE as u32 | WS_BORDER), 0);
                    assert_eq!(ex & WS_EX_CLIENTEDGE, 0);
                    assert_ne!(style & WS_CLIPSIBLINGS, 0);
                }
                if id == IDOK as u16 {
                    assert_ne!(style & BS_DEFPUSHBUTTON as u32, 0);
                }
                at += 11;
                read_text(&words, &mut at);
                assert_eq!(words[at], 0);
                at += 1;
            }
            assert_eq!(
                tab_ids,
                vec![
                    EDIT,
                    PASTE,
                    KIND,
                    HOST,
                    PORT,
                    USER,
                    PASS,
                    IDOK as u16,
                    IDCANCEL as u16
                ]
            );
            assert!(words.len() - at <= 1);
        }
    }

    #[test]
    fn hidden_owner_modal_uses_real_controls_and_restores_owner() {
        let class = wide("STATIC");
        let module = unsafe { GetModuleHandleW(null()) };
        let owner = unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                [0u16].as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                640,
                480,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                module,
                null(),
            )
        };
        assert!(!owner.is_null());
        struct Owner(HWND);
        impl Drop for Owner {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let owner = Owner(owner);
        for (script, dark) in [
            (Script::Cancel, false),
            (Script::Submit, true),
            (Script::Reject, true),
            (Script::Manual, false),
        ] {
            let mut dialog = Dialog::new(
                Some("socks5://127.0.0.1:1080".into()),
                Language::English,
                Palette::standard(dark),
            );
            dialog.probe = Some(Probe {
                owner: owner.0,
                script,
                disabled: Cell::new(false),
                prefilled: Cell::new(false),
                rejected: Cell::new(false),
                manual_state: Cell::new(false),
                commands: Cell::new(0),
                hover: Default::default(),
            });
            let result = unsafe { show(owner.0, Language::English, &dialog) };
            let probe = dialog.probe.as_ref().unwrap();
            assert_eq!(
                probe.hover.borrow().as_ref(),
                Some(&Ok(())),
                "native proxy EDIT hover bounds on dark={dark}: {:?}",
                probe.hover.borrow(),
            );
            assert!(
                probe.disabled.get(),
                "owner must be disabled inside real Win32 modal"
            );
            assert!(
                probe.prefilled.get(),
                "preexisting anonymous endpoint was not shown"
            );
            assert_ne!(
                unsafe { IsWindowEnabled(owner.0) },
                0,
                "owner enabled state was not restored"
            );
            assert_eq!(
                probe.commands.get(),
                match script {
                    Script::Submit | Script::Manual => 1,
                    Script::Cancel => 2,
                    Script::Reject => 3,
                },
                "expected native BN_CLICKED notifications, not timeout or direct dialog teardown",
            );
            match script {
                Script::Submit => {
                    assert!(result.is_some_and(|p| p.url() == "socks5://127.0.0.1:1081"))
                }
                Script::Reject => assert!(probe.rejected.get() && result.is_none()),
                Script::Manual => {
                    assert!(
                        probe.manual_state.get(),
                        "manual proxy controls lost their state"
                    );
                    assert!(result.is_some_and(|ep| ep.kind() == ProxyKind::Https
                        && ep.host() == "proxy.example"
                        && ep.port() == 443
                        && ep.username() == "demo"
                        && ep.password() == "fixture"));
                }
                Script::Cancel => assert!(result.is_none()),
            }
        }
    }
}
