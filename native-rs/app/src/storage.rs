//! Private local working copy, distinct from Telegram and from the original app.
use crate::E;
use fs2::FileExt;
use re_teledrive_catalog::{IndexMessage, TeleFile};
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
const LIMIT: u64 = 128 * 1024 * 1024;
const PREFERENCES_LIMIT: u64 = 4096;
pub fn private_dir(p: &Path) -> Result<(), E> {
    let meta = fs::symlink_metadata(p)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err("profile must be an ordinary private directory".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err("profile must have mode 0700".into());
        }
    }
    Ok(())
}
fn new_dir(p: &Path) -> Result<(), E> {
    let mut b = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(p)?;
    Ok(())
}
pub fn session_dir(p: &Path) -> Result<(), E> {
    match fs::symlink_metadata(p) {
        Ok(_) => private_dir(p),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => new_dir(p),
        Err(e) => Err(e.into()),
    }
}
/// Only the OS's advisory-lock contention is classified as an active owner.
/// Access issues, unsupported filesystems, and other I/O errors are distinct.
#[derive(Debug)]
pub(crate) enum ProfileLockError {
    InUse,
    Io(std::io::Error),
    Directory(E),
}
impl std::fmt::Display for ProfileLockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InUse => f.write_str("profile is already in use"),
            Self::Io(e) => write!(f, "{e}"),
            Self::Directory(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for ProfileLockError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InUse => None,
            Self::Io(e) => Some(e),
            Self::Directory(e) => Some(e.as_ref()),
        }
    }
}
pub(crate) fn lock(p: &Path) -> Result<File, ProfileLockError> {
    private_dir(p).map_err(ProfileLockError::Directory)?;
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(p.join("instance.lock"))
        .map_err(ProfileLockError::Io)?;
    FileExt::try_lock_exclusive(&f).map_err(|e| {
        let expected = fs2::lock_contended_error();
        if let Some(code) = expected.raw_os_error() {
            if e.raw_os_error() == Some(code) {
                return ProfileLockError::InUse;
            }
        } else if e.raw_os_error().is_none() && e.kind() == expected.kind() {
            return ProfileLockError::InUse;
        }
        ProfileLockError::Io(e)
    })?;
    Ok(f)
}
pub fn create(p: &Path, rows: Vec<IndexMessage>) -> Result<(), E> {
    if rows.iter().any(|r| {
        r.chunk
            .e2ee
            .as_ref()
            .is_some_and(|v| v.get("accountKeyB64").is_some())
    }) {
        return Err("this catalog contains a synced vault secret; offline import refuses to copy it into a plain JSON working profile".into());
    }
    new_dir(p)?;
    let imported: Vec<_> = rows
        .iter()
        .map(|r| json!({"messageId":r.msg_id,"chunk":r.chunk}))
        .collect();
    file_json(p, "origin.json", &json!(imported))?;
    let files = rows
        .into_iter()
        .flat_map(|r| r.chunk.files)
        .collect::<Vec<_>>();
    file_json(p, "catalog.json", &json!(files))?;
    Ok(())
}
pub fn read_limited(p: &Path, limit: u64) -> Result<Vec<u8>, E> {
    let mut vec = vec![];
    let f = File::open(p)?;
    if !f.metadata()?.is_file() || f.metadata()?.len() > limit {
        return Err("invalid or oversized input".into());
    }
    f.take(limit + 1).read_to_end(&mut vec)?;
    if vec.len() as u64 > limit {
        return Err("input grew beyond limit".into());
    }
    Ok(vec)
}
pub fn read_message(p: &Path) -> Result<String, E> {
    Ok(String::from_utf8(read_limited(p, 64 * 1024)?)?)
}
pub fn files(p: &Path) -> Result<Vec<TeleFile>, E> {
    Ok(serde_json::from_slice(&read_limited(
        &p.join("catalog.json"),
        LIMIT,
    )?)?)
}
pub fn file_json(p: &Path, name: &str, v: &Value) -> Result<(), E> {
    private_dir(p)?;
    let mut t = tempfile::NamedTempFile::new_in(p)?;
    serde_json::to_writer(&mut t, v)?;
    if t.as_file().metadata()?.len() > LIMIT {
        return Err("local catalog too large".into());
    }
    t.flush()?;
    t.as_file().sync_all()?;
    t.persist(p.join(name))?;
    #[cfg(unix)]
    File::open(p)?.sync_all()?;
    Ok(())
}
pub fn preferences(p: &Path) -> Result<Value, E> {
    let f = p.join("settings.json");
    if !f.try_exists()? {
        return Ok(json!({"theme":"system","language":"en"}));
    }
    Ok(serde_json::from_slice(&read_limited(
        &f,
        PREFERENCES_LIMIT,
    )?)?)
}

