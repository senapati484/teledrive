//! Opt-in, journal-compatible copy-on-write on ONE explicitly selected private channel.
use super::{E, native_session::NativeWriteIssue};
use re_teledrive_catalog::{
    CommitError, IndexMessage, IndexStore, TeleFile, commit_catalog, decode_chunk_strict,
    select_snapshot,
};
use re_teledrive_telegram::{StorageChannel, StorageMessage, Telegram};
use std::collections::{BTreeMap, BTreeSet};
pub(crate) struct Backend<'a> {
    pub(crate) tg: &'a Telegram,
    pub(crate) channel: &'a StorageChannel,
}
fn failure(e: impl std::fmt::Display) -> CommitError {
    CommitError::Transport(e.to_string())
}
fn candidate(m: StorageMessage) -> Result<Option<IndexMessage>, CommitError> {
    let text = m.text.trim();
    if !(text.starts_with("teledrive_index")
        || (text.starts_with('{') && text.contains("\"teledrive_index\"")))
    {
        return Ok(None);
    }
    let chunk = decode_chunk_strict(text)?;
    Ok(Some(IndexMessage {
        msg_id: i64::from(m.id),
        edited_at: u64::try_from(m.date_unix).unwrap_or(0) * 1000,
        chunk,
    }))
}
impl IndexStore for Backend<'_> {
    async fn read_index(&mut self) -> Result<Vec<IndexMessage>, CommitError> {
        let mut items = BTreeMap::new();
        let mut before = None;
        let mut finished = false;
        for _ in 0..100 {
            let page = self
                .tg
                .history(self.channel, before, 100)
                .await
                .map_err(failure)?;
            if page.is_empty() {
                finished = true;
                break;
            }
            let end = page.last().unwrap().id;
            if before.is_some_and(|p| end >= p) {
                return Err(CommitError::Invalid("history cursor did not advance"));
            }
            before = Some(end);
            let count = page.len();
            for m in page {
                if let Some(r) = candidate(m)? {
                    items.insert(r.msg_id, r);
                }
            }
            if count < 100 {
                finished = true;
                break;
            }
        }
        if !finished {
            return Err(CommitError::Invalid(
                "complete history unavailable; writes disabled",
            ));
        }
        let sats: BTreeSet<_> = items
            .values()
            .flat_map(|r| r.chunk.chunk_msg_ids.iter().flatten().copied())
            .filter(|id| !items.contains_key(id))
            .collect();
        for id in sats {
            let m = self
                .tg
                .message(self.channel, i32::try_from(id).map_err(failure)?)
                .await
                .map_err(failure)?;
            if let Some(m) = m
                && let Some(r) = candidate(m)?
            {
                items.insert(id, r);
            }
        }
        Ok(items.into_values().collect())
    }
    async fn post_index(&mut self, text: String) -> Result<i64, CommitError> {
        self.tg
            .publish_text(self.channel, &text)
            .await
            .map(i64::from)
            .map_err(failure)
    }
    async fn pin_index(&mut self, id: i64) -> Result<(), CommitError> {
        self.tg
            .pin(self.channel, i32::try_from(id).map_err(failure)?)
            .await
            .map_err(failure)
    }
}
pub async fn load(t: &Telegram) -> Result<(StorageChannel, Vec<IndexMessage>), E> {
    let id = std::env::var("TELEDRIVE_CHANNEL_ID")
        .map_err(|_| "writable mode requires an explicit existing owned channel ID")?
        .parse::<i64>()?;
    let c = t
        .find_storage(Some(id))
        .await?
        .filter(|c| c.id == id && c.is_creator() && c.is_private_broadcast())
        .ok_or("not the owner of the selected private channel")?;
    let mut b = Backend { tg: t, channel: &c };
    let data = b.read_index().await?;
    let snap = select_snapshot(&data).ok_or("no complete writable index")?;
    if !snap.iter().all(|r| r.chunk.version <= 3) {
        return Err("unsupported catalog version".into());
    }
    Ok((c, snap))
}
/// Exact lookup only. Unlike automatic read-only discovery, never rank or
/// examine an alternate storage channel when the chosen ID is missing.
pub(crate) async fn owned_native_channel(
    t: &Telegram,
    id: i64,
) -> Result<StorageChannel, NativeWriteIssue> {
    match t.select_channel(&id.to_string()).await {
        Ok(c) if c.id == id && c.is_creator() && c.is_private_broadcast() => Ok(c),
        Ok(_) | Err(re_teledrive_telegram::Error::Invalid(_)) => {
            Err(NativeWriteIssue::OwnershipRequired)
        }
        Err(_) => Err(NativeWriteIssue::VerificationUnavailable),
    }
}

