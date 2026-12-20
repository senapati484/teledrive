//! Opt-in, journal-compatible copy-on-write on ONE explicitly selected private channel.
use super::{
    E,
    native_session::{NativeWriteIssue, NativeWriteLevel},
};
use re_teledrive_catalog::{
    CommitError, IndexMessage, IndexStore, TeleFile, commit_catalog, current_write_snapshot,
    decode_chunk_strict, select_snapshot,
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
impl Backend<'_> {
    pub(crate) async fn history(
        &self,
        mut observe: impl FnMut(&StorageMessage) + Send,
    ) -> Result<Vec<IndexMessage>, CommitError> {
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
            let Some(end) = page.last().map(|m| m.id) else {
                break;
            };
            if before.is_some_and(|p| end >= p) {
                return Err(CommitError::Invalid("history cursor did not advance"));
            }
            before = Some(end);
            let count = page.len();
            for m in page {
                observe(&m);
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
}
impl IndexStore for Backend<'_> {
    async fn read_index(&mut self) -> Result<Vec<IndexMessage>, CommitError> {
        self.history(|_| {}).await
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

fn classify_catalog_error(error: CommitError) -> NativeWriteIssue {
    match error {
        CommitError::Transport(_) => NativeWriteIssue::CatalogReadFailed,
        CommitError::Conflict
        | CommitError::NoCompleteSnapshot
        | CommitError::Invalid(
            "complete history unavailable; writes disabled" | "history cursor did not advance",
        ) => NativeWriteIssue::CatalogIncomplete,
        _ => NativeWriteIssue::CatalogUnsupported,
    }
}

fn native_snapshot(
    data: &[IndexMessage],
) -> Result<(Vec<IndexMessage>, NativeWriteLevel), NativeWriteIssue> {
    if data.is_empty() {
        // No index messages from this read is not proof of a brand-new
        // channel: older data messages may still be present. Never publish.
        return Err(NativeWriteIssue::CatalogMissing);
    }
    let snap = current_write_snapshot(data).map_err(classify_catalog_error)?;
    let protected = snap.iter().any(|r| {
        r.chunk.e2ee.is_some()
            || r.chunk
                .files
                .iter()
                .any(|f| f.0.get("enc").is_some_and(|value| !value.is_null()))
    });
    let level = if !protected {
        NativeWriteLevel::Full
    } else if snap
        .first()
        .and_then(|r| r.chunk.e2ee.as_ref())
        .and_then(|v| v.get("encryptNewUploads"))
        .and_then(serde_json::Value::as_bool)
        == Some(false)
    {
        NativeWriteLevel::AppendOnly
    } else {
        NativeWriteLevel::FoldersOnly
    };
    Ok((snap, level))
}

/// Read and validate an existing owned catalog, never post/pin/initialize.
pub(crate) async fn load_native_owned(
    t: &Telegram,
    id: i64,
) -> Result<(StorageChannel, Vec<IndexMessage>, NativeWriteLevel), NativeWriteIssue> {
    let c = owned_native_channel(t, id).await?;
    let (snapshot, level) = inspect_native_catalog(&mut Backend { tg: t, channel: &c }).await?;
    Ok((c, snapshot, level))
}

async fn inspect_native_catalog<S: IndexStore>(
    store: &mut S,
) -> Result<(Vec<IndexMessage>, NativeWriteLevel), NativeWriteIssue> {
    let data = store.read_index().await.map_err(classify_catalog_error)?;
    native_snapshot(&data)
}

/// Extra write boundary for a vault-bearing or encrypted-file catalog:
/// an exact append of one ordinary upstream directory record is the only
/// admissible delta. No row, file envelope, or unknown field is rewritten.
pub(crate) fn is_native_folder_append(
    base: &[IndexMessage],
    next: &[TeleFile],
    channel_id: i64,
) -> bool {
    let mut allowed = base.iter().flat_map(|m| m.chunk.files.iter());
    let Some((folder, existing)) = next.split_last() else {
        return false;
    };
    if !existing.iter().eq(allowed.by_ref())
        || !folder.is_dir()
        || folder.text("channelId") != channel_id.to_string()
        || folder.0.get("enc").is_some_and(|v| !v.is_null())
        || folder.number("size") != 0
        || folder.number("messageId") != 0
    {
        return false;
    }
    // The ordinary create-folder path builds exactly this record. Anything
    // with extra payload metadata or an implicit namespace is rejected.
    let expected = re_teledrive_catalog::folder_record(
        folder.folder_path(),
        folder.name(),
        &channel_id.to_string(),
        folder.number("uploadedAt"),
    );
    *folder == expected && !existing.iter().any(|row| row.id() == folder.id())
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
        assert_eq!(inspect_native_catalog(&mut read).await.unwrap().0.len(), 1);
        assert_eq!(read.0, 1);
    }

    fn fixture(chunk: IndexChunk, msg_id: i64) -> IndexMessage {
        IndexMessage {
            msg_id,
            edited_at: msg_id as u64,
            chunk,
        }
    }

    #[test]
    fn no_index_incomplete_newer_or_invalid_protection_are_not_an_empty_drive() {
        assert!(matches!(
            native_snapshot(&[]),
            Err(NativeWriteIssue::CatalogMissing)
        ));
        let good = IndexChunk::new(0, 1, Vec::new());
        let broken = IndexChunk::new(0, 2, Vec::new());
        assert_eq!(
            native_snapshot(&[fixture(good.clone(), 1)]).unwrap().1,
            NativeWriteLevel::Full
        );
        assert!(matches!(
            native_snapshot(&[fixture(good.clone(), 1), fixture(broken, 2)]),
            Err(NativeWriteIssue::CatalogIncomplete)
        ));
        let mut unsupported = good.clone();
        unsupported.version = 9;
        assert!(matches!(
            native_snapshot(&[fixture(unsupported, 3)]),
            Err(NativeWriteIssue::CatalogUnsupported)
        ));
        let mut malformed = good;
        malformed.e2ee = Some(serde_json::json!({"synthetic": true}));
        assert!(matches!(
            native_snapshot(&[fixture(malformed, 4)]),
            Err(NativeWriteIssue::CatalogUnsupported)
        ));
        assert_eq!(
            classify_catalog_error(CommitError::Transport("made-up".into())),
            NativeWriteIssue::CatalogReadFailed
        );
    }

    #[test]
    fn vault_with_new_encryption_disabled_allows_uploads_but_not_edits() {
        const CHANNEL: i64 = -1_234_567_890_123;
        let protected_file: TeleFile = serde_json::from_value(serde_json::json!({
            "id":"fixture", "name":"unchanged.txt", "folderPath":"/", "channelId":CHANNEL.to_string(),
            "size":6, "messageId":77, "uploadedAt":12, "mime":"text/plain",
            "enc":{"v":1, "s":"fixture-envelope", "plainSize":2, "futureFixture":1},
            "customFixture":true
        })).unwrap();
        let mut chunk = IndexChunk::new(0, 1, vec![protected_file.clone()]);
        // An opaque, entirely invented serialized shape. No key material is
        // decoded, generated, authenticated, replaced or used in this test.
        let vault = serde_json::json!({
            "v":1,"vaultId":"fixture","saltB64":"fixture","canaryIvB64":"fixture",
            "canaryCtB64":"fixture","encryptNewUploads":false,"futureFixture":"unchanged"
        });
        chunk.e2ee = Some(vault.clone());
        chunk.extra.insert("futureHeader".into(), 1.into());
        let (base, level) = native_snapshot(&[fixture(chunk.clone(), 1)]).unwrap();
        assert_eq!(level, NativeWriteLevel::AppendOnly);
        assert!(level.allows("create_folder"));
        assert!(level.allows("upload"));
        for action in [
            "load_file",
            "rename",
            "archive",
            "trash",
            "restore",
            "delete",
            "move",
            "star",
        ] {
            assert!(!level.allows(action), "{action} changed scope");
        }
        for flag in [Some(true), None] {
            let object = chunk.e2ee.as_mut().unwrap().as_object_mut().unwrap();
            object.remove("encryptNewUploads");
            if let Some(value) = flag {
                object.insert("encryptNewUploads".into(), value.into());
            }
            let limited = native_snapshot(&[fixture(chunk.clone(), 1)]).unwrap().1;
            assert_eq!(limited, NativeWriteLevel::FoldersOnly);
            assert!(!limited.allows("upload"));
        }
        chunk.e2ee = None;
        assert_eq!(
            native_snapshot(&[fixture(chunk, 1)]).unwrap().1,
            NativeWriteLevel::FoldersOnly
        );

        let folder =
            re_teledrive_catalog::folder_record("/", "Synthetic folder", &CHANNEL.to_string(), 22);
        let rows = vec![protected_file.clone(), folder.clone()];
        assert!(is_native_folder_append(&base, &rows, CHANNEL));
        assert!(!is_native_folder_append(&base, &rows, CHANNEL + 1));
        assert!(!is_native_folder_append(&base, &[folder.clone()], CHANNEL));
        assert!(!is_native_folder_append(
            &base,
            &[protected_file.clone(), protected_file.clone()],
            CHANNEL
        ));
        let mut touched = rows.clone();
        touched[0].set("name", "not the same");
        assert!(!is_native_folder_append(&base, &touched, CHANNEL));
        let mut envelope_changed = rows.clone();
        envelope_changed[0].0.remove("enc");
        assert!(!is_native_folder_append(&base, &envelope_changed, CHANNEL));
        let mut non_folder_metadata = rows.clone();
        non_folder_metadata[1].set("extra", true);
        assert!(!is_native_folder_append(
            &base,
            &non_folder_metadata,
            CHANNEL
        ));

        let mut rows = rows;
        let mut upload = crate::native_session::native_folder::file_record(
            "/Synthetic folder",
            "new.txt",
            "new-file",
            32,
            25,
        );
        upload.0.remove("nativeBlob");
        upload.set("channelId", CHANNEL.to_string());
        upload.set("messageId", 78);
        rows.push(upload);
        // Generic folder edits cannot smuggle in an upload. The upload path
        // appends staged records to the exact snapshot and preserves the vault.
        assert!(!is_native_folder_append(&base, &rows, CHANNEL));
        let plan = re_teledrive_catalog::prepare_commit(&base, &rows, 40).unwrap();
        assert_eq!(plan.chunks[0].e2ee, Some(vault));
        assert_eq!(plan.chunks[0].extra, base[0].chunk.extra);
        assert_eq!(
            plan.chunks
                .into_iter()
                .flat_map(|c| c.files)
                .collect::<Vec<_>>(),
            rows
        );
    }

    #[tokio::test]
    async fn actual_cow_commit_publishes_only_the_folder_delta_and_pins_after_verification() {
        struct MockStore {
            rows: Vec<IndexMessage>,
            posted: u32,
            pinned: bool,
        }
        impl IndexStore for MockStore {
            async fn read_index(&mut self) -> Result<Vec<IndexMessage>, CommitError> {
                Ok(self.rows.clone())
            }
            async fn post_index(&mut self, text: String) -> Result<i64, CommitError> {
                self.posted += 1;
                let id = self.posted as i64 + 1;
                self.rows.push(fixture(decode_chunk_strict(&text)?, id));
                Ok(id)
            }
            async fn pin_index(&mut self, id: i64) -> Result<(), CommitError> {
                assert_eq!(self.rows.last().unwrap().msg_id, id);
                self.pinned = true;
                Ok(())
            }
        }
        const CHANNEL: i64 = -1_234_567_890_123;
        let legacy = re_teledrive_catalog::folder_record("/", "Existing", &CHANNEL.to_string(), 5);
        let mut chunk = IndexChunk::new(0, 1, vec![legacy.clone()]);
        chunk.e2ee = Some(serde_json::json!({
            "v":1, "vaultId":"synthetic", "saltB64":"synthetic", "canaryIvB64":"synthetic",
            "canaryCtB64":"synthetic", "encryptNewUploads":true
        }));
        let original = fixture(chunk, 1);
        let (base, level) = native_snapshot(&[original.clone()]).unwrap();
        assert_eq!(level, NativeWriteLevel::FoldersOnly);
        let mut next = vec![legacy];
        re_teledrive_catalog::create_folder(
            &mut next,
            "/Existing",
            "Subfolder",
            &CHANNEL.to_string(),
            25,
        )
        .unwrap();
        assert!(is_native_folder_append(&base, &next, CHANNEL));

        let mut concurrent = MockStore {
            rows: vec![original.clone(), fixture(IndexChunk::new(0, 2, vec![]), 2)],
            posted: 0,
            pinned: false,
        };
        assert!(
            commit_catalog(&mut concurrent, &base, &next, 44)
                .await
                .is_err()
        );
        assert_eq!(concurrent.posted, 0);
        assert!(!concurrent.pinned);

        let mut store = MockStore {
            rows: vec![original.clone()],
            posted: 0,
            pinned: false,
        };
        let receipt = commit_catalog(&mut store, &base, &next, 44).await.unwrap();
        assert_eq!(store.posted, 1);
        assert!(store.pinned);
        assert_eq!(store.rows[0].chunk, original.chunk);
        assert_eq!(receipt.snapshot[0].chunk.e2ee, original.chunk.e2ee);
        assert_eq!(receipt.snapshot[0].chunk.files, next);
    }

    #[test]
    fn strict_catalog_inspection_never_normalizes_existing_user_rows() {
        let mut file = re_teledrive_catalog::folder_record("/", "Fixture", "42", 7);
        file.set("folderPath", "/unsafe//legacy/");
        let text = re_teledrive_catalog::encode_chunk(&IndexChunk::new(0, 1, vec![file])).unwrap();
        assert!(re_teledrive_catalog::decode_chunk(&text).is_ok());
        assert!(decode_chunk_strict(&text).is_err());
    }
}
