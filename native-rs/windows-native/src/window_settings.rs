//! Connect actual Win32 pointer/keyboard events to the original Settings page.
use super::*;
use crate::{
    settings_panel::{
        BackupCompletedRun, BackupCompletion, BackupPanelStatus, BackupSourceStatus,
        ProxyPanelStatus, ProxyRouteStatus,
    },
    state::{BackupRequest, ProxyChange, ProxyFeedback},
};
use re_teledrive_native::backup_engine::{BackupStatus, Schedule};
use re_teledrive_native::proxy_config::ProxyRoute;
use std::{
    cell::RefCell,
    os::windows::ffi::OsStrExt,
    path::{Component, Path, Prefix},
};
use windows_sys::Win32::{
    Storage::FileSystem::GetDriveTypeW,
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
    UI::Shell::{
        BIF_NEWDIALOGSTYLE, BIF_NONEWFOLDERBUTTON, BIF_NOTRANSLATETARGETS, BIF_RETURNONLYFSDIRS,
        BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW,
    },
};

use crate::{
    desktop_platform::{AutostartState, LaunchMode, NotificationKind, NotificationOutcome},
    settings_model::{self, Section},
    settings_panel::{
        PanelCaps, PanelFeedback, ScrollWarmStep, SettingsHit, SettingsLayout,
        SettingsMotionRegion, SettingsPainter, SettingsRasterCache, StorageStats,
    },
    state::{DesktopPreference, SyncInterval},
    widget_motion::{PanelContour, composite_settings_body},
};
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::{
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::Shell::ShellExecuteW,
};

// UI-owner-only, low-priority one-shot wake, inactive in hidden windows.
pub(super) const SETTINGS_SCROLL_WARM_TIMER: usize = 3;
const WARM_QUIET: Duration = Duration::from_millis(140);
const WARM_NEXT: Duration = Duration::from_millis(32);

#[derive(Clone, Copy, PartialEq, Eq)]
struct WarmKey {
    geometry: u64,
    revision: u64,
    monitor: usize,
    section: Section,
    menu: bool,
}

#[derive(Default)]
struct ScrollWarm {
    revision: u64,
    due: Option<Instant>,
    last_input: Option<Instant>,
    completed: Option<(WarmKey, bool)>,
    steps: u64,
    max_step_us: u64,
    used_on_motion: Cell<u64>,
}

pub(super) struct SettingsUi {
    pub active: Section,
    pub scroll: i32,
    pub menu: bool,
    pub focus: Option<SettingsHit>,
    pub auto_start: Option<bool>,
    last_backup_notice: Option<&'static str>,
    raster_cache: RefCell<SettingsRasterCache>,
    scroll_warm: ScrollWarm,
}
impl Default for SettingsUi {
    fn default() -> Self {
        Self {
            active: Section::Account,
            scroll: 0,
            menu: true,
            focus: None,
            auto_start: None,
            last_backup_notice: None,
            raster_cache: RefCell::default(),
            scroll_warm: ScrollWarm::default(),
        }
    }
}

fn proxy_route_display(route: &ProxyRoute) -> ProxyRouteStatus {
    match route {
        ProxyRoute::Environment => ProxyRouteStatus::Environment,
        ProxyRoute::Direct => ProxyRouteStatus::Direct,
        ProxyRoute::Custom(endpoint) => ProxyRouteStatus::Custom {
            protocol: endpoint.kind().label(),
            host: endpoint.host().to_owned(),
            port: endpoint.port(),
        },
    }
}

fn proxy_feedback(lang: Language, feedback: ProxyFeedback) -> &'static str {
    match feedback {
        ProxyFeedback::Unreadable => lang.text(
            "The stored route could not be read safely. It was not changed or bypassed.",
            "Не удалось безопасно прочитать сохранённый маршрут. Он не изменён и не обойдён.",
        ),
        ProxyFeedback::NoConnection => lang.text(
            "Telegram could not start. Check the selected route and your local Telegram application setup.",
            "Не удалось подключиться к Telegram. Проверьте маршрут и локальную настройку Telegram API.",
        ),
        ProxyFeedback::BadRoute => lang.text(
            "The route cannot be changed in this profile.",
            "В этом профиле нельзя изменить маршрут.",
        ),
        ProxyFeedback::ProbeFailed => lang.text(
            "The proxy test failed. The saved route is unchanged.",
            "Проверка прокси не пройдена. Сохранённый маршрут не изменён.",
        ),
        ProxyFeedback::SaveFailed => lang.text(
            "The new route was not saved. The existing setting was not reset.",
            "Не удалось сохранить новый маршрут. Существующая настройка не сброшена.",
        ),
        ProxyFeedback::SavedForRestart => lang.text(
            "Saved. Close and reopen this Telegram profile to use the new route.",
            "Сохранено. Закройте и снова откройте этот профиль Telegram, чтобы применить маршрут.",
        ),
    }
}

impl State {
    pub(super) unsafe fn open_settings(&mut self, h: HWND) {
        self.settings = SettingsUi::default();
        if self.ctl.snapshot().can_open_login_network_settings() {
            self.settings.active = Section::Network;
            self.settings.menu = false;
        }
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

    /// Release only the disposable Settings drawing layers. Window hide
    /// and display-change events may be followed by no further paint.
    pub(super) fn retire_settings_rasters(&mut self) {
        self.settings.raster_cache.get_mut().clear();
        self.settings_scroll_warm_dirty();
    }

    pub(super) fn settings_scroll_warm_dirty(&mut self) {
        self.settings.scroll_warm.revision = self.settings.scroll_warm.revision.wrapping_add(1);
        self.settings.scroll_warm.completed = None;
    }

    // This cheap stamp avoids redundant wake-ups. The raster checks all
    // drawing inputs when building and consuming, not just this stamp.
    unsafe fn settings_warm_key(&self, h: HWND) -> WarmKey {
        WarmKey {
            geometry: self.geometry_seq,
            revision: self.settings.scroll_warm.revision,
            monitor: MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) as usize,
            section: self.settings.active,
            menu: self.settings.menu,
        }
    }