// Native desktop preferences are additive; the legacy WebView/Android
// settings protocol continues using its own validation and defaults.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncInterval {
    Manual,
    Seconds15,
    #[default]
    Seconds30,
    Minute,
    Minutes5,
}
impl SyncInterval {
    pub const fn from_millis(value: u64) -> Option<Self> {
        match value {
            0 => Some(Self::Manual),
            15_000 => Some(Self::Seconds15),
            30_000 => Some(Self::Seconds30),
            60_000 => Some(Self::Minute),
            300_000 => Some(Self::Minutes5),
            _ => None,
        }
    }
    pub const fn as_millis(self) -> u64 {
        match self {
            Self::Manual => 0,
            Self::Seconds15 => 15_000,
            Self::Seconds30 => 30_000,
            Self::Minute => 60_000,
            Self::Minutes5 => 300_000,
        }
    }
    pub const fn delay(self) -> Option<std::time::Duration> {
        match self {
            Self::Manual => None,
            other => Some(std::time::Duration::from_millis(other.as_millis())),
        }
    }
}
const WINDOWS_THEMES: &[&str] = &["system", "light", "dark"];
const WINDOWS_LANGUAGES: &[&str] = &[
    "en", "pt-BR", "es", "zh-TW", "zh-CN", "hi", "fr", "id", "ja", "de", "ru",
];

const WINDOWS_BOOLEAN_DEFAULTS: &[(&str, bool)] = &[
    ("startMinimizedToTray", false),
    ("notificationsEnabled", true),
    ("notificationsBackgroundOnly", true),
];

pub(crate) fn windows_preferences(prefs: &Value) -> Result<Value, E> {
    let map = prefs.as_object().ok_or("preferences are not an object")?;
    let theme = map
        .get("theme")
        .and_then(Value::as_str)
        .filter(|value| WINDOWS_THEMES.contains(value))
        .unwrap_or("system");
    let language = map
        .get("language")
        .and_then(Value::as_str)
        .filter(|value| WINDOWS_LANGUAGES.contains(value))
        .unwrap_or("en");
    let sync = map
        .get("syncIntervalMs")
        .and_then(Value::as_u64)
        .and_then(SyncInterval::from_millis)
        .unwrap_or_default()
        .as_millis();
    let mut value = json!({"theme":theme,"language":language,"syncIntervalMs":sync});
    for &(key, default) in WINDOWS_BOOLEAN_DEFAULTS {
        value[key] = Value::Bool(map.get(key).and_then(Value::as_bool).unwrap_or(default));
    }
    Ok(value)
}