fn native_snapshot(data: &[IndexMessage]) -> Result<Vec<IndexMessage>, NativeWriteIssue> {
    let snap = select_snapshot(data).ok_or(NativeWriteIssue::CatalogUnavailable)?;
    if snap.is_empty()
        || !snap
            .iter()
            .all(|r| r.chunk.version <= 3 && r.chunk.e2ee.is_none())
    {
        return Err(NativeWriteIssue::CatalogUnavailable);
    }
    Ok(snap)
}

/// Read and validate, never post/pin/initialize. In-app enablement does not
/// advertise writes for encrypted or incomplete preview catalogs.
pub(crate) async fn load_native_owned(
    t: &Telegram,
    id: i64,
) -> Result<(StorageChannel, Vec<IndexMessage>), NativeWriteIssue> {
    let c = owned_native_channel(t, id).await?;
    let mut b = Backend { tg: t, channel: &c };
    let snapshot = inspect_native_catalog(&mut b).await?;
    Ok((c, snapshot))
}

async fn inspect_native_catalog<S: IndexStore>(
    store: &mut S,
) -> Result<Vec<IndexMessage>, NativeWriteIssue> {
    let data = store
        .read_index()
        .await
        .map_err(|_| NativeWriteIssue::CatalogUnavailable)?;
    native_snapshot(&data)
}

pub async fn save(
    t: &Telegram,
    c: &StorageChannel,
    base: &[IndexMessage],
    files: &[TeleFile],
) -> Result<Vec<IndexMessage>, E> {
    let mut b = Backend { tg: t, channel: c };
    let r = commit_catalog(&mut b, base, files, crate::host::timestamp()).await?;
    if matches!(r.pin_state, re_teledrive_catalog::PinState::Failed(_)) {
        eprintln!(
            "Catalog was published and verified, but could not be pinned. Check channel permissions."
        );
    }
    Ok(r.snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use re_teledrive_catalog::IndexChunk;

    #[tokio::test]
    async fn enabling_access_can_inspect_the_catalog_without_posting_or_pinning() {
        struct ReadOnlyWitness(usize);
        impl IndexStore for ReadOnlyWitness {
            async fn read_index(&mut self) -> Result<Vec<IndexMessage>, CommitError> {
                self.0 += 1;
                Ok(vec![IndexMessage {
                    msg_id: 1,
                    edited_at: 1,
                    chunk: IndexChunk::new(0, 1, Vec::new()),
                }])
            }
            async fn post_index(&mut self, _: String) -> Result<i64, CommitError> {
                panic!("enabling writes must never post an index")
            }
            async fn pin_index(&mut self, _: i64) -> Result<(), CommitError> {
                panic!("enabling writes must never pin an index")
            }
        }
        let mut read = ReadOnlyWitness(0);
        assert_eq!(inspect_native_catalog(&mut read).await.unwrap().len(), 1);
        assert_eq!(read.0, 1);
    }

    #[test]
    fn enabling_native_writes_requires_a_complete_supported_unencrypted_catalog() {
        let record = |chunk| IndexMessage {
            msg_id: 1,
            edited_at: 1,
            chunk,
        };
        assert!(matches!(
            native_snapshot(&[]),
            Err(NativeWriteIssue::CatalogUnavailable)
        ));
        let incomplete = IndexChunk::new(0, 2, Vec::new());
        assert!(matches!(
            native_snapshot(&[record(incomplete)]),
            Err(NativeWriteIssue::CatalogUnavailable)
        ));
        let plain = IndexChunk::new(0, 1, Vec::new());
        assert_eq!(native_snapshot(&[record(plain.clone())]).unwrap().len(), 1);
        let mut encrypted = plain;
        encrypted.e2ee = Some(serde_json::json!({"synthetic": true}));
        assert!(matches!(
            native_snapshot(&[record(encrypted)]),
            Err(NativeWriteIssue::CatalogUnavailable)
        ));
    }
}