    unsafe fn can_schedule_scroll_warm(&self, h: HWND) -> bool {
        self.scroll_caches_enabled
            && (!self.smoke || (self.smoke_settings_scroll_only && !self.smoke_settings_cold))
            && !self.closing
            && self.ctl.snapshot().scope == Scope::Settings
            && IsWindowVisible(h) != 0
            && IsWindowEnabled(h) != 0
            && IsIconic(h) == 0
    }

    unsafe fn settings_warm_arm(&mut self, h: HWND, at: Instant) {
        if self.settings.scroll_warm.due.is_some_and(|due| due <= at) {
            return;
        }
        let delay = at.saturating_duration_since(Instant::now());
        let ms = delay.as_micros().div_ceil(1000).clamp(10, 1000) as u32;
        self.settings.scroll_warm.due =
            (SetTimer(h, SETTINGS_SCROLL_WARM_TIMER, ms, None) != 0).then_some(at);
    }

    pub(super) unsafe fn settings_warm_disarm(&mut self, h: HWND) {
        KillTimer(h, SETTINGS_SCROLL_WARM_TIMER);
        self.settings.scroll_warm.due = None;
    }

    pub(super) fn settings_warm_input(&mut self) {
        if self.ctl.snapshot().scope == Scope::Settings {
            self.settings.scroll_warm.last_input = Some(Instant::now());
        }
    }

    pub(super) unsafe fn settings_warm_after_paint(&mut self, h: HWND) {
        if self.can_schedule_scroll_warm(h)
            && self.settings_geometry_has_overflow()
            && !self.settings_scroll_pending()
            && self.settings.scroll_warm.due.is_none()
            && self
                .settings
                .scroll_warm
                .completed
                .is_none_or(|(key, _)| key != self.settings_warm_key(h))
        {
            self.settings_warm_arm(h, Instant::now() + WARM_QUIET);
        }
    }

    pub(super) unsafe fn settings_warm_idle(&mut self, h: HWND) {
        // WndProc consumed this low-priority timer before borrowing State.
        let Some(due) = self.settings.scroll_warm.due.take() else {
            return;
        };
        if !self.can_schedule_scroll_warm(h) || !self.settings_geometry_has_overflow() {
            return;
        }
        let now = Instant::now();
        let key = self.settings_warm_key(h);
        if self
            .settings
            .scroll_warm
            .completed
            .is_some_and(|(old, _)| old == key)
        {
            return;
        }
        if self.settings_scroll_pending()
            || self.settings_body_frame().is_some()
            || !GetCapture().is_null()
            || (self.smoke_settings_scroll_only && self.smoke_settings_scroll_perf.measuring())
        {
            // The next real stationary paint can re-arm after the activity.
            return;
        }
        let earliest = due.max(
            self.settings
                .scroll_warm
                .last_input
                .map_or(due, |at| at + WARM_QUIET),
        );
        if now < earliest {
            self.settings_warm_arm(h, earliest);
            return;
        }
        if GetUpdateRect(h, null_mut(), 0) != 0 {
            self.settings_warm_arm(h, now + WARM_NEXT);
            return;
        }
        let started = Instant::now();
        let dc = GetDC(h);
        let result = if dc.is_null() {
            ScrollWarmStep::Unavailable
        } else {
            let layout = self.settings_layout(h);
            let painter = SettingsPainter::new(&layout, self.colors, self.settings.focus);
            let result =
                self.settings
                    .raster_cache
                    .get_mut()
                    .prime_scroll_step(dc, &painter, key.monitor);
            ReleaseDC(h, dc);
            result
        };
        let progress = &mut self.settings.scroll_warm;
        progress.steps = progress.steps.saturating_add(1);
        progress.max_step_us = progress
            .max_step_us
            .max(u64::try_from(started.elapsed().as_micros()).unwrap_or(u64::MAX));
        match result {
            ScrollWarmStep::More => self.settings_warm_arm(h, Instant::now() + WARM_NEXT),
            ScrollWarmStep::Ready => progress.completed = Some((key, true)),
            ScrollWarmStep::Unavailable => progress.completed = Some((key, false)),
        }
    }

    pub(super) fn settings_scroll_cache_ready(&self) -> bool {
        self.settings
            .scroll_warm
            .completed
            .is_some_and(|(key, ready)| {
                ready
                    && key.geometry == self.geometry_seq
                    && key.section == self.settings.active
                    && key.menu == self.settings.menu
            })
    }

    pub(super) fn settings_scroll_warm_steps(&self) -> u64 {
        self.settings.scroll_warm.steps
    }

    pub(super) fn settings_scroll_warm_max_step_us(&self) -> u64 {
        self.settings.scroll_warm.max_step_us
    }

    pub(super) fn settings_scroll_cached_paints(&self) -> u64 {
        self.settings.scroll_warm.used_on_motion.get()
    }

    /// Do not keep newly failed work invisible above a scrolled panel. A
    /// persistent, already-shown Backup error never resets the user's scroll.
    pub(super) fn reveal_new_backup_feedback(&mut self) {
        let (scope, error) = {
            let snap = self.ctl.snapshot();
            (snap.scope, snap.backup.error)
        };
        if scope != Scope::Settings {
            // The accepted route may leave Settings in the middle of an entrance.
            self.retire_settings_rasters();
        } else {
            self.settings_scroll_warm_dirty();
        }
        let newly_visible = scope == Scope::Settings
            && self.settings.active == Section::Backup
            && error.is_some()
            && self.settings.last_backup_notice != error;
        self.settings.last_backup_notice = error;
        if newly_visible && self.settings.scroll > 0 {
            self.reset_settings_scroll();
        }
    }

