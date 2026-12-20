//! Connect actual Win32 pointer/keyboard events to the original Settings page.
use super::*;
use crate::{
    desktop_platform::{
        AutostartState, LaunchMode, NotificationAvailability, NotificationKind, NotificationOutcome,
    },
    settings_model::{self, Section},
    settings_panel::{self, PanelCaps, SettingsHit, SettingsLayout, StorageStats},
    state::{DesktopPreference, SyncInterval},
};
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::{
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::Shell::ShellExecuteW,
};

pub(super) struct SettingsUi {
    pub active: Section,
    pub scroll: i32,
    pub menu: bool,
    pub focus: Option<SettingsHit>,
    pub auto_start: Option<bool>,
}
impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            active: Section::Account,
            scroll: 0,
            menu: true,
            focus: None,
            auto_start: None,
        }
    }
}

impl State {
    pub(super) unsafe fn open_settings(&mut self, h: HWND) {
        self.settings = SettingsUi::default();
        if !self.smoke {
            self.inspect_settings();
        }
        self.dispatch(h, Action::Navigate(Scope::Settings));
    }

    pub(super) fn inspect_settings(&mut self) {
        self.settings.auto_start = match crate::desktop_platform::autostart_status() {
            Ok(AutostartState::Registered(_)) => Some(true),
            Ok(AutostartState::Disabled) => Some(false),
            _ => None,
        };
    }

    pub(super) unsafe fn settings_layout(&self, h: HWND) -> SettingsLayout {
        let l = self.layout(h);
        self.settings_layout_for(l.client, l.dpi, self.settings.active)
    }

    pub(super) fn settings_layout_for(
        &self,
        client: Rect,
        dpi: u32,
        section: Section,
    ) -> SettingsLayout {
        let s = self.ctl.snapshot();
        let live = s.mode.is_telegram() && s.auth == Auth::Ready;
        let tray = self.desktop.tray.is_some() && !self.smoke;
        let notify = tray
            && crate::desktop_platform::notification_status()
                != NotificationAvailability::Unavailable;
        let storage = s.storage_summary;
        let caps = PanelCaps {
            preferences: s.permits("settings"),
            connect: s.mode.is_telegram() && s.auth == Auth::Phone,
            sign_out: live && s.permits("logout"),
            sync_now: live && s.permits("refresh"),
            change_sync: live && s.permits("refresh"),
            sync_interval_ms: live.then_some(s.sync_interval.as_millis() as u32),
            show_backups: s.ready && s.catalog_loaded,
            // Original Windows has the Network section; route changes remain
            // explicitly unavailable until an equivalent verified client exists.
            network: true,
            visit_source: true,
            compact_menu: self.settings.menu,
            channel_id: storage.and_then(|stats| stats.channel_id),
            copy_channel: storage.is_some_and(|stats| stats.channel_id.is_some()),
            storage_stats: storage.map(|stats| StorageStats {
                total_bytes: stats.total_bytes,
                file_count: stats.file_count,
                folder_count: stats.folder_count,
                trashed_count: stats.trashed_count,
            }),
            auto_start: if self.smoke {
                None
            } else {
                self.settings.auto_start
            },
            start_minimized: tray.then_some(s.desktop.start_minimized),
            notifications_enabled: notify.then_some(s.desktop.notifications_enabled),
            notifications_background_only: notify
                .then_some(s.desktop.notifications_background_only),
            notification_test: notify,
        };
        SettingsLayout::new(client, dpi, section, self.settings.scroll, s, caps)
    }

    pub(super) unsafe fn settings_move(&mut self, h: HWND, delta: i32) {
        let layout = self.settings_layout(h);
        self.settings.scroll = self
            .settings
            .scroll
            .saturating_add(delta)
            .clamp(0, layout.max_scroll);
        self.settings.focus = None;
        self.invalidate(h);
    }

