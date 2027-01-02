//! Pure-Rust streaming STORE-mode ZIP writer (ZIP32 + ZIP64, zero new crates).
//!
//! Writes entries sequentially into a `.part` sibling via a 256 KiB `BufWriter`,
//! computing IEEE CRC-32 natively in Rust and atomically renaming `.part` ->
//! target path on `finish`. Eliminates JS `fflate` buffering, `pendingOut`
//! chunk arrays, and `concatChunks` doubling on desktop/mobile ZIP exports.

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use tauri::ipc::{InvokeBody, Request};

use crate::{normalize_local_file_path, temp_sibling, MAX_WRITE_CHUNK_BYTES};

const WRITER_BUF_BYTES: usize = 256 * 1024;
const MAX_ACTIVE_ZIPS: usize = 8;
const ZIP32_MAX_U32: u64 = u32::MAX as u64;
const ZIP32_MAX_ENTRIES: usize = u16::MAX as usize;
const ZIP_FLAGS_UTF8_AND_DESCRIPTOR: u16 = 0x0808;

const SIG_LFH: u32 = 0x0403_4b50;
const SIG_DATA_DESCRIPTOR: u32 = 0x0807_4b50;
const SIG_CDH: u32 = 0x0201_4b50;
const SIG_ZIP64_EOCD: u32 = 0x0606_4b50;
const SIG_ZIP64_LOCATOR: u32 = 0x0706_4b50;
const SIG_EOCD: u32 = 0x0605_4b50;

const CRC32_SLICE8: [[u32; 256]; 8] = {
    let mut tables = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut crc = i as u32;
        let mut j = 0;
        while j < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            j += 1;
        }
        tables[0][i] = crc;
        i += 1;
    }
    let mut t = 1;
    while t < 8 {
        let mut k = 0;
        while k < 256 {
            let prev = tables[t - 1][k];
            tables[t][k] = (prev >> 8) ^ tables[0][(prev & 0xFF) as usize];
            k += 1;
        }
        t += 1;
    }
    tables
};

