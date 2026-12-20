//! Confirmed Telegram mirror of completed, non-excluded local snapshots.
use super::*;
use re_teledrive::native_session::{Session, SessionError};
use ring::rand::{SecureRandom, SystemRandom};

struct Item {
    source: Source,
    relative: PathBuf,
    destination: String,
    stamp: String,
    hash: String,
    object: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirror_is_opt_in_scoped_and_does_not_publish_removed_or_excluded_sources() {
        let (_tmp, engine, source) = super::super::tests::setup();
        fs::write(source.join("a.txt"), b"example").unwrap();
        let view = engine.add_source(&source).unwrap();
        assert_eq!(view.mirror_channel, None);
        assert!(engine.set_cleanup(true).is_err());
        engine.set_mirror(Some(42)).unwrap();
        engine.run(&AtomicBool::new(false)).unwrap();
        assert!(engine.mirror_plan(43).is_err());
        let items = engine.mirror_plan(42).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].destination.ends_with("/1-source/a.txt"));
        assert!(engine.verified_object(&items[0]).is_ok());
        assert!(engine.set_cleanup(true).unwrap().cleanup);
        assert!(!engine.set_exclusions(vec!["*.txt".into()]).unwrap().cleanup);
        assert!(engine.mirror_plan(42).unwrap().is_empty());
        engine.remove_source(1).unwrap();
        assert!(engine.mirror_plan(42).unwrap().is_empty());
        assert_eq!(fs::read(source.join("a.txt")).unwrap(), b"example");
    }
    #[cfg(windows)]
    #[test]
    fn cleanup_rejects_changed_sources_cancellation_and_retired_consent() {
        let (_tmp, engine, source) = super::super::tests::setup();
        let path = source.join("a.txt");
        fs::write(&path, b"example").unwrap();
        engine.add_source(&source).unwrap();
        engine.set_mirror(Some(42)).unwrap();
        engine.set_cleanup(true).unwrap();
        let flag = AtomicBool::new(false);
        engine.run(&flag).unwrap();
        let items = engine.mirror_plan(42).unwrap();
        assert!(
            engine
                .cleanup_verified(42, &items[0], &AtomicBool::new(true))
                .is_err()
        );
        fs::write(&path, b"changed").unwrap();
        assert!(engine.cleanup_verified(42, &items[0], &flag).is_err());
        engine.set_mirror(None).unwrap();
        assert!(engine.cleanup_verified(42, &items[0], &flag).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"changed");
    }
}