/// Merge a single validated namespace member without exposing or overwriting
/// unrelated values, then publish through the existing atomic file writer.
pub(crate) fn set_windows_preference(
    profile: &Path,
    current: &Value,
    key: &str,
    value: &Value,
) -> Result<Value, E> {
    let valid = match key {
        "theme" => value.as_str().is_some_and(|v| WINDOWS_THEMES.contains(&v)),
        "language" => value
            .as_str()
            .is_some_and(|v| WINDOWS_LANGUAGES.contains(&v)),
        "syncIntervalMs" => value.as_u64().and_then(SyncInterval::from_millis).is_some(),
        key => {
            WINDOWS_BOOLEAN_DEFAULTS
                .iter()
                .any(|(name, _)| *name == key)
                && value.is_boolean()
        }
    };
    if !valid {
        return Err("invalid or unsupported Windows preference".into());
    }
    let mut next = current.clone();
    let map = next
        .as_object_mut()
        .ok_or("preferences are not an object")?;
    if map.get(key) == Some(value) {
        return Ok(next);
    }
    map.insert(key.to_owned(), value.clone());
    // Keep the committed document inside the existing loader's bound as well
    // as the writer's overall catalog bound. Preserve the old bytes on failure.
    if serde_json::to_vec(&next)?.len() as u64 > PREFERENCES_LIMIT {
        return Err("updated preferences exceed the profile limit".into());
    }
    file_json(profile, "settings.json", &next)?;
    Ok(next)
}

#[cfg(test)]
mod windows_preferences_tests {
    use super::*;
    #[test]
    fn sync_cadence_has_exact_upstream_presets_and_manual_is_disabled() {
        for ms in [0, 15_000, 30_000, 60_000, 300_000] {
            let interval = SyncInterval::from_millis(ms).unwrap();
            assert_eq!(interval.as_millis(), ms);
            assert_eq!(
                interval.delay().map(|d| d.as_millis()),
                (ms > 0).then_some(ms as u128)
            );
        }
        assert!(SyncInterval::from_millis(30_001).is_none());
        assert_eq!(SyncInterval::default(), SyncInterval::Seconds30);
    }
    #[test]
    fn opaque_fields_survive_native_setting_write() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("profile");
        create(&p, vec![]).unwrap();
        let base = json!({"future":{"x":[1,2,3]},"theme":"system","language":"en"});
        file_json(&p, "settings.json", &base).unwrap();
        let next = set_windows_preference(&p, &base, "syncIntervalMs", &json!(0)).unwrap();
        assert_eq!(windows_preferences(&next).unwrap()["syncIntervalMs"], 0);
        let raw = preferences(&p).unwrap();
        assert_eq!(raw["future"], base["future"]);
        assert_eq!(raw["theme"], "system");
        assert!(set_windows_preference(&p, &next, "syncIntervalMs", &json!("30")).is_err());
        assert!(set_windows_preference(&p, &next, "syncIntervalMs", &json!(100)).is_err());
        assert_eq!(preferences(&p).unwrap(), raw);
    }
    #[test]
    fn preference_write_will_not_make_a_profile_unreadable() {
        let root = tempfile::tempdir().unwrap();
        let p = root.path().join("profile");
        create(&p, vec![]).unwrap();
        let baseline = json!({"future":"a".repeat(4070)});
        file_json(&p, "settings.json", &baseline).unwrap();
        let before = std::fs::read(p.join("settings.json")).unwrap();
        assert!(before.len() as u64 <= PREFERENCES_LIMIT);
        assert!(set_windows_preference(&p, &baseline, "syncIntervalMs", &json!(300000)).is_err());
        assert_eq!(std::fs::read(p.join("settings.json")).unwrap(), before);
        assert_eq!(preferences(&p).unwrap(), baseline);
    }
    #[test]
    fn old_or_bad_boolean_types_get_defaults_without_writing_anything() {
        let base = json!({"startMinimizedToTray":"true","notificationsEnabled":1,"notificationsBackgroundOnly":null,"launchAtLogin":true});
        let view = windows_preferences(&base).unwrap();
        assert_eq!(view["startMinimizedToTray"], false);
        assert_eq!(view["notificationsEnabled"], true);
        assert_eq!(view["notificationsBackgroundOnly"], true);
        assert!(view.get("launchAtLogin").is_none());
        assert_eq!(base["startMinimizedToTray"], "true");
    }
}