/// Slicing-by-8 IEEE 802.3 CRC-32 update (~5-8x faster than byte-at-a-time, zero dependencies).
fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    let (chunks, tail) = data.as_chunks::<8>();
    for chunk in chunks {
        let lo = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]) ^ crc;
        let hi = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        crc = CRC32_SLICE8[7][(lo & 0xFF) as usize]
            ^ CRC32_SLICE8[6][((lo >> 8) & 0xFF) as usize]
            ^ CRC32_SLICE8[5][((lo >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE8[4][(lo >> 24) as usize]
            ^ CRC32_SLICE8[3][(hi & 0xFF) as usize]
            ^ CRC32_SLICE8[2][((hi >> 8) & 0xFF) as usize]
            ^ CRC32_SLICE8[1][((hi >> 16) & 0xFF) as usize]
            ^ CRC32_SLICE8[0][(hi >> 24) as usize];
    }
    for &b in tail {
        let idx = ((crc ^ (b as u32)) & 0xFF) as usize;
        crc = (crc >> 8) ^ CRC32_SLICE8[0][idx];
    }
    crc
}

/// Converts a Unix timestamp (seconds) into DOS `(time, date)` fields (UTC).
/// Uses Howard Hinnant's civil-from-days algorithm (zero `chrono` dependency).
fn unix_to_dos_datetime(unix_secs: Option<i64>) -> (u16, u16) {
    let secs = unix_secs.unwrap_or(1_577_836_800).max(315_532_800); // clamp >= 1980-01-01
    let days = secs.div_euclid(86_400);
    let secs_of_day = secs.rem_euclid(86_400);
    let hour = (secs_of_day / 3600) as u16;
    let minute = ((secs_of_day % 3600) / 60) as u16;
    let second = ((secs_of_day % 60) / 2) as u16;

    // civil_from_days
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u16; // [1, 31]
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u16; // [1, 12]
    let year = (if m <= 2 { y + 1 } else { y }).clamp(1980, 2107) as u16;

    let dos_time = (hour << 11) | (minute << 5) | second;
    let dos_date = ((year - 1980) << 9) | (m << 5) | d;
    (dos_time, dos_date)
}

struct FinishedEntry {
    name: Vec<u8>,
    crc32: u32,
    size: u64,
    local_header_offset: u64,
    dos_time: u16,
    dos_date: u16,
    zip64_entry: bool,
}

struct ActiveEntry {
    name: Vec<u8>,
    crc_state: u32,
    size: u64,
    local_header_offset: u64,
    dos_time: u16,
    dos_date: u16,
    zip64_descriptor: bool,
}

pub(crate) struct ZipSession {
    final_path: PathBuf,
    temp_path: PathBuf,
    writer: Option<BufWriter<File>>,
    offset: u64,
    entries: Vec<FinishedEntry>,
    current: Option<ActiveEntry>,
    uses_zip64: bool,
    finished: bool,
}

impl Drop for ZipSession {
    fn drop(&mut self) {
        if !self.finished {
            let _ = self.writer.take();
            let _ = fs::remove_file(&self.temp_path);
        }
    }
}

fn validate_zip_entry_name(name: &str) -> Result<String, String> {
    if name.contains('\0') {
        return Err("ZIP entry name contains NUL byte".to_string());
    }
    let normalized = name.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    if trimmed.is_empty() {
        return Err("ZIP entry name is empty".to_string());
    }
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    if parts.is_empty() {
        return Err("ZIP entry name is empty".to_string());
    }
    for (i, part) in parts.iter().enumerate() {
        if *part == "." || *part == ".." {
            return Err(format!("ZIP entry name contains invalid segment: {part}"));
        }
        if i == 0
            && part.len() == 2
            && part.as_bytes()[0].is_ascii_alphabetic()
            && part.as_bytes()[1] == b':'
        {
            return Err("ZIP entry name must not contain a drive prefix".to_string());
        }
    }
    Ok(parts.join("/"))
}

impl ZipSession {
    pub(crate) fn open(final_path: PathBuf) -> Result<Self, String> {
        if let Some(parent) = final_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
        }
        static ZIP_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = ZIP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut rand_bytes = [0u8; 8];
        let _ = getrandom::fill(&mut rand_bytes);
        let rand_hex = u64::from_le_bytes(rand_bytes);
        let temp_path = temp_sibling(
            &final_path,
            &format!("{}-{seq}-{rand_hex:016x}.part", std::process::id()),
        )?;
        let mut opts = OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let file = opts
            .open(&temp_path)
            .map_err(|e| format!("Failed to create temp ZIP {}: {e}", temp_path.display()))?;
        Ok(Self {
            final_path,
            temp_path,
            writer: Some(BufWriter::with_capacity(WRITER_BUF_BYTES, file)),
            offset: 0,
            entries: Vec::new(),
            current: None,
            uses_zip64: false,
            finished: false,
        })
    }

    fn write_all(&mut self, bytes: &[u8]) -> Result<(), String> {
        self.writer
            .as_mut()
            .ok_or_else(|| "ZIP session already closed".to_string())?
            .write_all(bytes)
            .map_err(|e| format!("ZIP write failed: {e}"))?;
        self.offset = self.offset.saturating_add(bytes.len() as u64);
        Ok(())
    }

    pub(crate) fn begin_entry(
        &mut self,
        name: &str,
        mtime_unix: Option<i64>,
        expected_size: Option<u64>,
    ) -> Result<(), String> {
        if self.current.is_some() {
            return Err("Previous ZIP entry was not closed".to_string());
        }
        let name = validate_zip_entry_name(name)?;
        let name_bytes = name.as_bytes().to_vec();
        if name_bytes.is_empty() || name_bytes.len() > u16::MAX as usize {
            return Err("Invalid ZIP entry path length".to_string());
        }
        let (dos_time, dos_date) = unix_to_dos_datetime(mtime_unix);
        // Use ZIP64 descriptor if expected size exceeds ZIP32 OR is unknown (`None`).
        let zip64_descriptor = expected_size.is_none_or(|s| s > ZIP32_MAX_U32);
        let local_header_offset = self.offset;
        let version_needed: u16 = if zip64_descriptor { 45 } else { 20 };

        let mut lfh = Vec::with_capacity(30 + name_bytes.len() + if zip64_descriptor { 20 } else { 0 });
        lfh.extend_from_slice(&SIG_LFH.to_le_bytes());
        lfh.extend_from_slice(&version_needed.to_le_bytes());
        lfh.extend_from_slice(&ZIP_FLAGS_UTF8_AND_DESCRIPTOR.to_le_bytes());
        lfh.extend_from_slice(&0u16.to_le_bytes()); // method 0 = STORE
        lfh.extend_from_slice(&dos_time.to_le_bytes());
        lfh.extend_from_slice(&dos_date.to_le_bytes());
        lfh.extend_from_slice(&0u32.to_le_bytes()); // CRC in data descriptor
        let placeholder_size: u32 = if zip64_descriptor { u32::MAX } else { 0 };
        lfh.extend_from_slice(&placeholder_size.to_le_bytes()); // compressed size
        lfh.extend_from_slice(&placeholder_size.to_le_bytes()); // uncompressed size
        lfh.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        let extra_len: u16 = if zip64_descriptor { 20 } else { 0 };
        lfh.extend_from_slice(&extra_len.to_le_bytes());
        lfh.extend_from_slice(&name_bytes);
        if zip64_descriptor {
            lfh.extend_from_slice(&0x0001u16.to_le_bytes()); // ZIP64 extra tag
            lfh.extend_from_slice(&16u16.to_le_bytes()); // payload bytes
            lfh.extend_from_slice(&0u64.to_le_bytes()); // uncompressed (patched via DD)
            lfh.extend_from_slice(&0u64.to_le_bytes()); // compressed (patched via DD)
        }

        self.write_all(&lfh)?;
        if zip64_descriptor {
            self.uses_zip64 = true;
        }
        self.current = Some(ActiveEntry {
            name: name_bytes,
            crc_state: !0u32,
            size: 0,
            local_header_offset,
            dos_time,
            dos_date,
            zip64_descriptor,
        });
        Ok(())
    }

    pub(crate) fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let Some(entry) = self.current.as_mut() else {
            return Err("No active ZIP entry".to_string());
        };
        entry.crc_state = crc32_update(entry.crc_state, bytes);
        entry.size = entry.size.saturating_add(bytes.len() as u64);
        self.write_all(bytes)
    }

    pub(crate) fn end_entry(&mut self) -> Result<(), String> {
        let Some(entry) = self.current.take() else {
            return Err("No active ZIP entry to end".to_string());
        };
        let crc = !entry.crc_state;
        let use_zip64 = entry.zip64_descriptor || entry.size > ZIP32_MAX_U32;
        if use_zip64 {
            self.uses_zip64 = true;
            let mut dd = [0u8; 24];
            dd[0..4].copy_from_slice(&SIG_DATA_DESCRIPTOR.to_le_bytes());
            dd[4..8].copy_from_slice(&crc.to_le_bytes());
            dd[8..16].copy_from_slice(&entry.size.to_le_bytes());
            dd[16..24].copy_from_slice(&entry.size.to_le_bytes());
            self.write_all(&dd)?;
        } else {
            let mut dd = [0u8; 16];
            dd[0..4].copy_from_slice(&SIG_DATA_DESCRIPTOR.to_le_bytes());
            dd[4..8].copy_from_slice(&crc.to_le_bytes());
            dd[8..12].copy_from_slice(&(entry.size as u32).to_le_bytes());
            dd[12..16].copy_from_slice(&(entry.size as u32).to_le_bytes());
            self.write_all(&dd)?;
        }

        self.entries.push(FinishedEntry {
            name: entry.name,
            crc32: crc,
            size: entry.size,
            local_header_offset: entry.local_header_offset,
            dos_time: entry.dos_time,
            dos_date: entry.dos_date,
            zip64_entry: use_zip64,
        });
        Ok(())
    }

    pub(crate) fn finish(mut self) -> Result<(), String> {
        if self.current.is_some() {
            return Err("Cannot finish ZIP with an open entry".to_string());
        }

        let cd_offset = self.offset;
        for entry in &self.entries {
            let need_size64 = entry.zip64_entry || entry.size > ZIP32_MAX_U32;
            let need_off64 = entry.local_header_offset > ZIP32_MAX_U32;
            let need_z64_extra = need_size64 || need_off64;
            if need_z64_extra {
                self.uses_zip64 = true;
            }

            let mut extra_buf = [0u8; 32];
            let mut extra_len: usize = 0;
            if need_z64_extra {
                let mut data_len: usize = 0;
                let base = 4;
                if need_size64 {
                    extra_buf[base + data_len..base + data_len + 8]
                        .copy_from_slice(&entry.size.to_le_bytes());
                    data_len += 8;
                    extra_buf[base + data_len..base + data_len + 8]
                        .copy_from_slice(&entry.size.to_le_bytes());
                    data_len += 8;
                }
                if need_off64 {
                    extra_buf[base + data_len..base + data_len + 8]
                        .copy_from_slice(&entry.local_header_offset.to_le_bytes());
                    data_len += 8;
                }
                extra_buf[0..2].copy_from_slice(&0x0001u16.to_le_bytes());
                extra_buf[2..4].copy_from_slice(&(data_len as u16).to_le_bytes());
                extra_len = base + data_len;
            }

            let version_needed: u16 = if need_z64_extra { 45 } else { 20 };
            let size32: u32 = if need_size64 {
                u32::MAX
            } else {
                entry.size as u32
            };
            let off32: u32 = if need_off64 {
                u32::MAX
            } else {
                entry.local_header_offset as u32
            };

            let mut cdh = [0u8; 46];
            cdh[0..4].copy_from_slice(&SIG_CDH.to_le_bytes());
            cdh[4..6].copy_from_slice(&45u16.to_le_bytes()); // version made by
            cdh[6..8].copy_from_slice(&version_needed.to_le_bytes());
            cdh[8..10].copy_from_slice(&ZIP_FLAGS_UTF8_AND_DESCRIPTOR.to_le_bytes());
            cdh[10..12].copy_from_slice(&0u16.to_le_bytes()); // STORE
            cdh[12..14].copy_from_slice(&entry.dos_time.to_le_bytes());
            cdh[14..16].copy_from_slice(&entry.dos_date.to_le_bytes());
            cdh[16..20].copy_from_slice(&entry.crc32.to_le_bytes());
            cdh[20..24].copy_from_slice(&size32.to_le_bytes());
            cdh[24..28].copy_from_slice(&size32.to_le_bytes());
            cdh[28..30].copy_from_slice(&(entry.name.len() as u16).to_le_bytes());
            cdh[30..32].copy_from_slice(&(extra_len as u16).to_le_bytes());
            // bytes 32..42 remain zero (comment len, disk number, internal/external attrs)
            cdh[42..46].copy_from_slice(&off32.to_le_bytes());

            let writer = self
                .writer
                .as_mut()
                .ok_or_else(|| "ZIP session already closed".to_string())?;
            writer
                .write_all(&cdh)
                .and_then(|()| writer.write_all(&entry.name))
                .and_then(|()| writer.write_all(&extra_buf[..extra_len]))
                .map_err(|e| format!("ZIP central dir write failed: {e}"))?;
            self.offset = self
                .offset
                .saturating_add((46 + entry.name.len() + extra_len) as u64);
        }

        let cd_size = self.offset.saturating_sub(cd_offset);
        let entry_count = self.entries.len();
        let needs_zip64_eocd = self.uses_zip64
            || entry_count >= ZIP32_MAX_ENTRIES
            || cd_size > ZIP32_MAX_U32
            || cd_offset > ZIP32_MAX_U32;

        if needs_zip64_eocd {
            let z64_eocd_offset = self.offset;
            let mut z64_eocd = [0u8; 56];
            z64_eocd[0..4].copy_from_slice(&SIG_ZIP64_EOCD.to_le_bytes());
            z64_eocd[4..12].copy_from_slice(&44u64.to_le_bytes());
            z64_eocd[12..14].copy_from_slice(&45u16.to_le_bytes());
            z64_eocd[14..16].copy_from_slice(&45u16.to_le_bytes());
            z64_eocd[24..32].copy_from_slice(&(entry_count as u64).to_le_bytes());
            z64_eocd[32..40].copy_from_slice(&(entry_count as u64).to_le_bytes());
            z64_eocd[40..48].copy_from_slice(&cd_size.to_le_bytes());
            z64_eocd[48..56].copy_from_slice(&cd_offset.to_le_bytes());
            self.write_all(&z64_eocd)?;

            let mut locator = [0u8; 20];
            locator[0..4].copy_from_slice(&SIG_ZIP64_LOCATOR.to_le_bytes());
            locator[8..16].copy_from_slice(&z64_eocd_offset.to_le_bytes());
            locator[16..20].copy_from_slice(&1u32.to_le_bytes());
            self.write_all(&locator)?;
        }

        let eocd_entries: u16 = if entry_count >= ZIP32_MAX_ENTRIES {
            u16::MAX
        } else {
            entry_count as u16
        };
        let eocd_cd_size: u32 = if cd_size > ZIP32_MAX_U32 {
            u32::MAX
        } else {
            cd_size as u32
        };
        let eocd_cd_offset: u32 = if cd_offset > ZIP32_MAX_U32 {
            u32::MAX
        } else {
            cd_offset as u32
        };

        let mut eocd = [0u8; 22];
        eocd[0..4].copy_from_slice(&SIG_EOCD.to_le_bytes());
        eocd[8..10].copy_from_slice(&eocd_entries.to_le_bytes());
        eocd[10..12].copy_from_slice(&eocd_entries.to_le_bytes());
        eocd[12..16].copy_from_slice(&eocd_cd_size.to_le_bytes());
        eocd[16..20].copy_from_slice(&eocd_cd_offset.to_le_bytes());
        self.write_all(&eocd)?;

        self.writer
            .as_mut()
            .ok_or_else(|| "ZIP session already closed".to_string())?
            .flush()
            .map_err(|e| format!("ZIP flush failed: {e}"))?;
        let file = self
            .writer
            .take()
            .ok_or_else(|| "ZIP session already closed".to_string())?
            .into_inner()
            .map_err(|e| format!("ZIP finish buffer failed: {e}"))?;
        file.sync_all()
            .map_err(|e| format!("ZIP sync failed: {e}"))?;
        drop(file);

        if let Err(rename_err) = fs::rename(&self.temp_path, &self.final_path) {
            fs::copy(&self.temp_path, &self.final_path).map_err(|copy_err| {
                let _ = fs::remove_file(&self.temp_path);
                format!(
                    "Failed to finalize ZIP {}: rename={rename_err}; copy={copy_err}",
                    self.final_path.display()
                )
            })?;
            let _ = fs::remove_file(&self.temp_path);
        }
        self.finished = true;
        Ok(())
    }

    pub(crate) fn abort(mut self) {
        self.finished = true;
        let _ = self.writer.take();
        let _ = fs::remove_file(&self.temp_path);
    }
}

