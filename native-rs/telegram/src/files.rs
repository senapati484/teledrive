use crate::{Error, Result, StorageChannel, Telegram};
use grammers_client::{
    InputMessage,
    types::{Media, Message},
};
use re_teledrive_transfer::{Config, Control, PartError, async_download};
use std::{ops::Range, path::Path};
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use tokio::sync::RwLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    pub name: String,
    pub mime: Option<String>,
    pub size: u64,
}
impl RemoteFile {
    pub(crate) fn from_message(m: &Message) -> Option<Self> {
        match m.media()? {
            Media::Document(d) => Some(Self {
                name: d.name().to_owned(),
                mime: d.mime_type().map(str::to_owned),
                size: u64::try_from(d.size()).ok()?,
            }),
            _ => None,
        }
    }
}
pub fn validate_range(size: u64, range: Option<Range<u64>>) -> Result<Range<u64>> {
    let r = range.unwrap_or(0..size);
    if r.start > r.end || r.end > size {
        return Err(Error::Invalid("requested range is outside the document"));
    }
    Ok(r)
}
impl Telegram {
    fn transfer_ready(&self) -> std::result::Result<(), PartError> {
        let guard = self
            .transfer_cooldown
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(remaining) =
            guard.and_then(|x| x.checked_duration_since(std::time::Instant::now()))
        {
            return Err(PartError::RetryAfter(remaining));
        }
        Ok(())
    }
    pub(crate) fn record_wait(&self, e: &grammers_client::InvocationError) {
        if let grammers_client::InvocationError::Rpc(r) = e {
            if r.code == 420 {
                if let Some(secs) = r.value {
                    let until = std::time::Instant::now() + Duration::from_secs(u64::from(secs));
                    let mut guard = self
                        .transfer_cooldown
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    *guard = Some(guard.map_or(until, |old| old.max(until)));
                }
            }
        }
    }
    fn classify(&self, e: grammers_client::InvocationError) -> PartError {
        self.record_wait(&e);
        part_error(e)
    }
    pub(crate) fn start_transfer(&self) -> Result<()> {
        self.transfer_ready()
            .map_err(|e| Error::Transfer(re_teledrive_transfer::Error::Remote(e)))
    }
    pub async fn upload_stream<R: AsyncRead + Unpin>(
        &self,
        c: &StorageChannel,
        source: &mut R,
        size: u64,
        name: &str,
        mime: &str,
        caption: &str,
    ) -> Result<i32> {
        if name.is_empty() || name.contains(['/', '\\', '\0']) {
            return Err(Error::Invalid("provide a file basename, not a path"));
        }
        if size > 4 * 1024 * 1024 * 1024 {
            return Err(Error::Invalid("segment this file before uploading it"));
        }
        let size = usize::try_from(size)
            .map_err(|_| Error::Invalid("document is too large for platform"))?;
        size.checked_add(512 * 1024 - 1)
            .ok_or(Error::Invalid("upload too large for this platform"))?;
        self.start_transfer()?;
        let mut exact = source.take(size as u64);
        let upload = self
            .download_client
            .upload_stream(&mut exact, size, name.to_owned())
            .await
            .map_err(|e| {
                if let Some(rpc) = e
                    .get_ref()
                    .and_then(|inner| inner.downcast_ref::<grammers_client::InvocationError>())
                {
                    self.record_wait(rpc);
                }
                Error::Io(e)
            })?;
        if exact.limit() != 0 {
            return Err(Error::Invalid("source file shortened during upload"));
        }
        let msg = InputMessage::new()
            .text(caption)
            .mime_type(mime)
            .file(upload)
            .silent(true);
        self.start_transfer()?;
        Ok(self
            .download_client
            .send_message(c.peer, msg)
            .await
            .map_err(|e| {
                self.record_wait(&e);
                Error::Protocol(e)
            })?
            .id())
    }
    pub async fn upload_file(
        &self,
        c: &StorageChannel,
        path: impl AsRef<Path>,
        name: &str,
        mime: &str,
        caption: &str,
    ) -> Result<i32> {
        let mut file = tokio::fs::File::open(path).await?;
        let meta = file.metadata().await?;
        if !meta.is_file() {
            return Err(Error::Invalid("upload source must be a regular file"));
        }
        self.upload_stream(c, &mut file, meta.len(), name, mime, caption)
            .await
    }
    /// Write exactly the half-open range, or the entire document. No shell, temporary file,
    /// externally supplied URL, or whole-file allocation. The caller owns cancellation and commit.
    pub async fn download_to<W: AsyncWrite + Unpin>(
        &self,
        c: &StorageChannel,
        id: i32,
        range: Option<Range<u64>>,
        writer: &mut W,
    ) -> Result<u64> {
        self.download_controlled(
            c,
            id,
            range,
            writer,
            &Config::default(),
            &Control::default(),
        )
        .await
    }
    /// Supply a cancel/pause control for the queue UI, and an optional bounded transfer window.
    pub async fn download_controlled<W: AsyncWrite + Unpin>(
        &self,
        c: &StorageChannel,
        id: i32,
        range: Option<Range<u64>>,
        writer: &mut W,
        cfg: &Config,
        control: &Control,
    ) -> Result<u64> {
        if control.is_cancelled() {
            return Err(Error::Transfer(re_teledrive_transfer::Error::Cancelled));
        }
        cfg.validate().map_err(Error::Transfer)?;
        self.start_transfer()?;
        let msg = self
            .download_client
            .get_messages_by_id(c.peer, &[id])
            .await
            .map_err(|e| {
                self.record_wait(&e);
                Error::Protocol(e)
            })?
            .into_iter()
            .flatten()
            .next()
            .ok_or(Error::Invalid("message not found"))?;
        let Some(Media::Document(doc)) = msg.media() else {
            return Err(Error::Invalid("message contains no document"));
        };
        let size =
            u64::try_from(doc.size()).map_err(|_| Error::Invalid("invalid document size"))?;
        let range = validate_range(size, range)?;
        let state = RwLock::new((0u64, Arc::new(doc)));
        let state = &state;
        let client = &self.download_client;
        let metrics = async_download(
            size,
            range,
            writer,
            cfg,
            control,
            |offset, chunk| async move {
                self.transfer_ready()?;
                let part = i32::try_from(offset / (chunk as u64))
                    .map_err(|_| PartError::Fatal("range offset too large".into()))?;
                let (version, document) = {
                    let lock = state.read().await;
                    (lock.0, Arc::clone(&lock.1))
                };
                let mut dl = client
                    .iter_download(&*document)
                    .chunk_size(chunk as i32)
                    .skip_chunks(part);
                let bytes = match dl.next().await {
                    // Re-fetch at most once per part. Do not switch documents after an edit.
                    Err(e) if e.is("FILE_REFERENCE_EXPIRED") || e.is("FILE_REFERENCE_*") => {
                        let updated = {
                            let mut lock = state.write().await;
                            if version == lock.0 {
                                let fresh = client
                                    .get_messages_by_id(c.peer, &[id])
                                    .await
                                    .map_err(|e| self.classify(e))?
                                    .into_iter()
                                    .flatten()
                                    .next()
                                    .and_then(|m| m.media());
                                let Some(Media::Document(new)) = fresh else {
                                    return Err(PartError::Fatal(
                                        "source document is no longer available".into(),
                                    ));
                                };
                                if document.id() != new.id() || document.size() != new.size() {
                                    return Err(PartError::Fatal("source document changed".into()));
                                }
                                lock.1 = Arc::new(new);
                                lock.0 += 1;
                            }
                            Arc::clone(&lock.1)
                        };
                        client
                            .iter_download(&*updated)
                            .chunk_size(chunk as i32)
                            .skip_chunks(part)
                            .next()
                            .await
                            .map_err(|e| self.classify(e))?
                    }
                    other => other.map_err(|e| self.classify(e))?,
                };
                bytes.ok_or_else(|| PartError::Fatal("truncated Telegram document".into()))
            },
        )
        .await
        .map_err(Error::Transfer)?;
        Ok(metrics.bytes)
    }
}

