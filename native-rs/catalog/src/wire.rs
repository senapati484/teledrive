use crate::{Error, TeleFile, normalize_path};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
};

pub const INDEX_VERSION: u32 = 3;
pub const TEXT_LIMIT: usize = 4096;
pub const FILE_CAP: usize = 60;
const PREFIX: &str = "teledrive_index gz:";
const INFLATE_LIMIT: usize = 4 * 1024 * 1024;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexChunk {
    #[serde(rename = "teledrive_index")]
    pub teledrive_index: bool,
    #[serde(default = "legacy_version")]
    pub version: u32,
    pub chunk_index: usize,
    pub total_chunks: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_msg_ids: Option<Vec<i64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee: Option<Value>,
    pub files: Vec<TeleFile>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}
impl std::fmt::Debug for IndexChunk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IndexChunk")
            .field("version", &self.version)
            .field("chunk_index", &self.chunk_index)
            .field("total_chunks", &self.total_chunks)
            .field("file_count", &self.files.len())
            .field("has_vault", &self.e2ee.is_some())
            .finish_non_exhaustive()
    }
}
fn legacy_version() -> u32 {
    1
}
impl IndexChunk {
    pub fn new(chunk_index: usize, total_chunks: usize, files: Vec<TeleFile>) -> Self {
        Self {
            teledrive_index: true,
            version: INDEX_VERSION,
            chunk_index,
            total_chunks,
            saved_at: None,
            chunk_msg_ids: None,
            e2ee: None,
            files,
            extra: Map::new(),
        }
    }
    pub fn valid_manifest(&self) -> bool {
        self.chunk_index == 0
            && self.chunk_msg_ids.as_ref().is_some_and(|ids| {
                ids.len().checked_add(1) == Some(self.total_chunks)
                    && ids.iter().all(|x| *x > 0)
                    && ids.iter().collect::<HashSet<_>>().len() == ids.len()
            })
    }
}
pub fn decode_chunk(text: &str) -> Result<IndexChunk, Error> {
    decode(text, false)
}
/// Use for write preconditions: malformed headers or records must not disappear
/// in the tolerant reader before an optimistic read/modify/write.
pub fn decode_chunk_strict(text: &str) -> Result<IndexChunk, Error> {
    decode(text, true)
}
fn decode(text: &str, strict: bool) -> Result<IndexChunk, Error> {
    if text.len() > TEXT_LIMIT * 4 {
        return Err(Error("index message too large"));
    }
    let mut data: Value = if let Some(encoded) = text.strip_prefix(PREFIX) {
        let bytes = STANDARD
            .decode(encoded)
            .map_err(|_| Error("invalid base64"))?;
        let mut plain = Vec::new();
        GzDecoder::new(bytes.as_slice())
            .take(INFLATE_LIMIT as u64 + 1)
            .read_to_end(&mut plain)
            .map_err(|_| Error("invalid gzip"))?;
        if plain.len() > INFLATE_LIMIT {
            return Err(Error("inflated index too large"));
        }
        serde_json::from_slice(&plain)
    } else {
        serde_json::from_str(text)
    }
    .map_err(|_| Error("invalid index JSON"))?;
    let header = data.as_object_mut().ok_or(Error("invalid index object"))?;
    if strict {
        if header.get("version").is_some_and(|v| {
            !v.as_u64()
                .is_some_and(|n| (1..=INDEX_VERSION as u64).contains(&n))
        }) {
            return Err(Error("unsupported index version"));
        }
        if header
            .get("savedAt")
            .is_some_and(|v| !v.as_u64().is_some_and(|n| n > 0))
        {
            return Err(Error("invalid savedAt"));
        }
        if header.get("chunkMsgIds").is_some_and(|v| {
            !v.as_array()
                .is_some_and(|ids| ids.iter().all(|id| id.as_i64().is_some_and(|n| n > 0)))
        }) {
            return Err(Error("invalid manifest fields"));
        }
    }
    if !header.get("version").is_some_and(|n| n.as_u64().is_some()) {
        header.remove("version");
    }
    if !header
        .get("savedAt")
        .is_some_and(|n| n.as_u64().is_some_and(|v| v > 0))
    {
        header.remove("savedAt");
    }
    if !header
        .get("chunkMsgIds")
        .and_then(Value::as_array)
        .is_some_and(|ids| ids.iter().all(|id| id.as_i64().is_some_and(|n| n > 0)))
    {
        header.remove("chunkMsgIds");
    }
    let files = data
        .get_mut("files")
        .and_then(Value::as_array_mut)
        .ok_or(Error("missing files"))?;
    if strict
        && files.iter().any(|f| {
            !f.get("id")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty())
                || !f.get("folderPath").is_some_and(Value::is_string)
        })
    {
        return Err(Error("invalid file fields"));
    }
    files.retain(|f| {
        f.get("id")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.is_empty())
    });
    if !strict {
        for f in files {
            let p = normalize_path(f.get("folderPath").and_then(Value::as_str).unwrap_or(""));
            f["folderPath"] = Value::String(p);
        }
    } // The write validator rejects noncanonical values without altering them.
    let chunk: IndexChunk =
        serde_json::from_value(data).map_err(|_| Error("invalid index fields"))?;
    if !chunk.teledrive_index || chunk.chunk_index >= chunk.total_chunks {
        return Err(Error("invalid index header"));
    }
    if strict {
        crate::validate_write_chunk(&chunk)
            .map_err(|_| Error("invalid or unsupported index for writing"))?;
    }
    Ok(chunk)
}
fn compressed<T: Serialize>(chunk: &T) -> Result<String, Error> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::new(6));
    serde_json::to_writer(&mut gz, chunk).map_err(|_| Error("cannot encode index"))?;
    let bytes = gz.finish().map_err(|_| Error("gzip failed"))?;
    let mut s = String::from(PREFIX);
    STANDARD.encode_string(bytes, &mut s);
    Ok(s)
}
pub fn encode_chunk(chunk: &IndexChunk) -> Result<String, Error> {
    if !chunk.teledrive_index
        || chunk.chunk_index >= chunk.total_chunks
        || chunk.files.iter().any(|f| f.id().is_empty())
    {
        return Err(Error("invalid index header or file id"));
    }
    let encoded = compressed(chunk)?;
    if encoded.len() > TEXT_LIMIT {
        return Err(Error("index exceeds Telegram text limit"));
    }
    Ok(encoded)
}
pub fn encode_chunk_ids(ids: &[i64]) -> Result<String, Error> {
    if ids.iter().any(|n| *n <= 0) {
        return Err(Error("message ids must be positive"));
    }
    let mut last = 0;
    let mut parts = Vec::new();
    for &id in ids {
        let diff = id - last;
        last = id;
        let mut n = diff.unsigned_abs();
        let mut s = Vec::new();
        loop {
            s.push(b"0123456789abcdefghijklmnopqrstuvwxyz"[(n % 36) as usize]);
            n /= 36;
            if n == 0 {
                break;
            }
        }
        if diff < 0 {
            s.push(b'-')
        }
        s.reverse();
        parts.push(String::from_utf8(s).unwrap());
    }
    Ok(parts.join(","))
}
pub fn decode_chunk_ids(s: &str) -> Result<Vec<i64>, Error> {
    if s.is_empty() {
        return Ok(vec![]);
    }
    let mut ids = Vec::new();
    let mut last = 0i64;
    for p in s.split(',') {
        let digits = p.strip_prefix('-').unwrap_or(p);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Error("invalid base36 segment"));
        }
        let n = i64::from_str_radix(digits, 36).map_err(|_| Error("invalid base36 message id"))?;
        last = if p.starts_with('-') {
            last.checked_sub(n)
        } else {
            last.checked_add(n)
        }
        .filter(|n| *n > 0)
        .ok_or(Error("invalid absolute message id"))?;
        ids.push(last);
    }
    Ok(ids)
}

