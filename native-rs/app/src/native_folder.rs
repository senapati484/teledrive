//! Bounded import of a selected directory into the local or Telegram drive.
//! Native callers supply capabilities (regular open handles) rather than ambient source paths.
use crate::{E, storage};
use re_teledrive_catalog as cat;
use std::{
    collections::HashSet,
    fs::{File, Metadata},
    io::SeekFrom,
    path::Path,
};
use tempfile::NamedTempFile;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

pub const LOCAL_FOLDER_MAX_ENTRIES: usize = 256;
pub const LOCAL_FOLDER_MAX_DEPTH: usize = 24;
pub const LOCAL_FOLDER_MAX_FILE_BYTES: u64 = 4 * 1024 * 1024 * 1024;
pub const LOCAL_FOLDER_MAX_TOTAL_BYTES: u64 = 8 * 1024 * 1024 * 1024;
const MAX_CATALOG_PATH_BYTES: usize = 8192;
const COPY_BUFFER: usize = 256 * 1024;

pub struct LocalFolderTree {
    /// The selected directory's name, not a path.
    pub root: String,
    /// Entries beneath the root. Parents must be explicit and the order is immaterial.
    pub entries: Vec<LocalFolderEntry>,
}

pub enum LocalFolderEntry {
    Directory {
        components: Vec<String>,
    },
    File {
        components: Vec<String>,
        source: File,
        expected_len: u64,
    },
}
impl LocalFolderEntry {
    fn components(&self) -> &[String] {
        match self {
            Self::Directory { components } | Self::File { components, .. } => components,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalFolderImportReport {
    /// Includes the selected root, even when empty.
    pub folders: usize,
    pub files: usize,
    /// Exact file bytes copied; directories contribute no bytes.
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum LocalFolderImportError {
    /// The destination already has the selected name or descendants.
    DestinationConflict,
    /// Telegram may have accepted files before the catalog was confirmed.
    RemoteUnverified,
    RemoteFileLimit,
    /// Catalog publication may have happened; reopen to check before retrying.
    PublicationUnverified,
}
impl std::fmt::Display for LocalFolderImportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::RemoteUnverified => "check the channel and refresh before retrying",
            Self::RemoteFileLimit => "Telegram documents must be nonempty and at most 2 GiB",
            Self::DestinationConflict => "the destination already contains this name or subtree",
            Self::PublicationUnverified => {
                "folder catalog publication unverified; reopen the profile before retrying"
            }
        })
    }
}
impl std::error::Error for LocalFolderImportError {}

/// The existing native upload name rules also apply to each tree component.
/// The catalog compares canonical NFC/trimmed names but stores their display spelling.
pub fn valid_local_folder_component(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !matches!(name.trim(), "." | "..")
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\'))
}

struct Payload {
    id: String,
    handle: File,
    expected: u64,
    seen: Metadata,
}

pub(crate) struct Plan {
    records: Vec<cat::TeleFile>,
    payloads: Vec<Payload>,
    report: LocalFolderImportReport,
}

/// Conservative portable key: two spellings which compare equal when
/// uppercased cannot be added as separate Windows-facing names. Normalize
/// again in case the uppercase mapping introduced a decomposed sequence.
fn portable_path_key(path: &str) -> String {
    cat::normalize_path(&cat::normalize_path(path).to_uppercase())
}

fn reserved_backup_path(path: &str) -> bool {
    cat::within(&portable_path_key(path), "/TELEDRIVE BACKUPS")
}

