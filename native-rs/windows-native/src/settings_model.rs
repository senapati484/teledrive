//! Immutable view contract for the pinned upstream settings inventory.
//! An enabled control additionally needs a real native backend/OS capability;
//! descriptors alone never persist or accomplish a setting.
use crate::state::Language;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Account,
    Backup,
    Security,
    General,
    Network,
    Appearance,
    Language,
    Storage,
    About,
}
pub const SECTIONS: &[Section] = &[
    Section::Account,
    Section::Backup,
    Section::Security,
    Section::General,
    Section::Network,
    Section::Appearance,
    Section::Language,
    Section::Storage,
    Section::About,
];
impl Section {
    pub const fn key(self) -> &'static str {
        match self {
            Self::Account => "account",
            Self::Backup => "backup",
            Self::Security => "security",
            Self::General => "general",
            Self::Network => "network",
            Self::Appearance => "appearance",
            Self::Language => "language",
            Self::Storage => "storage",
            Self::About => "about",
        }
    }
    pub fn label(self, language: Language) -> &'static str {
        let t = match self {
            Self::Account => Text::new("Telegram Account", "Аккаунт Telegram"),
            Self::Backup => Text::new("Device Backup", "Резервные копии"),
            Self::Security => Text::new("Security & App Lock", "Безопасность и блокировка"),
            Self::General => Text::new("General", "Основные"),
            Self::Network => Text::new("Network & Proxy", "Сеть и прокси"),
            Self::Appearance => Text::new("Appearance", "Оформление"),
            Self::Language => Text::new("Language", "Язык"),
            Self::Storage => Text::new("Storage", "Хранилище"),
            Self::About => Text::new("About", "О программе"),
        };
        if !matches!(language.as_str(), "en" | "ru") {
            if let Some(text) = language.settings_key(self.upstream_label_key()) {
                return text;
            }
        }
        t.get(language)
    }
    pub const fn upstream_label_key(self) -> &'static str {
        match self {
            Self::Account => "nav.account",
            Self::Backup => "nav.backup",
            Self::Security => "nav.security",
            Self::General => "nav.general",
            Self::Network => "nav.network",
            Self::Appearance => "nav.appearance",
            Self::Language => "nav.language",
            Self::Storage => "nav.storage",
            Self::About => "nav.about",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Text {
    pub en: &'static str,
    pub ru: &'static str,
    upstream_key: Option<&'static str>,
}
impl Text {
    pub const fn new(en: &'static str, ru: &'static str) -> Self {
        Self {
            en,
            ru,
            upstream_key: None,
        }
    }
    pub const fn from_upstream(en: &'static str, ru: &'static str, key: &'static str) -> Self {
        Self {
            en,
            ru,
            upstream_key: if key.is_empty() { None } else { Some(key) },
        }
    }
    pub const fn upstream_key(self) -> Option<&'static str> {
        self.upstream_key
    }
    pub fn get(self, language: Language) -> &'static str {
        if !matches!(language.as_str(), "en" | "ru") {
            if let Some(text) = self
                .upstream_key
                .and_then(|key| language.settings_key(key))
                .filter(|text| !text.contains("{{") && !text.contains('<') && !text.contains('>'))
            {
                return text;
            }
        }
        language.text(self.en, self.ru)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice {
    pub value: &'static str,
    pub title: Text,
    pub supported: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Information,
    Action,
    Toggle,
    Choice(&'static [Choice]),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Availability {
    /// Implemented for this native client (subject to usual runtime guards).
    Ready,
    /// Existing real operation in a ready, signed-in Telegram session.
    Telegram,
    /// Visible only as actionable after its consuming integration confirms support.
    Conditional,
    /// An upstream control without a safe native Windows consumer here.
    Unavailable,
    /// Explicitly belongs to a different platform in the upstream UI.
    OtherPlatform,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SettingRow {
    pub key: &'static str,
    pub group: &'static str,
    pub title: Text,
    pub description: Text,
    pub kind: SettingKind,
    pub availability: Availability,
    /// Documentation only. Never report this as current state when unavailable.
    pub upstream_default: Option<&'static str>,
}

/// A positive check is required from the platform owner, not merely from the
/// profile settings store. Autostart state is never a persisted JSON boolean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlatformGate {
    Autostart,
    Tray,
    Notifier,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowsBoolean {
    StartMinimizedToTray,
    NotificationsEnabled,
    NotificationsBackgroundOnly,
}
impl WindowsBoolean {
    pub const fn key(self) -> &'static str {
        match self {
            Self::StartMinimizedToTray => "startMinimizedToTray",
            Self::NotificationsEnabled => "notificationsEnabled",
            Self::NotificationsBackgroundOnly => "notificationsBackgroundOnly",
        }
    }
    pub const fn default_value(self) -> bool {
        !matches!(self, Self::StartMinimizedToTray)
    }
    pub const fn platform_gate(self) -> PlatformGate {
        match self {
            Self::StartMinimizedToTray => PlatformGate::Tray,
            _ => PlatformGate::Notifier,
        }
    }
}
impl SettingRow {
    pub fn windows_boolean(&self) -> Option<WindowsBoolean> {
        match self.key {
            "start_minimized_tray" => Some(WindowsBoolean::StartMinimizedToTray),
            "notifications_enabled" => Some(WindowsBoolean::NotificationsEnabled),
            "notifications_background" => Some(WindowsBoolean::NotificationsBackgroundOnly),
            _ => None,
        }
    }
    pub fn platform_gate(&self) -> Option<PlatformGate> {
        match self.key {
            "launch_at_login" => Some(PlatformGate::Autostart),
            "notification_permission" | "notification_test" => Some(PlatformGate::Notifier),
            _ => self.windows_boolean().map(WindowsBoolean::platform_gate),
        }
    }
}
macro_rules! row {
    ($key:literal,$group:literal,$kind:expr,$avail:ident,$default:expr,$upstream:literal,
     $en:literal,$ru:literal,$end:literal,$rud:literal) => {
        SettingRow {
            key: $key,
            group: $group,
            kind: $kind,
            availability: Availability::$avail,
            upstream_default: $default,
            title: Text::from_upstream($en, $ru, $upstream),
            description: Text::new($end, $rud),
        }
    };
}
macro_rules! opt {
    ($value:literal,$en:literal,$ru:literal,$supported:literal,$upstream:literal) => {
        Choice {
            value: $value,
            title: Text::from_upstream($en, $ru, $upstream),
            supported: $supported,
        }
    };
    ($value:literal,$en:literal,$ru:literal,$supported:literal) => {
        Choice {
            value: $value,
            title: Text::new($en, $ru),
            supported: $supported,
        }
    };
}
use SettingKind::{Action, Information, Toggle};
pub const THEMES: &[Choice] = &[
    opt!(
        "system",
        "System",
        "Как в системе",
        true,
        "appearance.themes.system.label"
    ),
    opt!(
        "light",
        "Light",
        "Светлая",
        true,
        "appearance.themes.light.label"
    ),
    opt!(
        "dark",
        "Dark",
        "Тёмная",
        true,
        "appearance.themes.dark.label"
    ),
];
pub const LANGUAGES: &[Choice] = &[
    opt!("en", "English", "English", true),
    opt!("pt-BR", "Português (Brasil)", "Português (Brasil)", true),
    opt!("es", "Español", "Español", true),
    opt!("zh-TW", "繁體中文", "繁體中文", true),
    opt!("zh-CN", "简体中文", "简体中文", true),
    opt!("hi", "हिन्दी", "हिन्दी", true),
    opt!("fr", "Français", "Français", true),
    opt!("id", "Bahasa Indonesia", "Bahasa Indonesia", true),
    opt!("ja", "日本語", "日本語", true),
    opt!("de", "Deutsch", "Deutsch", true),
    opt!("ru", "Русский", "Русский", true),
];
pub const SYNC_INTERVALS: &[Choice] = &[
    opt!(
        "15000",
        "15 seconds",
        "15 секунд",
        true,
        "storage.sync.every15s"
    ),
    opt!(
        "30000",
        "30 seconds (default)",
        "30 секунд (по умолчанию)",
        true
    ),
    opt!(
        "60000",
        "1 minute",
        "1 минута",
        true,
        "storage.sync.every60s"
    ),
    opt!(
        "300000",
        "5 minutes",
        "5 минут",
        true,
        "storage.sync.every5m"
    ),
    opt!(
        "0",
        "Manual only",
        "Только вручную",
        true,
        "storage.sync.manual"
    ),
];
pub const BACKUP_INTERVALS: &[Choice] = &[
    opt!("off", "Off", "Выключено", true, "backup.cadence.off"),
    opt!(
        "on-change",
        "On change",
        "При изменении",
        false,
        "backup.cadence.onChange"
    ),
    opt!(
        "6h",
        "Every 6 hours",
        "Каждые 6 часов",
        true,
        "backup.cadence.every6h"
    ),
    opt!(
        "12h",
        "Every 12 hours",
        "Каждые 12 часов",
        true,
        "backup.cadence.every12h"
    ),
    opt!(
        "24h",
        "Every 24 hours",
        "Каждые 24 часа",
        true,
        "backup.cadence.every24h"
    ),
];
const LOCK_METHODS: &[Choice] = &[
    opt!(
        "device_biometric",
        "Device credentials / biometrics",
        "Данные устройства / биометрия",
        false
    ),
    opt!("pin", "Custom PIN", "Свой PIN-код", false),
    opt!(
        "alphanumeric",
        "Custom passcode",
        "Свой буквенно-цифровой пароль",
        false
    ),
];
const LOCK_INTERVALS: &[Choice] = &[
    opt!(
        "0",
        "Immediately on minimize",
        "Сразу при сворачивании",
        false
    ),
    opt!("1", "1 minute idle", "1 минута бездействия", false),
    opt!("5", "5 minutes idle", "5 минут бездействия", false),
    opt!("15", "15 minutes idle", "15 минут бездействия", false),
    opt!("60", "1 hour idle", "1 час бездействия", false),
    opt!("-1", "Manual only", "Только вручную", false),
];
const ACCOUNT: &[SettingRow] = &[
    row!(
        "account_status",
        "session",
        Information,
        Ready,
        None,
        "account.activeSession",
        "Current profile",
        "Текущий профиль",
        "Shows offline, read-only, or writable mode for this private profile.",
        "Режим этого профиля: офлайн, только чтение или запись."
    ),
    row!(
        "telegram_signin",
        "session",
        Action,
        Conditional,
        None,
        "account.notConnected.connect",
        "Sign in to Telegram",
        "Войти в Telegram",
        "Uses native sign-in when this app was started in Telegram mode.",
        "Нативный вход доступен при запуске в режиме Telegram."
    ),
    row!(
        "telegram_account_switch",
        "session",
        Action,
        Unavailable,
        None,
        "account.accounts.title",
        "Add or switch accounts",
        "Добавить или сменить аккаунт",
        "Saved-account switching has not been ported. Separate native profiles do not reuse saved credentials.",
        "Переключение сохранённых аккаунтов не перенесено. Нативные профили не используют общие сохранённые данные входа."
    ),
    row!(
        "telegram_logout",
        "session",
        Action,
        Telegram,
        None,
        "logout.button",
        "Sign out",
        "Выйти",
        "Signs out of the current Telegram session only.",
        "Завершает только текущий сеанс Telegram."
    ),
    row!(
        "active_channel",
        "channel",
        Information,
        Telegram,
        None,
        "account.channel.title",
        "Connected storage channel",
        "Подключённый канал хранения",
        "Shown after the current catalog was read successfully.",
        "Показывается после успешного чтения каталога."
    ),
    row!(
        "copy_channel",
        "channel",
        Action,
        Conditional,
        None,
        "account.channel.copyId",
        "Copy channel ID",
        "Скопировать ID канала",
        "Copies only the known connected channel identifier.",
        "Копирует только ID уже подключённого канала."
    ),
    row!(
        "sync_now",
        "channel",
        Action,
        Telegram,
        None,
        "account.syncNow",
        "Sync now",
        "Синхронизировать",
        "Read the current catalog from the connected Telegram channel.",
        "Прочитать текущий каталог из подключённого канала."
    ),
    row!(
        "change_channel",
        "channel",
        Action,
        Unavailable,
        None,
        "account.switchChannel",
        "Switch / bind storage channel",
        "Сменить канал хранения",
        "Interactive channel discovery and rebinding are not implemented in this Windows profile.",
        "Поиск и смена канала через интерфейс не перенесены в этот профиль Windows."
    ),
];
const BACKUP: &[SettingRow] = &[
    row!(
        "backup_folders",
        "sources",
        Action,
        Conditional,
        Some("[]"),
        "backup.folders.title",
        "Choose backup folders",
        "Выбрать папки для копирования",
        "Choose up to five source folders for local copies. Removing a source does not delete any files.",
        "Выберите до пяти папок для локального копирования. Удаление папки из списка не удаляет файлы."
    ),
    row!(
        "backup_exclusions",
        "sources",
        Action,
        Unavailable,
        Some("[]"),
        "backup.excludes.title",
        "Excluded paths",
        "Исключения",
        "Original supports up to 20 additional exclusion patterns in the UI.",
        "Оригинал поддерживает до 20 дополнительных шаблонов исключения."
    ),
    row!(
        "backup_cadence",
        "schedule",
        SettingKind::Choice(BACKUP_INTERVALS),
        Conditional,
        Some("off"),
        "backup.cadence.title",
        "Backup schedule",
        "Расписание копирования",
        "Schedule a local backup while this Windows app is running. Changes are not watched.",
        "Локальные копии создаются по расписанию, пока работает приложение Windows. Изменения не отслеживаются."
    ),
    row!(
        "backup_last_result",
        "schedule",
        Information,
        Conditional,
        None,
        "backup.lastBackup",
        "Last backup and next run",
        "Последняя и следующая копия",
        "Shows the recorded outcome of the local adapter and its next scheduled time.",
        "Показывает сохранённый результат локального копирования и время следующего запуска."
    ),
    row!(
        "backup_run",
        "operations",
        Action,
        Conditional,
        None,
        "backup.runNow",
        "Run backup now",
        "Создать копию сейчас",
        "Start a local backup of the selected source folders. Nothing is sent to Telegram.",
        "Запустить локальное копирование выбранных папок. Данные не отправляются в Telegram."
    ),
    row!(
        "backup_cancel",
        "operations",
        Action,
        Conditional,
        None,
        "backup.cancel",
        "Cancel current backup",
        "Отменить копирование",
        "Request cancellation of the current local run. Previously copied data is retained.",
        "Запросить остановку текущего локального копирования. Готовые копии сохраняются."
    ),
    row!(
        "backup_view",
        "operations",
        Action,
        Ready,
        None,
        "backup.viewBackups",
        "View catalog backups",
        "Открыть копии в каталоге",
        "Open backups in the existing catalog, not the local backup folder.",
        "Открывает копии в существующем каталоге, а не локальную папку."
    ),
    row!(
        "backup_delete_originals",
        "maintenance",
        Toggle,
        Unavailable,
        Some("false"),
        "backup.autoDelete.title",
        "Delete originals after backup",
        "Удалять оригиналы после копирования",
        "This client does not enable automatic deletion of source data.",
        "Эта версия не включает автоматическое удаление исходных файлов."
    ),
    row!(
        "backup_rebuild_manifest",
        "maintenance",
        Action,
        Unavailable,
        None,
        "backup.rebuildManifest",
        "Rebuild backup manifest",
        "Восстановить список резервных копий",
        "Recovery and rewriting need a verified device backup runner.",
        "Для восстановления и перезаписи нужен проверенный модуль копирования."
    ),
    row!(
        "backup_android_storage",
        "android",
        Action,
        OtherPlatform,
        None,
        "backup.androidPermission.title",
        "Android storage access",
        "Доступ к памяти Android",
        "This upstream permission applies only on Android.",
        "Это разрешение оригинала применяется только на Android."
    ),
    row!(
        "backup_android_background",
        "android",
        Action,
        OtherPlatform,
        None,
        "general.android.batteryTitle",
        "Android background permissions",
        "Фоновая работа Android",
        "Windows does not use the Android battery exemption.",
        "В Windows не используются исключения энергосбережения Android."
    ),
];
const SECURITY: &[SettingRow] = &[
    row!(
        "app_lock",
        "authentication",
        Toggle,
        Unavailable,
        Some("false"),
        "security.enableLock",
        "App lock",
        "Блокировка приложения",
        "This Windows build does not enforce an app unlock prompt.",
        "Эта версия Windows не запрашивает отдельную разблокировку приложения."
    ),
    row!(
        "unlock_method",
        "authentication",
        SettingKind::Choice(LOCK_METHODS),
        Unavailable,
        Some("device_biometric"),
        "security.methodHeader",
        "Unlock method",
        "Способ разблокировки",
        "Windows Hello and custom credential management are not connected.",
        "Windows Hello и управление отдельным паролем не подключены."
    ),
    row!(
        "change_passcode",
        "authentication",
        Action,
        Unavailable,
        None,
        "security.methods.changePasscode",
        "Change passcode",
        "Сменить пароль приложения",
        "This client does not create or migrate an app passcode.",
        "Эта версия не создаёт и не переносит пароль приложения."
    ),
    row!(
        "auto_lock",
        "locking",
        SettingKind::Choice(LOCK_INTERVALS),
        Unavailable,
        Some("5"),
        "security.cadence.title",
        "Auto-lock timeout",
        "Время автоблокировки",
        "This requires a native app-lock controller that is not implemented here.",
        "Для этого нужен нативный модуль блокировки, которого здесь нет."
    ),
    row!(
        "lock_on_minimize",
        "locking",
        Toggle,
        Unavailable,
        Some("false"),
        "security.options.lockOnMinimize",
        "Lock when minimized",
        "Блокировать при сворачивании",
        "Minimizing is not a security lock in this build.",
        "Сворачивание не блокирует доступ в этой версии."
    ),
    row!(
        "privacy_shield",
        "locking",
        Toggle,
        Unavailable,
        Some("true"),
        "security.options.privacyShield",
        "Privacy shield",
        "Защита содержимого окна",
        "This build does not claim to block system capture.",
        "Эта версия не гарантирует защиту от захвата окна."
    ),
    row!(
        "lock_now",
        "locking",
        Action,
        Unavailable,
        None,
        "",
        "Lock now",
        "Заблокировать сейчас",
        "No native app-lock operation is available.",
        "Операция нативной блокировки недоступна."
    ),
];
const GENERAL: &[SettingRow] = &[
    row!(
        "launch_at_login",
        "startup",
        Toggle,
        Conditional,
        Some("false"),
        "general.startup.launchAtLogin.title",
        "Launch at sign-in",
        "Запуск при входе",
        "Requires an authoritative Windows startup registration. No preference alone enables startup.",
        "Нужна фактическая регистрация автозапуска Windows. Запись настройки сама по себе его не включает."
    ),
    row!(
        "start_minimized_tray",
        "startup",
        Toggle,
        Conditional,
        Some("false"),
        "general.startup.startMinimized.title",
        "Start minimized to tray",
        "Запуск в системном трее",
        "When Windows launches the app at sign-in, start in the tray if available. Opening it yourself still shows the main window.",
        "При автозапуске Windows приложение открывается в трее, если он доступен. При ручном запуске открывается основное окно."
    ),
    row!(
        "notification_permission",
        "notifications",
        Information,
        Conditional,
        None,
        "general.notifications.title",
        "Windows notification permission",
        "Разрешение уведомлений Windows",
        "OS permission is separate from an application switch.",
        "Системное разрешение не равно переключателю приложения."
    ),
    row!(
        "notification_test",
        "notifications",
        Action,
        Conditional,
        None,
        "general.notifications.testBtn",
        "Send a test notification",
        "Отправить тестовое уведомление",
        "Only available when Windows delivery can be requested through a real native notifier.",
        "Доступно только при наличии рабочего отправителя уведомлений Windows."
    ),
    row!(
        "notifications_enabled",
        "notifications",
        Toggle,
        Conditional,
        Some("true"),
        "general.notifications.enabledTitle",
        "System notifications",
        "Системные уведомления",
        "Allow native Windows notifications for completed operations.",
        "Разрешает нативные уведомления Windows о завершённых операциях."
    ),
    row!(
        "notifications_background",
        "notifications",
        Toggle,
        Conditional,
        Some("true"),
        "general.notifications.backgroundOnlyTitle",
        "Only when in background",
        "Только в фоне",
        "Do not show normal system notifications while the app is in focus.",
        "Не показывать обычные системные уведомления, пока окно приложения активно."
    ),
    row!(
        "android_battery",
        "android",
        Action,
        OtherPlatform,
        None,
        "general.android.batteryTitle",
        "Android battery optimization",
        "Энергосбережение Android",
        "Windows has no equivalent setting on this screen.",
        "На этом экране Windows нет соответствующей настройки."
    ),
    row!(
        "android_notifications",
        "android",
        Action,
        OtherPlatform,
        None,
        "general.android.notificationsTitle",
        "Android notification permission",
        "Уведомления Android",
        "Windows uses different system notification controls.",
        "В Windows используются другие системные разрешения."
    ),
];
const NETWORK: &[SettingRow] = &[
    row!(
        "network_mode",
        "transport",
        Information,
        Conditional,
        None,
        "",
        "Telegram connection",
        "Подключение Telegram",
        "Current and saved routes are supplied by the native transport.",
        "Текущий и сохранённый маршруты сообщает нативный транспорт."
    ),
    row!(
        "proxy_manual",
        "proxy",
        Action,
        Conditional,
        None,
        "",
        "Configure SOCKS5",
        "Настроить SOCKS5",
        "Enter a server and port. The native transport tests the anonymous proxy before saving.",
        "Укажите сервер и порт. Нативный транспорт проверит прокси без авторизации перед сохранением."
    ),
    row!(
        "proxy_link",
        "proxy",
        Action,
        Conditional,
        None,
        "",
        "Anonymous SOCKS5 link",
        "Ссылка на SOCKS5 без авторизации",
        "Enter host and port or paste an anonymous SOCKS5 link.",
        "Укажите сервер и порт или вставьте ссылку на SOCKS5 без авторизации."
    ),
    row!(
        "proxy_use_direct",
        "proxy",
        Action,
        Conditional,
        None,
        "network.actions.useDirect",
        "Use Direct",
        "Подключаться напрямую",
        "Use a direct Telegram connection when Telegram mode next starts.",
        "Подключаться напрямую при следующем запуске режима Telegram."
    ),
    row!(
        "proxy_mtproto",
        "proxy_unavailable",
        Action,
        Unavailable,
        None,
        "",
        "MTProto proxy",
        "Прокси MTProto",
        "This native transport supports anonymous SOCKS5, not MTProto proxy servers.",
        "Нативный транспорт поддерживает SOCKS5 без авторизации, но не прокси-серверы MTProto."
    ),
    row!(
        "proxy_http",
        "proxy_unavailable",
        Action,
        Unavailable,
        None,
        "",
        "HTTP proxy",
        "Прокси HTTP",
        "HTTP proxy tunneling is not implemented by this native transport.",
        "Нативный транспорт не поддерживает туннели через HTTP-прокси."
    ),
    row!(
        "proxy_auth",
        "proxy_unavailable",
        Action,
        Unavailable,
        None,
        "",
        "SOCKS5 with authentication",
        "SOCKS5 с авторизацией",
        "Proxy usernames and passwords are not accepted or saved.",
        "Имена пользователей и пароли прокси не вводятся и не сохраняются."
    ),
    row!(
        "proxy_failed_override",
        "proxy_unavailable",
        Action,
        Unavailable,
        None,
        "network.actions.saveAnyway",
        "Save a proxy after a failed test",
        "Сохранить прокси после неудачной проверки",
        "A failed test does not change the saved route.",
        "Неудачная проверка не меняет сохранённый маршрут."
    ),
];
const APPEARANCE: &[SettingRow] = &[row!(
    "theme",
    "theme",
    SettingKind::Choice(THEMES),
    Ready,
    Some("system"),
    "appearance.themeMode.title",
    "Theme",
    "Тема",
    "Changes the native window appearance and saves the selection to this profile.",
    "Меняет оформление окна и сохраняет выбор в этом профиле."
)];
const LANGUAGE_ROWS: &[SettingRow] = &[row!(
    "language",
    "language",
    SettingKind::Choice(LANGUAGES),
    Ready,
    Some("en"),
    "language.activeLanguage",
    "Interface language",
    "Язык интерфейса",
    "Select an original TeleDrive language. Strings specific to the native window use an English fallback when there is no translation.",
    "Выберите язык оригинального TeleDrive. Для надписей, которые есть только в нативном окне, при отсутствии перевода используется английский."
)];
const STORAGE: &[SettingRow] = &[
    row!(
        "storage_usage",
        "usage",
        Information,
        Ready,
        None,
        "storage.totalUsed",
        "Catalog storage usage",
        "Объём хранилища по каталогу",
        "Read non-trashed file bytes, file/folder counts, and the trash count from the loaded catalog.",
        "Показывает размер файлов вне корзины и количество файлов, папок и записей в корзине по загруженному каталогу."
    ),
    row!(
        "storage_recalculate",
        "usage",
        Action,
        Telegram,
        None,
        "storage.recalculate",
        "Recalculate from Telegram history",
        "Пересчитать по истории Telegram",
        "Read the channel history again and count files in the latest complete index.",
        "Заново прочитать историю канала и пересчитать файлы по последнему полному индексу."
    ),
    row!(
        "storage_recovery",
        "usage",
        Action,
        Unavailable,
        None,
        "storage.recovery.button",
        "Recover files from prior indexes",
        "Восстановить из прежних каталогов",
        "The original selectable historical and deleted-file recovery is not connected.",
        "Выбор файлов для восстановления из предыдущих каталогов не подключён."
    ),
    row!(
        "syncIntervalMs",
        "sync",
        SettingKind::Choice(SYNC_INTERVALS),
        Conditional,
        Some("30000"),
        "storage.sync.title",
        "Multi-device sync frequency",
        "Частота синхронизации",
        "Changes the schedule only in a live native session with an active sync timer.",
        "Меняет расписание только в сеансе Telegram с работающим нативным таймером."
    ),
    row!(
        "sync_now",
        "sync",
        Action,
        Telegram,
        None,
        "account.syncNow",
        "Sync now",
        "Синхронизировать",
        "Reload the connected Telegram catalog without publishing changes.",
        "Перечитать каталог подключённого канала без публикации изменений."
    ),
    row!(
        "active_channel",
        "channel",
        Information,
        Telegram,
        None,
        "storage.channel.title",
        "Connected storage channel",
        "Подключённый канал хранения",
        "Shows the actual channel after successful catalog loading.",
        "Показывает реальный канал после загрузки каталога."
    ),
    row!(
        "change_channel",
        "channel",
        Action,
        Unavailable,
        None,
        "account.switchChannel",
        "Switch storage channel",
        "Сменить канал хранения",
        "Interactive rebinding is not available in this native window.",
        "Смена канала через интерфейс недоступна в этом нативном окне."
    ),
];
const ABOUT: &[SettingRow] = &[
    row!(
        "app_version",
        "identity",
        Information,
        Ready,
        None,
        "",
        "Native app version",
        "Версия нативного приложения",
        "Shows the build's actual version.",
        "Показывает фактическую версию сборки."
    ),
    row!(
        "whats_new",
        "identity",
        Action,
        Conditional,
        None,
        "",
        "What’s new",
        "Что нового",
        "See recent changes to the Windows client on GitHub.",
        "Посмотреть последние изменения клиента Windows на GitHub."
    ),
    row!(
        "project_source",
        "resources",
        Action,
        Conditional,
        None,
        "about.githubRepository",
        "Project source",
        "Исходный код",
        "Opens the fixed public source link only on an explicit click.",
        "Открывает фиксированную публичную ссылку на исходный код только по нажатию."
    ),
    row!(
        "project_issues",
        "resources",
        Action,
        Conditional,
        None,
        "about.reportIssue",
        "Issue tracker",
        "Сообщить о проблеме",
        "Opens the fixed public issues page; no report is sent automatically.",
        "Открывает публичный список проблем и ничего не отправляет автоматически."
    ),
    row!(
        "project_star",
        "resources",
        Action,
        Conditional,
        None,
        "about.starOnGithub",
        "Star the project",
        "Поставить звезду проекту",
        "Opens the source repository; the app does not change your account.",
        "Открывает репозиторий. Приложение не меняет ничего в вашем аккаунте."
    ),
    row!(
        "project_demo",
        "resources",
        Action,
        Conditional,
        None,
        "about.watchDemo",
        "Demo video",
        "Демонстрация",
        "Opens the fixed upstream video only on an explicit click.",
        "Открывает видео оригинала только по нажатию."
    ),
    row!(
        "project_beta",
        "resources",
        Action,
        Conditional,
        None,
        "about.joinBeta",
        "Beta discussion",
        "Обсуждение бета-версии",
        "Opens the fixed upstream public discussion page.",
        "Открывает публичное обсуждение оригинала."
    ),
    row!(
        "project_website",
        "resources",
        Action,
        Conditional,
        None,
        "about.website",
        "Project website",
        "Сайт проекта",
        "Opens the fixed public upstream website.",
        "Открывает публичный сайт оригинала."
    ),
    row!(
        "check_updates",
        "updates",
        Action,
        Conditional,
        None,
        "about.checkUpdates",
        "Check for updates",
        "Проверить обновления",
        "View successful Windows builds for folio-native on GitHub Actions.",
        "Открыть успешные сборки Windows для folio-native в GitHub Actions."
    ),
];

pub fn rows(section: Section) -> &'static [SettingRow] {
    match section {
        Section::Account => ACCOUNT,
        Section::Backup => BACKUP,
        Section::Security => SECURITY,
        Section::General => GENERAL,
        Section::Network => NETWORK,
        Section::Appearance => APPEARANCE,
        Section::Language => LANGUAGE_ROWS,
        Section::Storage => STORAGE,
        Section::About => ABOUT,
    }
}
pub fn group_label(group: &str, language: Language) -> &'static str {
    let t = match group {
        "session" => Text::new("Current session", "Текущий сеанс"),
        "channel" => {
            Text::from_upstream("Storage channel", "Канал хранения", "account.channel.title")
        }
        "sources" => Text::new("Sources and exclusions", "Папки и исключения"),
        "schedule" => Text::from_upstream("Schedule", "Расписание", "backup.cadence.title"),
        "operations" => Text::new("Backup actions", "Действия с копиями"),
        "maintenance" => Text::new("Maintenance", "Обслуживание"),
        "authentication" => Text::new("Authentication", "Аутентификация"),
        "locking" => Text::from_upstream(
            "Lock and privacy",
            "Блокировка и приватность",
            "security.title",
        ),
        "startup" => Text::from_upstream(
            "Startup & system tray",
            "Автозапуск и системный трей",
            "general.startup.title",
        ),
        "notifications" => Text::from_upstream(
            "Notifications",
            "Уведомления",
            "general.notifications.title",
        ),
        "android" => Text::new("Android-only options", "Только для Android"),
        "transport" => Text::new("Connection", "Подключение"),
        "proxy" => Text::from_upstream("Proxy settings", "Настройки прокси", "nav.network"),
        "theme" => {
            Text::from_upstream("App theme", "Тема приложения", "appearance.themeMode.title")
        }
        "language" => Text::from_upstream(
            "Interface language",
            "Язык интерфейса",
            "language.activeLanguage",
        ),
        "usage" => Text::from_upstream("Storage overview", "Обзор хранилища", "storage.title"),
        "sync" => Text::from_upstream(
            "Multi-device sync",
            "Синхронизация между устройствами",
            "storage.sync.title",
        ),
        "identity" => Text::new("Build information", "О сборке"),
        "resources" => Text::new("Project links", "Ссылки"),
        "updates" => Text::new("Updates", "Обновления"),
        _ => Text::new("Settings", "Настройки"),
    };
    t.get(language)
}
/// Fixed, non-secret URLs suitable for an explicitly clicked external link.
pub fn link_for(key: &str) -> Option<&'static str> {
    match key {
        "whats_new" => Some(
            "https://github.com/saymonpolicity/RE-TeleDrive/commits/folio-native/native-rs/windows-native/",
        ),
        "check_updates" => Some(
            "https://github.com/saymonpolicity/RE-TeleDrive/actions/workflows/re-teledrive-windows-native.yml?query=branch%3Afolio-native+is%3Asuccess",
        ),
        "project_source" | "project_star" => Some("https://github.com/saymonpolicity/RE-TeleDrive"),
        "project_issues" => Some("https://github.com/saymonpolicity/RE-TeleDrive/issues"),
        "project_demo" => Some("https://youtu.be/4AiMn7HSlFg"),
        "project_beta" => Some("https://github.com/senapati484/teledrive/discussions/35"),
        "project_website" => Some("https://www.teledrive.space"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    #[test]
    fn inventory_has_explicit_real_or_unavailable_semantics() {
        assert_eq!(SECTIONS.len(), 9);
        for section in SECTIONS {
            let mut used = HashSet::new();
            for r in rows(*section) {
                assert!(used.insert(r.key));
                assert!(!r.title.en.is_empty() && !r.description.ru.is_empty());
                if let SettingKind::Choice(choices) = r.kind {
                    let ids: HashSet<_> = choices.iter().map(|o| o.value).collect();
                    assert_eq!(ids.len(), choices.len());
                    if let Some(expected) = r.upstream_default {
                        assert!(ids.contains(expected), "{expected}");
                    }
                }
                if r.key == "app_lock" || r.key == "backup_delete_originals" {
                    assert_eq!(r.availability, Availability::Unavailable);
                }
            }
        }
        assert_eq!(LANGUAGES.len(), 11);
        assert_eq!(LANGUAGES.iter().filter(|l| l.supported).count(), 11);
        assert!(link_for("project_source").unwrap().starts_with("https://"));
        assert_eq!(link_for("arbitrary://test"), None);
    }
    #[test]
    fn titles_follow_the_original_locale_keys_and_keep_native_descriptions() {
        let lang = Language::Spanish;
        let expected = lang.settings_key("nav.appearance").unwrap();
        assert_eq!(Section::Appearance.label(lang), expected);
        assert_ne!(expected, "Appearance");
        let theme = &rows(Section::Appearance)[0];
        assert_eq!(
            theme.title.upstream_key(),
            Some("appearance.themeMode.title")
        );
        assert_eq!(
            theme.title.get(lang),
            lang.settings_key("appearance.themeMode.title").unwrap()
        );
        assert!(theme.description.upstream_key().is_none());
        assert!(!theme.description.get(lang).contains("{{"));
    }
    #[test]
    fn native_general_preferences_require_real_platform_capabilities() {
        let by_key = |key| {
            rows(Section::General)
                .iter()
                .find(|r| r.key == key)
                .unwrap()
        };
        for (ui, key, gate, default) in [
            (
                "start_minimized_tray",
                "startMinimizedToTray",
                PlatformGate::Tray,
                false,
            ),
            (
                "notifications_enabled",
                "notificationsEnabled",
                PlatformGate::Notifier,
                true,
            ),
            (
                "notifications_background",
                "notificationsBackgroundOnly",
                PlatformGate::Notifier,
                true,
            ),
        ] {
            let row = by_key(ui);
            let opt = row.windows_boolean().unwrap();
            assert_eq!(row.availability, Availability::Conditional);
            assert_eq!(row.platform_gate(), Some(gate));
            assert_eq!(opt.key(), key);
            assert_eq!(opt.default_value(), default);
        }
        assert_eq!(
            by_key("launch_at_login").platform_gate(),
            Some(PlatformGate::Autostart)
        );
        assert_eq!(by_key("launch_at_login").windows_boolean(), None);
    }
}