type SharedZipSlot = std::sync::Arc<tokio::sync::Mutex<Option<ZipSession>>>;

static NEXT_ZIP_ID: AtomicU64 = AtomicU64::new(1);

fn sessions() -> &'static Mutex<HashMap<String, SharedZipSlot>> {
    static SESSIONS: OnceLock<Mutex<HashMap<String, SharedZipSlot>>> = OnceLock::new();
    SESSIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn abort_all() {
    let drained: Vec<SharedZipSlot> = sessions()
        .lock()
        .map(|mut map| map.drain().map(|(_, s)| s).collect())
        .unwrap_or_default();
    for slot in drained {
        if let Ok(mut guard) = slot.try_lock() {
            if let Some(s) = guard.take() {
                s.abort();
            }
        }
    }
}

#[tauri::command]
pub async fn zip_writer_open(path: String) -> Result<String, String> {
    if path.starts_with("content://") {
        return Err("content:// URIs are not supported by native zip_writer".to_string());
    }
    let final_path = normalize_local_file_path(&path)?;
    {
        let map = sessions()
            .lock()
            .map_err(|_| "ZIP session lock poisoned".to_string())?;
        if map.len() >= MAX_ACTIVE_ZIPS {
            return Err("Too many concurrent ZIP exports".to_string());
        }
    }
    let session = tauri::async_runtime::spawn_blocking(move || ZipSession::open(final_path))
        .await
        .map_err(|e| format!("zip_writer_open join failed: {e}"))??;
    let id = format!("zip_{}", NEXT_ZIP_ID.fetch_add(1, Ordering::Relaxed));
    let mut map = sessions()
        .lock()
        .map_err(|_| "ZIP session lock poisoned".to_string())?;
    if map.len() >= MAX_ACTIVE_ZIPS {
        drop(map);
        session.abort();
        return Err("Too many concurrent ZIP exports".to_string());
    }
    map.insert(
        id.clone(),
        std::sync::Arc::new(tokio::sync::Mutex::new(Some(session))),
    );
    Ok(id)
}