pub(crate) fn ordinary_destination(files: &[cat::TeleFile], id: Option<&str>) -> Result<String, E> {
    let Some(id) = id else {
        return Ok("/".into());
    };
    if id.is_empty() || id.len() > 4096 {
        return Err("invalid destination folder identity".into());
    }
    let mut matches = files.iter().filter(|f| f.id() == id);
    let folder = matches.next().ok_or("destination folder not found")?;
    if matches.next().is_some()
        || !folder.active()
        || !folder.is_dir()
        || folder.is_backup()
        || folder.is_encrypted()
        || !valid_local_folder_component(folder.name())
    {
        return Err("destination is not an ordinary writable folder".into());
    }
    let path = folder.full_path();
    if path == "/" || path.len() > MAX_CATALOG_PATH_BYTES || reserved_backup_path(&path) {
        return Err("destination is not an ordinary writable folder".into());
    }

    // A stale/ambiguous item's ID must not permit writes into a deleted,
    // archived, or missing ancestor through an orphaned directory record.
    let key = portable_path_key(&path);
    let mut expected = HashSet::new();
    let mut p = key.as_str();
    loop {
        expected.insert(p);
        p = p.rsplit_once('/').map_or("", |(parent, _)| parent);
        if p.is_empty() {
            break;
        }
    }
    for f in files {
        // In a valid model, every directory in the selected path is the
        // unique ordinary active catalog row for that canonical path.
        if !f.is_dir() && f.name().is_empty() {
            continue;
        }
        let full = portable_path_key(&f.full_path());
        if cat::within(&key, &full) && full != "/" {
            if !f.is_dir()
                || !f.active()
                || f.is_backup()
                || f.is_encrypted()
                || !valid_local_folder_component(f.name())
                || !expected.remove(full.as_str())
            {
                return Err("destination hierarchy is ambiguous or read-only".into());
            }
        }
    }
    if !expected.is_empty() {
        return Err("destination hierarchy is incomplete".into());
    }
    Ok(path)
}

fn add_component(parent: &str, name: &str) -> Result<String, E> {
    if !valid_local_folder_component(name) {
        return Err("invalid folder import name or component".into());
    }
    let path = cat::join_path(parent, name);
    if path.len() > MAX_CATALOG_PATH_BYTES || reserved_backup_path(&path) {
        return Err("folder import path is too long or reserved".into());
    }
    Ok(path)
}

fn observed_source(meta: &Metadata, expected: u64) -> Result<(), E> {
    if !meta.is_file() || meta.len() != expected {
        return Err("folder import source is not the expected regular file".into());
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // A source preflight already excludes reparse points. An opened
        // reparse-point handle is not a regular payload, either.
        if meta.file_attributes() & 0x0400 != 0 {
            return Err("folder import source is a reparse point".into());
        }
    }
    // Don't silently waive change detection if this filesystem cannot
    // supply an ordinary modification timestamp.
    meta.modified()?;
    Ok(())
}