    pub(super) unsafe fn settings_layout(&self, h: HWND) -> SettingsLayout {
        // Settings needs only HWND geometry. A Drive Layout also lays out
        // rows, thumbnails, filters and the live Search editor.
        let mut client = RECT::default();
        GetClientRect(h, &mut client);
        self.settings_layout_for(
            Rect::from_win(client),
            effective_dpi(h, self.depth),
            self.settings.active,
        )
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
        let notification_status = (section == Section::General && !self.smoke)
            .then(crate::desktop_platform::notification_status);
        let storage = s.storage_summary;
        let caps = PanelCaps {
            lock_method: self.policy.method(),
            lock_minutes: self.policy.minutes,
            lock_minimized: self.policy.minimize,
            shield: self.policy.shield,
            preferences: s.permits("settings"),
            connect: s.mode.is_telegram() && s.auth == Auth::Phone,
            open_telegram: self.mode_navigation && !s.mode.is_telegram() && s.ready && !s.busy,
            sign_out: live && s.permits("logout"),
            sync_now: live && s.permits("refresh"),
            change_sync: live && s.permits("refresh"),
            sync_interval_ms: live.then_some(s.sync_interval.as_millis() as u32),
            show_backups: s.ready && s.catalog_loaded,
            // Proxy capabilities are distinct from authenticated catalog capabilities.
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
            notifications_enabled: tray.then_some(s.desktop.notifications_enabled),
            notifications_background_only: tray.then_some(s.desktop.notifications_background_only),
            notification_status,
        };
        let synthetic_backup = self.smoke_settings_scroll_only && section == Section::Backup;
        let backup = s
            .backup
            .view
            .as_ref()
            .filter(|_| section == Section::Backup)
            .map(|view| {
                let last = view.last_run.as_ref().map(|last| BackupCompletedRun {
                    status: match last.status {
                        BackupStatus::Success => BackupCompletion::Success,
                        BackupStatus::Partial => BackupCompletion::Partial,
                        BackupStatus::Failed => BackupCompletion::Failed,
                        BackupStatus::Cancelled => BackupCompletion::Cancelled,
                    },
                    copied: last.copied,
                    skipped: last.skipped,
                    failed: last.failed,
                    missing_roots: last.missing_roots,
                    completed_unix_ms: last.completed_unix_ms,
                    warning: last.warning.clone(),
                });
                BackupPanelStatus {
                    on_change: view.schedule == Schedule::OnChange,
                    exclusions: view.exclusions.clone(),
                    sources: view
                        .sources
                        .iter()
                        .map(|item| BackupSourceStatus {
                            id: item.id,
                            path: item.path.clone(),
                        })
                        .collect(),
                    schedule_minutes: view.schedule.hours() * 60,
                    output: view.output.clone(),
                    output_exists: view.output_ready,
                    last_run: last,
                    next_due_unix_ms: view.next_due_unix_ms,
                    running: s.backup.running,
                    cancelling: s.backup.cancelling,
                    can_edit: s.ready && !s.backup.running,
                    can_run: s.ready && !s.backup.running && !view.sources.is_empty(),
                    can_cancel: s.backup.running && !s.backup.cancelling,
                    can_open_folder: view.output_ready,
                }
            });
        let backup = if synthetic_backup {
            Some(super::settings_scroll_perf_smoke::synthetic_backup_panel())
        } else {
            backup
        };
        let proxy = (section == Section::Network).then(|| ProxyPanelStatus {
            active: s.proxy.running.as_ref().map(proxy_route_display),
            saved: s.proxy.saved.as_ref().map(proxy_route_display),
            can_edit: s.proxy.editable && !self.smoke,
            failed_test: s.proxy.feedback == Some(ProxyFeedback::ProbeFailed),
            busy: s.busy,
            feedback: s.proxy.feedback.map(|v| {
                let message = proxy_feedback(s.language, v);
                match (v, s.proxy.latency) {
                    (ProxyFeedback::SavedForRestart, Some(duration)) => format!(
                        "{}: {} {}. {message}",
                        s.language.text("Proxy test", "Проверка прокси"),
                        duration.as_millis(),
                        s.language.text("ms", "мс")
                    ),
                    _ => message.into(),
                }
            }),
        });
        SettingsLayout::new_with_feedback(
            client,
            dpi,
            section,
            self.settings.scroll,
            s,
            caps,
            backup.as_ref(),
            proxy.as_ref(),
            PanelFeedback {
                host: &self.error,
                backup_error: if synthetic_backup {
                    None
                } else {
                    s.backup.error
                },
            },
        )
    }

