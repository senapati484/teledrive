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
    Ok(serde_json::from_slice(&read_limited(&f, 4096)?)?)
}