fn source_unchanged(before: &Metadata, after: &Metadata, expected: u64) -> Result<(), E> {
    observed_source(after, expected)?;
    if before.modified()? != after.modified()? {
        return Err("folder import source changed while copying".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if (
            before.dev(),
            before.ino(),
            before.ctime(),
            before.ctime_nsec(),
        ) != (after.dev(), after.ino(), after.ctime(), after.ctime_nsec())
        {
            return Err("folder import source changed while copying".into());
        }
    }
    Ok(())
}

fn directory_record(parent: &str, name: &str, now: u64) -> cat::TeleFile {
    let mut record = cat::folder_record(parent, name, "local", now);
    // Catalog IDs/paths are canonical; display spelling remains as selected.
    record.set("name", name);
    record
}

pub(crate) fn file_record(
    parent: &str,
    name: &str,
    id: &str,
    size: u64,
    now: u64,
) -> cat::TeleFile {
    let mut record = cat::TeleFile(serde_json::Map::new());
    record.set("id", id);
    record.set("name", name);
    record.set("folderPath", parent);
    record.set("size", size);
    record.set(
        "mime",
        mime_guess::from_path(name).first_or_octet_stream().as_ref(),
    );
    record.set("uploadedAt", now);
    record.set("channelId", "local");
    record.set("messageId", 0);
    record.set("nativeBlob", id);
    for key in ["starred", "archived", "trashed"] {
        record.set(key, false);
    }
    record
}

pub(crate) fn plan(
    files: &[cat::TeleFile],
    target_id: Option<&str>,
    tree: LocalFolderTree,
    now: u64,
) -> Result<Plan, E> {
    if tree.entries.len() >= LOCAL_FOLDER_MAX_ENTRIES {
        return Err("folder import has too many entries".into());
    }
    let destination = ordinary_destination(files, target_id)?;
    let root_path = add_component(&destination, &tree.root)?;
    let root_key = portable_path_key(&root_path);
    if files.iter().any(|f| {
        // Include hidden/archived/trashed records and orphaned descendants.
        // Never merge them into the new tree or replace anything by name.
        cat::within(&portable_path_key(&f.full_path()), &root_key)
            || cat::within(&portable_path_key(f.folder_path()), &root_key)
    }) {
        return Err(LocalFolderImportError::DestinationConflict.into());
    }

    let mut report = LocalFolderImportReport {
        folders: 1,
        ..Default::default()
    };
    let mut directories = HashSet::new();
    let mut paths = HashSet::new();
    for entry in &tree.entries {
        let parts = entry.components();
        if parts.is_empty() || parts.len() >= LOCAL_FOLDER_MAX_DEPTH {
            return Err("invalid folder import depth".into());
        }
        let mut path = root_path.clone();
        for part in parts {
            path = add_component(&path, part)?;
        }
        if !paths.insert(portable_path_key(&path)) {
            return Err("the folder import contains conflicting names".into());
        }
        match entry {
            LocalFolderEntry::Directory { components } => {
                directories.insert(components.as_slice());
                report.folders += 1;
            }
            LocalFolderEntry::File { expected_len, .. } => {
                if *expected_len > LOCAL_FOLDER_MAX_FILE_BYTES {
                    return Err("an imported file exceeds the per-file limit".into());
                }
                report.bytes = report
                    .bytes
                    .checked_add(*expected_len)
                    .filter(|n| *n <= LOCAL_FOLDER_MAX_TOTAL_BYTES)
                    .ok_or("folder import exceeds its byte limit")?;
                report.files += 1;
            }
        }
    }
    for entry in &tree.entries {
        let parts = entry.components();
        if parts.len() > 1 && !directories.contains(&parts[..parts.len() - 1]) {
            return Err("folder import is missing an exact parent directory".into());
        }
    }

    let existing_ids = files.iter().map(cat::TeleFile::id).collect::<HashSet<_>>();
    let existing_blob_ids = files
        .iter()
        .map(|f| f.text("nativeBlob"))
        .collect::<HashSet<_>>();
    let mut new_ids = HashSet::<String>::new();
    let mut records = Vec::with_capacity(tree.entries.len() + 1);
    let root = directory_record(&destination, &tree.root, now);
    if existing_ids.contains(root.id()) {
        return Err("the folder import would reuse an existing item identity".into());
    }
    new_ids.insert(root.id().to_owned());
    records.push(root);

    let mut entries = tree.entries;
    entries.sort_by(|a, b| {
        let a = a.components();
        let b = b.components();
        a.len().cmp(&b.len()).then_with(|| a.cmp(b))
    });

    let mut payloads = Vec::with_capacity(report.files);
    for entry in entries {
        let (components, source) = match entry {
            LocalFolderEntry::Directory { components } => (components, None),
            LocalFolderEntry::File {
                components,
                source,
                expected_len,
            } => (components, Some((source, expected_len))),
        };
        let (name, parent_parts) = components
            .split_last()
            .ok_or("invalid folder import entry")?;
        let mut parent = root_path.clone();
        for component in parent_parts {
            parent = cat::join_path(&parent, component);
        }
        let record = if let Some((handle, expected)) = source {
            let id = Uuid::new_v4().to_string();
            if existing_blob_ids.contains(id.as_str()) {
                return Err("the folder import would reuse an existing object identity".into());
            }
            let seen = handle.metadata()?;
            observed_source(&seen, expected)?;
            let record = file_record(&parent, name, &id, expected, now);
            payloads.push(Payload {
                id,
                handle,
                expected,
                seen,
            });
            record
        } else {
            directory_record(&parent, name, now)
        };
        if existing_ids.contains(record.id()) || !new_ids.insert(record.id().to_owned()) {
            return Err("the folder import would reuse an existing item identity".into());
        }
        records.push(record);
    }
    Ok(Plan {
        records,
        payloads,
        report,
    })
}

pub(crate) struct StagedFolder {
    records: Vec<cat::TeleFile>,
    report: LocalFolderImportReport,
}
impl StagedFolder {
    pub(crate) fn count(&self) -> usize {
        self.records.len()
    }

    pub(crate) fn into_catalog_additions(self) -> (Vec<cat::TeleFile>, LocalFolderImportReport) {
        (self.records, self.report)
    }
}

fn ordinary_private_object_dir(path: &Path) -> Result<(), E> {
    storage::private_dir(path)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if std::fs::symlink_metadata(path)?.file_attributes() & 0x0400 != 0 {
            return Err("folder import requires ordinary private object storage".into());
        }
    }
    Ok(())
}
async fn stage_payload(payload: Payload, dir: &Path) -> Result<(String, NamedTempFile), E> {
    let staged = NamedTempFile::new_in(dir).map_err(|_| "cannot stage a private folder payload")?;
    let mut source = tokio::fs::File::from_std(payload.handle);
    let before = source.metadata().await?;
    source_unchanged(&payload.seen, &before, payload.expected)?;
    source.seek(SeekFrom::Start(0)).await?;
    let mut reader = BufReader::with_capacity(COPY_BUFFER, source.take(payload.expected + 1));
    let mut destination = tokio::fs::File::from_std(
        staged
            .reopen()
            .map_err(|_| "cannot reopen the private temporary payload")?,
    );
    let bytes = tokio::io::copy_buf(&mut reader, &mut destination).await?;
    if bytes != payload.expected {
        return Err("folder import source changed size while copying".into());
    }
    let after = reader.into_inner().into_inner().metadata().await?;
    source_unchanged(&before, &after, payload.expected)?;
    destination.flush().await?;
    destination.sync_all().await?;
    Ok((payload.id, staged))
}
/// Only newly generated rows travel with the staged bytes. The existing
/// snapshot is never passed to the sender for modification.
pub(crate) struct UploadBatch {
    pub records: Vec<cat::TeleFile>,
    pub payloads: Vec<(String, NamedTempFile)>,
}