    pub(super) unsafe fn settings_key(&mut self, h: HWND, key: u16) -> bool {
        if key == VK_ESCAPE {
            if self.settings.active == Section::Storage
                && self.ctl.snapshot().recovery.is_some()
                && !self.ctl.snapshot().busy
            {
                self.settings_action(h, SettingsHit::CancelRecovery);
                return true;
            }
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
        if [VK_NEXT, VK_PRIOR, VK_HOME, VK_END].contains(&key) {
            let step = match key {
                VK_NEXT => self.settings_layout(h).viewport.h,
                VK_PRIOR => -self.settings_layout(h).viewport.h,
                VK_HOME => i32::MIN,
                _ => i32::MAX,
            };
            self.scroll_delta(h, step);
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

    fn choose_account(&mut self, h: HWND) {
        let lang = self.ctl.snapshot().language;
        let Some(root) = std::env::var_os("LOCALAPPDATA") else {
            return;
        };
        let base = PathBuf::from(root)
            .join("RE-TeleDrive Native")
            .join("Telegram");
        let mut profiles = Vec::new();
        let mut free = None;
        for n in 1..=20 {
            let path = base.join(if n == 1 {
                "default".to_owned()
            } else {
                format!("account-{n}")
            });
            if path.is_dir() {
                profiles.push((n, path));
            } else if free.is_none() && !path.exists() {
                free = Some((n, path));
            }
        }
        let saved = profiles.len();
        profiles.extend(free);
        let edit_label = self.ctl.snapshot().mode.is_telegram() && self.policy.method().is_none();
        let current_label = edit_label
            .then(|| crate::profile_label::visible(&self.profile))
            .flatten();
        // SAFETY: menu and its copied UTF-16 labels live through the synchronous
        // selection. The owner is the current UI thread's top-level window.
        let selected = unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            for (index, (n, path)) in profiles.iter().enumerate() {
                let title = if index == saved {
                    lang.text("Add account", "Добавить аккаунт").to_owned()
                } else if let Some(name) = crate::profile_label::visible(path) {
                    format!(
                        "{} {n} — {}",
                        lang.text("Telegram profile", "Профиль Telegram"),
                        name.replace('&', "&&")
                    )
                } else {
                    format!("{} {n}", lang.text("Telegram profile", "Профиль Telegram"))
                };
                let flags = if path == &self.profile {
                    MF_CHECKED | MF_GRAYED
                } else {
                    MF_STRING
                };
                AppendMenuW(menu, flags, index + 1, wide(&title).as_ptr());
            }
            if edit_label {
                let title = lang.text(
                    "Rename this local profile…",
                    "Переименовать текущий профиль…",
                );
                AppendMenuW(menu, MF_STRING, profiles.len() + 1, wide(title).as_ptr());
                if current_label.is_some() {
                    let clear = lang.text(
                        "Clear this profile label",
                        "Убрать подпись текущего профиля",
                    );
                    AppendMenuW(menu, MF_STRING, profiles.len() + 2, wide(clear).as_ptr());
                }
            }
            let mut rect = RECT::default();
            GetWindowRect(h, &mut rect);
            let choice = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY,
                (rect.left + rect.right) / 2,
                (rect.top + rect.bottom) / 2,
                0,
                h,
                null(),
            );
            DestroyMenu(menu);
            usize::try_from(choice).ok().and_then(|i| i.checked_sub(1))
        };
        if current_label.is_some() && selected == Some(profiles.len() + 1) {
            if crate::profile_label::save(&self.profile, "").is_err() {
                self.error = lang
                    .text("Could not clear the label.", "Не удалось убрать подпись.")
                    .into();
            }
            return;
        }
        if edit_label && selected == Some(profiles.len()) {
            // SAFETY: the menu is closed and this UI thread owns the modal's parent.
            let Some(name) = (unsafe {
                input_dialog(
                    h,
                    self.depth,
                    lang.text("Local profile label", "Подпись профиля на этом ПК"),
                    lang.text(
                        "Local name only, up to 40 characters.",
                        "Только на этом ПК, до 40 символов.",
                    ),
                    current_label.as_deref().unwrap_or_default(),
                    false,
                )
            }) else {
                return;
            };
            if crate::profile_label::save(&self.profile, &name).is_err() {
                self.error = lang
                    .text(
                        "Could not save the label. Check the text and folder access.",
                        "Не удалось сохранить подпись. Проверьте текст и доступ к папке.",
                    )
                    .into();
            }
            return;
        }
        let Some((_, path)) = selected.and_then(|i| profiles.get(i)) else {
            return;
        };
        if path == &self.profile {
            return;
        }
        let opened = std::env::current_exe().and_then(|exe| {
            std::process::Command::new(exe)
                .args(["--telegram", "--profile"])
                .arg(path)
                .env_remove("RE_TELEDRIVE_LOGIN_STARTUP_FIXTURE")
                .env_remove("RE_TELEDRIVE_LOGIN_STARTUP_REPORT")
                .spawn()
        });
        if opened.is_err() {
            self.error = lang
                .text(
                    "Could not open the selected profile.",
                    "Не удалось открыть выбранный профиль.",
                )
                .into();
        }
    }

    pub(super) unsafe fn settings_action(&mut self, h: HWND, hit: SettingsHit) {
        self.settings_scroll_warm_dirty();
        self.error.clear();
        let frame = self.ctl.snapshot();
        let lang = frame.language;
        match hit {
            SettingsHit::ScanRecovery if !frame.busy && frame.capabilities.restore => {
                self.reset_settings_scroll();
                self.dispatch(h, Action::ScanRecovery);
            }
            SettingsHit::SelectRecovery(i) if !frame.busy => {
                self.dispatch(h, Action::SelectRecovery(i))
            }
            SettingsHit::SelectRecoveryGroup(i) if !frame.busy => {
                self.dispatch(h, Action::SelectRecoveryGroup(i))
            }
            SettingsHit::SelectAllRecovery if !frame.busy => {
                self.dispatch(h, Action::SelectAllRecovery)
            }
            SettingsHit::ToggleRecoveryTrash if !frame.busy => {
                self.reset_settings_scroll();
                self.dispatch(h, Action::ToggleRecoveryTrash);
            }
            SettingsHit::CancelRecovery if !frame.busy => {
                self.reset_settings_scroll();
                self.dispatch(h, Action::CancelRecovery);
            }
            SettingsHit::PageRecovery(i) if !frame.busy => {
                self.reset_settings_scroll();
                self.dispatch(h, Action::PageRecovery(i));
            }
            SettingsHit::RestoreMissing if !frame.busy && frame.capabilities.restore => {
                let Some(shown) = frame
                    .recovery
                    .as_ref()
                    .filter(|r| !r.selected.is_empty())
                    .cloned()
                else {
                    return;
                };
                let text = format!("{}: {} · {}\n\n{}", lang.text("Selected", "Выбрано"),
                    shown.selected.len(), crate::settings_panel::format_usage(shown.selected_bytes(), lang),
                    lang.text("Add selected files to the drive? Older snapshots may include intentionally deleted files. Existing files are kept.","Добавить выбранные файлы на диск? В старых копиях могут быть намеренно удалённые файлы. Текущие файлы сохранятся."));
                // SAFETY: the synchronous dialog borrows the live owner and terminated strings.
                if unsafe {
                    MessageBoxW(
                        h,
                        wide(&text).as_ptr(),
                        wide(lang.text("Restore files", "Восстановление файлов")).as_ptr(),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                } == IDYES
                {
                    self.dispatch(h, Action::RestoreMissing(shown));
                }
            }
            SettingsHit::ListChannels
                if frame.mode.is_telegram()
                    && frame.permits("refresh")
                    && !frame.busy
                    && !self.smoke =>
            {
                self.reset_settings_scroll();
                self.dispatch(h, Action::ListChannels);
            }
            SettingsHit::PageChannels(start) if !frame.busy => {
                self.reset_settings_scroll();
                self.dispatch(h, Action::PageChannels(start));
            }
            SettingsHit::ChooseChannel(id)
                if frame.mode.is_telegram()
                    && frame.permits("refresh")
                    && !frame.busy
                    && !frame.backup.running
                    && !self.smoke =>
            {
                let Some((_, title)) = frame
                    .channel_choices
                    .as_deref()
                    .and_then(|items| items.iter().find(|(key, _)| *key == id))
                else {
                    return;
                };
                let prompt = format!(
                    "{}\n\n{id}\n{title}",
                    lang.text(
                        "Switch to this private channel? Existing files will not be moved.",
                        "Переключиться на этот закрытый канал? Файлы не будут перенесены."
                    )
                );
                // SAFETY: the owner is live and both UTF-16 buffers span the synchronous call.
                if unsafe {
                    MessageBoxW(
                        h,
                        wide(&prompt).as_ptr(),
                        wide(lang.text("Storage channel", "Канал хранения")).as_ptr(),
                        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                    )
                } == IDYES
                {
                    self.dispatch(h, Action::SwitchChannel(id.to_string()));
                    self.reset_settings_scroll();
                }
            }
            SettingsHit::SwitchChannel
                if frame.mode.is_telegram()
                    && frame.permits("refresh")
                    && !frame.busy
                    && !frame.backup.running
                    && !self.smoke =>
            {
                if let Some(target) = input_dialog(
                    h,
                    self.depth,
                    lang.text("Switch storage channel", "Сменить канал хранения"),
                    lang.text(
                        "Your private channel ID or t.me/c/ link",
                        "ID вашего закрытого канала или ссылка t.me/c/",
                    ),
                    "",
                    false,
                ) {
                    self.dispatch(h, Action::SwitchChannel(target));
                    self.reset_settings_scroll();
                }
            }
            SettingsHit::SwitchAccount if !frame.busy && !frame.backup.running && !self.smoke => {
                self.choose_account(h);
            }
            SettingsHit::LockMethod(_)
            | SettingsHit::LockNow
            | SettingsHit::LockMinutes(_)
            | SettingsHit::LockMinimized(_)
            | SettingsHit::SetShield(_)
                if frame.ready && !frame.busy && self.settings.active == Section::Security =>
            {
                self.security_action(h, hit)
            }
            SettingsHit::OpenTelegram
                if self.settings.active == Section::Account
                    && self.mode_navigation
                    && !frame.mode.is_telegram()
                    && frame.ready
                    && frame.auth == Auth::Ready
                    && frame.catalog_loaded
                    && !frame.busy =>
            {
                if !self.launch_profile_mode(h, true) {
                    self.error = lang
                        .text(
                            "Couldn't open the Telegram sign-in window.",
                            "Не удалось открыть окно входа в Telegram.",
                        )
                        .into();
                }
            }
            SettingsHit::Back => self.dispatch(h, Action::Navigate(Scope::Drive)),
            SettingsHit::ShowSections => {
                self.settings.menu = true;
                self.settings.focus = None;
            }
            SettingsHit::EditProxy
                if frame.mode.is_telegram()
                    && frame.proxy.editable
                    && !frame.busy
                    && !self.smoke =>
            {
                let suggestion = match &frame.proxy.saved {
                    Some(ProxyRoute::Custom(endpoint)) => Some(endpoint.clone()),
                    _ => None,
                };
                let dpi = self.layout(h).dpi;
                if let Some(endpoint) =
                    super::proxy_dialog::prompt(h, lang, suggestion.as_ref(), dpi, self.colors)
                {
                    self.dispatch(h, Action::SetProxy(ProxyChange::TestAndSave(endpoint)));
                }
            }
            SettingsHit::SaveFailedProxy
                if frame.mode.is_telegram()
                    && frame.proxy.editable
                    && !frame.busy
                    && !self.smoke
                    && frame.proxy.feedback == Some(ProxyFeedback::ProbeFailed) =>
            {
                let warning=lang.text("The last proxy test failed. Save those settings anyway? Telegram may not connect until you change the route.","Последняя проверка прокси не прошла. Всё равно сохранить эти настройки? Для входа в Telegram может потребоваться сменить маршрут.");
                if MessageBoxW(
                    h,
                    wide(warning).as_ptr(),
                    wide(lang.text("Network & Proxy", "Сеть и прокси")).as_ptr(),
                    MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                ) == IDYES
                {
                    self.dispatch(h, Action::SetProxy(ProxyChange::SaveFailedCandidate));
                }
            }
            SettingsHit::UseDirectProxy
                if frame.mode.is_telegram()
                    && frame.proxy.editable
                    && !frame.busy
                    && !self.smoke =>
            {
                let text = lang.text(
                    "After you close and reopen this Telegram profile, it will connect without a proxy. Use direct connection?",
                    "После закрытия и повторного запуска этот профиль Telegram будет подключаться без прокси. Использовать прямое подключение?",
                );
                if MessageBoxW(
                    h,
                    wide(text).as_ptr(),
                    wide(lang.text("Network & Proxy", "Сеть и прокси")).as_ptr(),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                ) == IDYES
                {
                    self.dispatch(h, Action::SetProxy(ProxyChange::Direct));
                }
            }
            SettingsHit::Navigate(section) => {
                let reveal_compact = self.settings.menu && self.settings_layout(h).compact;
                let changed = self.settings.active != section || reveal_compact;
                if let Some(diagnostics) = self.frame_diagnostics.as_mut() {
                    diagnostics.accepted_tab(
                        super::frame_diagnostics::Route::Settings(self.settings.active),
                        super::frame_diagnostics::Route::Settings(section),
                        super::diagnostic_window_kind(h),
                        Instant::now(),
                    );
                }
                self.settings.active = section;
                self.settings.menu = false;
                if changed {
                    self.settings.focus = None;
                    SetTimer(h, PULSE, 75, None);
                }
            }
            SettingsHit::SetTheme(theme) if frame.permits("settings") && !frame.busy => {
                self.dispatch(h, Action::SetTheme(theme))
            }
            SettingsHit::SetLanguage(code) if frame.permits("settings") && !frame.busy => {
                if let Some(lang) = Language::ALL.into_iter().find(|lang| lang.as_str() == code) {
                    self.dispatch(h, Action::SetLanguage(lang));
                }
            }
            SettingsHit::RecalculateStorage
                if self.settings.active == Section::Storage
                    && frame.mode.is_telegram()
                    && frame.permits("refresh")
                    && !frame.busy
                    && !frame.backup.running =>
            {
                self.reset_settings_scroll();
                self.dispatch(h, Action::RecalculateStorage)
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
            SettingsHit::CheckUpdates
                if !self.smoke && !frame.busy && self.settings.active == Section::About =>
            {
                self.reset_settings_scroll();
                self.dispatch(h, Action::CheckUpdates);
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
            SettingsHit::BackupMirror(channel)
                if !frame.backup.running && !frame.busy && !self.smoke =>
            {
                if let Some(id) = channel {
                    if !frame.capabilities.restore
                        || frame.storage_summary.and_then(|s| s.channel_id) != Some(id)
                    {
                        return;
                    }
                    let text=format!("{} {id}?",lang.text("Upload the selected folders on manual and scheduled runs to private Telegram channel","При ручном запуске и по расписанию отправлять выбранные папки в закрытый канал Telegram"));
                    // SAFETY: synchronous dialog uses the live owner and terminated UTF-16 buffers.
                    if unsafe {
                        MessageBoxW(
                            h,
                            wide(&text).as_ptr(),
                            wide("Telegram").as_ptr(),
                            MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                        )
                    } != IDYES
                    {
                        return;
                    }
                }
                self.dispatch(h, Action::Backup(BackupRequest::Mirror(channel)));
            }
            SettingsHit::BackupCleanup(on)
                if !frame.backup.running && !frame.busy && !self.smoke =>
            {
                let text=lang.text("Delete originals from all selected folders after each verified Telegram backup, including automatic runs? Local snapshots will remain. This bypasses the Recycle Bin.","Удалять оригиналы из всех выбранных папок после проверки копии в Telegram, в том числе по расписанию? Локальные копии останутся. Удаление без корзины.");
                // SAFETY: synchronous dialog borrows a live owner and terminated UTF-16 buffers.
                if !on
                    || unsafe {
                        MessageBoxW(
                            h,
                            wide(text).as_ptr(),
                            wide(lang.text("Delete originals", "Удаление оригиналов")).as_ptr(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
                        )
                    } == IDYES
                {
                    self.dispatch(h, Action::Backup(BackupRequest::Cleanup(on)));
                }
            }
            SettingsHit::BackupOnChange if frame.backup.view.is_some() && !frame.backup.running => {
                self.dispatch(
                    h,
                    Action::Backup(BackupRequest::SetSchedule(Schedule::OnChange)),
                );
            }
            SettingsHit::BackupRepair if frame.backup.view.is_some() && !frame.backup.running => {
                self.dispatch(h, Action::Backup(BackupRequest::Repair));
            }
            SettingsHit::BackupRemoveExclusion(i) if !frame.busy && !frame.backup.running => {
                if let Some(view) = frame.backup.view.as_ref()
                    && i < view.exclusions.len()
                {
                    let mut patterns = view.exclusions.clone();
                    patterns.remove(i);
                    self.dispatch(h, Action::Backup(BackupRequest::Exclusions(patterns)));
                }
            }
            SettingsHit::BackupExclusions if !frame.busy && !frame.backup.running => {
                if let Some(view) = frame.backup.view.as_ref()
                    && view.exclusions.len() < 20
                    && let Some(rule) = input_dialog(
                        h,
                        self.depth,
                        lang.text("Backup exclusions", "Исключения"),
                        lang.text(
                            "One pattern, e.g. *.tmp or logs/**",
                            "Один шаблон, например *.tmp или logs/**",
                        ),
                        "",
                        false,
                    )
                {
                    let rule = rule.trim();
                    if view.exclusions.iter().any(|existing| existing == rule) {
                        self.error = lang
                            .text("Pattern already added.", "Шаблон уже добавлен.")
                            .into();
                        return;
                    }
                    let mut patterns = view.exclusions.clone();
                    patterns.push(rule.to_owned());
                    self.dispatch(h, Action::Backup(BackupRequest::Exclusions(patterns)));
                }
            }
            SettingsHit::BackupEnterPath
                if frame.ready
                    && !frame.busy
                    && frame.backup.view.is_some()
                    && !frame.backup.running =>
            {
                // Allow one extra unit so an oversized paste never becomes a valid prefix.
                // SAFETY: this UI thread owns h for the lifetime of the modal prompt.
                let Some(value) = (unsafe {
                    prompt(
                        h,
                        self.depth,
                        lang.text("Add backup folder", "Добавить папку для копирования"),
                        lang.text(
                            r"Local folder, e.g. C:\Photos",
                            r"Локальная папка, например C:\Фото",
                        ),
                        "",
                        false,
                        false,
                        None,
                        4097,
                    )
                }) else {
                    return;
                };
                let Some(path) = manual_backup_path(&value) else {
                    self.error = lang
                        .text(
                            "Enter an absolute path to a local folder.",
                            "Укажите полный путь к локальной папке.",
                        )
                        .into();
                    return;
                };
                self.dispatch(h, Action::Backup(BackupRequest::Add(path)));
            }
            SettingsHit::BackupEditFolders if self.settings.active == Section::Backup => {
                self.reset_settings_scroll();
                self.settings.focus = None;
            }
            SettingsHit::BackupAddRoot if frame.backup.view.is_some() && !frame.backup.running => {
                if let Some(path) = choose_backup_source(
                    h,
                    lang.text(
                        "Choose a folder to back up",
                        "Выберите папку для резервного копирования",
                    ),
                ) {
                    self.dispatch(h, Action::Backup(BackupRequest::Add(path)));
                }
            }
            SettingsHit::BackupRemoveRoot(id)
                if frame.backup.view.is_some() && !frame.backup.running =>
            {
                self.dispatch(h, Action::Backup(BackupRequest::Remove(id)));
            }
            SettingsHit::BackupSetSchedule(minutes)
                if frame.backup.view.is_some() && !frame.backup.running =>
            {
                if minutes % 60 == 0 {
                    if let Some(schedule) = Schedule::from_hours(minutes / 60) {
                        self.dispatch(h, Action::Backup(BackupRequest::SetSchedule(schedule)));
                    }
                }
            }
            SettingsHit::BackupRunNow if frame.backup.view.is_some() && !frame.backup.running => {
                self.dispatch(h, Action::Backup(BackupRequest::Run));
            }
            SettingsHit::BackupCancel if frame.backup.running && !frame.backup.cancelling => {
                self.dispatch(h, Action::Backup(BackupRequest::Cancel));
            }
            SettingsHit::BackupOpenFolder => {
                if let Some(view) = frame.backup.view.as_ref().filter(|v| v.output_ready) {
                    let path: Vec<u16> = view
                        .output
                        .as_os_str()
                        .encode_wide()
                        .chain(Some(0))
                        .collect();
                    if view.output.is_dir() {
                        let result = ShellExecuteW(
                            h,
                            wide("open").as_ptr(),
                            path.as_ptr(),
                            null(),
                            null(),
                            SW_SHOWNORMAL,
                        ) as isize;
                        if result <= 32 {
                            self.error = lang
                                .text(
                                    "Could not open the backup folder",
                                    "Не удалось открыть папку копий",
                                )
                                .into();
                        }
                    }
                }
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
                            "Could not submit the test. Check Windows notification settings.",
                            "Не удалось отправить тест. Проверьте параметры уведомлений Windows.",
                        ),
                    }
                    .into();
                }
            }
            _ => {}
        }
        if !self.error.trim().is_empty() && self.settings.scroll > 0 {
            self.reset_settings_scroll();
        }
        self.update_content_motion(h);
        self.invalidate(h);
    }

    pub(super) unsafe fn paint_settings(&self, h: HWND, dc: HDC) {
        self.paint_settings_frame(h, dc, self.settings_body_frame());
    }

    pub(super) unsafe fn paint_settings_frame(
        &self,
        h: HWND,
        dc: HDC,
        frame: Option<crate::motion::Frame>,
    ) -> (bool, bool, Option<super::scroll_host::ScrollPresentation>) {
        let l = self.settings_layout(h);
        let shown_scroll = self.settings_scroll_presentation(&l);
        let painter = SettingsPainter::new(&l, self.colors, self.settings.focus);
        let active = frame.zip(l.motion_content());
        let scrolling = self.settings_scroll_pending();
        let can_reuse_layers = active.is_some() && !scrolling;
        if let Ok(mut cache) = self.settings.raster_cache.try_borrow_mut() {
            if !can_reuse_layers {
                cache.clear_entrance();
            }
            if self.scroll_caches_enabled && frame.is_none() && l.max_scroll > 0 {
                let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) as usize;
                if cache.paint_scroll(dc, &painter, monitor) {
                    if scrolling
                        || (self.smoke_settings_scroll_only
                            && self.smoke_settings_scroll_perf.measuring())
                    {
                        let used = &self.settings.scroll_warm.used_on_motion;
                        used.set(used.get().saturating_add(1));
                    }
                    return (true, false, shown_scroll);
                }
            }
        }
        let composited = active.is_some_and(|(frame, content)| {
            let to_device = super::scroll_host::motion_device_rect;
            let region = SettingsMotionRegion {
                clip: Self::settings_body_rect(&l),
                content: to_device(content),
                contour: l
                    .sheet_contour()
                    .map(|(sheet, radius)| PanelContour::new(to_device(sheet), radius)),
            };
            let cached = can_reuse_layers
                && self
                    .settings
                    .raster_cache
                    .try_borrow_mut()
                    .ok()
                    .is_some_and(|mut cache| {
                        let monitor = MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) as usize;
                        cache.paint_active(dc, &painter, monitor, region, frame)
                    });
            cached
                || (painter.draw_chrome(dc)
                    && composite_settings_body(
                        dc,
                        region.clip,
                        region.content,
                        region.contour,
                        l.dpi,
                        frame,
                        self.colors.surface,
                        |source| painter.draw_body(source),
                    ))
        });
        if !composited {
            // Allocation/unsupported device fallback always paints one fully
            // opaque ordinary body; never publish an empty or half tween.
            return (painter.draw_complete(dc), false, shown_scroll);
        }
        (true, true, shown_scroll)
    }
}