fn get_slot(id: &str) -> Result<SharedZipSlot, String> {
    sessions()
        .lock()
        .map_err(|_| "ZIP session lock poisoned".to_string())?
        .get(id)
        .cloned()
        .ok_or_else(|| format!("Unknown ZIP session {id}"))
}

#[tauri::command]
pub async fn zip_writer_begin_entry(
    id: String,
    name: String,
    mtime_unix: Option<i64>,
    expected_size: Option<u64>,
) -> Result<(), String> {
    let slot = get_slot(&id)?;
    let mut guard = slot.lock().await;
    let mut session = guard
        .take()
        .ok_or_else(|| format!("ZIP session {id} already aborted or finished"))?;
    let (session, inner_res) = match tauri::async_runtime::spawn_blocking(move || {
        let r = session.begin_entry(&name, mtime_unix, expected_size);
        (session, r)
    })
    .await
    {
        Ok(pair) => pair,
        Err(e) => {
            drop(guard);
            if let Ok(mut map) = sessions().lock() {
                map.remove(&id);
            }
            return Err(format!("zip_writer_begin_entry join failed: {e}"));
        }
    };
    if inner_res.is_ok() {
        *guard = Some(session);
    } else {
        drop(guard);
        if let Ok(mut map) = sessions().lock() {
            map.remove(&id);
        }
        let _ = tauri::async_runtime::spawn_blocking(move || session.abort()).await;
    }
    inner_res
}