impl UploadBatch {
    pub(crate) fn prepare(&mut self, channel: i64) -> Result<(), E> {
        let mut payloads = self.payloads.iter();
        for row in &mut self.records {
            row.set("channelId", channel.to_string());
            if !row.is_dir() {
                if payloads.next().map(|p| p.0.as_str()) != Some(row.id()) {
                    return Err("missing or mismatched staged payload".into());
                }
                row.0.remove("nativeBlob");
                // Dry-run catalog packing with a worst-case message ID before sending.
                row.set("messageId", i32::MAX);
            }
        }
        if payloads.next().is_some() {
            return Err("unexpected staged payload".into());
        }
        Ok(())
    }

    pub(crate) async fn send(
        mut self,
        mut upload: impl AsyncFnMut(&cat::TeleFile, &Path) -> Result<i32, E>,
    ) -> Result<Vec<cat::TeleFile>, E> {
        for (row, (_, file)) in self
            .records
            .iter_mut()
            .filter(|r| !r.is_dir())
            .zip(self.payloads)
        {
            let id = upload(row, file.path()).await?;
            if id <= 0 {
                return Err("unconfirmed Telegram message".into());
            }
            row.set("messageId", id);
        }
        Ok(self.records)
    }
}

impl Plan {
    pub(crate) async fn stage_remote(
        self,
        profile: &Path,
    ) -> Result<(UploadBatch, LocalFolderImportReport), E> {
        if self
            .payloads
            .iter()
            .any(|p| p.expected == 0 || p.expected > 2 * 1024 * 1024 * 1024)
        {
            return Err(LocalFolderImportError::RemoteFileLimit.into());
        }
        let dir = profile.join("objects");
        ordinary_private_object_dir(profile)?;
        storage::session_dir(&dir)?;
        ordinary_private_object_dir(&dir)?;
        let mut payloads = Vec::with_capacity(self.payloads.len());
        for payload in self.payloads {
            payloads.push(stage_payload(payload, &dir).await?);
        }
        Ok((
            UploadBatch {
                records: self.records,
                payloads,
            },
            self.report,
        ))
    }

