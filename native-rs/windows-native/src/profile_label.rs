//! Optional user-supplied names for the local account switcher.
use crate::app_lock::Policy;
use std::{
    fs,
    io::{self, Write},
    path::Path,
};

const FILE: &str = "profile-label.txt";

fn is_valid(value: &str) -> bool {
    value.chars().count() <= 40
        && !value.chars().any(|c| {
            c.is_control() || matches!(c, '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        })
}

/// Never reveal a name when the lock state cannot be established.
pub(crate) fn visible(profile: &Path) -> Option<String> {
    if !profile.symlink_metadata().ok()?.is_dir() || Policy::load(profile).ok()?.method().is_some()
    {
        return None;
    }
    let path = profile.join(FILE);
    let meta = path.symlink_metadata().ok()?;
    if !meta.is_file() || meta.len() > 160 {
        return None;
    }
    let value = fs::read_to_string(path).ok()?;
    (is_valid(&value) && !value.trim().is_empty()).then_some(value)
}

/// Atomically replace the local label, or clear it on blank input.
pub(crate) fn save(profile: &Path, value: &str) -> io::Result<()> {
    if !is_valid(value) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid profile label",
        ));
    }
    let value = value.trim();
    let path = profile.join(FILE);
    if value.is_empty() {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            result => result,
        };
    }
    let mut tmp = tempfile::NamedTempFile::new_in(profile)?;
    tmp.write_all(value.as_bytes())?;
    tmp.as_file().sync_all()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locked_or_unreadable_policy_hides_the_label() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        save(root, "  Работа  ").unwrap();
        assert_eq!(visible(root).as_deref(), Some("Работа"));

        let mut lock = Policy::default();
        lock.device();
        lock.save(root).unwrap();
        assert!(visible(root).is_none());
        fs::write(root.join("app-lock.json"), "{").unwrap();
        assert!(visible(root).is_none());
    }

    #[test]
    fn invalid_edits_keep_the_old_label_and_blank_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        save(root, "Personal").unwrap();
        for bad in ["a\tb", "a\u{202e}b", &"я".repeat(41)] {
            assert!(save(root, bad).is_err());
            assert_eq!(visible(root).as_deref(), Some("Personal"));
        }
        save(root, " ").unwrap();
        assert!(visible(root).is_none());
    }
}
