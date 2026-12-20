// SPDX-License-Identifier: GPL-3.0-only
//! Bounded, no-follow inspection of one explicitly selected local directory.
//! The upload stage receives handles, not paths it would have to reopen.

use crate::backup_engine::{
    FileIdentity, OpenedDirectory, directory_identity, identity, open_chain, open_directory,
    open_regular,
};
use cap_std::fs::Dir;
use re_teledrive::native_session::{
    LOCAL_FOLDER_MAX_DEPTH, LOCAL_FOLDER_MAX_ENTRIES, LOCAL_FOLDER_MAX_FILE_BYTES,
    LOCAL_FOLDER_MAX_TOTAL_BYTES, LocalFolderEntry, LocalFolderTree, valid_local_folder_component,
};
use std::{collections::HashSet, ffi::OsStr, fmt, fs::File, path::Path};

const MAX_VIRTUAL_PATH_BYTES: usize = 4096;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FolderSourceError {
    UnsafeSource,
    UnsafeProfile,
    ProtectedOverlap,
    InvalidName,
    Alias,
    Limit,
    CannotRead,
}
impl fmt::Display for FolderSourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::UnsafeSource => {
                "Select an ordinary local folder, not a drive, network path, or link"
            }
            Self::UnsafeProfile => "Could not verify the private application profile",
            Self::ProtectedOverlap => "The selected folder overlaps protected application data",
            Self::InvalidName => "A selected name cannot be imported without changing it",
            Self::Alias => "The selected folder contains a linked or aliased item",
            Self::Limit => "The selected folder exceeds the local upload limit",
            Self::CannotRead => "Could not read the complete selected folder",
        })
    }
}
impl std::error::Error for FolderSourceError {}

/// A successful preflight includes every directory (even empty) and every
/// ordinary file under the explicitly selected root. Any unsupported item or
/// inaccessible subtree drops every provisional handle with no source writes.
pub(crate) fn preflight(
    source: &Path,
    profile: &Path,
) -> Result<LocalFolderTree, FolderSourceError> {
    let source_text = source.to_str().ok_or(FolderSourceError::UnsafeSource)?;
    if source_text
        .split(['/', '\\'])
        .any(|s| matches!(s, "." | ".."))
    {
        return Err(FolderSourceError::UnsafeSource);
    }
    let selected = open_chain(source).map_err(|_| FolderSourceError::UnsafeSource)?;
    if selected.chain.len() < 2 {
        return Err(FolderSourceError::UnsafeSource);
    }
    let profile = open_chain(profile).map_err(|_| FolderSourceError::UnsafeProfile)?;
    let protected = vec![profile];
    #[cfg(windows)]
    let protected = {
        let mut protected = protected;
        if let Some(store) = default_native_store()? {
            protected.push(store);
        }
        protected
    };
    if protected
        .iter()
        .any(|p| p.chain.contains(&selected.identity()) || selected.chain.contains(&p.identity()))
    {
        return Err(FolderSourceError::ProtectedOverlap);
    }

    let actual = actual_selected_path(&selected)?;
    let name = actual.file_name().ok_or(FolderSourceError::InvalidName)?;
    let root = checked_name(name)?.to_owned();
    let source_mount = mount_id(&selected.file)?;
    let mut scan = Walk {
        discovered: 1, // root is part of the transaction and the limits
        entries: Vec::new(),
        byte_count: 0,
        volume: selected.identity().volume,
        source_mount,
        protected,
        seen: HashSet::from([selected.identity()]),
    };
    scan.tree(&selected.file, &mut Vec::new(), root.len() + 1)?;
    Ok(LocalFolderTree {
        root,
        entries: scan.entries,
    })
}