fn part_error(e: grammers_client::InvocationError) -> PartError {
    use grammers_client::InvocationError as E;
    match &e {
        E::Rpc(r) if r.code == 420 && r.value.is_some() => {
            PartError::RetryAfter(Duration::from_secs(u64::from(r.value.unwrap_or(0))))
        }
        E::Rpc(r) if r.code >= 500 => PartError::Transient(e.to_string()),
        E::Io(io)
            if matches!(
                io.kind(),
                std::io::ErrorKind::TimedOut
                    | std::io::ErrorKind::ConnectionReset
                    | std::io::ErrorKind::Interrupted
                    | std::io::ErrorKind::ConnectionAborted
            ) =>
        {
            PartError::Transient(e.to_string())
        }
        _ => PartError::Fatal(e.to_string()),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn rpc(code: i32, name: &str, value: Option<u32>) -> grammers_client::InvocationError {
        grammers_client::InvocationError::Rpc(grammers_mtsender::RpcError {
            code,
            name: name.into(),
            value,
            caused_by: None,
        })
    }
    #[test]
    fn preserves_telegram_wait_and_does_not_retry_auth() {
        assert!(
            matches!(part_error(rpc(420,"FLOOD_WAIT",Some(480))),PartError::RetryAfter(d) if d==Duration::from_secs(480))
        );
        assert!(matches!(
            part_error(rpc(420, "FLOOD", None)),
            PartError::Fatal(_)
        ));
        assert!(matches!(
            part_error(rpc(403, "CHANNEL_PRIVATE", None)),
            PartError::Fatal(_)
        ));
        assert!(matches!(
            part_error(rpc(500, "INTERNAL", None)),
            PartError::Transient(_)
        ));
    }
}
