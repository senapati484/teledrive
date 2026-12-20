//! Win32 app lock: never draw profile data or route commands until verified.
use super::*;
use crate::app_lock::{Method, Policy};
use crate::settings_panel::SettingsHit;

fn hello(h: HWND) -> bool {
    use windows::{
        Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier},
        Win32::{Foundation::HWND as Owner, System::WinRT::IUserConsentVerifierInterop},
        core::{HSTRING, factory},
    };
    use windows_future::IAsyncOperation;
    let Ok(verifier) = factory::<UserConsentVerifier, IUserConsentVerifierInterop>() else {
        return false;
    };
    let message = HSTRING::from("RE-TeleDrive");
    // SAFETY: the UI thread owns the live top-level HWND throughout verification.
    let request = unsafe {
        verifier
            .RequestVerificationForWindowAsync::<IAsyncOperation<UserConsentVerificationResult>>(
                Owner(h),
                &message,
            )
    };
    request
        .and_then(|op| op.join())
        .is_ok_and(|r| r == UserConsentVerificationResult::Verified)
}

impl State {
    fn ask_code(&self, h: HWND, caption: &str) -> Option<String> {
        // SAFETY: this dialog runs synchronously on its owner's UI thread.
        unsafe { input_dialog(h, self.depth, "RE-TeleDrive", caption, "", true) }
    }

    fn verified(&self, h: HWND) -> bool {
        match self.policy.method() {
            None => true,
            Some(Method::Device) => hello(h),
            Some(Method::Pin | Method::Password) => self
                .ask_code(
                    h,
                    self.ctl
                        .snapshot()
                        .language
                        .text("Enter your app passcode", "Введите пароль приложения"),
                )
                .is_some_and(|code| self.policy.accepts(&code)),
        }
    }

    pub(super) fn lock_profile(&mut self, h: HWND) {
        if self.locked || self.policy.method().is_none() {
            return;
        }
        self.locked = true;
        self.inactive_backdrop = None;
        self.drive_modal = None;
        self.awaiting_info = None;
        // SAFETY: h and its child controls belong to this State's UI thread.
        unsafe {
            self.dismiss_suggestions(h);
            self.hide_shielded_edits(h);
            SetFocus(h);
            self.invalidate(h);
        }
    }

    pub(super) fn unlock_profile(&mut self, h: HWND) {
        if self.closing || !self.verified(h) {
            self.unlock_failed = true;
        } else {
            self.locked = false;
            self.unlock_failed = false;
            self.last_input = Instant::now();
            self.privacy_since = None;
            // SAFETY: h is still owned by this window during the synchronous UI event.
            unsafe {
                self.edit_layout(h, true);
            }
        }
        // SAFETY: repaint the live owner after the modal prompt closes.
        unsafe {
            self.invalidate(h);
        }
    }

    pub(super) fn paint_lock(&self, h: HWND) {
        let l = self.ctl.snapshot().language;
        let label = if self.unlock_failed {
            l.text(
                "Could not unlock. Click to retry.",
                "Не удалось разблокировать. Нажмите, чтобы повторить.",
            )
        } else {
            l.text(
                "RE-TeleDrive is locked · Click or press Enter to unlock",
                "RE-TeleDrive заблокирован · Нажмите здесь или Enter для разблокировки",
            )
        };
        let mut ps = PAINTSTRUCT::default();
        let mut rect = RECT::default();
        // SAFETY: only called from WM_PAINT with a valid owner, stack-backed
        // structures and a terminated UTF-16 string. EndPaint releases the DC.
        unsafe {
            let dc = BeginPaint(h, &mut ps);
            GetClientRect(h, &mut rect);
            SetDCBrushColor(dc, self.colors.background);
            FillRect(dc, &rect, GetStockObject(DC_BRUSH) as _);
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, self.colors.text);
            let mut text = wide(label);
            DrawTextW(
                dc,
                text.as_mut_ptr(),
                -1,
                &mut rect,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
            EndPaint(h, &ps);
        }
    }

    pub(super) fn security_action(&mut self, h: HWND, hit: SettingsHit) {
        let l = self.ctl.snapshot().language;
        let mut next: Policy = self.policy.clone();
        match hit {
            SettingsHit::LockNow => {
                self.lock_profile(h);
                return;
            }
            SettingsHit::SetShield(on) => next.shield = on,
            SettingsHit::LockMinimized(on) => {
                next.minimize = on;
                if !on && next.minutes == 0 {
                    next.minutes = 5;
                }
            }
            SettingsHit::LockMinutes(m) if matches!(m, -1 | 0 | 1 | 5 | 15 | 60) => {
                next.minutes = m;
                if m == 0 {
                    next.minimize = true;
                }
            }
            SettingsHit::LockMethod(method) => {
                if !self.verified(h) {
                    self.error = l
                        .text(
                            "Verification failed or cancelled.",
                            "Проверка не пройдена или отменена.",
                        )
                        .into();
                    return;
                }
                match method {
                    None => next.disable(),
                    Some(Method::Device) if hello(h) => next.device(),
                    Some(Method::Device) if self.policy.method().is_some() => {
                        self.error = l
                            .text(
                                "Set up Windows Hello in Windows Settings, or use a PIN.",
                                "Настройте Windows Hello в параметрах Windows или выберите PIN.",
                            )
                            .into();
                        return;
                    }
                    Some(choice) => {
                        let pin = choice != Method::Password;
                        let hint = if pin {
                            l.text("New PIN (4–6 digits)", "Новый PIN (4–6 цифр)")
                        } else {
                            l.text(
                                "New passcode (6 or more characters)",
                                "Новый пароль (от 6 символов)",
                            )
                        };
                        let Some(code) = self.ask_code(h, hint) else {
                            return;
                        };
                        if next.set_code(pin, &code).is_err() {
                            self.error = hint.into();
                            return;
                        }
                        let Some(confirm) =
                            self.ask_code(h, l.text("Confirm the new code", "Повторите новый код"))
                        else {
                            return;
                        };
                        if confirm != code {
                            self.error = l
                                .text("Passcodes do not match.", "Пароли не совпадают.")
                                .into();
                            return;
                        }
                    }
                }
            }
            _ => return,
        }
        if next.save(&self.profile).is_err() {
            self.error = l
                .text(
                    "Could not save security settings.",
                    "Не удалось сохранить настройки защиты.",
                )
                .into();
            return;
        }
        self.policy = next;
        self.last_input = Instant::now();
        self.retire_settings_rasters();
    }
}