    pub(crate) async fn stage(self, profile: &Path) -> Result<StagedFolder, E> {
        ordinary_private_object_dir(profile)?;
        if !self.payloads.is_empty() {
            let dir = profile.join("objects");
            storage::session_dir(&dir)?;
            ordinary_private_object_dir(&dir)?;

            let mut staged = Vec::with_capacity(self.payloads.len());
            for payload in self.payloads {
                staged.push(stage_payload(payload, &dir).await?);
            }
            for (id, _) in &staged {
                match std::fs::symlink_metadata(dir.join(id)) {
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Ok(_) => {
                        return Err("an opaque folder payload identity is already in use".into());
                    }
                    Err(e) => return Err(e.into()),
                }
            }
            // Persist only fully synced tempfiles and never overwrite an object.
            // The profile lock excludes other instances. If a late filesystem
            // failure or external writer races these operations, do not unlink
            // previously published names: they may have been swapped, and there
            // is no portable atomic compare-identity-and-unlink operation.
            for (id, file) in staged {
                file.persist_noclobber(dir.join(id)).map_err(|e| e.error)?;
            }
            #[cfg(unix)]
            {
                File::open(dir)?.sync_all()?;
                // The objects directory itself may have just been created.
                File::open(profile)?.sync_all()?;
            }
        }
        Ok(StagedFolder {
            records: self.records,
            report: self.report,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::native_session::{OwnedConnectionRoute, Session};
    use serde_json::json;
    use std::{
        fs,
        io::{Seek, SeekFrom},
    };

    fn parts(names: &[&str]) -> Vec<String> {
        names.iter().map(|n| n.to_string()).collect()
    }
    fn directory(names: &[&str]) -> LocalFolderEntry {
        LocalFolderEntry::Directory {
            components: parts(names),
        }
    }
    fn file(path: &Path, names: &[&str], expected_len: u64) -> LocalFolderEntry {
        LocalFolderEntry::File {
            components: parts(names),
            source: File::open(path).unwrap(),
            expected_len,
        }
    }
    fn tree(root: &str, entries: Vec<LocalFolderEntry>) -> LocalFolderTree {
        LocalFolderTree {
            root: root.into(),
            entries,
        }
    }

    #[tokio::test]
    async fn telegram_batch_sends_staged_bytes_and_preserves_paths_without_local_ids() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        storage::session_dir(&profile).unwrap();
        let src = tmp.path().join("payload.txt");
        fs::write(&src, b"selected").unwrap();
        let selection = tree(
            "Фото",
            vec![
                file(&src, &["nested", "one.txt"], 8),
                directory(&["empty"]),
                directory(&["nested"]),
            ],
        );
        let (mut batch, report) = plan(&[], None, selection, 123)
            .unwrap()
            .stage_remote(&profile)
            .await
            .unwrap();
        fs::write(&src, b"modified").unwrap();
        batch.prepare(-100123).unwrap();
        let rows = batch
            .send(async |row, path| {
                assert_eq!(row.name(), "one.txt");
                assert_eq!(row.folder_path(), "/Фото/nested");
                assert_eq!(fs::read(path).unwrap(), b"selected");
                Ok(42)
            })
            .await
            .unwrap();
        assert_eq!((report.folders, report.files, report.bytes), (3, 1, 8));
        assert!(
            rows.iter()
                .all(|r| r.text("channelId") == "-100123" && !r.0.contains_key("nativeBlob"))
        );
        assert!(
            rows.iter()
                .any(|r| r.is_dir() && r.full_path() == "/Фото/empty")
        );
        assert_eq!(rows.last().unwrap().number("messageId"), 42);
        assert_eq!(fs::read_dir(profile.join("objects")).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn telegram_batch_stops_on_unconfirmed_message_and_discards_staging() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        storage::session_dir(&profile).unwrap();
        let src = tmp.path().join("payload");
        fs::write(&src, b"content").unwrap();
        let selection = tree(
            "Test",
            vec![
                file(&src, &["a"], 7),
                file(&src, &["b"], 7),
                file(&src, &["c"], 7),
            ],
        );
        let (mut batch, _) = plan(&[], None, selection, 123)
            .unwrap()
            .stage_remote(&profile)
            .await
            .unwrap();
        batch.prepare(-100123).unwrap();
        let mut sent = 0;
        let result = batch
            .send(async |_, _| {
                sent += 1;
                Ok(if sent == 1 { 42 } else { 0 })
            })
            .await;
        assert!(result.is_err());
        assert_eq!(sent, 2);
        assert_eq!(fs::read_dir(profile.join("objects")).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn native_session_imports_unordered_tree_empty_dirs_unicode_and_exact_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let mut s = Session::open(profile.clone(), false, false).await.unwrap();
        s.command(json!({"action":"create_folder","name":"Inbox"}))
            .await
            .unwrap();
        let inbox = s.files()[0].id().to_owned();
        let source = tmp.path().join("payload");
        let zero = tmp.path().join("zero");
        let bytes = b"downloadable\0payload\r\n\xff";
        fs::write(&source, bytes).unwrap();
        fs::write(&zero, []).unwrap();
        let mut held = File::open(&source).unwrap();
        held.seek(SeekFrom::Start(7)).unwrap();

        let report = s
            .import_local_folder(
                tree(
                    "旅行",
                    vec![
                        file(&zero, &["空.txt"], 0),
                        LocalFolderEntry::File {
                            components: parts(&["資料", "уровень", "帰り.bin"]),
                            source: held,
                            expected_len: bytes.len() as u64,
                        },
                        directory(&["資料", "уровень"]),
                        directory(&["пусто"]),
                        directory(&["資料"]),
                    ],
                ),
                Some(&inbox),
            )
            .await
            .unwrap();
        assert_eq!(
            report,
            LocalFolderImportReport {
                folders: 4,
                files: 2,
                bytes: bytes.len() as u64
            }
        );
        let rows = s
            .command(json!({"action":"list","scope":"drive","folderId":inbox}))
            .await
            .unwrap();
        assert_eq!(rows["items"][0]["name"], "旅行");
        let empty_id = s
            .files()
            .iter()
            .find(|f| f.name() == "пусто")
            .unwrap()
            .id()
            .to_owned();
        let rows = s
            .command(json!({"action":"list","scope":"drive","folderId":empty_id}))
            .await
            .unwrap();
        assert_eq!(rows["items"], json!([]));
        let payload = s.files().iter().find(|f| f.name() == "帰り.bin").unwrap();
        let file_id = payload.id().to_owned();
        assert_eq!(payload.folder_path(), "/Inbox/旅行/資料/уровень");
        assert_eq!(payload.text("nativeBlob"), file_id);
        assert_eq!(fs::read(&source).unwrap(), bytes);
        let zero_id = s
            .files()
            .iter()
            .find(|f| f.name() == "空.txt")
            .unwrap()
            .id()
            .to_owned();
        drop(s);

        let mut reopened = Session::open(profile.clone(), false, false).await.unwrap();
        assert_eq!(reopened.files().len(), 7);
        let output = tmp.path().join("download");
        let zero_out = tmp.path().join("download-zero");
        reopened.download_path(&file_id, &output).await.unwrap();
        reopened.download_path(&zero_id, &zero_out).await.unwrap();
        assert_eq!(fs::read(output).unwrap(), bytes);
        assert_eq!(fs::read(zero_out).unwrap(), b"");
        assert_eq!(fs::read_dir(profile.join("objects")).unwrap().count(), 2);
    }

    #[tokio::test]
    async fn a_selected_empty_root_is_a_real_committed_folder_without_any_object_storage() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let mut s = Session::open(profile.clone(), false, false).await.unwrap();
        let report = s
            .import_local_folder(tree("empty", vec![]), None)
            .await
            .unwrap();
        assert_eq!(
            report,
            LocalFolderImportReport {
                folders: 1,
                files: 0,
                bytes: 0
            }
        );
        assert_eq!(s.files()[0].name(), "empty");
        assert!(s.files()[0].is_dir());
        assert!(!profile.join("objects").exists());
        drop(s);
        let reopened = Session::open(profile, false, false).await.unwrap();
        assert_eq!(reopened.files().len(), 1);
        assert_eq!(reopened.files()[0].name(), "empty");
    }

    #[tokio::test]
    async fn collisions_and_invalid_plans_leave_catalog_and_objects_entirely_unchanged() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let mut s = Session::open(profile.clone(), false, false).await.unwrap();
        for title in ["Pack", "café"] {
            s.command(json!({"action":"create_folder","name":title}))
                .await
                .unwrap();
        }
        let catalog = profile.join("catalog.json");
        let before = fs::read(&catalog).unwrap();
        for title in ["pack", " cafe\u{301} "] {
            let error = s
                .import_local_folder(tree(title, vec![]), None)
                .await
                .unwrap_err();
            assert_eq!(
                error.downcast_ref::<LocalFolderImportError>(),
                Some(&LocalFolderImportError::DestinationConflict)
            );
        }
        for invalid in [
            tree("escape", vec![directory(&[".."])]),
            tree("prefix", vec![directory(&["missing", "child"])]),
            tree(
                "names",
                vec![directory(&["Folder"]), directory(&["folder"])],
            ),
            tree(
                "names",
                vec![directory(&["café"]), directory(&["cafe\u{301}"])],
            ),
            tree(
                "exact-parent",
                vec![directory(&["Parent"]), directory(&["parent", "child"])],
            ),
            tree("TeLeDriVe Backups", vec![]),
            tree(
                "too-deep",
                vec![LocalFolderEntry::Directory {
                    components: vec!["x".to_owned(); LOCAL_FOLDER_MAX_DEPTH],
                }],
            ),
            tree(
                "too-many",
                (0..LOCAL_FOLDER_MAX_ENTRIES)
                    .map(|i| LocalFolderEntry::Directory {
                        components: vec![i.to_string()],
                    })
                    .collect(),
            ),
        ] {
            assert!(s.import_local_folder(invalid, None).await.is_err());
        }
        let source = tmp.path().join("payload");
        fs::write(&source, b"a").unwrap();
        for invalid in [
            tree("wrong-len", vec![file(&source, &["x"], 2)]),
            tree(
                "file-cap",
                vec![file(&source, &["x"], LOCAL_FOLDER_MAX_FILE_BYTES + 1)],
            ),
            tree(
                "total-cap",
                vec![
                    file(&source, &["a"], LOCAL_FOLDER_MAX_FILE_BYTES),
                    file(&source, &["b"], LOCAL_FOLDER_MAX_FILE_BYTES),
                    file(&source, &["c"], 1),
                ],
            ),
        ] {
            assert!(s.import_local_folder(invalid, None).await.is_err());
        }
        assert_eq!(fs::read(&catalog).unwrap(), before);
        assert_eq!(s.files().len(), 2);
        assert!(!profile.join("objects").exists());

        let archived = s.files()[0].id().to_owned();
        s.command(json!({"action":"archive","id":archived,"archived":true}))
            .await
            .unwrap();
        let archived_catalog = fs::read(&catalog).unwrap();
        assert!(
            s.import_local_folder(tree("child", vec![]), Some(&archived))
                .await
                .is_err()
        );
        assert_eq!(fs::read(&catalog).unwrap(), archived_catalog);
    }

    #[tokio::test]
    async fn all_bytes_are_staged_before_naming_and_no_existing_payload_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let s = Session::open(profile.clone(), false, false).await.unwrap();
        let first = tmp.path().join("source-a");
        let second = tmp.path().join("source-b");
        fs::write(&first, b"A").unwrap();
        fs::write(&second, b"B").unwrap();
        let p = plan(
            s.files(),
            None,
            tree(
                "tree",
                vec![file(&first, &["a"], 1), file(&second, &["b"], 1)],
            ),
            1,
        )
        .unwrap();
        fs::write(&second, b"changed").unwrap();
        assert!(p.stage(&profile).await.is_err());
        let objects = profile.join("objects");
        assert_eq!(fs::read_dir(&objects).unwrap().count(), 0);
        assert_eq!(fs::read(profile.join("catalog.json")).unwrap(), b"[]");

        let p = plan(
            s.files(),
            None,
            tree(
                "tree",
                vec![file(&first, &["a"], 1), file(&second, &["b"], 7)],
            ),
            1,
        )
        .unwrap();
        let collision = objects.join(&p.payloads[1].id);
        fs::write(&collision, b"foreign").unwrap();
        assert!(p.stage(&profile).await.is_err());
        assert_eq!(fs::read(&collision).unwrap(), b"foreign");
        assert_eq!(fs::read_dir(&objects).unwrap().count(), 1);
        assert_eq!(fs::read(profile.join("catalog.json")).unwrap(), b"[]");
    }

    #[tokio::test]
    async fn ambiguous_commit_keeps_staged_objects_but_never_changes_in_memory_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let mut s = Session::open(profile.clone(), false, false).await.unwrap();
        let catalog = profile.join("catalog.json");
        fs::remove_file(&catalog).unwrap();
        fs::create_dir(&catalog).unwrap();
        let source = tmp.path().join("source");
        fs::write(&source, b"retained").unwrap();
        let error = s
            .import_local_folder(tree("folder", vec![file(&source, &["payload"], 8)]), None)
            .await
            .unwrap_err();
        assert_eq!(
            error.downcast_ref::<LocalFolderImportError>(),
            Some(&LocalFolderImportError::PublicationUnverified)
        );
        assert!(s.files().is_empty());
        assert!(catalog.is_dir());
        let mut files = fs::read_dir(profile.join("objects")).unwrap();
        assert_eq!(
            fs::read(files.next().unwrap().unwrap().path()).unwrap(),
            b"retained"
        );
        assert!(files.next().is_none());
    }