#[tauri::command]
pub async fn zip_writer_write_chunk(request: Request<'_>) -> Result<(), String> {
    let id = request
        .headers()
        .get("x-zip-id")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Missing x-zip-id header".to_string())?
        .to_string();
    let bytes: Vec<u8> = match request.body() {
        InvokeBody::Raw(raw) => {
            if raw.len() > MAX_WRITE_CHUNK_BYTES {
                return Err(format!("ZIP chunk too large ({} bytes)", raw.len()));
            }
            raw.clone()
        }
        InvokeBody::Json(val) => {
            let arr = val.as_array().ok_or_else(|| {
                "Expected raw binary body or JSON byte array for zip_writer_write_chunk".to_string()
            })?;
            if arr.len() > MAX_WRITE_CHUNK_BYTES {
                return Err(format!("ZIP chunk too large ({} bytes)", arr.len()));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let n = item
                    .as_u64()
                    .ok_or_else(|| "Invalid byte in JSON ZIP chunk".to_string())?;
                if n > 255 {
                    return Err("Byte out of range in JSON ZIP chunk".to_string());
                }
                out.push(n as u8);
            }
            out
        }
    };
    let slot = get_slot(&id)?;
    let mut guard = slot.lock().await;
    let mut session = guard
        .take()
        .ok_or_else(|| format!("ZIP session {id} already aborted or finished"))?;
    let (session, inner_res) = match tauri::async_runtime::spawn_blocking(move || {
        let r = session.write_chunk(&bytes);
        (session, r)
    })
    .await
    {
        Ok(pair) => pair,
        Err(e) => {
            drop(guard);
            if let Ok(mut map) = sessions().lock() {
                map.remove(&id);
            }
            return Err(format!("zip_writer_write_chunk join failed: {e}"));
        }
    };
    if inner_res.is_ok() {
        *guard = Some(session);
    } else {
        drop(guard);
        if let Ok(mut map) = sessions().lock() {
            map.remove(&id);
        }
        let _ = tauri::async_runtime::spawn_blocking(move || session.abort()).await;
    }
    inner_res
}