struct Walk {
    discovered: usize,
    entries: Vec<LocalFolderEntry>,
    byte_count: u64,
    volume: u64,
    source_mount: Option<u64>,
    protected: Vec<OpenedDirectory>,
    seen: HashSet<FileIdentity>,
}
impl Walk {
    fn tree(
        &mut self,
        directory: &File,
        components: &mut Vec<String>,
        path_bytes: usize,
    ) -> Result<(), FolderSourceError> {
        let dir = directory
            .try_clone()
            .map(Dir::from_std_file)
            .map_err(|_| FolderSourceError::CannotRead)?;
        let mut names = Vec::new();
        let mut aliases = HashSet::new();
        for item in dir.entries().map_err(|_| FolderSourceError::CannotRead)? {
            if self.discovered >= LOCAL_FOLDER_MAX_ENTRIES
                || components.len() + 2 > LOCAL_FOLDER_MAX_DEPTH
            {
                return Err(FolderSourceError::Limit);
            }
            self.discovered += 1;
            let name = item.map_err(|_| FolderSourceError::CannotRead)?.file_name();
            let decoded = checked_name(&name)?;
            // Some Windows folders can be configured case-sensitive. Their
            // siblings must still be unambiguous for ordinary Windows export.
            if !aliases.insert(re_teledrive_catalog::normalized_name(decoded).to_lowercase()) {
                return Err(FolderSourceError::Alias);
            }
            names.push((decoded.to_owned(), name));
        }
        names.sort_unstable_by(|(a, _), (b, _)| a.cmp(b));

        for (name, leaf) in names {
            let next_bytes = path_bytes
                .checked_add(name.len() + 1)
                .ok_or(FolderSourceError::Limit)?;
            if next_bytes > MAX_VIRTUAL_PATH_BYTES {
                return Err(FolderSourceError::Limit);
            }
            let metadata = dir
                .symlink_metadata(&leaf)
                .map_err(|_| FolderSourceError::CannotRead)?;
            if metadata.is_symlink() || reparse_point(&metadata) {
                return Err(FolderSourceError::Alias);
            }
            components.push(name);
            if metadata.is_dir() {
                let child = open_directory(directory, &leaf)
                    .map_err(|_| FolderSourceError::UnsafeSource)?;
                let id = directory_identity(&child).map_err(|_| FolderSourceError::UnsafeSource)?;
                self.check_handle(&child, id)?;
                self.entries.push(LocalFolderEntry::Directory {
                    components: components.clone(),
                });
                self.tree(&child, components, next_bytes)?;
            } else if metadata.is_file() {
                let source = open_regular(directory, &leaf).map_err(|e| {
                    if e.kind() == std::io::ErrorKind::InvalidInput {
                        FolderSourceError::Alias
                    } else {
                        FolderSourceError::UnsafeSource
                    }
                })?;
                let current = source
                    .metadata()
                    .map_err(|_| FolderSourceError::CannotRead)?;
                let (id, links) =
                    identity(&source, &current).map_err(|_| FolderSourceError::CannotRead)?;
                if !current.is_file() || links != 1 {
                    return Err(FolderSourceError::Alias);
                }
                self.check_handle(&source, id)?;
                let expected_len = current.len();
                self.byte_count = self
                    .byte_count
                    .checked_add(expected_len)
                    .ok_or(FolderSourceError::Limit)?;
                if expected_len > LOCAL_FOLDER_MAX_FILE_BYTES
                    || self.byte_count > LOCAL_FOLDER_MAX_TOTAL_BYTES
                {
                    return Err(FolderSourceError::Limit);
                }
                self.entries.push(LocalFolderEntry::File {
                    components: components.clone(),
                    source,
                    expected_len,
                });
            } else {
                return Err(FolderSourceError::UnsafeSource);
            }
            components.pop();
        }
        Ok(())
    }

    fn check_handle(&mut self, file: &File, id: FileIdentity) -> Result<(), FolderSourceError> {
        if self.protected.iter().any(|p| p.chain.contains(&id)) {
            return Err(FolderSourceError::ProtectedOverlap);
        }
        if id.volume != self.volume || mount_id(file)? != self.source_mount || !self.seen.insert(id)
        {
            return Err(FolderSourceError::Alias);
        }
        Ok(())
    }
}