/// Pick an existing filesystem folder, not a target to create. No contents or
/// metadata paths are traversed here; the upload worker reopens the exact
/// choice through its authoritative no-follow source and overlap checks.
pub(super) unsafe fn choose_local_upload_folder(h: HWND, title: &str) -> Option<PathBuf> {
    if h.is_null() || IsWindow(h) == 0 {
        return None;
    }
    let selected =
        choose_filesystem_folder(h, title, BIF_NONEWFOLDERBUTTON | BIF_NOTRANSLATETARGETS)?;
    local_upload_selection(selected, |root| GetDriveTypeW(root.as_ptr()))
}

fn local_upload_selection(
    selected: PathBuf,
    drive_type: impl FnOnce(&[u16; 4]) -> u32,
) -> Option<PathBuf> {
    let root = upload_drive_root(&selected)?;
    // Windows drive types: 2 removable, 3 fixed, 6 RAM disk. Refuse mapped
    // remote, unknown and no-root drives without opening any selected path.
    matches!(drive_type(&root), 2 | 3 | 6).then_some(selected)
}

fn upload_drive_root(selected: &Path) -> Option<[u16; 4]> {
    let mut parts = selected.components();
    let Some(Component::Prefix(prefix)) = parts.next() else {
        return None;
    };
    let letter = match prefix.kind() {
        Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter.to_ascii_uppercase(),
        _ => return None, // UNC, device namespace or a volume alias.
    };
    if parts.next() != Some(Component::RootDir) {
        return None; // Drive-relative paths are not selected filesystem folders.
    }
    let mut ordinary_folder = false;
    for component in parts {
        if !matches!(component, Component::Normal(_)) {
            return None;
        }
        ordinary_folder = true;
    }
    // Do not arm an upload of the whole drive when the user clicked its root.
    ordinary_folder.then_some([u16::from(letter), b':' as u16, b'\\' as u16, 0])
}

