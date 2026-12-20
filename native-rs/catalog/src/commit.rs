//! Optimistic, append-only publication. A storage adapter never edits or deletes
//! the current catalog through this trait. Uncommitted satellite messages can
//! be observed after interruption; their mere presence must not reset a drive.
use crate::{
    Error, INDEX_VERSION, IndexChunk, IndexMessage, TeleFile, encode_chunk, normalize_path,
    select_snapshot,
};
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fmt,
    future::Future,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitError {
    Invalid(&'static str),
    NoCompleteSnapshot,
    Conflict,
    Transport(String),
    /// Posting the anchor may have succeeded even if the network returned an error.
    PublicationUnknown {
        anchor: Option<i64>,
        detail: String,
    },
    /// A different head won after this transaction posted its anchor.
    Superseded {
        anchor: i64,
    },
}
impl fmt::Display for CommitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => write!(f, "refusing catalog write: {s}"),
            Self::NoCompleteSnapshot => write!(
                f,
                "no unambiguous complete catalog; no new account is initialized"
            ),
            Self::Conflict => write!(f, "catalog changed: reload before editing"),
            Self::Transport(s) => write!(f, "catalog transport: {s}"),
            Self::PublicationUnknown { anchor, detail } => write!(
                f,
                "publication uncertain (anchor {anchor:?}); reload before retrying: {detail}"
            ),
            Self::Superseded { anchor } => write!(
                f,
                "another catalog won after publication of anchor {anchor}; reload before retrying"
            ),
        }
    }
}
impl std::error::Error for CommitError {}
impl From<Error> for CommitError {
    fn from(e: Error) -> Self {
        Self::Invalid(e.0)
    }
}