impl BackupEngine {
    pub(crate) fn set_mirror(&self, channel: Option<i64>) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let mut config = self.config()?;
        if channel.is_some() && config.device.is_empty() {
            let mut random = [0; 8];
            SystemRandom::new()
                .fill(&mut random)
                .map_err(|_| bad("device identity generation failed"))?;
            config.device = format!("{:016x}", u64::from_le_bytes(random));
        }
        config.mirror_channel = channel;
        config.cleanup = false;
        self.write_config(&config)?;
        self.view_config(config)
    }

    pub(crate) fn set_cleanup(&self, enabled: bool) -> io::Result<BackupView> {
        let _guard = self.lock()?;
        let mut config = self.config()?;
        if enabled && (config.mirror_channel.is_none() || config.sources.is_empty()) {
            return Err(bad("select a destination and folders first"));
        }
        config.cleanup = enabled;
        self.write_config(&config)?;
        self.view_config(config)
    }

    fn mirror_plan(&self, channel: i64) -> io::Result<Vec<Item>> {
        let _guard = self.lock()?;
        let _protected = self.prepare(false)?;
        let config = self.config()?;
        if config.mirror_channel != Some(channel) {
            return Err(bad("backup channel changed"));
        }
        let excludes = exclusion_set(&config.exclusions)?;
        let manifest = ManifestStore::new(self.base()).load(CHANNEL)?;
        let mut items = Vec::new();
        for (path, entry) in manifest.entries {
            if entry.source_missing {
                continue;
            }
            let Some(root) = config
                .sources
                .iter()
                .find(|s| Some(s.id) == entry.extra.get("nativeSourceId").and_then(|v| v.as_u64()))
            else {
                continue;
            };
            let relative = Path::new(&path)
                .strip_prefix(&root.path)
                .map_err(|_| bad("invalid source path"))?;
            if relative.as_os_str().is_empty()
                || relative
                    .components()
                    .any(|c| !matches!(c,Component::Normal(n) if plain_name(n)))
            {
                return Err(bad("invalid relative path"));
            }
            if relative.ancestors().any(|p| {
                excludes.is_match(p)
                    || p.file_name()
                        .is_some_and(|n| excludes.is_match(Path::new(n)))
            }) {
                continue;
            }
            let destination = format!(
                "Windows-{}/{}-{}/{}",
                config.device,
                root.id,
                root.path
                    .file_name()
                    .and_then(OsStr::to_str)
                    .ok_or_else(|| bad("invalid root"))?,
                relative.to_string_lossy().replace('\\', "/")
            );
            items.push(Item {
                source: root.clone(),
                relative: relative.to_owned(),
                destination,
                stamp: entry
                    .extra
                    .get("nativeSourceStamp")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| bad("missing source stamp"))?
                    .to_owned(),
                hash: entry.hash.ok_or_else(|| bad("missing object digest"))?,
                object: entry.message_id,
            });
        }
        Ok(items)
    }

    fn verified_object(&self, item: &Item) -> io::Result<File> {
        use std::io::Seek;
        let dir = open_chain(&self.base().join(OBJECTS))?;
        let mut file = open_regular(
            &dir.file,
            OsStr::new(&format!("{:020}.snapshot", item.object)),
        )?;
        if content_sha256(&file)? != item.hash {
            return Err(bad("damaged snapshot"));
        }
        file.rewind()?;
        Ok(file)
    }

    pub(crate) async fn mirror(
        &self,
        session: &mut Session,
        channel: i64,
        cleanup: bool,
        cancel: &Arc<AtomicBool>,
    ) -> Result<(), SessionError> {
        let engine = self.clone();
        let items = tokio::task::spawn_blocking(move || engine.mirror_plan(channel)).await??;
        for item in items {
            if is_cancelled(cancel) {
                return Err(interrupted().into());
            }
            let engine = self.clone();
            let (item, file) = tokio::task::spawn_blocking(move || {
                engine.verified_object(&item).map(|file| (item, file))
            })
            .await??;
            if is_cancelled(cancel) {
                return Err(interrupted().into());
            }
            session
                .mirror_backup(channel, &item.destination, &item.hash, file, cleanup)
                .await?;
            if cleanup && !is_cancelled(cancel) {
                let engine = self.clone();
                let flag = Arc::clone(cancel);
                tokio::task::spawn_blocking(move || engine.cleanup_verified(channel, &item, &flag))
                    .await??;
            }
        }
        Ok(())
    }

    #[cfg(not(windows))]
    fn cleanup_verified(
        &self,
        _channel: i64,
        _item: &Item,
        _cancel: &AtomicBool,
    ) -> io::Result<()> {
        Err(bad("cleanup requires Windows file handles"))
    }

    #[cfg(windows)]
    fn cleanup_verified(&self, channel: i64, item: &Item, cancel: &AtomicBool) -> io::Result<()> {
        use cap_primitives::fs::OpenOptionsExt;
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            DELETE, FILE_DISPOSITION_INFO, FILE_GENERIC_READ, FILE_SHARE_READ, FileDispositionInfo,
            SetFileInformationByHandle,
        };
        let _guard = self.lock()?;
        let config = self.config()?;
        if !config.cleanup
            || config.mirror_channel != Some(channel)
            || !config.sources.iter().any(|s| {
                s.id == item.source.id
                    && s.identity == item.source.identity
                    && s.path == item.source.path
            })
        {
            return Err(bad("backup consent changed"));
        }
        let root = self.check_source(&item.source.path)?;
        if root.identity() != item.source.identity {
            return Err(bad("source replaced"));
        }
        let mut dirs = vec![root.file];
        let mut components = item.relative.components();
        let Some(Component::Normal(leaf)) = components.next_back() else {
            return Err(bad("invalid file name"));
        };
        for part in components {
            let Component::Normal(name) = part else {
                return Err(bad("invalid path"));
            };
            let dir = open_directory(dirs.last().ok_or_else(|| bad("missing root"))?, name)?;
            let id = directory_identity(&dir)?;
            if id.volume != item.source.identity.volume || self.protection.contains(&id) {
                return Err(bad("invalid source directory"));
            }
            dirs.push(dir);
        }
        let mut options = OpenOptions::new();
        options
            .read(true)
            .access_mode(FILE_GENERIC_READ | DELETE)
            .share_mode(FILE_SHARE_READ)
            ._cap_fs_ext_follow(FollowSymlinks::No);
        let file = open(
            dirs.last().ok_or_else(|| bad("missing directory"))?,
            Path::new(leaf),
            &options,
        )?;
        if source_stamp(&file)?.3 != item.stamp
            || content_sha256(&file)? != item.hash
            || source_stamp(&file)?.3 != item.stamp
            || is_cancelled(cancel)
        {
            return Err(bad("source changed or cancelled"));
        }
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: the live, exclusive-for-write handle identifies the same
        // regular file we just hashed. Windows copies this sized input synchronously.
        if unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileDispositionInfo,
                (&raw const info).cast(),
                u32::try_from(size_of::<FILE_DISPOSITION_INFO>())
                    .map_err(|_| bad("invalid disposition size"))?,
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}