    #[tokio::test]
    async fn recovery_disallows_import_before_tree_or_handles_are_examined() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("live-recovery");
        let mut s = Session::open_native_configured(profile.clone(), true, true, |_| {
            Err::<OwnedConnectionRoute, _>("synthetic unavailable route".into())
        })
        .await
        .unwrap();
        let error = s
            .import_local_folder(tree("invalid/name", vec![]), Some("invalid"))
            .await
            .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("only in the offline local drive")
        );
        assert!(!profile.join("objects").exists());
        assert_eq!(
            s.command(json!({"action":"state"})).await.unwrap()["auth"],
            "unavailable"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn import_never_reopens_the_selected_source_path() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = tmp.path().join("profile");
        let mut s = Session::open(profile, false, false).await.unwrap();
        let original_path = tmp.path().join("selected");
        fs::write(&original_path, b"original").unwrap();
        let selected = file(&original_path, &["leaf"], 8);
        fs::rename(&original_path, tmp.path().join("moved")).unwrap();
        fs::write(&original_path, b"replaced").unwrap();
        s.import_local_folder(tree("root", vec![selected]), None)
            .await
            .unwrap();
        let id = s
            .files()
            .iter()
            .find(|f| f.name() == "leaf")
            .unwrap()
            .id()
            .to_owned();
        let destination = tmp.path().join("download");
        s.download_path(&id, &destination).await.unwrap();
        assert_eq!(fs::read(destination).unwrap(), b"original");
        assert_eq!(fs::read(original_path).unwrap(), b"replaced");
    }
}