/// All operations must target exactly the same private authorized channel.
/// Return Err for an incomplete discovery window, a malformed index-marked
/// message or an uncertain anchor. Decode candidate messages with
/// decode_chunk_strict. read_index must cover named satellites and newly posted
/// staging rows; unindexed file payloads are NOT candidates.
pub trait IndexStore: Send {
    fn read_index(&mut self)
    -> impl Future<Output = Result<Vec<IndexMessage>, CommitError>> + Send;
    fn post_index(&mut self, text: String)
    -> impl Future<Output = Result<i64, CommitError>> + Send;
    fn pin_index(&mut self, id: i64) -> impl Future<Output = Result<(), CommitError>> + Send;
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PinState {
    NotNeeded,
    Pinned,
    Failed(String),
}
#[derive(Clone, Debug)]
pub struct CommitReceipt {
    pub snapshot: Vec<IndexMessage>,
    pub published_new: bool,
    pub pin_state: PinState,
}
#[derive(Clone, Debug)]
pub struct CommitPlan {
    pub chunks: Vec<IndexChunk>,
    /// Reusable previously committed satellites, one slot per chunk, 0 always None.
    pub reuse_ids: Vec<Option<i64>>,
    pub manifest_omitted: bool,
    pub unchanged: bool,
}
fn valid_record(f: &TeleFile) -> Result<(), CommitError> {
    if ["id", "name", "mime", "channelId"]
        .iter()
        .any(|k| f.text(k).trim().is_empty())
        || f.0.get("folderPath").and_then(Value::as_str).is_none()
        || f.folder_path() != normalize_path(f.folder_path())
        || ["size", "messageId", "uploadedAt"]
            .iter()
            .any(|k| f.0.get(*k).and_then(Value::as_u64).is_none())
    {
        return Err(CommitError::Invalid(
            "missing or malformed file identity, path or size",
        ));
    }
    if f.number("messageId") > i32::MAX as u64
        || !f.is_dir() && f.number("messageId") == 0
        || f.is_dir()
            && (f.name().contains('/') || f.number("messageId") != 0 || f.number("size") != 0)
    {
        return Err(CommitError::Invalid("invalid file/folder message identity"));
    }
    if ["archived", "trashed", "starred", "offline"]
        .iter()
        .any(|k| f.0.get(*k).is_some_and(|v| !v.is_boolean()))
        || f.0
            .get("lastOpenedAt")
            .is_some_and(|v| v.as_u64().is_none())
        || f.0
            .get("enc")
            .is_some_and(|v| !v.is_null() && !v.is_object())
    {
        return Err(CommitError::Invalid("malformed file flags or envelope"));
    }
    if let Some(enc) = f.0.get("enc").filter(|v| !v.is_null()) {
        if enc.get("v").and_then(Value::as_u64) != Some(1)
            || !enc
                .get("s")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
            || enc.get("plainSize").is_some_and(|v| v.as_u64().is_none())
        {
            return Err(CommitError::Invalid(
                "invalid or unsupported file envelope metadata",
            ));
        }
    }
    if let Some(v) = f.0.get("segments") {
        let rows = v
            .as_array()
            .ok_or(CommitError::Invalid("malformed segment list"))?;
        let mut ids = HashSet::new();
        for row in rows {
            if !row
                .get("messageId")
                .and_then(Value::as_u64)
                .is_some_and(|id| id > 0 && id <= i32::MAX as u64 && ids.insert(id))
                || row.get("size").and_then(Value::as_u64).is_none()
            {
                return Err(CommitError::Invalid("invalid or repeated segment"));
            }
        }
    }
    Ok(())
}
pub(crate) fn validate_write_chunk(c: &IndexChunk) -> Result<(), CommitError> {
    if !c.teledrive_index
        || !(1..=INDEX_VERSION).contains(&c.version)
        || c.chunk_index >= c.total_chunks
        || c.saved_at == Some(0)
    {
        return Err(CommitError::Invalid("invalid or future index header"));
    }
    if c.chunk_msg_ids.is_some() && (!c.valid_manifest() || c.saved_at.is_none()) {
        return Err(CommitError::Invalid("invalid or timestamp-less manifest"));
    }
    if let Some(v) = &c.e2ee {
        let version = v.get("v").and_then(Value::as_u64);
        let mode = v
            .get("mode")
            .and_then(Value::as_str)
            .or(if version == Some(1) {
                Some("passphrase")
            } else {
                None
            });
        if c.chunk_index != 0
            || !matches!(version, Some(1 | 2))
            || !matches!(mode, Some("auto" | "passphrase"))
            || ["vaultId", "saltB64", "canaryIvB64", "canaryCtB64"]
                .iter()
                .any(|k| {
                    !v.get(*k)
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                })
            || mode == Some("auto")
                && !v
                    .get("accountKeyB64")
                    .and_then(Value::as_str)
                    .is_some_and(|s| !s.is_empty())
            || v.get("encryptNewUploads").is_some_and(|v| !v.is_boolean())
            || v.get("updatedAt").is_some_and(|v| v.as_u64().is_none())
        {
            return Err(CommitError::Invalid(
                "malformed or unsupported vault metadata",
            ));
        }
    }
    if [
        "teledrive_index",
        "version",
        "chunkIndex",
        "totalChunks",
        "savedAt",
        "chunkMsgIds",
        "files",
        "e2ee",
    ]
    .iter()
    .any(|k| c.extra.contains_key(*k))
    {
        return Err(CommitError::Invalid("duplicate reserved header"));
    }
    let mut seen = HashSet::new();
    for f in &c.files {
        valid_record(f)?;
        if !seen.insert(f.id()) {
            return Err(CommitError::Invalid("duplicate record id"));
        }
    }
    Ok(())
}
fn same_snapshot(a: &[IndexMessage], b: &[IndexMessage]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.msg_id == y.msg_id && x.chunk == y.chunk)
}
fn validate_snapshot(rows: &[IndexMessage]) -> Result<(), CommitError> {
    if rows.is_empty() {
        return Err(CommitError::NoCompleteSnapshot);
    }
    let mut msg_ids = HashSet::new();
    let mut ids = HashSet::new();
    for (i, m) in rows.iter().enumerate() {
        validate_write_chunk(&m.chunk)?;
        if !(1..=i32::MAX as i64).contains(&m.msg_id)
            || !msg_ids.insert(m.msg_id)
            || m.chunk.total_chunks != rows.len()
            || m.chunk.chunk_index != i
        {
            return Err(CommitError::Invalid("invalid ordered snapshot"));
        }
        for f in &m.chunk.files {
            if !ids.insert(f.id()) {
                return Err(CommitError::Invalid("duplicate record across chunks"));
            }
        }
    }
    let zero = &rows[0].chunk;
    if let Some(named) = &zero.chunk_msg_ids {
        if !rows
            .iter()
            .skip(1)
            .map(|m| m.msg_id)
            .eq(named.iter().copied())
        {
            return Err(CommitError::Invalid("nonmatching manifest"));
        }
        return Ok(());
    }
    let observed = select_snapshot(rows).ok_or(CommitError::NoCompleteSnapshot)?;
    if !same_snapshot(rows, &observed) {
        return Err(CommitError::Invalid("mixed commit epochs"));
    }
    Ok(())
}
/// Select and validate the exact current write baseline, not a tolerant
/// read-only view. A newer unresolved anchor must block editing here too.
pub fn current_write_snapshot(rows: &[IndexMessage]) -> Result<Vec<IndexMessage>, CommitError> {
    let mut seen = HashSet::new();
    for m in rows {
        if !seen.insert(m.msg_id) || !(1..=i32::MAX as i64).contains(&m.msg_id) {
            return Err(CommitError::Invalid("invalid/duplicate candidate id"));
        }
        validate_write_chunk(&m.chunk)?;
    }
    let current = select_snapshot(rows).ok_or(CommitError::NoCompleteSnapshot)?;
    validate_snapshot(&current)?;
    let anchor = &current[0];
    let ts = anchor.chunk.saved_at.unwrap_or(anchor.edited_at);
    // The tolerant reader can display an older complete manifest if a more
    // recent manifest is incomplete. That is NOT a safe write baseline.
    for m in rows
        .iter()
        .filter(|m| m.chunk.chunk_index == 0 && m.msg_id != anchor.msg_id)
    {
        if (m.chunk.saved_at.unwrap_or(m.edited_at), m.msg_id) > (ts, anchor.msg_id) {
            return Err(CommitError::Conflict);
        }
    }
    Ok(current)
}
fn same_immutable_parts(old: &TeleFile, new: &TeleFile) -> bool {
    // General metadata edits cannot strip or replace unknown future data.
    let known = [
        "id",
        "name",
        "size",
        "mime",
        "folderPath",
        "messageId",
        "channelId",
        "uploadedAt",
        "hash",
        "segments",
        "enc",
        "starred",
        "trashed",
        "archived",
        "lastOpenedAt",
        "thumbnailUrl",
        "offline",
    ];
    if old
        .0
        .iter()
        .any(|(k, v)| !known.contains(&k.as_str()) && new.0.get(k) != Some(v))
    {
        return false;
    }
    // When a file is merely renamed or starred, retain its encryption and split
    // metadata verbatim, including future nested properties.
    if old.number("messageId") == new.number("messageId")
        && old.text("channelId") == new.text("channelId")
    {
        for k in ["segments", "enc"] {
            if old.0.get(k) != new.0.get(k) {
                return false;
            }
        }
    }
    true
}
/// Derive copy-on-write messages from a known ordered baseline. This function
/// never touches a network. Metadata that cannot be assigned after a reshape
/// causes an explicit refusal instead of disappearing.
pub fn prepare_commit(
    expected: &[IndexMessage],
    files: &[TeleFile],
    now_ms: u64,
) -> Result<CommitPlan, CommitError> {
    validate_snapshot(expected)?;
    let old = expected
        .iter()
        .flat_map(|m| &m.chunk.files)
        .map(|f| (f.id(), f))
        .collect::<HashMap<_, _>>();
    let mut ids = HashSet::new();
    for f in files {
        valid_record(f)?;
        if !ids.insert(f.id()) {
            return Err(CommitError::Invalid("duplicate proposed record id"));
        }
        if old
            .get(f.id())
            .is_some_and(|prior| !same_immutable_parts(prior, f))
        {
            return Err(CommitError::Invalid(
                "changed or missing protected metadata",
            ));
        }
    }
    if expected
        .iter()
        .flat_map(|m| m.chunk.files.iter())
        .eq(files.iter())
    {
        return Ok(CommitPlan {
            chunks: expected.iter().map(|m| m.chunk.clone()).collect(),
            reuse_ids: vec![None; expected.len()],
            manifest_omitted: false,
            unchanged: true,
        });
    }
    if now_ms == 0 {
        return Err(CommitError::Invalid("missing save timestamp"));
    }
    let saved = expected
        .iter()
        .map(|m| m.chunk.saved_at.unwrap_or(m.edited_at))
        .max()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(CommitError::Invalid("timestamp overflow"))?
        .max(now_ms);
    let prev = expected
        .iter()
        .map(|m| m.chunk.files.as_slice())
        .collect::<Vec<_>>();
    let zero = &expected[0].chunk;
    let extra = serde_json::to_vec(&(&zero.extra, &zero.e2ee))
        .map_err(|_| CommitError::Invalid("invalid header metadata"))?
        .len();
    let p = crate::wire::pack_chunks_refs(files, Some(&prev), extra)?;
    let n = p.chunks.len();
    for m in expected.iter().skip(n) {
        if m.chunk.e2ee.is_some() || !m.chunk.extra.is_empty() {
            return Err(CommitError::Invalid(
                "cannot discard an unknown chunk header during reshape",
            ));
        }
    }
    let mut chunks = Vec::with_capacity(n);
    let mut reuse_ids = vec![None; n];
    for (i, bucket) in p.chunks.into_iter().enumerate() {
        let mut c = IndexChunk::new(i, n, bucket);
        c.saved_at = Some(saved);
        if let Some(old) = expected.get(i) {
            c.e2ee = old.chunk.e2ee.clone();
            c.extra = old.chunk.extra.clone();
            if i > 0 && n == expected.len() && old.chunk.files == c.files && !p.manifest_omitted {
                reuse_ids[i] = Some(old.msg_id);
            }
        }
        encode_chunk(&c)?;
        chunks.push(c);
    }
    Ok(CommitPlan {
        chunks,
        reuse_ids,
        manifest_omitted: p.manifest_omitted,
        unchanged: false,
    })
}
/// Caller serializes same-process writers. Read, stage changed satellites, read
/// again, publish the commit marker, verify, then pin. No prior or orphaned
/// message is ever edited, unpinned or deleted here. Telegram provides no CAS:
/// another device can still commit between our last read and publishing.
pub async fn commit_catalog<S: IndexStore>(
    store: &mut S,
    expected: &[IndexMessage],
    files: &[TeleFile],
    now_ms: u64,
) -> Result<CommitReceipt, CommitError> {
    validate_snapshot(expected)?;
    let before = store.read_index().await?;
    let current = current_write_snapshot(&before)?;
    if !same_snapshot(&current, expected) {
        return Err(CommitError::Conflict);
    }
    let max_seen = before
        .iter()
        .filter_map(|m| m.chunk.saved_at)
        .max()
        .unwrap_or(0);
    let now = now_ms.max(
        max_seen
            .checked_add(1)
            .ok_or(CommitError::Invalid("timestamp overflow"))?,
    );
    let mut ids: HashSet<_> = before.iter().map(|m| m.msg_id).collect();
    drop(before);
    let mut plan = prepare_commit(expected, files, now)?;
    if plan.unchanged {
        return Ok(CommitReceipt {
            snapshot: current,
            published_new: false,
            pin_state: PinState::NotNeeded,
        });
    }
    drop(current);
    let total = plan.chunks.len();
    let mut named = Vec::with_capacity(total.saturating_sub(1));
    let mut staged = Vec::new();
    for i in 1..total {
        if let Some(id) = plan.reuse_ids[i] {
            named.push(id);
            continue;
        }
        let id = store.post_index(encode_chunk(&plan.chunks[i])?).await?;
        if !(1..=i32::MAX as i64).contains(&id) || !ids.insert(id) {
            return Err(CommitError::Invalid(
                "storage returned invalid or reused id",
            ));
        }
        named.push(id);
        staged.push((id, i));
    }
    // If the actual ID manifest cannot fit, safely stage a *fresh*, entirely
    // sequential set before writing an unmanifested anchor. Never publish one
    // over a mix of historical and new chunks.
    if !plan.manifest_omitted {
        plan.chunks[0].chunk_msg_ids = Some(named.clone());
        if encode_chunk(&plan.chunks[0]).is_err() {
            plan.chunks[0].chunk_msg_ids = None;
            if plan.reuse_ids.iter().any(Option::is_some) {
                named.clear();
                staged.clear();
                for i in 1..total {
                    let id = store.post_index(encode_chunk(&plan.chunks[i])?).await?;
                    if !(1..=i32::MAX as i64).contains(&id) || !ids.insert(id) {
                        return Err(CommitError::Invalid(
                            "storage returned invalid or reused id",
                        ));
                    }
                    named.push(id);
                    staged.push((id, i));
                }
            }
        }
    }
    let anchor_text = encode_chunk(&plan.chunks[0])?;
    let check = store.read_index().await?;
    if !same_snapshot(&current_write_snapshot(&check)?, expected) {
        return Err(CommitError::Conflict);
    }
    let by_id = check
        .iter()
        .map(|m| (m.msg_id, m))
        .collect::<HashMap<_, _>>();
    for (id, i) in &staged {
        if !by_id.get(id).is_some_and(|m| m.chunk == plan.chunks[*i]) {
            return Err(CommitError::Invalid(
                "staged satellite missing or changed; anchor not posted",
            ));
        }
    }
    drop(by_id);
    drop(check);
    let id = store
        .post_index(anchor_text)
        .await
        .map_err(|e| CommitError::PublicationUnknown {
            anchor: None,
            detail: e.to_string(),
        })?;
    if !(1..=i32::MAX as i64).contains(&id) || !ids.insert(id) {
        return Err(CommitError::PublicationUnknown {
            anchor: None,
            detail: "invalid published message id".into(),
        });
    }
    let verify = store
        .read_index()
        .await
        .map_err(|e| CommitError::PublicationUnknown {
            anchor: Some(id),
            detail: e.to_string(),
        })?;
    let snap = current_write_snapshot(&verify).map_err(|e| CommitError::PublicationUnknown {
        anchor: Some(id),
        detail: e.to_string(),
    })?;
    if snap[0].msg_id != id {
        return Err(if verify.iter().any(|m| m.msg_id == id) {
            CommitError::Superseded { anchor: id }
        } else {
            CommitError::PublicationUnknown {
                anchor: Some(id),
                detail: "new commit not visible".into(),
            }
        });
    }
    if snap.len() != total
        || snap[0].chunk != plan.chunks[0]
        || snap
            .iter()
            .skip(1)
            .map(|m| m.msg_id)
            .ne(named.iter().copied())
        || staged
            .iter()
            .any(|(_, i)| snap[*i].chunk != plan.chunks[*i])
        || plan.reuse_ids.iter().enumerate().skip(1).any(|(i, id)| {
            id.is_some_and(|id| {
                Some(id) == named.get(i - 1).copied() && snap[i].chunk != expected[i].chunk
            })
        })
    {
        return Err(CommitError::PublicationUnknown {
            anchor: Some(id),
            detail: "different content on readback".into(),
        });
    }
    let pin_state = match store.pin_index(id).await {
        Ok(()) => PinState::Pinned,
        Err(e) => PinState::Failed(e.to_string()),
    };
    Ok(CommitReceipt {
        snapshot: snap,
        published_new: true,
        pin_state,
    })
}
