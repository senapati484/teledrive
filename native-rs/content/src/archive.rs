//! File previews never unpack to a filesystem. Links/devices are omitted; unsafe names fail closed.
use crate::invalid;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{self, Cursor, Read},
};
use zip::ZipArchive;
pub const MAX_BYTES: usize = 80 * 1024 * 1024;
pub const MAX_ENTRIES: usize = 10_000;
pub(crate) const MAX_DOC_PART: usize = 8 * 1024 * 1024;
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveEntry {
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
}
pub(crate) fn read_bound(r: impl Read, max: usize) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    r.take(max as u64 + 1).read_to_end(&mut b)?;
    if b.len() > max {
        Err(invalid("preview exceeds the decompressed byte limit"))
    } else {
        Ok(b)
    }
}
pub(crate) fn safe_name(name: &str) -> io::Result<String> {
    let n = name.replace('\\', "/");
    if n.len() > 4096 || n.starts_with('/') || n.chars().any(|c| c.is_control() || c == ':') {
        return Err(invalid("unsafe archive member path"));
    }
    let mut parts = vec![];
    for p in n.split('/') {
        match p {
            "" | "." => {}
            ".." => return Err(invalid("parent component in archive path")),
            _ => parts.push(p),
        }
    }
    if parts.is_empty() {
        return Err(invalid("empty archive member name"));
    }
    Ok(parts.join("/"))
}
/// Reject oversized directory counts *before* the ZIP parser preallocates per-file metadata.
/// Inspect all candidate records, not just the last one (readers may fall back on earlier ones).
/// ZIP64 is permitted for small archives; oversized declared directories are never needed here.
fn zip_directory_budget(b: &[u8]) -> io::Result<()> {
    for pos in memchr::memmem::find_iter(b, b"PK\x05\x06") {
        if let Some(h) = b.get(pos..pos.saturating_add(22)) {
            if h[4..6] != h[6..8] {
                continue;
            }
            let on_disk = u16::from_le_bytes([h[8], h[9]]);
            let total = u16::from_le_bytes([h[10], h[11]]);
            // 0xffff means the wide counts are in a ZIP64 record. Reject a missing locator rather than
            // letting a reader interpret this as a 65,535-entry ordinary archive.
            if [on_disk, total]
                .into_iter()
                .any(|n| n as usize > MAX_ENTRIES)
            {
                let wide = pos >= 20
                    && b.get(pos - 20..pos - 16) == Some(b"PK\x06\x07")
                    && on_disk == u16::MAX
                    && total == u16::MAX;
                if !wide {
                    return Err(invalid("too many declared ZIP entries"));
                }
            }
        }
    }
    for pos in memchr::memmem::find_iter(b, b"PK\x06\x06") {
        if let Some(h) = b.get(pos..pos.saturating_add(56)) {
            if h[16..20] != h[20..24] {
                continue;
            }
            for off in [24, 32] {
                let n = u64::from_le_bytes(h[off..off + 8].try_into().expect("8-byte slice"));
                if n > MAX_ENTRIES as u64 {
                    return Err(invalid("too many declared ZIP64 entries"));
                }
            }
        }
    }
    Ok(())
}
/// The ZIP crate indexes raw filename bytes and coalesces exact duplicates; compare
/// with the physical directory before presenting path-based extraction choices.
fn check_physical_zip_entries(data: &[u8], from: u64, expected: usize) -> io::Result<()> {
    let mut offset = usize::try_from(from).map_err(invalid)?;
    let mut count = 0usize;
    while data.get(offset..offset.saturating_add(4)) == Some(b"PK\x01\x02") {
        let header = data
            .get(offset..offset.saturating_add(46))
            .ok_or_else(|| invalid("short ZIP directory header"))?;
        let len = [28, 30, 32]
            .into_iter()
            .map(|at| u16::from_le_bytes([header[at], header[at + 1]]) as usize)
            .sum::<usize>();
        offset = offset
            .checked_add(46 + len)
            .filter(|end| *end <= data.len())
            .ok_or_else(|| invalid("ZIP directory header extends beyond input"))?;
        count += 1;
        if count > expected {
            return Err(invalid("ambiguous duplicate ZIP member"));
        }
    }
    if count != expected {
        return Err(invalid("ZIP directory entry count mismatch"));
    }
    Ok(())
}
pub(crate) struct Zip<'a> {
    z: ZipArchive<Cursor<&'a [u8]>>,
    pub index: BTreeMap<String, (usize, u64, bool)>,
    budget: usize,
}
impl<'a> Zip<'a> {
    pub fn new(data: &'a [u8]) -> io::Result<Self> {
        if data.len() > MAX_BYTES {
            return Err(invalid("archive source exceeds preview size limit"));
        }
        zip_directory_budget(data)?;
        let mut z = ZipArchive::new(Cursor::new(data)).map_err(invalid)?;
        if z.len() > MAX_ENTRIES {
            return Err(invalid("too many archive members"));
        }
        check_physical_zip_entries(data, z.central_directory_start(), z.len())?;
        let mut index = BTreeMap::new();
        let mut sum = 0u64;
        for i in 0..z.len() {
            let f = z.by_index_raw(i).map_err(invalid)?;
            let mode = f.unix_mode().unwrap_or(0) & 0o170000;
            if !matches!(mode, 0 | 0o040000 | 0o100000) {
                continue;
            }
            if f.is_dir() && matches!(f.name(), "." | "./") {
                continue;
            }
            let n = safe_name(f.name())?;
            sum = sum
                .checked_add(f.size())
                .ok_or_else(|| invalid("archive size overflow"))?;
            if sum > MAX_BYTES as u64 {
                return Err(invalid("archive exceeds decompressed byte limit"));
            }
            if index.insert(n, (i, f.size(), f.is_dir())).is_some() {
                return Err(invalid("duplicate archive member"));
            }
        }
        Ok(Self {
            z,
            index,
            budget: MAX_BYTES,
        })
    }
    pub fn bytes(&mut self, name: &str, max: usize) -> io::Result<Vec<u8>> {
        let (i, size, dir) = self
            .index
            .get(name)
            .copied()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "archive member missing"))?;
        let cap = max.min(self.budget);
        if dir || size > cap as u64 {
            return Err(invalid("invalid or oversized preview member"));
        }
        let f = self.z.by_index(i).map_err(invalid)?;
        let b = read_bound(f, cap.min(size as usize))?;
        if b.len() as u64 != size {
            return Err(invalid("archive member size mismatch"));
        }
        self.budget -= b.len();
        Ok(b)
    }
    pub fn xml(&mut self, name: &str) -> io::Result<String> {
        String::from_utf8(self.bytes(name, MAX_DOC_PART)?).map_err(invalid)
    }
}
fn gz_name(name: &str) -> io::Result<String> {
    let leaf = name.rsplit(['/', '\\']).next().unwrap_or("");
    safe_name(
        leaf.get(..leaf.len().saturating_sub(3))
            .filter(|s| !s.is_empty())
            .unwrap_or("uncompressed"),
    )
}
/// Sequential TAR/TGZ traversal; do not copy content of unselected members.
fn tar_read(r: impl Read, want: Option<&str>) -> io::Result<(Vec<ArchiveEntry>, Option<Vec<u8>>)> {
    // Includes padding and extended headers, so metadata floods do not evade the byte cap.
    let mut ar = tar::Archive::new(r.take(MAX_BYTES as u64 + 1));
    let mut rows = vec![];
    let mut found = None;
    let mut seen = BTreeSet::new();
    let mut total = 0u64;
    for (i, en) in ar.entries()?.enumerate() {
        if i >= MAX_ENTRIES {
            return Err(invalid("too many tar entries"));
        }
        let mut e = en?;
        let t = e.header().entry_type();
        if !t.is_file() && !t.is_dir() {
            continue;
        }
        let p = e.path_bytes();
        let p = std::str::from_utf8(&p).map_err(invalid)?;
        if t.is_dir() && matches!(p, "." | "./") {
            continue;
        }
        let n = safe_name(p)?;
        if !seen.insert(n.clone()) {
            return Err(invalid("duplicate tar path"));
        }
        let size = e.size();
        total = total
            .checked_add(size)
            .ok_or_else(|| invalid("tar size overflow"))?;
        if total > MAX_BYTES as u64 || e.raw_file_position().saturating_add(size) > MAX_BYTES as u64
        {
            return Err(invalid("tar exceeds preview limit"));
        }
        if want == Some(n.as_str()) && t.is_file() {
            let b = read_bound(&mut e, size as usize)?;
            if b.len() as u64 != size {
                return Err(invalid("short tar member"));
            }
            found = Some(b);
        }
        rows.push(ArchiveEntry {
            path: n,
            size,
            is_dir: t.is_dir(),
        });
    }
    rows.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((rows, found))
}
fn query(
    name: &str,
    data: &[u8],
    want: Option<&str>,
) -> io::Result<(Vec<ArchiveEntry>, Option<Vec<u8>>)> {
    if data.len() > MAX_BYTES {
        return Err(invalid("archive input too large"));
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return tar_read(flate2::read::MultiGzDecoder::new(data), want);
    }
    if lower.ends_with(".tar") {
        return tar_read(data, want);
    }
    if lower.ends_with(".gz") {
        let name = gz_name(name)?;
        let mut d = flate2::read::MultiGzDecoder::new(data);
        let (found, size) = if want == Some(name.as_str()) {
            let b = read_bound(&mut d, MAX_BYTES)?;
            let size = b.len() as u64;
            (Some(b), size)
        } else {
            let n = io::copy(&mut d.take(MAX_BYTES as u64 + 1), &mut io::sink())?;
            if n > MAX_BYTES as u64 {
                return Err(invalid("gzip exceeds preview limit"));
            }
            (None, n)
        };
        return Ok((
            vec![ArchiveEntry {
                path: name,
                size,
                is_dir: false,
            }],
            found,
        ));
    }
    let mut z = Zip::new(data)?;
    let rows = z
        .index
        .iter()
        .filter(|(_, (_, _, dir))| !*dir)
        .map(|(p, (_, n, dir))| ArchiveEntry {
            path: p.clone(),
            size: *n,
            is_dir: *dir,
        })
        .collect();
    let b = want.map(|n| z.bytes(n, MAX_BYTES)).transpose()?;
    Ok((rows, b))
}
pub fn list(name: &str, data: &[u8]) -> io::Result<Vec<ArchiveEntry>> {
    query(name, data, None).map(|v| v.0)
}
/// Returns file bytes, never interprets commands and never writes a local file.
pub fn member(name: &str, data: &[u8], path: &str) -> io::Result<Vec<u8>> {
    let path = safe_name(path)?;
    query(name, data, Some(&path))?
        .1
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "archive member missing"))
}
