//! Build a selection ZIP without buffering entire Telegram documents.
use super::{Session, SessionError, TeleFile};
use std::{collections::HashSet, path::Path};
use tokio::io::duplex;
use tokio_util::io::SyncIoBridge;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

fn entries<'a>(
    files: &'a [TeleFile],
    ids: &[String],
) -> Result<Vec<(String, &'a TeleFile)>, SessionError> {
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    if ids.is_empty() || selected.len() != ids.len() {
        return Err("empty or duplicate selection".into());
    }
    let mut roots = HashSet::new();
    let mut found = HashSet::new();
    for f in files.iter().filter(|f| selected.contains(f.id())) {
        if !found.insert(f.id()) || f.flag("trashed") {
            return Err("unavailable selection".into());
        }
        if f.is_dir() {
            roots.insert(f.full_path());
        }
    }
    if found != selected {
        return Err("selection changed".into());
    }
    let mut names = HashSet::new();
    let mut result = Vec::new();
    for f in files {
        // Use the outermost selected ancestor. Selecting both a folder and
        // a child must not add the child twice or flatten the tree.
        let path = f.full_path();
        let parent = path
            .match_indices('/')
            .skip(1)
            .map(|(i, _)| &path[..i])
            .find(|p| roots.contains(*p));
        let name = if let Some(root) = parent.filter(|_| f.active()) {
            &path[root.rfind('/').map_or(0, |i| i + 1)..]
        } else if selected.contains(f.id()) {
            f.name()
        } else {
            continue;
        };
        if f.is_encrypted()
            || name.split('/').any(|part| {
                !super::valid_local_folder_component(part)
                    || part.contains(':')
                    || part.ends_with(['.', ' '])
            })
            || f.name().contains('/')
            || !names.insert(name.to_uppercase())
        {
            return Err("unsafe, encrypted or conflicting archive entry".into());
        }
        result.push((name.to_owned(), f));
    }
    Ok(result)
}

impl Session {
    /// Save the entire selection to a new ZIP file or leave no final output.
    pub async fn download_zip(&self, ids: &[String], path: &Path) -> Result<(), SessionError> {
        let (dir, destination) = self.download_target(path)?;
        let items = entries(self.files(), ids)?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        let mut zip = ZipWriter::new(tmp.reopen()?);
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        for (name, item) in items {
            if item.is_dir() {
                zip.add_directory(name, options)?;
                continue;
            }
            let size = item.number("size");
            let (reader, mut output) = duplex(256 * 1024);
            // ZIP needs a synchronous seekable writer. The bounded pipe keeps
            // backpressure on the existing checked local/Telegram stream.
            let worker = tokio::task::spawn_blocking(move || -> Result<_, SessionError> {
                zip.start_file(name, options.large_file(size >= u32::MAX as u64))?;
                let n = std::io::copy(&mut SyncIoBridge::new(reader), &mut zip)?;
                if n != size {
                    return Err("incomplete archive entry".into());
                }
                Ok(zip)
            });
            let copied = self.app.native_copy(item, &mut output, None).await;
            drop(output);
            zip = worker.await??;
            copied?;
        }
        tokio::task::spawn_blocking(move || -> Result<(), SessionError> {
            zip.finish()?.sync_all()?;
            Ok(())
        })
        .await??;
        tmp.persist_noclobber(destination)?;
        #[cfg(unix)]
        std::fs::File::open(dir)?.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use re_teledrive_catalog::folder_record;
    use std::{fs, io::Read};

    #[test]
    fn refuses_unsafe_or_ambiguous_zip_names() {
        for name in ["..", "a\\b", "C:bad", "bad."] {
            let row = folder_record("/", name, "local", 1);
            assert!(entries(&[row.clone()], &[row.id().into()]).is_err());
        }
        let a = folder_record("/one", "Data", "local", 1);
        let b = folder_record("/two", "data", "local", 1);
        let ids = [a.id().to_owned(), b.id().to_owned()];
        assert!(entries(&[a, b], &ids).is_err());
    }

    #[tokio::test]
    async fn selection_zip_keeps_nested_bytes_and_empty_folders_without_overwriting() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let mut s = Session::open(base.join("profile"), false, false)
            .await
            .unwrap();
        s.command(serde_json::json!({"action":"create_folder","name":"Фото"}))
            .await
            .unwrap();
        let folder = s.files()[0].id().to_owned();
        s.command(serde_json::json!({"action":"create_folder","name":"Empty"}))
            .await
            .unwrap();
        let source = base.join("image.bin");
        let data = vec![42u8; 600_000];
        fs::write(&source, &data).unwrap();
        s.upload_path(&source, Some(&folder)).await.unwrap();
        let ids = s
            .files()
            .iter()
            .map(|f| f.id().to_owned())
            .collect::<Vec<_>>();
        let dest = base.join("output.zip");
        s.download_zip(&ids, &dest).await.unwrap();
        assert!(s.download_zip(&ids, &dest).await.is_err());
        assert!(
            s.download_zip(&ids, &base.join("profile/output.zip"))
                .await
                .is_err()
        );
        let mut zip = zip::ZipArchive::new(fs::File::open(&dest).unwrap()).unwrap();
        assert_eq!(zip.len(), 3);
        assert!(zip.by_name("Empty/").unwrap().is_dir());
        let mut bytes = vec![];
        zip.by_name("Фото/image.bin")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, data);
        let failed = base.join("failed.zip");
        fs::remove_dir_all(base.join("profile/objects")).unwrap();
        assert!(s.download_zip(&ids, &failed).await.is_err());
        assert!(!failed.exists());
    }
}