fn manual_backup_path(value: &str) -> Option<PathBuf> {
    if value.len() > 4096 || value.chars().any(char::is_control) {
        return None;
    }
    let value = value.trim();
    let path = value
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(value);
    let folder = PathBuf::from(path);
    // The backup engine reopens and validates the drive and every component.
    upload_drive_root(&folder)?;
    Some(folder)
}

unsafe fn choose_backup_source(h: HWND, title: &str) -> Option<PathBuf> {
    choose_filesystem_folder(h, title, 0)
}

unsafe fn choose_filesystem_folder(h: HWND, title: &str, extra_flags: u32) -> Option<PathBuf> {
    let hr = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
    if hr < 0 {
        return None;
    }
    let title = wide(title);
    let mut display = [0u16; 260];
    let info = BROWSEINFOW {
        hwndOwner: h,
        pidlRoot: null_mut(),
        pszDisplayName: display.as_mut_ptr(),
        lpszTitle: title.as_ptr(),
        ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE | extra_flags,
        lpfn: None,
        lParam: 0,
        iImage: 0,
    };
    let id = SHBrowseForFolderW(&info);
    let mut path = [0u16; 260];
    let extracted = !id.is_null() && SHGetPathFromIDListW(id, path.as_mut_ptr()) != 0;
    if !id.is_null() {
        CoTaskMemFree(id.cast());
    }
    CoUninitialize();
    filesystem_folder_result(extracted, &path)
}