#[tauri::command]
pub async fn zip_writer_end_entry(id: String) -> Result<(), String> {
    let slot = get_slot(&id)?;
    let mut guard = slot.lock().await;
    let mut session = guard
        .take()
        .ok_or_else(|| format!("ZIP session {id} already aborted or finished"))?;
    let (session, inner_res) = match tauri::async_runtime::spawn_blocking(move || {
        let r = session.end_entry();
        (session, r)
    })
    .await
    {
        Ok(pair) => pair,
        Err(e) => {
            drop(guard);
            if let Ok(mut map) = sessions().lock() {
                map.remove(&id);
            }
            return Err(format!("zip_writer_end_entry join failed: {e}"));
        }
    };
    if inner_res.is_ok() {
        *guard = Some(session);
    } else {
        drop(guard);
        if let Ok(mut map) = sessions().lock() {
            map.remove(&id);
        }
        let _ = tauri::async_runtime::spawn_blocking(move || session.abort()).await;
    }
    inner_res
}

#[tauri::command]
pub async fn zip_writer_finish(id: String) -> Result<(), String> {
    let slot = get_slot(&id)?;
    let mut guard = slot.lock().await;
    let session = guard
        .take()
        .ok_or_else(|| format!("ZIP session {id} already aborted or finished"))?;
    drop(guard);
    if let Ok(mut map) = sessions().lock() {
        map.remove(&id);
    }
    tauri::async_runtime::spawn_blocking(move || session.finish())
        .await
        .map_err(|e| format!("zip_writer_finish join failed: {e}"))?
}

