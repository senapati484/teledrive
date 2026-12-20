//! Device backup publication. Local paths never enter a Telegram caption.
use super::*;
use re_teledrive_content::backup::content_sha256;

fn plan(
    files: &mut Vec<cat::TeleFile>,
    relative: &str,
    hash: &str,
    channel: &str,
    size: u64,
) -> Result<(cat::TeleFile, Option<i32>), E> {
    let mut parts = relative.split('/');
    let name = parts.next_back().ok_or("empty backup path")?;
    if !relative.split('/').all(|part| {
        !part.is_empty()
            && part.trim() == part
            && !matches!(part, "." | "..")
            && !part.contains('\\')
            && !part.chars().any(char::is_control)
    }) {
        return Err("invalid backup path".into());
    }
    let mut parent = String::from("/");
    for part in std::iter::once("TeleDrive Backups").chain(parts) {
        let folder = cat::folder_record(&parent, part, channel, now());
        parent = folder.full_path();
        if let Some(found) = files
            .iter()
            .find(|f| f.full_path() == parent || f.id() == folder.id())
        {
            if !found.active()
                || !found.is_dir()
                || found.full_path() != parent
                || found.text("channelId") != channel
            {
                return Err("backup folder conflict".into());
            }
        } else {
            files.push(folder);
        }
    }
    let path = cat::join_path(&parent, name);
    if let Some(existing) = files.iter().find(|f| {
        f.active()
            && !f.is_dir()
            && f.text("channelId") == channel
            && f.text("nativeBackupPath") == path
            && f.text("hash") == hash
            && f.number("size") == size
            && f.is_backup()
    }) {
        return Ok((
            existing.clone(),
            Some(i32::try_from(existing.number("messageId"))?),
        ));
    }
    let mut row = native_folder::file_record(
        &parent,
        name,
        &uuid::Uuid::new_v4().to_string(),
        size,
        now(),
    );
    row.0.remove("nativeBlob");
    row.set("nativeBackupPath", path);
    row.set("hash", hash);
    row.set("channelId", channel);
    row.set("messageId", i32::MAX);
    if files.iter().any(|f| f.full_path() == row.full_path()) {
        let (stem, ext) = name
            .rfind('.')
            .filter(|i| *i > 0)
            .map_or((name, ""), |i| name.split_at(i));
        row.set("name", format!("{stem} ({}){ext}", row.id()));
    }
    Ok((row, None))
}

impl App {
    pub(crate) async fn mirror_backup(
        &mut self,
        channel_id: i64,
        relative: &str,
        hash: &str,
        file: std::fs::File,
        verify: bool,
    ) -> Result<(), E> {
        self.check_ready()?;
        let binding = self
            .native_write_binding
            .filter(|b| b.channel_id == channel_id && b.level == NativeWriteLevel::Full)
            .ok_or("backup drive changed")?;
        if !self.can_native_upload()
            || hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid backup".into());
        }
        let tg = Arc::clone(self.telegram.as_ref().ok_or("offline")?);
        let (channel, head) = Self::verify_native_bound_catalog(&tg, binding).await?;
        if !head.iter().flat_map(|m| &m.chunk.files).eq(&self.files) {
            return Err("sync before backup".into());
        }
        let mut source = tokio::fs::File::from_std(file);
        let size = source.metadata().await?.len();
        if size == 0 || size > 4 * 1024 * 1024 * 1024u64 {
            return Err("unsupported document size".into());
        }
        let mut next = self.files.clone();
        let (mut row, existing) = plan(&mut next, relative, hash, &channel_id.to_string(), size)?;
        let id = if let Some(id) = existing {
            id
        } else {
            next.push(row.clone());
            cat::prepare_commit(&head, &next, now())?;
            let caption = format!("teledrive_file:{}", json!({"folder":row.folder_path()}));
            let id = tg
                .upload_stream(
                    &channel,
                    &mut source,
                    size,
                    row.name(),
                    row.mime(),
                    &caption,
                )
                .await?;
            if id <= 0 {
                return Err("upload not confirmed".into());
            }
            row.set("messageId", id);
            next.pop();
            next.push(row);
            self.snapshot = head;
            self.save(next).await?;
            id
        };
        if tg
            .message(&channel, id)
            .await?
            .and_then(|m| m.file)
            .is_none_or(|d| d.size != size)
        {
            return Err("missing remote backup".into());
        }
        if verify {
            let mut temp = tokio::fs::File::from_std(tempfile::tempfile_in(&self.profile)?);
            if tg.download_to(&channel, id, None, &mut temp).await? != size {
                return Err("short read-back".into());
            }
            temp.flush().await?;
            let mut file = temp.into_std().await;
            let digest = tokio::task::spawn_blocking(move || {
                use std::io::Seek;
                file.rewind()?;
                content_sha256(file)
            })
            .await??;
            if digest != hash {
                return Err("remote backup hash mismatch".into());
            }
            let (_, latest) = Self::verify_native_bound_catalog(&tg, binding).await?;
            if !latest.iter().flat_map(|m| &m.chunk.files).eq(&self.files) {
                return Err("backup catalog changed".into());
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn changed_backup_appends_a_version_and_reuses_identical_payloads() {
        let mut files = Vec::new();
        let path = "Windows-7/photos/image.jpg";
        let (mut row, existing) = plan(&mut files, path, "first", "42", 12).unwrap();
        assert!(existing.is_none());
        assert!(row.is_backup());
        row.set("messageId", 51);
        files.push(row.clone());
        assert_eq!(
            plan(&mut files, path, "first", "42", 12).unwrap().1,
            Some(51)
        );
        let (version, id) = plan(&mut files, path, "second", "42", 12).unwrap();
        assert!(id.is_none());
        assert_ne!(version.full_path(), row.full_path());
        assert!(version.name().ends_with(".jpg"));
        assert!(plan(&mut files, "../bad", "a", "42", 1).is_err());
    }
}