fn filesystem_folder_result(extracted: bool, path: &[u16]) -> Option<PathBuf> {
    if !extracted {
        return None;
    }
    let len = path.iter().position(|unit| *unit == 0)?;
    if len == 0 {
        return None;
    }
    let folder = PathBuf::from(OsString::from_wide(&path[..len]));
    folder.is_absolute().then_some(folder)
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

#[cfg(test)]
mod folder_picker_tests {
    use super::*;

    #[test]
    fn manual_backup_accepts_explorer_quotes_but_not_partial_or_remote_paths() {
        assert_eq!(
            manual_backup_path(r#""D:\Мои фото\2026""#),
            Some(PathBuf::from(r"D:\Мои фото\2026"))
        );
        for invalid in [
            r"C:\",
            r"C:folder",
            r"..\Photos",
            r"\\host\share\photos",
            r"C:\a\..\b",
            "C:\\a\nb",
        ] {
            assert!(manual_backup_path(invalid).is_none());
        }
        assert!(manual_backup_path(&format!("C:\\{}", "x".repeat(4094))).is_none());
    }

    #[test]
    fn shell_cancel_or_invalid_output_never_produces_a_folder() {
        let ordinary = wide(r"C:\Temp\Upload");
        assert_eq!(
            filesystem_folder_result(true, &ordinary),
            Some(PathBuf::from(r"C:\Temp\Upload"))
        );
        assert!(filesystem_folder_result(false, &ordinary).is_none());
        assert!(filesystem_folder_result(true, &[0]).is_none());
        assert!(filesystem_folder_result(true, &ordinary[..ordinary.len() - 1]).is_none());
        assert!(filesystem_folder_result(true, &wide(r"temp\upload")).is_none());
    }

    #[test]
    fn upload_chooser_queries_only_lettered_local_drive_roots() {
        for ordinary in [r"c:\Temp\Загрузки", r"\\?\C:\Temp\Close"] {
            let selected = PathBuf::from(ordinary);
            assert_eq!(
                local_upload_selection(selected.clone(), |root| {
                    assert_eq!(root, &[b'C' as u16, b':' as u16, b'\\' as u16, 0]);
                    3
                }),
                Some(selected.clone()),
            );
            assert!(local_upload_selection(selected, |_| 4).is_none()); // Mapped drive.
        }
        for untrusted in [
            r"\\server\share\folder",
            r"\\?\UNC\server\share\folder",
            r"\\.\C:\Temp",
            r"\Temp\Upload",
            r"C:Temp\Upload",
            r"C:\",
            r"C:\Temp\..\Upload",
        ] {
            assert!(
                local_upload_selection(PathBuf::from(untrusted), |_| {
                    panic!("an unsuitable path must not cause a drive or path lookup");
                })
                .is_none()
            );
        }
    }
}