#[tauri::command]
pub async fn zip_writer_abort(id: String) -> Result<(), String> {
    let slot = sessions().lock().ok().and_then(|mut map| map.remove(&id));
    if let Some(slot) = slot {
        // Wait for any in-flight blocking op to finish, then abort cleanly.
        let mut guard = slot.lock().await;
        if let Some(s) = guard.take() {
            let _ = tauri::async_runtime::spawn_blocking(move || s.abort()).await;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_zip_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "teledrive-zip-{tag}-{}-{nanos}.zip",
            std::process::id()
        ))
    }

    #[test]
    fn crc32_matches_ieee_standard_vector() {
        let crc = !crc32_update(!0u32, b"123456789");
        assert_eq!(crc, 0xCBF4_3926);

        // Verify slicing-by-8 matches byte-by-byte reference across alignments and lengths.
        let ref_crc = |data: &[u8]| {
            let mut c = !0u32;
            for &b in data {
                c = (c >> 8) ^ CRC32_SLICE8[0][((c ^ (b as u32)) & 0xFF) as usize];
            }
            !c
        };
        let mut buf = Vec::with_capacity(4096);
        let mut seed = 0x9E37_79B9u32;
        for _ in 0..4096 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            buf.push((seed >> 24) as u8);
        }
        for len in 0..=80 {
            assert_eq!(!crc32_update(!0u32, &buf[..len]), ref_crc(&buf[..len]));
        }
        assert_eq!(!crc32_update(!0u32, &buf), ref_crc(&buf));
    }

    #[test]
    fn dos_datetime_converts_leap_year_utc() {
        // 2024-02-29 12:34:56 UTC
        let (dos_time, dos_date) = unix_to_dos_datetime(Some(1_709_210_096));
        assert_eq!(dos_time >> 11, 12);
        assert_eq!((dos_time >> 5) & 0x3F, 34);
        assert_eq!((dos_time & 0x1F) * 2, 56);
        assert_eq!((dos_date >> 9) + 1980, 2024);
        assert_eq!((dos_date >> 5) & 0x0F, 2);
        assert_eq!(dos_date & 0x1F, 29);
    }

    #[test]
    fn writes_valid_multi_entry_zip_with_utf8_and_descriptors() {
        let dest = temp_zip_path("multi");
        let mut s = ZipSession::open(dest.clone()).unwrap();
        s.begin_entry("folder/héllo.txt", Some(1_709_210_096), Some(5))
            .unwrap();
        s.write_chunk(b"he").unwrap();
        s.write_chunk(b"llo").unwrap();
        s.end_entry().unwrap();

        s.begin_entry("empty.bin", None, Some(0)).unwrap();
        s.end_entry().unwrap();
        s.finish().unwrap();

        let bytes = fs::read(&dest).unwrap();
        let _ = fs::remove_file(&dest);

        // Verify Local File Header, Data Descriptor, Central Dir, and EOCD signatures
        assert_eq!(u32::from_le_bytes(bytes[0..4].try_into().unwrap()), SIG_LFH);
        let eocd_pos = bytes.len() - 22;
        assert_eq!(
            u32::from_le_bytes(bytes[eocd_pos..eocd_pos + 4].try_into().unwrap()),
            SIG_EOCD
        );
        let total_entries =
            u16::from_le_bytes(bytes[eocd_pos + 10..eocd_pos + 12].try_into().unwrap());
        assert_eq!(total_entries, 2);
        let cd_off =
            u32::from_le_bytes(bytes[eocd_pos + 16..eocd_pos + 20].try_into().unwrap()) as usize;
        assert_eq!(
            u32::from_le_bytes(bytes[cd_off..cd_off + 4].try_into().unwrap()),
            SIG_CDH
        );
        let crc_hello = !crc32_update(!0u32, b"hello");
        assert_eq!(
            u32::from_le_bytes(bytes[cd_off + 16..cd_off + 20].try_into().unwrap()),
            crc_hello
        );
        let name_len =
            u16::from_le_bytes(bytes[cd_off + 28..cd_off + 30].try_into().unwrap()) as usize;
        assert_eq!(
            std::str::from_utf8(&bytes[cd_off + 46..cd_off + 46 + name_len]).unwrap(),
            "folder/héllo.txt"
        );
    }

    #[test]
    fn abort_removes_part_file_without_creating_destination() {
        let dest = temp_zip_path("abort");
        let mut s = ZipSession::open(dest.clone()).unwrap();
        let part = s.temp_path.clone();
        s.begin_entry("a.bin", None, Some(3)).unwrap();
        s.write_chunk(b"abc").unwrap();
        assert!(part.exists());
        s.abort();
        assert!(!part.exists());
        assert!(!dest.exists());
    }

    #[test]
    fn validates_and_normalizes_zip_entry_names() {
        assert_eq!(
            validate_zip_entry_name("folder\\sub/file.txt").unwrap(),
            "folder/sub/file.txt"
        );
        assert_eq!(
            validate_zip_entry_name("/abs/path.txt").unwrap(),
            "abs/path.txt"
        );
        assert!(validate_zip_entry_name("../evil.txt").is_err());
        assert!(validate_zip_entry_name("C:/windows/win.ini").is_err());
        assert!(validate_zip_entry_name("bad\0name.txt").is_err());
    }
}