#[derive(Clone, Debug)]
pub struct IndexMessage {
    pub msg_id: i64,
    pub edited_at: u64,
    pub chunk: IndexChunk,
}
fn timestamp(rows: &[&IndexMessage]) -> u64 {
    let s = rows
        .iter()
        .filter_map(|c| c.chunk.saved_at)
        .max()
        .unwrap_or(0);
    if s > 0 {
        s
    } else {
        rows.iter().map(|c| c.edited_at).max().unwrap_or(0)
    }
}
fn consider<'a>(
    n: usize,
    w: &mut Vec<&'a IndexMessage>,
    best: &mut Option<((i64, i64), Vec<&'a IndexMessage>)>,
) {
    if w.len() == n {
        let rank = (w.last().unwrap().msg_id, w[0].msg_id);
        w.sort_by_key(|x| x.chunk.chunk_index);
        if w.iter().enumerate().all(|(i, m)| m.chunk.chunk_index == i)
            && best.as_ref().map_or(true, |(r, _)| rank > *r)
        {
            *best = Some((rank, std::mem::take(w)));
        }
    }
    w.clear();
}
/// Select from *one channel's* fetched index messages. None is incomplete or
/// absent, not an authoritative empty library. Never splice a partial manifest.
pub fn select_snapshot(messages: &[IndexMessage]) -> Option<Vec<IndexMessage>> {
    let map: HashMap<_, _> = messages
        .iter()
        .filter(|m| {
            m.msg_id > 0 && m.chunk.teledrive_index && m.chunk.chunk_index < m.chunk.total_chunks
        })
        .map(|m| (m.msg_id, m))
        .collect();
    let mut best_manifest: Option<((u64, i64), Vec<&IndexMessage>)> = None;
    let mut newest_partial: Option<u64> = None;
    let mut legacy: HashMap<usize, Vec<&IndexMessage>> = HashMap::new();
    for m in map.values().copied() {
        let c = &m.chunk;
        if c.chunk_index == 0 && c.chunk_msg_ids.is_some() {
            if !c.valid_manifest() {
                continue;
            }
            let Some(ts) = c.saved_at.filter(|n| *n > 0) else {
                continue;
            };
            let mut named = vec![m];
            for (i, id) in c.chunk_msg_ids.as_ref()?.iter().enumerate() {
                if let Some(&other) = map.get(id).filter(|o| {
                    o.chunk.chunk_index == i + 1 && o.chunk.total_chunks == c.total_chunks
                }) {
                    named.push(other)
                } else {
                    break;
                }
            }
            if named.len() != c.total_chunks {
                newest_partial = Some(newest_partial.unwrap_or(0).max(ts));
                continue;
            }
            let rank = (ts, m.msg_id);
            if best_manifest.as_ref().map_or(true, |(r, _)| rank > *r) {
                best_manifest = Some((rank, named))
            }
        } else {
            legacy.entry(c.total_chunks).or_default().push(m);
        }
    }
    let mut best_legacy: Option<((i64, i64), Vec<&IndexMessage>)> = None;
    for (n, mut group) in legacy {
        group.sort_by_key(|r| r.msg_id);
        let mut window = Vec::<&IndexMessage>::new();
        for m in group {
            let idx = m.chunk.chunk_index;
            if let Some(first) = window.first() {
                let last = window.last().unwrap().chunk.chunk_index;
                let equal =
                    first.chunk.saved_at.is_some() && first.chunk.saved_at == m.chunk.saved_at;
                let conflict =
                    first.chunk.saved_at.is_some() && m.chunk.saved_at.is_some() && !equal;
                if idx == 0 && first.chunk.chunk_index != 0 && equal && last > 0 {
                    window.push(m);
                    consider(n, &mut window, &mut best_legacy);
                    continue;
                }
                if conflict || idx <= last {
                    consider(n, &mut window, &mut best_legacy);
                }
            }
            window.push(m);
        }
        consider(n, &mut window, &mut best_legacy);
    }
    let selected = match (best_manifest, best_legacy) {
        (Some((rank, manifest)), Some(((id, _), legacy))) => {
            if (timestamp(&legacy), id) > rank
                && newest_partial.map_or(true, |p| timestamp(&legacy) > p)
            {
                legacy
            } else {
                manifest
            }
        }
        (Some((_, manifest)), None) => manifest,
        (None, Some((_, legacy))) if newest_partial.map_or(true, |p| timestamp(&legacy) > p) => {
            legacy
        }
        _ => return None,
    };
    Some(selected.into_iter().cloned().collect())
}
#[derive(Clone, Debug)]
pub struct Packed {
    pub chunks: Vec<Vec<TeleFile>>,
    pub manifest_omitted: bool,
}
fn file_chars(f: &TeleFile) -> usize {
    serde_json::to_string(f)
        .expect("JSON values serialize")
        .encode_utf16()
        .count()
        + 2
}
fn estimate(files: &[TeleFile]) -> Result<usize, Error> {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Estimate<'a> {
        #[serde(rename = "teledrive_index")]
        marker: bool,
        version: u32,
        chunk_index: u32,
        total_chunks: u32,
        saved_at: u64,
        files: &'a [TeleFile],
    }
    Ok(compressed(&Estimate {
        marker: true,
        version: 3,
        chunk_index: 1,
        total_chunks: 99,
        saved_at: 1,
        files,
    })?
    .len())
}
fn raw(files: &[TeleFile]) -> Vec<Vec<TeleFile>> {
    let mut out = Vec::new();
    let mut acc = Vec::new();
    let mut n = 120;
    for f in files {
        let len = file_chars(f);
        if !acc.is_empty() && (acc.len() >= FILE_CAP || n + len > 40_000) {
            out.push(std::mem::take(&mut acc));
            n = 120;
        }
        acc.push(f.clone());
        n += len;
    }
    if !acc.is_empty() {
        out.push(acc)
    }
    out
}
fn split(files: &[TeleFile], limit: usize, out: &mut Vec<Vec<TeleFile>>) -> Result<(), Error> {
    let n = estimate(files)?;
    if files.len() <= 1 || n <= limit {
        if n > TEXT_LIMIT {
            return Err(Error("individual record too large for one message"));
        }
        out.push(files.to_vec());
        return Ok(());
    }
    let m = (files.len() + 1) / 2;
    split(&files[..m], limit, out)?;
    split(&files[m..], limit, out)
}
fn layout(
    files: &[TeleFile],
    previous: Option<&[&[TeleFile]]>,
    first: usize,
) -> Result<Vec<Vec<TeleFile>>, Error> {
    let mut out = Vec::new();
    if let Some(prev) = previous.filter(|p| !p.is_empty()) {
        let mut rem: HashMap<_, _> = files.iter().map(|f| (f.id(), f)).collect();
        let mut buckets: Vec<Vec<TeleFile>> = prev
            .iter()
            .map(|slot| {
                slot.iter()
                    .filter_map(|f| rem.remove(f.id()).cloned())
                    .collect::<Vec<_>>()
            })
            .filter(|s| !s.is_empty())
            .collect();
        let added = files
            .iter()
            .filter_map(|f| rem.remove(f.id()).cloned())
            .collect::<Vec<_>>();
        if buckets.is_empty() {
            buckets = raw(&added)
        } else {
            let mut chars = 120
                + buckets
                    .last()
                    .unwrap()
                    .iter()
                    .map(file_chars)
                    .sum::<usize>();
            for f in added {
                let limit = if buckets.len() == 1 {
                    first
                } else {
                    TEXT_LIMIT - 24
                };
                let tail = buckets.last_mut().unwrap();
                let len = file_chars(&f);
                if len + chars <= 40_000 && tail.len() < FILE_CAP {
                    tail.push(f);
                    if estimate(tail)? <= limit {
                        chars += len;
                        continue;
                    }
                    let f = tail.pop().unwrap();
                    buckets.push(vec![f]);
                } else {
                    buckets.push(vec![f])
                }
                chars = 120 + len;
            }
        }
        for slot in buckets {
            let limit = if out.is_empty() {
                first
            } else {
                TEXT_LIMIT - 24
            };
            for group in slot.chunks(FILE_CAP) {
                split(group, limit, &mut out)?;
            }
        }
    } else {
        for (i, slot) in raw(files).iter().enumerate() {
            split(slot, if i == 0 { first } else { TEXT_LIMIT - 24 }, &mut out)?;
        }
    }
    Ok(out)
}
pub fn pack_chunks(
    files: &[TeleFile],
    previous: Option<&[Vec<TeleFile>]>,
    header_bytes: usize,
) -> Result<Packed, Error> {
    let refs = previous.map(|slots| slots.iter().map(Vec::as_slice).collect::<Vec<_>>());
    pack_chunks_refs(files, refs.as_deref(), header_bytes)
}
pub(crate) fn pack_chunks_refs(
    files: &[TeleFile],
    previous: Option<&[&[TeleFile]]>,
    header_bytes: usize,
) -> Result<Packed, Error> {
    if files.is_empty() {
        return Ok(Packed {
            chunks: vec![vec![]],
            manifest_omitted: false,
        });
    }
    let mut unique = HashSet::new();
    if files
        .iter()
        .any(|f| f.id().is_empty() || !unique.insert(f.id()))
    {
        return Err(Error("duplicate or empty record id"));
    }
    let mut n = layout(
        files,
        previous,
        (TEXT_LIMIT - 24).saturating_sub(header_bytes).max(400),
    )?
    .len();
    for attempt in 0..6 {
        let budget = 2400.min(24 + 12 * n.max(1));
        let slots = layout(
            files,
            previous,
            3600usize
                .saturating_sub(budget)
                .saturating_sub(header_bytes)
                .max(400),
        )?;
        if slots.len() == n || attempt == 5 {
            return Ok(Packed {
                manifest_omitted: slots.len() > 300,
                chunks: slots,
            });
        }
        n = slots.len();
    }
    unreachable!("six attempts return a layout")
}