fn checked_name(name: &OsStr) -> Result<&str, FolderSourceError> {
    let name = name.to_str().ok_or(FolderSourceError::InvalidName)?;
    if !valid_local_folder_component(name)
        || name.encode_utf16().count() > 255
        || matches!(name, "." | "..")
        || name.ends_with('.')
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*')
        })
        || name.trim() != name
    {
        return Err(FolderSourceError::InvalidName);
    }
    let head = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    if matches!(
        head.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || head
        .strip_prefix("COM")
        .or_else(|| head.strip_prefix("LPT"))
        .is_some_and(|n| {
            matches!(
                n,
                "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
    {
        return Err(FolderSourceError::InvalidName);
    }
    Ok(name)
}

fn reparse_point(metadata: &cap_std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    {
        let _ = metadata;
        false
    }
}

#[cfg(target_os = "linux")]
fn mount_id(file: &File) -> Result<Option<u64>, FolderSourceError> {
    use std::{mem::MaybeUninit, os::fd::AsRawFd};
    let mut out = MaybeUninit::<libc::statx>::zeroed();
    // A valid, already-open handle; AT_EMPTY_PATH reads metadata for that
    // handle rather than resolving any new pathname. This also detects bind
    // mounts using the same filesystem/device ID as their selected parent.
    let stat = unsafe {
        libc::statx(
            file.as_raw_fd(),
            c"".as_ptr(),
            libc::AT_EMPTY_PATH,
            libc::STATX_MNT_ID,
            out.as_mut_ptr(),
        )
    };
    if stat != 0 {
        return Err(FolderSourceError::UnsafeSource);
    }
    let out = unsafe { out.assume_init() };
    if out.stx_mask & libc::STATX_MNT_ID == 0 {
        return Err(FolderSourceError::UnsafeSource);
    }
    Ok(Some(out.stx_mnt_id))
}
#[cfg(not(target_os = "linux"))]
fn mount_id(_file: &File) -> Result<Option<u64>, FolderSourceError> {
    Ok(None)
}

#[cfg(not(windows))]
fn actual_selected_path(
    selected: &OpenedDirectory,
) -> Result<std::path::PathBuf, FolderSourceError> {
    Ok(selected.path.clone())
}

#[cfg(windows)]
fn actual_selected_path(
    selected: &OpenedDirectory,
) -> Result<std::path::PathBuf, FolderSourceError> {
    use std::{
        ffi::OsString,
        os::windows::ffi::OsStringExt,
        os::windows::io::AsRawHandle,
        path::{Component, PathBuf, Prefix},
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW, VOLUME_NAME_DOS,
    };
    fn components(path: &Path) -> Result<(u8, Vec<String>), FolderSourceError> {
        let mut parts = path.components();
        let drive = match parts.next() {
            Some(Component::Prefix(p)) => match p.kind() {
                Prefix::Disk(d) | Prefix::VerbatimDisk(d) => d.to_ascii_uppercase(),
                _ => return Err(FolderSourceError::Alias),
            },
            _ => return Err(FolderSourceError::Alias),
        };
        if parts.next() != Some(Component::RootDir) {
            return Err(FolderSourceError::Alias);
        }
        let names = parts
            .map(|p| match p {
                Component::Normal(s) => s
                    .to_str()
                    .map(str::to_lowercase)
                    .ok_or(FolderSourceError::InvalidName),
                _ => Err(FolderSourceError::Alias),
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok((drive, names))
    }
    let mut wide = vec![0u16; 32_768];
    // Read the normalized DOS path of the held directory handle; no path is
    // reopened. Buffer length is exactly the number of writable WCHARs.
    let len = unsafe {
        GetFinalPathNameByHandleW(
            selected.file.as_raw_handle(),
            wide.as_mut_ptr(),
            wide.len() as u32,
            FILE_NAME_NORMALIZED | VOLUME_NAME_DOS,
        )
    } as usize;
    if len == 0 || len >= wide.len() {
        return Err(FolderSourceError::Alias);
    }
    let actual = PathBuf::from(OsString::from_wide(&wide[..len]));
    // Normal casing differences are harmless; 8.3, volume aliases, and
    // unexpected alternate path components are not silently renamed.
    if components(&actual)? != components(&selected.path)? {
        return Err(FolderSourceError::Alias);
    }
    Ok(actual)
}

/// Even when the current profile is custom, don't ingest another default
/// native account or offline profile from the app's standard data root.
#[cfg(windows)]
fn default_native_store() -> Result<Option<OpenedDirectory>, FolderSourceError> {
    use crate::backup_engine::known_local_app_data;
    use std::io::ErrorKind;
    let local = known_local_app_data().map_err(|_| FolderSourceError::UnsafeProfile)?;
    let name = OsStr::new("RE-TeleDrive Native");
    let dir = local
        .file
        .try_clone()
        .map(Dir::from_std_file)
        .map_err(|_| FolderSourceError::UnsafeProfile)?;
    match dir.symlink_metadata(name) {
        Ok(m) if m.is_dir() && !m.is_symlink() && !reparse_point(&m) => {
            open_chain(&local.path.join(name))
                .map(Some)
                .map_err(|_| FolderSourceError::UnsafeProfile)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        _ => Err(FolderSourceError::UnsafeProfile),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, io::Read, path::PathBuf};

    fn setup() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().canonicalize().unwrap();
        let source = path.join("Папка");
        let profile = path.join("profile");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&profile).unwrap();
        (tmp, source, profile)
    }

    #[test]
    fn exact_unicode_names_nested_and_empty_folders_with_open_file_data() {
        let (_temp, source, profile) = setup();
        let sub = source.join("Архив");
        fs::create_dir(&sub).unwrap();
        fs::create_dir(sub.join("空")).unwrap();
        let name = "re\u{301}sume\u{301}.bin"; // intentionally decomposed, retained verbatim
        let payload = sub.join(name);
        fs::write(&payload, b"hello\x00\xff").unwrap();
        let tree = preflight(&source, &profile).unwrap();
        assert_eq!(tree.root, "Папка");
        assert_eq!(tree.entries.len(), 3);
        assert!(
            matches!(&tree.entries[0], LocalFolderEntry::Directory { components } if components == &["Архив"])
        );
        let mut got_empty = false;
        let mut got_file = false;
        for entry in tree.entries {
            match entry {
                LocalFolderEntry::Directory { components } if components == ["Архив", "空"] =>
                {
                    got_empty = true;
                }
                LocalFolderEntry::File {
                    components,
                    mut source,
                    expected_len,
                } => {
                    assert_eq!(components, ["Архив", name]);
                    assert_eq!(expected_len, 7);
                    let mut bytes = Vec::new();
                    source.read_to_end(&mut bytes).unwrap();
                    assert_eq!(bytes, b"hello\x00\xff");
                    got_file = true;
                }
                _ => {}
            }
        }
        assert!(got_empty && got_file);
        assert_eq!(fs::read(payload).unwrap(), b"hello\x00\xff");
        assert!(profile.read_dir().unwrap().next().is_none());
    }

    #[test]
    fn empty_root_and_protected_profile_overlaps() {
        let (_temp, source, profile) = setup();
        let tree = preflight(&source, &profile).unwrap();
        assert_eq!(tree.root, "Папка");
        assert!(tree.entries.is_empty());
        for candidate in [profile.as_path(), profile.parent().unwrap()] {
            assert!(matches!(
                preflight(candidate, &profile),
                Err(FolderSourceError::ProtectedOverlap)
            ));
        }
        let inside = profile.join("private");
        fs::create_dir(&inside).unwrap();
        assert!(matches!(
            preflight(&inside, &profile),
            Err(FolderSourceError::ProtectedOverlap)
        ));
        assert!(matches!(
            preflight(Path::new("relative"), &profile),
            Err(FolderSourceError::UnsafeSource)
        ));
        let root = source.ancestors().last().unwrap();
        assert!(matches!(
            preflight(root, &profile),
            Err(FolderSourceError::UnsafeSource)
        ));
    }

    #[test]
    fn unlinked_hardlink_is_not_relabelled_or_read() {
        let (_temp, source, profile) = setup();
        let target = profile.join("do-not-read");
        fs::write(&target, b"outside selection").unwrap();
        let link = source.join("linked-data");
        fs::hard_link(&target, &link).unwrap();
        fs::write(source.join("ordinary"), b"keep ordinary").unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Alias)
        ));
        assert_eq!(fs::read(&target).unwrap(), b"outside selection");
        assert_eq!(fs::read(link).unwrap(), b"outside selection");
        assert_eq!(fs::read(source.join("ordinary")).unwrap(), b"keep ordinary");
    }

    #[cfg(unix)]
    #[test]
    fn symlink_failures_are_all_or_nothing_and_do_not_redirect() {
        use std::os::unix::fs::symlink;
        let (_temp, source, profile) = setup();
        fs::write(source.join("normal"), b"valid").unwrap();
        let dir_link = source.join("substitute");
        symlink(&profile, &dir_link).unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Alias)
        ));
        assert!(matches!(
            preflight(&dir_link, &profile),
            Err(FolderSourceError::UnsafeSource)
        ));
        fs::remove_file(&dir_link).unwrap();
        symlink(profile.join("nonexistent"), &dir_link).unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Alias)
        ));
        assert_eq!(fs::read(source.join("normal")).unwrap(), b"valid");
        assert_eq!(profile.read_dir().unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn normalization_and_case_aliases_reject_without_overwriting() {
        let (_temp, source, profile) = setup();
        let upper = source.join("Rapport");
        let lower = source.join("rapport");
        fs::write(&upper, b"upper").unwrap();
        fs::write(&lower, b"lower").unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Alias)
        ));
        assert_eq!(fs::read(&upper).unwrap(), b"upper");
        assert_eq!(fs::read(&lower).unwrap(), b"lower");
        fs::remove_file(upper).unwrap();
        fs::write(source.join("é"), b"composed").unwrap();
        fs::write(source.join("e\u{301}"), b"decomposed").unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Alias)
        ));
    }

    #[test]
    fn unsupported_names_are_never_sanitized() {
        for name in [
            "",
            ".",
            "..",
            "folder.",
            " leading",
            "trailing ",
            "a:b",
            "a/b",
            "a\\b",
            "COM1.txt",
            "lpt².data",
            "con .txt",
            "NUL",
            "a\n",
            "x?y",
        ] {
            assert_eq!(
                checked_name(OsStr::new(name)),
                Err(FolderSourceError::InvalidName)
            );
        }
        assert_eq!(checked_name(OsStr::new("Фото 2026")), Ok("Фото 2026"));
        assert_eq!(checked_name(OsStr::new("e\u{301}")), Ok("e\u{301}"));
    }

    #[test]
    fn entry_and_depth_caps_include_the_selected_root() {
        let (_temp, source, profile) = setup();
        for i in 1..LOCAL_FOLDER_MAX_ENTRIES {
            fs::create_dir(source.join(format!("empty{i:03}"))).unwrap();
        }
        assert_eq!(
            preflight(&source, &profile).unwrap().entries.len(),
            LOCAL_FOLDER_MAX_ENTRIES - 1
        );
        fs::create_dir(source.join("overflow")).unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Limit)
        ));

        let (_second, source, profile) = setup();
        let mut deepest = source.clone();
        for _ in 1..LOCAL_FOLDER_MAX_DEPTH {
            deepest = deepest.join("a");
            fs::create_dir(&deepest).unwrap();
        }
        assert_eq!(
            preflight(&source, &profile).unwrap().entries.len(),
            LOCAL_FOLDER_MAX_DEPTH - 1
        );
        fs::create_dir(deepest.join("a")).unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Limit)
        ));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn sparse_per_file_and_aggregate_caps_are_validated_without_reading_bytes() {
        let (_temp, source, profile) = setup();
        let one = source.join("one");
        let two = source.join("two");
        let three = source.join("three");
        for p in [&one, &two] {
            File::create(p)
                .unwrap()
                .set_len(LOCAL_FOLDER_MAX_FILE_BYTES)
                .unwrap();
        }
        assert_eq!(preflight(&source, &profile).unwrap().entries.len(), 2);
        fs::write(&three, b"1").unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Limit)
        ));
        fs::remove_file(two).unwrap();
        File::create(&one)
            .unwrap()
            .set_len(LOCAL_FOLDER_MAX_FILE_BYTES + 1)
            .unwrap();
        assert!(matches!(
            preflight(&source, &profile),
            Err(FolderSourceError::Limit)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn held_source_not_substituted_after_selection() {
        let (_temp, source, profile) = setup();
        let path = source.join("payload");
        fs::write(&path, b"before selection").unwrap();
        let mut tree = preflight(&source, &profile).unwrap();
        fs::rename(&path, source.join("old")).unwrap();
        fs::write(&path, b"should not be read").unwrap();
        let LocalFolderEntry::File {
            source: mut held, ..
        } = tree.entries.pop().unwrap()
        else {
            panic!("preflight did not hold an ordinary file");
        };
        let mut content = Vec::new();
        held.read_to_end(&mut content).unwrap();
        assert_eq!(content, b"before selection");
        assert_eq!(fs::read(path).unwrap(), b"should not be read");
    }
}