    pub(super) unsafe fn settings_key(&mut self, h: HWND, key: u16) -> bool {
        if key == VK_ESCAPE {
            let l = self.settings_layout(h);
            self.settings_action(
                h,
                if l.compact && !self.settings.menu {
                    SettingsHit::ShowSections
                } else {
                    SettingsHit::Back
                },
            );
            return true;
        }
        if key == VK_RETURN || key == 0x20 {
            if let Some(hit) = self.settings.focus {
                self.settings_action(h, hit);
            }
            return true;
        }
        if [VK_TAB, VK_UP, VK_DOWN].contains(&key) {
            let l = self.settings_layout(h);
            let candidates = l.targets();
            if !candidates.is_empty() {
                let reverse = key == VK_UP || (key == VK_TAB && down(VK_SHIFT));
                let i = self
                    .settings
                    .focus
                    .and_then(|hit| candidates.iter().position(|candidate| candidate.hit == hit));
                let next = match (i, reverse) {
                    (Some(i), true) => (i + candidates.len() - 1) % candidates.len(),
                    (Some(i), false) => (i + 1) % candidates.len(),
                    (None, true) => candidates.len() - 1,
                    (None, false) => 0,
                };
                self.settings.focus = Some(candidates[next].hit);
                self.invalidate(h);
            }
            return true;
        }
        false
    }

    pub(super) unsafe fn settings_action(&mut self, h: HWND, hit: SettingsHit) {
        self.error.clear();
        let frame = self.ctl.snapshot();
        let lang = frame.language;
        match hit {
            SettingsHit::Back => self.dispatch(h, Action::Navigate(Scope::Drive)),
            SettingsHit::ShowSections => {
                self.settings.menu = true;
                self.settings.scroll = 0;
                self.settings.focus = None;
            }
            SettingsHit::Navigate(section) => {
                self.settings.active = section;
                self.settings.menu = false;
                self.settings.scroll = 0;
                self.settings.focus = None;
            }
            SettingsHit::SetTheme(theme) if frame.permits("settings") && !frame.busy => {
                self.dispatch(h, Action::SetTheme(theme))
            }
            SettingsHit::SetLanguage(code) if frame.permits("settings") && !frame.busy => {
                if let Some(lang) = Language::ALL.into_iter().find(|lang| lang.as_str() == code) {
                    self.dispatch(h, Action::SetLanguage(lang));
                }
            }
            SettingsHit::SyncNow
                if frame.mode.is_telegram() && frame.permits("refresh") && !frame.busy =>
            {
                self.dispatch(h, Action::Refresh)
            }
            SettingsHit::SetSyncInterval(ms)
                if frame.mode.is_telegram() && frame.auth == Auth::Ready && !frame.busy =>
            {
                if let Some(preset) = SyncInterval::from_millis(u64::from(ms)) {
                    self.dispatch(h, Action::SetSyncInterval(preset));
                }
            }
            SettingsHit::ShowBackups if frame.ready && frame.catalog_loaded => {
                self.dispatch(h, Action::Navigate(Scope::Backups))
            }
            SettingsHit::TelegramSignIn
                if frame.mode.is_telegram() && frame.auth == Auth::Phone =>
            {
                self.auth(h)
            }
            SettingsHit::LogoutConfirm if frame.mode.is_telegram() && frame.permits("logout") => {
                self.act_at(h, Hit::Logout, false, POINT::default())
            }
            SettingsHit::CopyChannelId(id)
                if frame.storage_summary.and_then(|s| s.channel_id) == Some(id) =>
            {
                if copy_text(h, &id.to_string()) {
                    self.error = lang
                        .text("Channel ID copied", "ID канала скопирован")
                        .into();
                } else {
                    self.error = lang
                        .text(
                            "Could not copy the channel ID",
                            "Не удалось скопировать ID канала",
                        )
                        .into();
                }
            }
            SettingsHit::OpenLink(url) => {
                let safe = settings_model::SECTIONS.iter().any(|section| {
                    settings_model::rows(*section)
                        .iter()
                        .any(|row| settings_model::link_for(row.key) == Some(url))
                });
                if safe {
                    let code = ShellExecuteW(
                        h,
                        wide("open").as_ptr(),
                        wide(url).as_ptr(),
                        null(),
                        null(),
                        SW_SHOWNORMAL,
                    ) as isize;
                    if code <= 32 {
                        self.error = lang
                            .text("Could not open the link", "Не удалось открыть ссылку")
                            .into();
                    }
                }
            }
            SettingsHit::SetAutostart(enabled)
                if self.settings.auto_start.is_some() && !self.smoke && !frame.busy =>
            {
                let mode = if frame.mode.is_telegram() {
                    LaunchMode::TelegramReadOnly
                } else {
                    LaunchMode::Offline
                };
                if crate::desktop_platform::set_autostart_for(enabled, mode).is_err() {
                    self.error = lang
                        .text(
                            "Windows did not change launch at login",
                            "Windows не изменила автозапуск",
                        )
                        .into();
                }
                self.inspect_settings();
            }
            SettingsHit::SetStartMinimized(value)
                if self.desktop.tray.is_some() && !self.smoke && !frame.busy =>
            {
                self.dispatch(
                    h,
                    Action::SetDesktopPreference(DesktopPreference::StartMinimized, value),
                )
            }
            SettingsHit::SetNotificationsEnabled(value)
                if self.desktop.tray.is_some() && !self.smoke && !frame.busy =>
            {
                self.dispatch(
                    h,
                    Action::SetDesktopPreference(DesktopPreference::NotificationsEnabled, value),
                )
            }
            SettingsHit::SetNotificationsBackgroundOnly(value)
                if self.desktop.tray.is_some()
                    && frame.desktop.notifications_enabled
                    && !self.smoke
                    && !frame.busy =>
            {
                self.dispatch(
                    h,
                    Action::SetDesktopPreference(
                        DesktopPreference::NotificationsBackgroundOnly,
                        value,
                    ),
                )
            }
            SettingsHit::TestNotification if !self.smoke => {
                if let Some(tray) = &self.desktop.tray {
                    let result = tray.notify(
                        "RE-TeleDrive",
                        lang.text("Notifications are working", "Уведомления работают"),
                        NotificationKind::Information,
                    );
                    self.error = match result {
                        Ok(NotificationOutcome::Submitted) => lang.text(
                            "Test request sent to Windows",
                            "Тестовое уведомление передано Windows",
                        ),
                        Ok(NotificationOutcome::Suppressed) => lang.text(
                            "Windows is suppressing notifications",
                            "Windows сейчас скрывает уведомления",
                        ),
                        _ => lang.text(
                            "Windows notifications are unavailable",
                            "Уведомления Windows недоступны",
                        ),
                    }
                    .into();
                }
            }
            _ => {}
        }
        self.invalidate(h);
    }

