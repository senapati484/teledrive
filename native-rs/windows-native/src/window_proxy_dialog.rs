// SPDX-License-Identifier: GPL-3.0-only
//! A real native modal that validates an anonymous SOCKS endpoint. It owns no
//! networking or persistence; only the caller can start Test & Save.
use crate::state::Language;
use re_teledrive_native::proxy_config::ProxyEndpoint;
use std::{cell::Cell, ptr::null};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::{
        Controls::{EM_SETLIMITTEXT, EM_SETSEL},
        Input::KeyboardAndMouse::{IsWindowEnabled, SetFocus},
        WindowsAndMessaging::*,
    },
};

const EDIT: u16 = 100;
const STATUS: u16 = 101;
const MAX_INPUT_UNITS: usize = 2048;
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
    b.dword(WS_POPUP | WS_CAPTION | WS_SYSMENU | (DS_CENTER | DS_MODALFRAME | DS_SETFONT) as u32);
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
        WS_TABSTOP | ES_AUTOHSCROLL as u32,
        WS_EX_CLIENTEDGE,
        [12, 46, 326, 15],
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

struct Dialog {
    initial: Option<String>,
    invalid: Vec<u16>,
    result: Cell<Option<ProxyEndpoint>>,
    #[cfg(test)]
    probe: Option<Probe>,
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
            SendMessageW(edit, EM_SETLIMITTEXT, MAX_INPUT_UNITS, 0);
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
    if message == WM_COMMAND && id == i32::from(EDIT) && (word >> 16) as u32 == EN_CHANGE {
        unsafe { SetDlgItemTextW(hwnd, i32::from(STATUS), [0u16].as_ptr()) };
        return 1;
    }
    #[cfg(test)]
    if let Some(probe) = &dialog.probe {
        if message == WM_TIMER && word == PROBE_TIMER {
            unsafe { finish(hwnd, 0) };
            return 1;
        }
        if message == PROBE {
            unsafe { exercise_modal(hwnd, probe) };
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
) -> Option<ProxyEndpoint> {
    let dialog = Dialog {
        initial: existing.map(ProxyEndpoint::url),
        invalid: wide(labels(language).invalid),
        result: Cell::new(None),
        #[cfg(test)]
        probe: None,
    };
    unsafe { show(owner, language, &dialog) }
}

#[cfg(test)]
const PROBE: u32 = WM_APP + 319;
#[cfg(test)]
const PROBE_TIMER: usize = 2;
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
}
#[cfg(test)]
unsafe fn exercise_modal(hwnd: HWND, probe: &Probe) {
    let edit = unsafe { GetDlgItem(hwnd, i32::from(EDIT)) };
    probe
        .disabled
        .set(unsafe { IsWindowEnabled(probe.owner) == 0 });
    probe.prefilled.set(
        unsafe { read_edit(edit) }.is_some_and(|value| value.url() == "socks5://127.0.0.1:1080"),
    );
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
                    assert_eq!(class, CLASS_EDIT);
                    assert_eq!(style & ES_MULTILINE as u32, 0);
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
        for script in [Script::Cancel, Script::Submit, Script::Reject] {
            let dialog = Dialog {
                initial: Some("socks5://127.0.0.1:1080".into()),
                invalid: wide(labels(Language::English).invalid),
                result: Cell::new(None),
                probe: Some(Probe {
                    owner: owner.0,
                    script,
                    disabled: Cell::new(false),
                    prefilled: Cell::new(false),
                    rejected: Cell::new(false),
                    commands: Cell::new(0),
                }),
            };
            let result = unsafe { show(owner.0, Language::English, &dialog) };
            let probe = dialog.probe.as_ref().unwrap();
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
