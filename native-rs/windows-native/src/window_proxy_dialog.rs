// SPDX-License-Identifier: GPL-3.0-only
//! A real native modal that validates an anonymous SOCKS endpoint. It owns no
//! networking or persistence; only the caller can start Test & Save.
use crate::{
    state::Language,
    theme::{self, Palette},
};
use re_teledrive_native::proxy_config::ProxyEndpoint;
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
        Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled, SetFocus},
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::*,
    },
};

const EDIT: u16 = 100;
const STATUS: u16 = 101;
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
    let (notice, field, test, invalid) = match language {
        Language::English => (
            "Anonymous SOCKS5 only. Do not enter a username, password, or secret.",
            "SOCKS5 URL or Telegram SOCKS link",
            "Only a successful test saves the proxy for the next launch.",
            "Enter a valid anonymous SOCKS5 link.",
        ),
        Language::BrazilianPortuguese => (
            "Somente SOCKS5 anônimo. Não informe usuário, senha ou segredo.",
            "URL SOCKS5 ou link SOCKS do Telegram",
            "O proxy só é salvo para a próxima abertura se o teste for bem-sucedido.",
            "Insira um link SOCKS5 anônimo válido.",
        ),
        Language::Spanish => (
            "Solo SOCKS5 anónimo. No introduzcas un usuario, contraseña ni secreto.",
            "URL SOCKS5 o enlace SOCKS de Telegram",
            "El proxy solo se guarda para el próximo inicio si la prueba tiene éxito.",
            "Introduce un enlace SOCKS5 anónimo válido.",
        ),
        Language::TraditionalChinese => (
            "只支援匿名 SOCKS5。請勿輸入使用者名稱、密碼或密鑰。",
            "SOCKS5 網址或 Telegram SOCKS 連結",
            "測試成功後才會儲存代理設定，並於下次啟動時生效。",
            "請輸入有效的匿名 SOCKS5 連結。",
        ),
        Language::SimplifiedChinese => (
            "仅支持匿名 SOCKS5。请勿输入用户名、密码或密钥。",
            "SOCKS5 网址或 Telegram SOCKS 链接",
            "测试成功后才会保存代理设置，并在下次启动时生效。",
            "请输入有效的匿名 SOCKS5 链接。",
        ),
        Language::Hindi => (
            "केवल बिना प्रमाणीकरण वाला SOCKS5। यूज़रनेम, पासवर्ड या सीक्रेट न डालें।",
            "SOCKS5 URL या Telegram SOCKS लिंक",
            "प्रॉक्सी केवल सफल जाँच के बाद अगले लॉन्च के लिए सहेजी जाती है।",
            "बिना प्रमाणीकरण वाला मान्य SOCKS5 लिंक डालें।",
        ),
        Language::French => (
            "SOCKS5 anonyme uniquement. Ne saisissez ni identifiant, ni mot de passe, ni secret.",
            "URL SOCKS5 ou lien SOCKS Telegram",
            "Le proxy est enregistré pour le prochain lancement uniquement si le test réussit.",
            "Saisissez un lien SOCKS5 anonyme valide.",
        ),
        Language::Indonesian => (
            "Hanya SOCKS5 tanpa autentikasi. Jangan masukkan nama pengguna, kata sandi, atau kunci rahasia.",
            "URL SOCKS5 atau tautan SOCKS Telegram",
            "Proksi hanya disimpan untuk peluncuran berikutnya jika pengujian berhasil.",
            "Masukkan tautan SOCKS5 tanpa autentikasi yang valid.",
        ),
        Language::Japanese => (
            "認証なしの SOCKS5 のみ対応します。ユーザー名、パスワード、シークレットは入力しないでください。",
            "SOCKS5 URL または Telegram SOCKS リンク",
            "テストに成功した場合のみ、次回起動用にプロキシ設定を保存します。",
            "認証なしの有効な SOCKS5 リンクを入力してください。",
        ),
        Language::German => (
            "Nur anonymes SOCKS5. Keinen Benutzernamen, kein Passwort und keinen geheimen Schlüssel eingeben.",
            "SOCKS5-URL oder Telegram-SOCKS-Link",
            "Der Proxy wird nur nach einem erfolgreichen Test für den nächsten Start gespeichert.",
            "Geben Sie einen gültigen anonymen SOCKS5-Link ein.",
        ),
        Language::Russian => (
            "Только SOCKS5 без авторизации. Не вводите логин, пароль или секретный ключ.",
            "Адрес SOCKS5 или ссылка Telegram SOCKS",
            "Прокси сохраняется для следующего запуска только после успешной проверки.",
            "Введите действительную ссылку SOCKS5 без авторизации.",
        ),
    };
    Labels {
        notice,
        field,
        test,
        invalid,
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
    b.0.extend([8, 0, 0, 350, 145, 0, 0]);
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
        WS_TABSTOP | WS_CLIPSIBLINGS | ES_AUTOHSCROLL as u32,
        0,
        [14, 48, 322, 11],
        EDIT,
        CLASS_EDIT,
        "",
    );
    b.label(
        [12, 65, 326, 19],
        u16::MAX,
        "socks5://host:1080    •    https://t.me/socks?server=host&port=1080",
    );
    b.label([12, 87, 326, 18], u16::MAX, copy.test);
    b.label([12, 105, 326, 13], STATUS, "");
    let submit = language
        .settings_key("network.actions.testAndSave")
        .unwrap_or("Test & Save Proxy")
        .replace('&', "&&"); // The ampersand is text, not an accelerator.
    b.item(
        WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
        0,
        [120, 122, 133, 15],
        IDOK as u16,
        CLASS_BUTTON,
        &submit,
    );
    b.item(
        WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        [260, 122, 78, 15],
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
        let edit = GetDlgItem(hwnd, i32::from(EDIT));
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

unsafe fn finish(hwnd: HWND, result: isize) {
    let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
    if !edit.is_null() {
        unsafe { SetWindowTextW(edit, [0u16].as_ptr()) };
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
            flat_edit(edit);
            SendMessageW(edit, EM_SETLIMITTEXT, MAX_INPUT_UNITS, 0);
            SendMessageW(edit, EM_SETMARGINS, 3, 0);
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
    if message == WM_COMMAND && id == IDOK {
        let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
        if let Some(endpoint) = unsafe { read_edit(edit) } {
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
    if message == WM_COMMAND && id == i32::from(EDIT) {
        let notice = (word >> 16) as u32;
        if notice == EN_CHANGE {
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
    let dialog = Dialog::new(existing.map(ProxyEndpoint::url), language, palette);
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
}
#[cfg(test)]
struct Probe {
    owner: HWND,
    script: Script,
    disabled: Cell<bool>,
    prefilled: Cell<bool>,
    rejected: Cell<bool>,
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
    fn malformed_or_non_anonymous_input_is_not_a_dialog_output() {
        for invalid in [
            "",
            "http://127.0.0.1:1080",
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
            assert_eq!(words[4], 8);
            assert_eq!(&words[9..11], &[0, 0]);
            let mut at = 11;
            read_text(&words, &mut at);
            assert_eq!(words[at], 9);
            at += 1;
            read_text(&words, &mut at);
            let mut tab_ids = Vec::new();
            for _ in 0..8 {
                at = (at + 1) & !1;
                let style = u32::from(words[at]) | (u32::from(words[at + 1]) << 16);
                let id = words[at + 8];
                assert_ne!(style & WS_CHILD, 0);
                assert_ne!(style & WS_VISIBLE, 0);
                assert_eq!(words[at + 9], 0xffff);
                let class = words[at + 10];
                if style & WS_TABSTOP != 0 {
                    tab_ids.push(id);
                    assert!(matches!(class, CLASS_BUTTON | CLASS_EDIT));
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
            assert_eq!(tab_ids, vec![EDIT, IDOK as u16, IDCANCEL as u16]);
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
                    Script::Submit => 1,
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
                Script::Cancel => assert!(result.is_none()),
            }
        }
    }
}