    pub(super) unsafe fn paint_settings(&self, h: HWND, dc: HDC) {
        let l = self.settings_layout(h);
        let s = self.ctl.snapshot();
        settings_panel::draw(dc, &l, s, self.colors, self.settings.focus);
        if !self.error.is_empty() {
            let client = self.layout(h).client;
            let w = paint::px(l.dpi, 406).min(client.w - 20).max(1);
            let h = paint::px(l.dpi, 42);
            let r = Rect::new(client.w - w - 12, client.h - h - 12, w, h);
            let brush = CreateSolidBrush(self.colors.secondary);
            if !brush.is_null() {
                FillRect(dc, &r.win(), brush);
                DeleteObject(brush);
            }
            let text = wide(&self.error);
            let mut rc = r.inset(8, 4).win();
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, self.colors.text);
            DrawTextW(
                dc,
                text.as_ptr(),
                (text.len() - 1) as i32,
                &mut rc,
                DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
            );
        }
    }
}

unsafe fn copy_text(h: HWND, value: &str) -> bool {
    const CF_UNICODETEXT: u32 = 13;
    let chars = wide(value);
    let size = chars.len() * std::mem::size_of::<u16>();
    if OpenClipboard(h) == 0 {
        return false;
    }
    let mut success = false;
    let allocation = GlobalAlloc(GMEM_MOVEABLE, size);
    if !allocation.is_null() {
        let data = GlobalLock(allocation);
        if !data.is_null() {
            std::ptr::copy_nonoverlapping(chars.as_ptr().cast::<u8>(), data.cast::<u8>(), size);
            GlobalUnlock(allocation);
            success =
                EmptyClipboard() != 0 && !SetClipboardData(CF_UNICODETEXT, allocation).is_null();
        }
        if !success {
            GlobalFree(allocation);
        }
    }
    CloseClipboard();
    success
}
