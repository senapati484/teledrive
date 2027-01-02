// Copyright (C) 2026 TeleDrive Authors
// SPDX-License-Identifier: GPL-3.0-or-later

//! WinFsp-based Windows drive mounting integration for TeleDrive WebDAV.
//!
//! Provides native Windows filesystem mounting using WinFsp, exposing TeleDrive
//! as a drive letter (e.g., `Z:` or configurable). On Windows, it handles
//! mounting/unmounting, autostart integration on system startup, and bridges
//! filesystem operations to the local loopback WebDAV server.
//! On non-Windows platforms, it provides graceful stubs and status reporting.

use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, Weak};
#[cfg(windows)]
use tauri::Manager;
use tauri::{AppHandle, State};

use crate::webdav::WebdavSettings;

#[cfg_attr(not(windows), allow(dead_code))]
const MOUNT_HTTP_READ_TIMEOUT_SECS: u64 = 180;
const MOUNT_HTTP_BODY_TIMEOUT_SECS: u64 = 1800;

/// Disk-backed staging buffer for WinFsp writes so multi-gigabyte (>2 GB) files
/// stream through a temporary file instead of allocating gigabytes of RAM.
pub struct WriteStaging {
    staging_dir: PathBuf,
    path: Option<PathBuf>,
    file: Option<std::fs::File>,
    size: u64,
    preserve_on_drop: bool,
}

impl WriteStaging {
    pub fn new(staging_dir: PathBuf) -> Self {
        Self {
            staging_dir,
            path: None,
            file: None,
            size: 0,
            preserve_on_drop: false,
        }
    }

    pub fn set_preserve_on_drop(&mut self, preserve: bool) {
        self.preserve_on_drop = preserve;
    }

    pub fn len(&self) -> u64 {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn ensure_file(&mut self) -> std::io::Result<&mut std::fs::File> {
        if self.file.is_none() {
            static STAGING_SEQ: AtomicU64 = AtomicU64::new(1);
            if let Ok(meta) = std::fs::symlink_metadata(&self.staging_dir) {
                if meta.file_type().is_symlink() || !meta.is_dir() {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "Refusing to use symlinked or non-directory WinFsp staging path",
                    ));
                }
            }
            std::fs::create_dir_all(&self.staging_dir)?;
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let seq = STAGING_SEQ.fetch_add(1, AtomicOrdering::Relaxed);
            let file_path = self.staging_dir.join(format!(
                "mount-{}-{nanos}-{seq}.tmp",
                std::process::id()
            ));
            let file = std::fs::OpenOptions::new()
                .create_new(true)
                .read(true)
                .write(true)
                .open(&file_path)?;
            self.path = Some(file_path);
            self.file = Some(file);
        }
        self.file
            .as_mut()
            .ok_or_else(|| std::io::Error::other("staging file not initialized"))
    }

    pub fn write_at(
        &mut self,
        offset: u64,
        write_to_eof: bool,
        data: &[u8],
    ) -> std::io::Result<usize> {
        let start = if write_to_eof { self.size } else { offset };
        let current_size = self.size;
        let file = self.ensure_file()?;
        if start > current_size {
            file.set_len(start)?;
        }
        file.seek(SeekFrom::Start(start))?;
        file.write_all(data)?;
        let end = start.saturating_add(data.len() as u64);
        if end > self.size {
            self.size = end;
        }
        Ok(data.len())
    }

    pub fn read_at(&mut self, offset: u64, buf: &mut [u8]) -> std::io::Result<usize> {
        if offset >= self.size || buf.is_empty() {
            return Ok(0);
        }
        let Some(file) = self.file.as_mut() else {
            return Ok(0);
        };
        let available = self.size - offset;
        let want = available.min(buf.len() as u64) as usize;
        file.seek(SeekFrom::Start(offset))?;
        let mut total = 0usize;
        while total < want {
            let n = file.read(&mut buf[total..want])?;
            if n == 0 {
                break;
            }
            total += n;
        }
        Ok(total)
    }

    pub fn set_len(&mut self, new_size: u64) -> std::io::Result<()> {
        if new_size == 0 && self.file.is_none() {
            self.size = 0;
            return Ok(());
        }
        let file = self.ensure_file()?;
        file.set_len(new_size)?;
        self.size = new_size;
        Ok(())
    }

    pub fn clear(&mut self) -> std::io::Result<()> {
        self.set_len(0)
    }

    pub fn flush(&mut self) -> std::io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.flush()?;
        }
        Ok(())
    }

    pub fn replace_from_remote<F>(&mut self, fetcher: F) -> std::io::Result<()>
    where
        F: FnOnce(&mut std::fs::File) -> std::io::Result<u64>,
    {
        self.set_len(0)?;
        let file = self.ensure_file()?;
        let result = (|| -> std::io::Result<u64> {
            file.seek(SeekFrom::Start(0))?;
            let written = fetcher(file)?;
            file.flush()?;
            Ok(written)
        })();
        match result {
            Ok(written) => {
                self.size = written;
                Ok(())
            }
            Err(err) => {
                self.size = 0;
                self.file.take();
                if let Some(path) = self.path.take() {
                    let _ = std::fs::remove_file(path);
                }
                Err(err)
            }
        }
    }
}

/// Tracks open WinFsp handle paths so renaming a file or directory retargets
/// every live handle (not just the handle that issued the rename).
#[derive(Default)]
pub struct OpenPathTracker {
    handles: Mutex<Vec<Weak<Mutex<String>>>>,
}

impl OpenPathTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&self, path: &str) -> Arc<Mutex<String>> {
        let entry = Arc::new(Mutex::new(path.to_string()));
        if let Ok(mut list) = self.handles.lock() {
            list.retain(|w| w.strong_count() > 0);
            list.push(Arc::downgrade(&entry));
        }
        entry
    }

    pub fn retarget(&self, old_path: &str, new_path: &str) {
        let prefix = if old_path == "/" {
            "/".to_string()
        } else {
            format!("{old_path}/")
        };
        if let Ok(mut list) = self.handles.lock() {
            list.retain(|weak| {
                let Some(arc) = weak.upgrade() else {
                    return false;
                };
                if let Ok(mut p) = arc.lock() {
                    if *p == old_path {
                        *p = new_path.to_string();
                    } else if old_path != "/" && p.starts_with(&prefix) {
                        let suffix = &p[old_path.len()..];
                        *p = format!("{new_path}{suffix}");
                    }
                }
                true
            });
        }
    }
}

/// Removes orphaned staging temp files left behind by crashed processes.
pub fn cleanup_stale_staging_dir(staging_dir: &Path) {
    let Ok(entries) = std::fs::read_dir(staging_dir) else {
        return;
    };
    let current_pid_prefix = format!("mount-{}-", std::process::id());
    for entry in entries.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("mount-")
            && !name_str.starts_with("mount-failed-")
            && !name_str.ends_with(".keep")
            && !name_str.starts_with(&current_pid_prefix)
        {
            let path = entry.path();
            let mut keep_marker = path.as_os_str().to_os_string();
            keep_marker.push(".keep");
            if Path::new(&keep_marker).exists() {
                continue;
            }
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Removes preserved `mount-failed-*` plaintext staging files and `.keep` markers on logout/account switch.
pub fn purge_failed_staging_dir(staging_dir: &Path) {
    if let Ok(meta) = std::fs::symlink_metadata(staging_dir) {
        if meta.file_type().is_symlink() || !meta.is_dir() {
            return;
        }
    }
    let Ok(entries) = std::fs::read_dir(staging_dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with("mount-failed-") || name_str.ends_with(".keep") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Drop for WriteStaging {
    fn drop(&mut self) {
        self.file.take();
        if let Some(path) = self.path.take() {
            if self.preserve_on_drop {
                let preserved = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .and_then(|n| n.strip_prefix("mount-"))
                    .map(|rest| path.with_file_name(format!("mount-failed-{rest}")));
                if let Some(dest) = preserved {
                    if let Err(err) = std::fs::rename(&path, &dest) {
                        eprintln!(
                            "[webdav_mount] failed to rename preserved staging file {:?} -> {:?} ({err}); writing .keep marker",
                            path, dest
                        );
                        let mut keep_marker = path.as_os_str().to_os_string();
                        keep_marker.push(".keep");
                        if let Err(marker_err) = std::fs::write(&keep_marker, b"failed-upload\n") {
                            eprintln!(
                                "[webdav_mount] failed to write keep marker {:?} ({marker_err})",
                                Path::new(&keep_marker)
                            );
                        }
                    }
                }
            } else {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

/// Streams a `PUT` request body directly from a staging file on disk so >2 GB
/// uploads never buffer in memory or hit short header timeouts.
pub fn stream_put_from_file(
    port: u16,
    auth_header: &str,
    path: &str,
    file_path: Option<&Path>,
    content_len: u64,
) -> std::io::Result<u16> {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
    let timeout = Some(std::time::Duration::from_secs(MOUNT_HTTP_BODY_TIMEOUT_SECS));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let encoded_path = percent_encode_path(path);
    let head = format!(
        "PUT {encoded_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth_header}\r\nContent-Length: {content_len}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(head.as_bytes())?;

    if content_len > 0 {
        let Some(src_path) = file_path else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "Missing staging file for non-empty PUT",
            ));
        };
        let mut src = std::fs::File::open(src_path)?;
        let mut remaining = content_len;
        let mut buf = vec![0u8; 64 * 1024];
        while remaining > 0 {
            let want = remaining.min(buf.len() as u64) as usize;
            let n = src.read(&mut buf[..want])?;
            if n == 0 {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "Staging file truncated before Content-Length",
                ));
            }
            stream.write_all(&buf[..n])?;
            remaining -= n as u64;
        }
    }
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid HTTP status line")
        })?;
    Ok(status)
}

/// Streams a `GET` (optionally with `Range`) response directly into `dest` on disk.
pub fn stream_get_to_file(
    port: u16,
    auth_header: &str,
    path: &str,
    offset: u64,
    length: Option<u64>,
    dest: &mut std::fs::File,
) -> std::io::Result<(u16, u64)> {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))?;
    let timeout = Some(std::time::Duration::from_secs(MOUNT_HTTP_BODY_TIMEOUT_SECS));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);

    let encoded_path = percent_encode_path(path);
    let mut head = format!(
        "GET {encoded_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth_header}\r\nConnection: close\r\n"
    );
    if let Some(len) = length.filter(|&l| l > 0) {
        let end = offset.saturating_add(len).saturating_sub(1);
        head.push_str(&format!("Range: bytes={offset}-{end}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.flush()?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line)?;
    let status = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidData, "Invalid HTTP status line")
        })?;

    let mut expected_len: Option<u64> = None;
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line)?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                expected_len = value.trim().parse::<u64>().ok();
            }
        }
    }

    if status != 200 && status != 206 {
        return Ok((status, 0));
    }

    let written = std::io::copy(&mut reader, dest)?;
    if let Some(expected) = expected_len {
        if written != expected {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!("HTTP GET body truncated: expected {expected} bytes, got {written}"),
            ));
        }
    }
    Ok((status, written))
}

/// Mount status returned to frontend callers and settings UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MountStatus {
    /// Whether the drive is currently mounted.
    pub mounted: bool,
    /// The active mount point (e.g., "Z:"), or None if unmounted.
    pub mount_point: Option<String>,
    /// Error message if mount failed or WinFsp is not installed.
    pub error: Option<String>,
    /// Whether WinFsp is detected and installed on this machine.
    pub winfsp_installed: bool,
}

// ---------------------------------------------------------------------------
// Cross-platform helper functions and types
// ---------------------------------------------------------------------------

/// Normalizes a user-specified mount point into a canonical drive letter (e.g. "Z:").
pub fn normalize_mount_point(input: &str) -> String {
    let trimmed = input.trim().to_uppercase();
    if trimmed.is_empty() {
        "Z:".to_string()
    } else if trimmed.len() == 1
        && trimmed
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        format!("{trimmed}:")
    } else {
        trimmed
    }
}

/// Percent-encodes a path so spaces and special characters are safe for HTTP URLs.
pub fn percent_encode_path(path: &str) -> String {
    let mut encoded = String::with_capacity(path.len() * 2);
    for b in path.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => {
                encoded.push(b as char);
            }
            _ => {
                encoded.push_str(&format!("%{b:02X}"));
            }
        }
    }
    encoded
}

/// Decodes percent-encoded URL components.
pub fn percent_decode_path(input: &str) -> Result<String, &'static str> {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("truncated percent-escape");
            }
            let high = hex_val(bytes[i + 1]).ok_or("invalid percent-escape")?;
            let low = hex_val(bytes[i + 2]).ok_or("invalid percent-escape")?;
            out.push((high << 4) | low);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "invalid utf-8 in decoded path")
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Standard RFC 4648 base64 encoder for HTTP Basic authentication headers.
pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        out.push(TABLE[b0 >> 2] as char);
        out.push(TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Converts seconds since UNIX epoch to Windows FILETIME (100-nanosecond intervals since Jan 1, 1601).
pub fn unix_secs_to_filetime(secs: u64) -> u64 {
    secs.saturating_mul(10_000_000)
        .saturating_add(116_444_736_000_000_000)
}

/// Returns the current timestamp in Windows FILETIME units.
pub fn current_filetime() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    unix_secs_to_filetime(now)
}

/// Howard Hinnant algorithm for Gregorian calendar civil date to unix timestamp.
pub fn days_from_civil(year: i32, month: u32, day: u32) -> i64 {
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u32;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    (era as i64 * 146097 + doe as i64) - 719468
}

/// Parses an HTTP Date header (RFC 1123 / RFC 822) into Windows FILETIME.
pub fn parse_http_date_to_filetime(s: &str) -> u64 {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 5 {
        let day: u32 = parts[1].parse().unwrap_or(1);
        let month = match parts[2] {
            "Jan" => 1,
            "Feb" => 2,
            "Mar" => 3,
            "Apr" => 4,
            "May" => 5,
            "Jun" => 6,
            "Jul" => 7,
            "Aug" => 8,
            "Sep" => 9,
            "Oct" => 10,
            "Nov" => 11,
            "Dec" => 12,
            _ => 1,
        };
        let year: i32 = parts[3].parse().unwrap_or(2026);
        let time_parts: Vec<&str> = parts[4].split(':').collect();
        if time_parts.len() == 3 {
            let hour: u32 = time_parts[0].parse().unwrap_or(0);
            let min: u32 = time_parts[1].parse().unwrap_or(0);
            let sec: u32 = time_parts[2].parse().unwrap_or(0);
            let unix_secs = days_from_civil(year, month, day) * 86400
                + (hour as i64 * 3600 + min as i64 * 60 + sec as i64);
            if unix_secs >= 0 {
                return unix_secs_to_filetime(unix_secs as u64);
            }
        }
    }
    current_filetime()
}

/// A parsed WebDAV resource item from a PROPFIND response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebdavResource {
    pub href: String,
    pub name: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: u64,
}

impl WebdavResource {
    /// Checks if this resource represents the query path itself.
    pub fn is_same_path(&self, query_path: &str) -> bool {
        let q = query_path.trim_end_matches('/');
        let h = self.href.trim_end_matches('/');
        if q == h {
            return true;
        }
        if let Some(pos) = h.find("://") {
            if let Some(slash) = h[pos + 3..].find('/') {
                let path_only = &h[pos + 3 + slash..];
                return path_only.trim_end_matches('/') == q;
            }
        }
        false
    }
}

/// Parses a WebDAV PROPFIND Multi-Status XML body into resources.
pub fn parse_propfind_multistatus(xml: &str) -> Vec<WebdavResource> {
    let mut entries = Vec::new();
    let mut pos = 0;
    while let Some(start) = find_tag_ci(&xml[pos..], "<D:response")
        .or_else(|| find_tag_ci(&xml[pos..], "<response"))
    {
        let resp_start = pos + start;
        let end_tag = find_tag_ci(&xml[resp_start..], "</D:response>")
            .map(|e| (e, 13))
            .or_else(|| find_tag_ci(&xml[resp_start..], "</response>").map(|e| (e, 11)));
        let (end_offset, tag_len) = match end_tag {
            Some(e) => e,
            None => break,
        };
        let resp_end = resp_start + end_offset + tag_len;
        let slice = &xml[resp_start..resp_end];
        if let Some(entry) = parse_single_response(slice) {
            entries.push(entry);
        }
        pos = resp_end;
    }
    entries
}

fn find_tag_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return Some(0);
    }
    if n.len() > h.len() {
        return None;
    }
    // XML tag names are ASCII, so byte-wise ASCII case-insensitive matching
    // avoids Unicode case-folding byte-length changes and preserves UTF-8 boundaries.
    h.windows(n.len()).position(|w| w.eq_ignore_ascii_case(n))
}

fn extract_xml_text<'a>(xml: &'a str, tag_name: &str) -> Option<&'a str> {
    let open_tag_d = format!("<D:{tag_name}>");
    let close_tag_d = format!("</D:{tag_name}>");
    let open_tag = format!("<{tag_name}>");
    let close_tag = format!("</{tag_name}>");

    if let Some(start) = find_tag_ci(xml, &open_tag_d) {
        let content_start = start + open_tag_d.len();
        if let Some(end) = find_tag_ci(&xml[content_start..], &close_tag_d) {
            return Some(&xml[content_start..content_start + end]);
        }
    }
    if let Some(start) = find_tag_ci(xml, &open_tag) {
        let content_start = start + open_tag.len();
        if let Some(end) = find_tag_ci(&xml[content_start..], &close_tag) {
            return Some(&xml[content_start..content_start + end]);
        }
    }
    None
}

fn parse_single_response(xml: &str) -> Option<WebdavResource> {
    let raw_href = extract_xml_text(xml, "href")?.trim();
    let href = percent_decode_path(raw_href).unwrap_or_else(|_| raw_href.to_string());

    let is_dir = find_tag_ci(xml, "<D:collection").is_some()
        || find_tag_ci(xml, "<collection").is_some();

    let size = if is_dir {
        0
    } else {
        extract_xml_text(xml, "getcontentlength")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
    };

    let modified = extract_xml_text(xml, "getlastmodified")
        .map(|s| parse_http_date_to_filetime(s.trim()))
        .unwrap_or_else(current_filetime);

    let clean_href = href.trim_end_matches('/');
    let name = clean_href
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();

    Some(WebdavResource {
        href,
        name,
        is_dir,
        size,
        modified,
    })
}

// ---------------------------------------------------------------------------
// Windows implementation: WinFsp FileSystemContext
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win_impl {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        FreeLibrary, HLOCAL, LocalFree, STATUS_ACCESS_DENIED, STATUS_BUFFER_OVERFLOW,
        STATUS_END_OF_FILE, STATUS_FILE_IS_A_DIRECTORY, STATUS_INTERNAL_ERROR,
        STATUS_OBJECT_NAME_COLLISION, STATUS_OBJECT_NAME_NOT_FOUND,
    };
    use windows::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows::Win32::Security::PSECURITY_DESCRIPTOR;
    use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
    use windows::Win32::System::LibraryLoader::{
        GetModuleHandleW, LoadLibraryExW, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR,
        LOAD_LIBRARY_SEARCH_SYSTEM32,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use winfsp::constants::FspCleanupFlags;
    use winfsp::filesystem::{
        DirBuffer, DirInfo, DirMarker, FileInfo, FileSecurity, FileSystemContext,
        ModificationDescriptor, OpenFileInfo, VolumeInfo, WideNameInfo,
    };
    use winfsp::host::{FileSystemHost, FineGuard};
    use winfsp::{FspError, U16CStr};

    // Fallback grants only SYSTEM and Administrators — never Everyone (WD).
    const FALLBACK_ROOT_SDDL: &str = "O:BAG:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

    fn current_user_sid_string() -> Option<String> {
        use windows::core::PWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
        use windows::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};

        unsafe {
            let mut token = windows::Win32::Foundation::HANDLE::default();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return None;
            }
            let mut needed = 0u32;
            let _ = GetTokenInformation(token, TokenUser, None, 0, &mut needed);
            if needed == 0 {
                let _ = CloseHandle(token);
                return None;
            }
            let mut buf = vec![0u8; needed as usize];
            let ok = GetTokenInformation(
                token,
                TokenUser,
                Some(buf.as_mut_ptr() as *mut _),
                needed,
                &mut needed,
            )
            .is_ok();
            let _ = CloseHandle(token);
            if !ok {
                return None;
            }
            let token_user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut sid_pwstr = PWSTR::null();
            if ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr).is_err()
                || sid_pwstr.is_null()
            {
                return None;
            }
            let sid = sid_pwstr.to_string().ok();
            let _ = LocalFree(Some(HLOCAL(sid_pwstr.0 as *mut _)));
            sid.filter(|s| s.starts_with("S-1-"))
        }
    }

    pub fn make_root_security() -> Vec<u8> {
        let sddl = match current_user_sid_string() {
            Some(sid) => format!("O:{sid}G:{sid}D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})"),
            None => FALLBACK_ROOT_SDDL.to_string(),
        };
        let wide: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        let mut size = 0u32;
        unsafe {
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                Some(&mut size),
            )
            .is_ok()
            {
                let bytes =
                    std::slice::from_raw_parts(descriptor.0 as *const u8, size as usize).to_vec();
                let _ = LocalFree(Some(HLOCAL(descriptor.0)));
                bytes
            } else {
                Vec::new()
            }
        }
    }

    pub fn find_winfsp_dll() -> Option<PathBuf> {
        let dll_name = crate::webdav_mount::winfsp_dll_name_for_arch(std::env::consts::ARCH);
        let subkeys = [
            windows::core::w!("SOFTWARE\\WinFsp"),
            windows::core::w!("SOFTWARE\\WOW6432Node\\WinFsp"),
        ];
        for subkey in subkeys {
            let mut hkey = HKEY::default();
            let status =
                unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey, Some(0), KEY_READ, &mut hkey) };
            if status.is_ok() {
                let mut buf = [0u16; 512];
                let mut size = (buf.len() * 2) as u32;
                let query = unsafe {
                    RegQueryValueExW(
                        hkey,
                        windows::core::w!("InstallDir"),
                        None,
                        None,
                        Some(buf.as_mut_ptr() as *mut u8),
                        Some(&mut size),
                    )
                };
                let _ = unsafe { RegCloseKey(hkey) };
                if query.is_ok() && size >= 2 {
                    let install_dir = crate::webdav_mount::trim_utf16_nul(&buf, size as usize);
                    if !install_dir.is_empty() {
                        let dll = PathBuf::from(install_dir).join("bin").join(dll_name);
                        if dll.exists() {
                            return Some(dll);
                        }
                    }
                }
            }
        }
        None
    }

    pub fn check_winfsp_installed() -> bool {
        let dll_name = crate::webdav_mount::winfsp_dll_name_for_arch(std::env::consts::ARCH);
        let wide_name: Vec<u16> = dll_name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            // Fast path: already loaded in this process.
            if GetModuleHandleW(PCWSTR(wide_name.as_ptr())).is_ok() {
                return true;
            }
        }
        // Only load WinFsp from its verified HKLM InstallDir (never from the
        // writable application directory via LOAD_LIBRARY_SEARCH_DEFAULT_DIRS).
        if let Some(dll_path) = find_winfsp_dll() {
            let wide_dll: Vec<u16> = dll_path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                if let Ok(module) = LoadLibraryExW(
                    PCWSTR(wide_dll.as_ptr()),
                    None,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                ) {
                    let _ = FreeLibrary(module);
                    return true;
                }
            }
        }
        false
    }

    pub fn init_winfsp() -> Result<(), String> {
        // Acquire an owned module reference strictly from HKLM InstallDir before
        // winfsp_init() so a concurrent check_winfsp_installed() probe cannot
        // unload the DLL and the writable app directory is never searched.
        let preload_guard = find_winfsp_dll().and_then(|dll_path| {
            let wide_dll: Vec<u16> = dll_path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            unsafe {
                LoadLibraryExW(
                    PCWSTR(wide_dll.as_ptr()),
                    None,
                    LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
                )
                .ok()
            }
        });
        let Some(module) = preload_guard else {
            return Err("WinFsp is not installed. Please install WinFsp from https://winfsp.dev/ to mount TeleDrive as a Windows drive.".to_string());
        };
        let init_res = winfsp::winfsp_init();
        unsafe {
            let _ = FreeLibrary(module);
        }
        init_res.map_err(|e| format!("Failed to initialize WinFsp: {e:?}"))?;
        Ok(())
    }

    pub fn ntfs_path_to_webdav(file_name: &U16CStr) -> String {
        let s = file_name.to_string_lossy();
        let mut normalized = s.replace('\\', "/");
        if !normalized.starts_with('/') {
            normalized.insert(0, '/');
        }
        if normalized.len() > 1 && normalized.ends_with('/') {
            normalized.pop();
        }
        normalized
    }

    pub struct TeleDriveFileContext {
        pub path: Arc<Mutex<String>>,
        pub is_dir: bool,
        pub file_info: Mutex<FileInfo>,
        pub dir_buffer: DirBuffer,
        pub staging: Mutex<WriteStaging>,
        pub modified: AtomicBool,
        pub delete_on_close: AtomicBool,
    }

    impl TeleDriveFileContext {
        pub fn new(
            path_handle: Arc<Mutex<String>>,
            is_dir: bool,
            size: u64,
            filetime: u64,
            staging_dir: PathBuf,
        ) -> Self {
            let attrs = if is_dir {
                FILE_ATTRIBUTE_DIRECTORY.0
            } else {
                FILE_ATTRIBUTE_NORMAL.0
            };
            let info = FileInfo {
                file_attributes: attrs,
                reparse_tag: 0,
                allocation_size: size,
                file_size: size,
                creation_time: filetime,
                last_access_time: filetime,
                last_write_time: filetime,
                change_time: filetime,
                index_number: 0,
                hard_links: 0,
                ea_size: 0,
            };
            Self {
                path: path_handle,
                is_dir,
                file_info: Mutex::new(info),
                dir_buffer: DirBuffer::new(),
                staging: Mutex::new(WriteStaging::new(staging_dir)),
                modified: AtomicBool::new(false),
                delete_on_close: AtomicBool::new(false),
            }
        }

        pub fn try_current_path(&self) -> winfsp::Result<String> {
            self.path
                .lock()
                .map(|g| g.clone())
                .map_err(|_| FspError::NTSTATUS(STATUS_INTERNAL_ERROR.0))
        }

        pub fn lock_file_info(&self) -> winfsp::Result<std::sync::MutexGuard<'_, FileInfo>> {
            self.file_info
                .lock()
                .map_err(|_| FspError::NTSTATUS(STATUS_INTERNAL_ERROR.0))
        }

        pub fn lock_staging(&self) -> winfsp::Result<std::sync::MutexGuard<'_, WriteStaging>> {
            self.staging
                .lock()
                .map_err(|_| FspError::NTSTATUS(STATUS_INTERNAL_ERROR.0))
        }
    }

    pub struct TeleDriveFs {
        pub conn: Arc<Mutex<(u16, String)>>,
        pub root_security: Vec<u8>,
        pub staging_dir: PathBuf,
        pub open_paths: OpenPathTracker,
    }

    impl TeleDriveFs {
        pub fn new(
            port: u16,
            username: &str,
            password: &str,
            staging_base_dir: Option<PathBuf>,
        ) -> Self {
            let creds = format!("{username}:{password}");
            let auth_header = format!("Basic {}", encode_base64(creds.as_bytes()));
            let staging_dir = staging_base_dir
                .map(|d| d.join("winfsp_staging"))
                .unwrap_or_else(|| std::env::temp_dir().join("teledrive-winfsp-staging"));
            cleanup_stale_staging_dir(&staging_dir);
            Self {
                conn: Arc::new(Mutex::new((port, auth_header))),
                root_security: make_root_security(),
                staging_dir,
                open_paths: OpenPathTracker::new(),
            }
        }

        pub fn connection_info(&self) -> (u16, String) {
            let guard = match self.conn.lock() {
                Ok(g) => g,
                Err(poisoned) => poisoned.into_inner(),
            };
            guard.clone()
        }

        pub fn http_request(
            &self,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
            body: &[u8],
        ) -> Result<(u16, Vec<u8>), FspError> {
            let (port, auth_header) = self.connection_info();
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port))
                .map_err(|_| FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0))?;
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(
                    MOUNT_HTTP_READ_TIMEOUT_SECS,
                )))
                .ok();
            stream
                .set_write_timeout(Some(std::time::Duration::from_secs(
                    MOUNT_HTTP_READ_TIMEOUT_SECS,
                )))
                .ok();

            let encoded_path = percent_encode_path(path);
            let mut head = format!(
                "{method} {encoded_path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: {auth_header}\r\nConnection: close\r\n"
            );
            for (name, val) in headers {
                head.push_str(name);
                head.push_str(": ");
                head.push_str(val);
                head.push_str("\r\n");
            }
            if !body.is_empty() || method == "PUT" {
                head.push_str(&format!("Content-Length: {}\r\n", body.len()));
            }
            head.push_str("\r\n");

            use std::io::{Read, Write};
            stream.write_all(head.as_bytes()).map_err(FspError::from)?;
            if !body.is_empty() {
                stream.write_all(body).map_err(FspError::from)?;
            }
            stream.flush().map_err(FspError::from)?;

            let mut raw = Vec::new();
            stream.read_to_end(&mut raw).map_err(FspError::from)?;

            let split = raw
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .ok_or(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0))?;

            let head_str = String::from_utf8_lossy(&raw[..split]);
            let status_line = head_str.lines().next().unwrap_or_default();
            let status: u16 = status_line
                .split_whitespace()
                .nth(1)
                .unwrap_or("500")
                .parse()
                .unwrap_or(500);

            Ok((status, raw[split + 4..].to_vec()))
        }

        pub fn propfind(&self, path: &str, depth: u8) -> Result<Vec<WebdavResource>, FspError> {
            let depth_str = depth.to_string();
            let headers = [("Depth", depth_str.as_str()), ("Content-Length", "0")];
            let (status, body) = self.http_request("PROPFIND", path, &headers, b"")?;
            if status == 404 {
                return Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0));
            }
            if status != 207 && status != 200 {
                return Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0));
            }
            let xml = String::from_utf8_lossy(&body);
            Ok(parse_propfind_multistatus(&xml))
        }

        pub fn get(&self, path: &str, offset: u64, length: usize) -> Result<Vec<u8>, FspError> {
            let end = offset.saturating_add(length as u64).saturating_sub(1);
            let range = format!("bytes={offset}-{end}");
            let headers = [("Range", range.as_str())];
            let (status, body) = self.http_request("GET", path, &headers, b"")?;
            if status == 404 {
                return Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0));
            }
            if status != 200 && status != 206 {
                return Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0));
            }
            Ok(body)
        }

        pub fn put_staging(&self, path: &str, staging: &WriteStaging) -> Result<(), FspError> {
            let (port, auth_header) = self.connection_info();
            let status = stream_put_from_file(
                port,
                &auth_header,
                path,
                staging.path(),
                staging.len(),
            )
            .map_err(FspError::from)?;
            if status == 200 || status == 201 || status == 204 {
                Ok(())
            } else {
                Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0))
            }
        }

        pub fn hydrate_staging_from_remote(
            &self,
            path: &str,
            cur_size: u64,
            staging: &mut WriteStaging,
        ) -> Result<(), FspError> {
            if cur_size == 0 {
                return Ok(());
            }
            let (port, auth_header) = self.connection_info();
            staging
                .replace_from_remote(|file| {
                    let (status, written) = stream_get_to_file(
                        port,
                        &auth_header,
                        path,
                        0,
                        Some(cur_size),
                        file,
                    )?;
                    if status != 200 && status != 206 {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::Other,
                            format!("WebDAV GET returned status {status}"),
                        ));
                    }
                    if written != cur_size {
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::UnexpectedEof,
                            format!("WebDAV GET hydrated {written} bytes, expected {cur_size}"),
                        ));
                    }
                    Ok(written)
                })
                .map_err(FspError::from)
        }

        pub fn mkcol(&self, path: &str) -> Result<(), FspError> {
            let (status, _) = self.http_request("MKCOL", path, &[("Content-Length", "0")], b"")?;
            if status == 201 || status == 200 {
                Ok(())
            } else if status == 405 {
                Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_COLLISION.0))
            } else {
                Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0))
            }
        }

        pub fn delete(&self, path: &str) -> Result<(), FspError> {
            let (status, _) = self.http_request("DELETE", path, &[("Content-Length", "0")], b"")?;
            if status == 200 || status == 204 || status == 404 {
                Ok(())
            } else {
                Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0))
            }
        }

        pub fn move_resource(
            &self,
            path: &str,
            destination: &str,
            overwrite: bool,
        ) -> Result<(), FspError> {
            let (port, _) = self.connection_info();
            let dest_url = format!(
                "http://127.0.0.1:{port}{}",
                percent_encode_path(destination)
            );
            let headers = [
                ("Destination", dest_url.as_str()),
                ("Overwrite", if overwrite { "T" } else { "F" }),
                ("Content-Length", "0"),
            ];
            let (status, _) = self.http_request("MOVE", path, &headers, b"")?;
            if status == 201 || status == 204 {
                Ok(())
            } else if status == 404 {
                Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0))
            } else if status == 412 {
                Err(FspError::NTSTATUS(STATUS_OBJECT_NAME_COLLISION.0))
            } else {
                Err(FspError::NTSTATUS(STATUS_ACCESS_DENIED.0))
            }
        }
    }

    impl FileSystemContext for TeleDriveFs {
        type FileContext = TeleDriveFileContext;

        fn get_security_by_name(
            &self,
            file_name: &U16CStr,
            security_descriptor: Option<&mut [c_void]>,
            _reparse_point_resolver: impl FnOnce(&U16CStr) -> Option<FileSecurity>,
        ) -> winfsp::Result<FileSecurity> {
            let path = ntfs_path_to_webdav(file_name);
            let attributes = if path == "/" {
                FILE_ATTRIBUTE_DIRECTORY.0
            } else {
                let resources = self.propfind(&path, 0)?;
                let res = resources
                    .into_iter()
                    .next()
                    .ok_or(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0))?;
                if res.is_dir {
                    FILE_ATTRIBUTE_DIRECTORY.0
                } else {
                    FILE_ATTRIBUTE_NORMAL.0
                }
            };

            let sec_size = self.root_security.len() as u64;
            if let Some(buf) = security_descriptor {
                if (buf.len() as u64) < sec_size {
                    return Ok(FileSecurity {
                        reparse: false,
                        sz_security_descriptor: sec_size,
                        attributes,
                    });
                }
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.root_security.as_ptr(),
                        buf.as_mut_ptr() as *mut u8,
                        self.root_security.len(),
                    );
                }
            }

            Ok(FileSecurity {
                reparse: false,
                sz_security_descriptor: sec_size,
                attributes,
            })
        }

        fn open(
            &self,
            file_name: &U16CStr,
            _create_options: u32,
            _granted_access: u32,
            file_info: &mut OpenFileInfo,
        ) -> winfsp::Result<Self::FileContext> {
            let path = ntfs_path_to_webdav(file_name);
            if path == "/" {
                let now = current_filetime();
                let info = file_info.as_mut();
                info.file_attributes = FILE_ATTRIBUTE_DIRECTORY.0;
                info.creation_time = now;
                info.last_write_time = now;
                info.last_access_time = now;
                info.change_time = now;
                return Ok(TeleDriveFileContext::new(
                    self.open_paths.register("/"),
                    true,
                    0,
                    now,
                    self.staging_dir.clone(),
                ));
            }

            let resources = self.propfind(&path, 0)?;
            let res = resources
                .into_iter()
                .next()
                .ok_or(FspError::NTSTATUS(STATUS_OBJECT_NAME_NOT_FOUND.0))?;

            let info = file_info.as_mut();
            info.file_attributes = if res.is_dir {
                FILE_ATTRIBUTE_DIRECTORY.0
            } else {
                FILE_ATTRIBUTE_NORMAL.0
            };
            info.file_size = res.size;
            info.allocation_size = res.size;
            info.creation_time = res.modified;
            info.last_write_time = res.modified;
            info.last_access_time = res.modified;
            info.change_time = res.modified;

            Ok(TeleDriveFileContext::new(
                self.open_paths.register(&path),
                res.is_dir,
                res.size,
                res.modified,
                self.staging_dir.clone(),
            ))
        }

        fn close(&self, _context: Self::FileContext) {}

        fn get_volume_info(&self, out_volume_info: &mut VolumeInfo) -> winfsp::Result<()> {
            out_volume_info.total_size = 100 * 1024 * 1024 * 1024; // 100 GB virtual drive
            out_volume_info.free_size = 100 * 1024 * 1024 * 1024;
            out_volume_info.set_volume_label("TeleDrive");
            Ok(())
        }

        fn get_file_info(
            &self,
            context: &Self::FileContext,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            let guard = context.lock_file_info()?;
            *file_info = guard.clone();
            Ok(())
        }

        fn read_directory(
            &self,
            context: &Self::FileContext,
            _pattern: Option<&U16CStr>,
            marker: DirMarker,
            buffer: &mut [u8],
        ) -> winfsp::Result<u32> {
            if marker.is_none() {
                let buffer_lock = context.dir_buffer.acquire(true, None)?;

                // Write '.' entry
                let mut dot = DirInfo::<255>::new();
                dot.set_name(".")?;
                dot.file_info_mut().file_attributes = FILE_ATTRIBUTE_DIRECTORY.0;
                dot.file_info_mut().last_write_time = current_filetime();
                buffer_lock.write(&mut dot)?;

                // Write '..' entry
                let mut dotdot = DirInfo::<255>::new();
                dotdot.set_name("..")?;
                dotdot.file_info_mut().file_attributes = FILE_ATTRIBUTE_DIRECTORY.0;
                dotdot.file_info_mut().last_write_time = current_filetime();
                buffer_lock.write(&mut dotdot)?;

                // Query directory children from WebDAV
                let dir_path = context.try_current_path()?;
                let entries = self.propfind(&dir_path, 1).unwrap_or_default();
                for entry in entries {
                    if entry.is_same_path(&dir_path) {
                        continue;
                    }
                    let mut dir_entry = DirInfo::<255>::new();
                    if dir_entry.set_name(&entry.name).is_ok() {
                        let info = dir_entry.file_info_mut();
                        info.file_attributes = if entry.is_dir {
                            FILE_ATTRIBUTE_DIRECTORY.0
                        } else {
                            FILE_ATTRIBUTE_NORMAL.0
                        };
                        info.file_size = entry.size;
                        info.allocation_size = entry.size;
                        info.last_write_time = entry.modified;
                        info.creation_time = entry.modified;
                        info.last_access_time = entry.modified;
                        info.change_time = entry.modified;
                        let _ = buffer_lock.write(&mut dir_entry);
                    }
                }
            }

            Ok(context.dir_buffer.read(marker, buffer))
        }

        fn read(
            &self,
            context: &Self::FileContext,
            buffer: &mut [u8],
            offset: u64,
        ) -> winfsp::Result<u32> {
            if context.is_dir {
                return Err(FspError::NTSTATUS(STATUS_FILE_IS_A_DIRECTORY.0));
            }
            if context.modified.load(Ordering::SeqCst) {
                let mut staging = context.lock_staging()?;
                if offset >= staging.len() {
                    return Err(FspError::NTSTATUS(STATUS_END_OF_FILE.0));
                }
                let read = staging.read_at(offset, buffer).map_err(FspError::from)?;
                if read == 0 {
                    return Err(FspError::NTSTATUS(STATUS_END_OF_FILE.0));
                }
                return Ok(read as u32);
            }

            let path = context.try_current_path()?;
            let bytes = self.get(&path, offset, buffer.len())?;
            if bytes.is_empty() {
                return Err(FspError::NTSTATUS(STATUS_END_OF_FILE.0));
            }
            let len = bytes.len().min(buffer.len());
            buffer[..len].copy_from_slice(&bytes[..len]);
            Ok(len as u32)
        }

        fn create(
            &self,
            file_name: &U16CStr,
            create_options: u32,
            _granted_access: u32,
            _file_attributes: u32,
            _security_descriptor: Option<&[c_void]>,
            _allocation_size: u64,
            _extra_buffer: Option<&[u8]>,
            _extra_buffer_is_reparse_point: bool,
            file_info: &mut OpenFileInfo,
        ) -> winfsp::Result<Self::FileContext> {
            const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
            let is_dir = (create_options & FILE_DIRECTORY_FILE) != 0;
            let path = ntfs_path_to_webdav(file_name);

            if is_dir {
                self.mkcol(&path)?;
                let now = current_filetime();
                let info = file_info.as_mut();
                info.file_attributes = FILE_ATTRIBUTE_DIRECTORY.0;
                info.creation_time = now;
                info.last_write_time = now;
                info.last_access_time = now;
                info.change_time = now;
                Ok(TeleDriveFileContext::new(
                    self.open_paths.register(&path),
                    true,
                    0,
                    now,
                    self.staging_dir.clone(),
                ))
            } else {
                let now = current_filetime();
                let info = file_info.as_mut();
                info.file_attributes = FILE_ATTRIBUTE_NORMAL.0;
                info.creation_time = now;
                info.last_write_time = now;
                info.last_access_time = now;
                info.change_time = now;
                let ctx = TeleDriveFileContext::new(
                    self.open_paths.register(&path),
                    false,
                    0,
                    now,
                    self.staging_dir.clone(),
                );
                ctx.modified.store(true, Ordering::SeqCst);
                Ok(ctx)
            }
        }

        fn write(
            &self,
            context: &Self::FileContext,
            buffer: &[u8],
            offset: u64,
            write_to_eof: bool,
            constrained_io: bool,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<u32> {
            let mut staging = context.lock_staging()?;
            if !context.modified.load(Ordering::SeqCst) && staging.is_empty() {
                let cur_size = context.lock_file_info()?.file_size;
                if cur_size > 0 {
                    let path = context.try_current_path()?;
                    self.hydrate_staging_from_remote(&path, cur_size, &mut staging)?;
                }
            }
            if constrained_io {
                let cur_len = staging.len();
                if offset >= cur_len {
                    *file_info = context.lock_file_info()?.clone();
                    return Ok(0);
                }
                let max_bytes = (cur_len - offset).min(buffer.len() as u64) as usize;
                let written = staging
                    .write_at(offset, false, &buffer[..max_bytes])
                    .map_err(FspError::from)?;
                context.modified.store(true, Ordering::SeqCst);
                let now = current_filetime();
                let mut info = context.lock_file_info()?;
                info.last_write_time = now;
                info.change_time = now;
                *file_info = info.clone();
                return Ok(written as u32);
            }
            let written = staging
                .write_at(offset, write_to_eof, buffer)
                .map_err(FspError::from)?;
            context.modified.store(true, Ordering::SeqCst);

            let total_size = staging.len();
            let now = current_filetime();
            let mut info = context.lock_file_info()?;
            info.file_size = total_size;
            info.allocation_size = info.allocation_size.max(total_size);
            info.last_write_time = now;
            info.change_time = now;
            *file_info = info.clone();
            Ok(written as u32)
        }

        fn overwrite(
            &self,
            context: &Self::FileContext,
            file_attributes: u32,
            replace_file_attributes: bool,
            _allocation_size: u64,
            _extra_buffer: Option<&[u8]>,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            let mut staging = context.lock_staging()?;
            staging.clear().map_err(FspError::from)?;
            context.modified.store(true, Ordering::SeqCst);

            let now = current_filetime();
            let mut info = context.lock_file_info()?;
            if replace_file_attributes {
                info.file_attributes = file_attributes;
            } else {
                info.file_attributes |= file_attributes;
            }
            info.file_size = 0;
            info.allocation_size = 0;
            info.last_write_time = now;
            info.change_time = now;
            *file_info = info.clone();
            Ok(())
        }

        fn cleanup(&self, context: &Self::FileContext, _file_name: Option<&U16CStr>, flags: u32) {
            let Ok(path) = context.try_current_path() else {
                return;
            };
            if context.delete_on_close.load(Ordering::SeqCst)
                || FspCleanupFlags::FspCleanupDelete.is_flagged(flags)
            {
                let _ = self.delete(&path);
            } else if context.modified.load(Ordering::SeqCst) {
                let Ok(mut staging) = context.lock_staging() else {
                    return;
                };
                if let Err(err) = staging.flush() {
                    staging.set_preserve_on_drop(true);
                    eprintln!(
                        "[webdav_mount] failed to flush staging file for '{path}' on close ({err}); preserving {:?}",
                        staging.path()
                    );
                    return;
                }
                match self.put_staging(&path, &staging) {
                    Ok(()) => {
                        staging.set_preserve_on_drop(false);
                        context.modified.store(false, Ordering::SeqCst);
                    }
                    Err(err) => {
                        staging.set_preserve_on_drop(true);
                        eprintln!(
                            "[webdav_mount] failed to upload '{path}' on close ({err:?}); preserving staged file {:?}",
                            staging.path()
                        );
                    }
                }
            }
        }

        fn flush(
            &self,
            context: Option<&Self::FileContext>,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            if let Some(ctx) = context {
                if ctx.modified.load(Ordering::SeqCst) {
                    let mut staging = ctx.lock_staging()?;
                    staging.flush().map_err(FspError::from)?;
                    let path = ctx.try_current_path()?;
                    self.put_staging(&path, &staging)?;
                    staging.set_preserve_on_drop(false);
                    ctx.modified.store(false, Ordering::SeqCst);
                }
                let guard = ctx.lock_file_info()?;
                *file_info = guard.clone();
            }
            Ok(())
        }

        fn set_basic_info(
            &self,
            context: &Self::FileContext,
            file_attributes: u32,
            creation_time: u64,
            last_access_time: u64,
            last_write_time: u64,
            change_time: u64,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            let mut info = context.lock_file_info()?;
            if file_attributes != 0 && file_attributes != u32::MAX {
                info.file_attributes = file_attributes;
            }
            if creation_time != 0 {
                info.creation_time = creation_time;
            }
            if last_access_time != 0 {
                info.last_access_time = last_access_time;
            }
            if last_write_time != 0 {
                info.last_write_time = last_write_time;
            }
            if change_time != 0 {
                info.change_time = change_time;
            }
            *file_info = info.clone();
            Ok(())
        }

        fn set_file_size(
            &self,
            context: &Self::FileContext,
            new_size: u64,
            set_allocation_size: bool,
            file_info: &mut FileInfo,
        ) -> winfsp::Result<()> {
            if set_allocation_size {
                let cur_size = context.lock_file_info()?.file_size;
                if new_size < cur_size {
                    let mut staging = context.lock_staging()?;
                    if !context.modified.load(Ordering::SeqCst) && staging.is_empty() && new_size > 0 {
                        let path = context.try_current_path()?;
                        self.hydrate_staging_from_remote(&path, cur_size, &mut staging)?;
                    }
                    staging.set_len(new_size).map_err(FspError::from)?;
                    context.modified.store(true, Ordering::SeqCst);
                    let mut info = context.lock_file_info()?;
                    info.file_size = new_size;
                    info.allocation_size = new_size;
                    *file_info = info.clone();
                } else {
                    let mut info = context.lock_file_info()?;
                    info.allocation_size = new_size;
                    *file_info = info.clone();
                }
                return Ok(());
            }

            let mut staging = context.lock_staging()?;
            if !context.modified.load(Ordering::SeqCst) && staging.is_empty() && new_size > 0 {
                let cur_size = context.lock_file_info()?.file_size;
                if cur_size > 0 {
                    let path = context.try_current_path()?;
                    self.hydrate_staging_from_remote(&path, cur_size, &mut staging)?;
                }
            }
            staging.set_len(new_size).map_err(FspError::from)?;
            context.modified.store(true, Ordering::SeqCst);

            let mut info = context.lock_file_info()?;
            info.file_size = new_size;
            info.allocation_size = info.allocation_size.max(new_size);
            *file_info = info.clone();
            Ok(())
        }

        fn set_delete(
            &self,
            context: &Self::FileContext,
            _file_name: &U16CStr,
            delete_file: bool,
        ) -> winfsp::Result<()> {
            context.delete_on_close.store(delete_file, Ordering::SeqCst);
            Ok(())
        }

        fn rename(
            &self,
            context: &Self::FileContext,
            _file_name: &U16CStr,
            new_file_name: &U16CStr,
            replace_if_exists: bool,
        ) -> winfsp::Result<()> {
            let old_path = context.try_current_path()?;
            let new_path = ntfs_path_to_webdav(new_file_name);
            self.move_resource(&old_path, &new_path, replace_if_exists)?;
            self.open_paths.retarget(&old_path, &new_path);
            Ok(())
        }

        fn get_security(
            &self,
            _context: &Self::FileContext,
            security_descriptor: Option<&mut [c_void]>,
        ) -> winfsp::Result<u64> {
            let sec_size = self.root_security.len() as u64;
            if let Some(buf) = security_descriptor {
                if (buf.len() as u64) < sec_size {
                    return Err(FspError::NTSTATUS(STATUS_BUFFER_OVERFLOW.0));
                }
                unsafe {
                    std::ptr::copy_nonoverlapping(
                        self.root_security.as_ptr(),
                        buf.as_mut_ptr() as *mut u8,
                        self.root_security.len(),
                    );
                }
            }
            Ok(sec_size)
        }

        fn set_security(
            &self,
            _context: &Self::FileContext,
            _security_information: u32,
            _modification_descriptor: ModificationDescriptor,
        ) -> winfsp::Result<()> {
            Ok(())
        }
    }

    pub struct MountInner {
        pub mounted: bool,
        pub mount_point: Option<String>,
        pub host: Option<FileSystemHost<TeleDriveFs, FineGuard>>,
        pub conn: Option<Arc<Mutex<(u16, String)>>>,
        pub error: Option<String>,
    }

    impl Default for MountInner {
        fn default() -> Self {
            Self {
                mounted: false,
                mount_point: None,
                host: None,
                conn: None,
                error: None,
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Non-Windows stub inner state
// ---------------------------------------------------------------------------

#[cfg(not(windows))]
mod non_win_impl {
    #[derive(Default)]
    pub struct MountInner {
        pub mounted: bool,
        pub mount_point: Option<String>,
        pub error: Option<String>,
    }

    pub fn check_winfsp_installed() -> bool {
        false
    }
}

/// Selects the architecture-specific WinFsp runtime DLL name.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn winfsp_dll_name_for_arch(arch: &str) -> &'static str {
    match arch {
        "aarch64" => "winfsp-a64.dll",
        "x86_64" => "winfsp-x64.dll",
        _ => "winfsp-x86.dll",
    }
}

/// Decodes a UTF-16 registry string slice of `byte_size` bytes, trimming any
/// trailing NUL code units without assuming the buffer is always NUL-terminated.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn trim_utf16_nul(buf: &[u16], byte_size: usize) -> String {
    let mut len = (byte_size / 2).min(buf.len());
    while len > 0 && buf[len - 1] == 0 {
        len -= 1;
    }
    String::from_utf16_lossy(&buf[..len])
}

#[cfg(windows)]
use win_impl::{check_winfsp_installed, init_winfsp, MountInner, TeleDriveFs};

#[cfg(not(windows))]
use non_win_impl::{check_winfsp_installed, MountInner};

/// Managed Tauri state holding the active mount lifecycle.
#[derive(Clone, Default)]
pub struct MountState {
    pub inner: Arc<Mutex<MountInner>>,
}

// ---------------------------------------------------------------------------
// Tauri Commands
// ---------------------------------------------------------------------------

/// Mounts the WebDAV server as a Windows drive letter via WinFsp.
#[tauri::command]
pub async fn start_webdav_mount(
    app: AppHandle,
    state: State<'_, MountState>,
    mount_point: Option<String>,
) -> Result<MountStatus, String> {
    #[cfg(not(windows))]
    {
        let _ = (app, state, mount_point);
        Err("WinFsp automount is only supported on Windows".to_string())
    }

    #[cfg(windows)]
    {
        use winfsp::host::{FileSystemHost, VolumeParams};

        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "Mount state lock poisoned".to_string())?;

        if inner.mounted {
            return Ok(MountStatus {
                mounted: true,
                mount_point: inner.mount_point.clone(),
                error: None,
                winfsp_installed: true,
            });
        }

        if !check_winfsp_installed() {
            let err = "WinFsp is not installed. Please install WinFsp from https://winfsp.dev/ to mount TeleDrive as a Windows drive.".to_string();
            inner.error = Some(err.clone());
            return Err(err);
        }

        init_winfsp()?;

        let (port, username, password) = crate::webdav::get_server_credentials(&app)
            .ok_or_else(|| "WebDAV server is not running. Please start the WebDAV server first.".to_string())?;

        let settings = crate::webdav::get_settings(&app).unwrap_or_default();
        let target_mount = mount_point
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(settings.mount_point);

        let target_mount = normalize_mount_point(&target_mount);

        let staging_base = app.path().app_data_dir().ok();
        let fs = TeleDriveFs::new(port, &username, &password, staging_base);
        let conn = fs.conn.clone();

        let mut params = VolumeParams::default();
        params.sector_size(512);
        params.sectors_per_allocation_unit(1);
        params.max_component_length(255);
        params.case_sensitive_search(false);
        params.case_preserved_names(true);
        params.unicode_on_disk(true);
        params.persistent_acls(false);
        params.post_cleanup_when_modified_only(true);
        params.filesystem_name("TeleDrive");

        let mut host: FileSystemHost<TeleDriveFs, winfsp::host::FineGuard> =
            FileSystemHost::new(params, fs)
                .map_err(|e| format!("Failed to create WinFsp host: {e:?}"))?;

        host.mount(target_mount.as_str())
            .map_err(|e| format!("Failed to mount drive {target_mount}: {e:?}"))?;

        host.start()
            .map_err(|e| format!("Failed to start WinFsp dispatcher: {e:?}"))?;

        inner.mounted = true;
        inner.mount_point = Some(target_mount.clone());
        inner.host = Some(host);
        inner.conn = Some(conn);
        inner.error = None;

        Ok(MountStatus {
            mounted: true,
            mount_point: Some(target_mount),
            error: None,
            winfsp_installed: true,
        })
    }
}

/// Unmounts the active Windows drive.
#[tauri::command]
pub async fn stop_webdav_mount(state: State<'_, MountState>) -> Result<MountStatus, String> {
    #[cfg(not(windows))]
    {
        let _ = state;
        Ok(MountStatus {
            mounted: false,
            mount_point: None,
            error: None,
            winfsp_installed: false,
        })
    }

    #[cfg(windows)]
    {
        let mut inner = state
            .inner
            .lock()
            .map_err(|_| "Mount state lock poisoned".to_string())?;

        if let Some(mut host) = inner.host.take() {
            host.unmount();
            host.stop();
        }
        inner.mounted = false;
        inner.mount_point = None;
        inner.conn = None;
        inner.error = None;

        Ok(MountStatus {
            mounted: false,
            mount_point: None,
            error: None,
            winfsp_installed: check_winfsp_installed(),
        })
    }
}

/// Retrieves the current mount status and WinFsp installation status.
#[tauri::command]
pub async fn get_mount_status(state: State<'_, MountState>) -> Result<MountStatus, String> {
    let winfsp_installed = check_winfsp_installed();
    let inner = state
        .inner
        .lock()
        .map_err(|_| "Mount state lock poisoned".to_string())?;

    let error = if !winfsp_installed && cfg!(windows) {
        Some("WinFsp is not installed. Please install WinFsp from https://winfsp.dev/ to mount TeleDrive as a Windows drive.".to_string())
    } else {
        inner.error.clone()
    };

    Ok(MountStatus {
        mounted: inner.mounted,
        mount_point: inner.mount_point.clone(),
        error,
        winfsp_installed,
    })
}

// ---------------------------------------------------------------------------
// Lifecycle Integration
// ---------------------------------------------------------------------------

/// Initializes the mount module on app startup.
pub fn initialize(_app: &AppHandle) {
    // Initial state initialized through manage(MountState::default()).
}

/// Automatically mounts the drive when the WebDAV server starts (if configured).
pub fn on_server_started(app: &AppHandle) {
    #[cfg(windows)]
    {
        let settings = match crate::webdav::get_settings(app) {
            Some(s) => s,
            None => return,
        };
        if settings.enabled && settings.auto_mount {
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Some(state) = app_handle.try_state::<MountState>() {
                    let _ = start_webdav_mount(app_handle.clone(), state, None).await;
                }
            });
        }
    }
    #[cfg(not(windows))]
    {
        let _ = app;
    }
}

/// Reacts to updated WebDAV settings from the frontend.
pub fn on_settings_updated(app: &AppHandle, settings: &WebdavSettings) {
    #[cfg(windows)]
    {
        // Refresh credentials/port synchronously while holding `conn` so
        // concurrent settings updates cannot snapshot in one order and publish
        // in another. Lock order is MountState.inner (released first) -> conn ->
        // WebdavState.inner (never reversed).
        if settings.enabled {
            if let Some(state) = app.try_state::<MountState>() {
                let conn = state.inner.lock().ok().and_then(|inner| {
                    if inner.mounted {
                        inner.conn.clone()
                    } else {
                        None
                    }
                });
                if let Some(conn) = conn {
                    let mut guard = match conn.lock() {
                        Ok(g) => g,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if let Some((port, username, password)) =
                        crate::webdav::get_server_credentials(app)
                    {
                        let creds = format!("{username}:{password}");
                        let auth_header = format!("Basic {}", encode_base64(creds.as_bytes()));
                        *guard = (port, auth_header);
                    }
                }
            }
        }
        let app_handle = app.clone();
        let settings = settings.clone();
        tauri::async_runtime::spawn(async move {
            let Some(state) = app_handle.try_state::<MountState>() else {
                return;
            };
            let (is_mounted, current_mount) = {
                let Ok(inner) = state.inner.lock() else {
                    return;
                };
                (inner.mounted, inner.mount_point.clone())
            };
            let normalized_target = normalize_mount_point(&settings.mount_point);

            if !settings.enabled {
                if is_mounted {
                    let _ = stop_webdav_mount(state).await;
                }
            } else if settings.auto_mount {
                if is_mounted {
                    if current_mount.as_deref() != Some(&normalized_target) {
                        let _ = stop_webdav_mount(state.clone()).await;
                        let _ = start_webdav_mount(
                            app_handle.clone(),
                            state,
                            Some(normalized_target),
                        )
                        .await;
                    }
                } else {
                    let _ =
                        start_webdav_mount(app_handle.clone(), state, Some(normalized_target))
                            .await;
                }
            }
        });
    }
    #[cfg(not(windows))]
    {
        let _ = (app, settings);
    }
}

/// Unmounts the drive cleanly during application shutdown.
pub fn shutdown(app: &AppHandle) {
    #[cfg(windows)]
    {
        if let Some(state) = app.try_state::<MountState>() {
            if let Ok(mut inner) = state.inner.lock() {
                if let Some(mut host) = inner.host.take() {
                    host.unmount();
                    host.stop();
                }
                inner.mounted = false;
                inner.mount_point = None;
                inner.conn = None;
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = app;
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_mount_points() {
        assert_eq!(normalize_mount_point(""), "Z:");
        assert_eq!(normalize_mount_point("   "), "Z:");
        assert_eq!(normalize_mount_point("t"), "T:");
        assert_eq!(normalize_mount_point("T"), "T:");
        assert_eq!(normalize_mount_point("t:"), "T:");
        assert_eq!(normalize_mount_point("Z:"), "Z:");
        assert_eq!(normalize_mount_point("  x: "), "X:");
    }

    #[test]
    fn percent_encode_and_decode_paths() {
        let original = "/Folder Name/File #1 (test) + & =.txt";
        let encoded = percent_encode_path(original);
        assert!(!encoded.contains(' '));
        assert!(!encoded.contains('#'));
        let decoded = percent_decode_path(&encoded).unwrap();
        assert_eq!(decoded, original);
    }

    #[test]
    fn base64_encoder_matches_standard() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn parses_propfind_multistatus_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/test/</D:href>
    <D:propstat>
      <D:prop>
        <D:resourcetype><D:collection/></D:resourcetype>
        <D:getlastmodified>Mon, 14 Dec 2026 12:00:00 GMT</D:getlastmodified>
      </D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
  <D:response>
    <D:href>/test/document.pdf</D:href>
    <D:propstat>
      <D:prop>
        <D:getcontentlength>1048576</D:getcontentlength>
        <D:getlastmodified>Mon, 14 Dec 2026 12:00:00 GMT</D:getlastmodified>
      </D:prop>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
</D:multistatus>"#;

        let resources = parse_propfind_multistatus(xml);
        assert_eq!(resources.len(), 2);

        assert_eq!(resources[0].href, "/test/");
        assert_eq!(resources[0].name, "test");
        assert!(resources[0].is_dir);
        assert_eq!(resources[0].size, 0);

        assert_eq!(resources[1].href, "/test/document.pdf");
        assert_eq!(resources[1].name, "document.pdf");
        assert!(!resources[1].is_dir);
        assert_eq!(resources[1].size, 1048576);
    }

    #[test]
    fn parses_http_dates_accurately() {
        let ft = parse_http_date_to_filetime("Mon, 14 Dec 2026 12:00:00 GMT");
        assert!(ft > 116_444_736_000_000_000);
    }

    #[test]
    fn mount_status_serialization_roundtrip() {
        let status = MountStatus {
            mounted: true,
            mount_point: Some("Z:".to_string()),
            error: None,
            winfsp_installed: true,
        };
        let serialized = serde_json::to_string(&status).unwrap();
        let deserialized: MountStatus = serde_json::from_str(&serialized).unwrap();
        assert_eq!(status, deserialized);
    }

    #[test]
    fn write_staging_writes_reads_resizes_and_cleans_up_on_drop() {
        let dir = std::env::temp_dir().join(format!(
            "teledrive-mount-staging-test-{}",
            std::process::id()
        ));
        let staged_path: PathBuf;
        {
            let mut staging = WriteStaging::new(dir.clone());
            assert_eq!(staging.write_at(0, false, b"hello ").unwrap(), 6);
            assert_eq!(staging.write_at(0, true, b"world!").unwrap(), 6);
            assert_eq!(staging.len(), 12);
            staged_path = staging.path().unwrap().to_path_buf();
            assert!(staged_path.exists());

            let mut buf = [0u8; 16];
            let n = staging.read_at(0, &mut buf).unwrap();
            assert_eq!(&buf[..n], b"hello world!");

            staging.set_len(5).unwrap();
            assert_eq!(staging.len(), 5);
            let n2 = staging.read_at(0, &mut buf).unwrap();
            assert_eq!(&buf[..n2], b"hello");

            staging.clear().unwrap();
            assert!(staging.is_empty());
        }
        assert!(
            !staged_path.exists(),
            "WriteStaging::drop must remove temporary staging file"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stream_put_and_get_roundtrip_via_disk_staging() {
        use std::io::{BufRead, BufReader, Read, Write};
        use std::net::TcpListener;

        let dir = std::env::temp_dir().join(format!(
            "teledrive-mount-stream-test-{}",
            std::process::id()
        ));
        let mut staging = WriteStaging::new(dir.clone());
        let payload = b"streaming-payload-for-large-file";
        staging.write_at(0, false, payload).unwrap();
        staging.flush().unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let auth = format!("Basic {}", encode_base64(b"teledrive:pass"));

        let put_server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut content_len = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("content-length") {
                        content_len = v.trim().parse().unwrap();
                    }
                }
            }
            let mut received = vec![0u8; content_len];
            reader.read_exact(&mut received).unwrap();
            stream
                .write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n")
                .unwrap();
            (received, listener)
        });

        let status = stream_put_from_file(
            port,
            &auth,
            "/Movies/big.mkv",
            staging.path(),
            staging.len(),
        )
        .unwrap();
        assert_eq!(status, 201);
        let (received, listener) = put_server.join().unwrap();
        assert_eq!(received, payload);

        let get_server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let resp = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\n\r\n",
                payload.len()
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.write_all(payload).unwrap();
        });

        staging
            .replace_from_remote(|file| {
                let (get_status, written) = stream_get_to_file(
                    port,
                    &auth,
                    "/Movies/big.mkv",
                    0,
                    Some(payload.len() as u64),
                    file,
                )?;
                assert_eq!(get_status, 206);
                Ok(written)
            })
            .unwrap();
        get_server.join().unwrap();

        let mut out = vec![0u8; payload.len()];
        let n = staging.read_at(0, &mut out).unwrap();
        assert_eq!(&out[..n], payload);

        drop(staging);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn truncated_get_resets_staging_and_errors_without_partial_state() {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let dir = std::env::temp_dir().join(format!(
            "teledrive-mount-trunc-test-{}",
            std::process::id()
        ));
        let mut staging = WriteStaging::new(dir.clone());

        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let auth = format!("Basic {}", encode_base64(b"teledrive:pass"));

        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort")
                .unwrap();
        });

        let res = staging.replace_from_remote(|file| {
            let (_status, written) =
                stream_get_to_file(port, &auth, "/truncated.bin", 0, None, file)?;
            Ok(written)
        });
        server.join().unwrap();

        assert!(res.is_err());
        assert_eq!(staging.len(), 0);
        assert!(staging.path().is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn open_path_tracker_retargets_sibling_and_descendant_handles_on_rename() {
        let tracker = OpenPathTracker::new();
        let h_file_a = tracker.register("/Docs/report.txt");
        let h_file_b = tracker.register("/Docs/report.txt");
        let h_child = tracker.register("/Docs/Sub/note.md");
        let h_unrelated = tracker.register("/Docs/report.txt.bak");

        tracker.retarget("/Docs/report.txt", "/Docs/final.txt");
        assert_eq!(*h_file_a.lock().unwrap(), "/Docs/final.txt");
        assert_eq!(*h_file_b.lock().unwrap(), "/Docs/final.txt");
        assert_eq!(*h_unrelated.lock().unwrap(), "/Docs/report.txt.bak");

        tracker.retarget("/Docs", "/Archive");
        assert_eq!(*h_file_a.lock().unwrap(), "/Archive/final.txt");
        assert_eq!(*h_child.lock().unwrap(), "/Archive/Sub/note.md");
        assert_eq!(*h_unrelated.lock().unwrap(), "/Archive/report.txt.bak");
    }

    #[test]
    fn selects_winfsp_dll_name_for_architecture() {
        assert_eq!(winfsp_dll_name_for_arch("x86_64"), "winfsp-x64.dll");
        assert_eq!(winfsp_dll_name_for_arch("aarch64"), "winfsp-a64.dll");
        assert_eq!(winfsp_dll_name_for_arch("x86"), "winfsp-x86.dll");
    }

    #[test]
    fn trims_utf16_registry_values_with_or_without_nul_terminator() {
        let with_nul: Vec<u16> = "C:\\Program Files (x86)\\WinFsp\0".encode_utf16().collect();
        assert_eq!(
            trim_utf16_nul(&with_nul, with_nul.len() * 2),
            "C:\\Program Files (x86)\\WinFsp"
        );
        let without_nul: Vec<u16> = "C:\\WinFsp".encode_utf16().collect();
        assert_eq!(
            trim_utf16_nul(&without_nul, without_nul.len() * 2),
            "C:\\WinFsp"
        );
        let multi_nul: Vec<u16> = "C:\\WinFsp\0\0".encode_utf16().collect();
        assert_eq!(
            trim_utf16_nul(&multi_nul, multi_nul.len() * 2),
            "C:\\WinFsp"
        );
        assert_eq!(trim_utf16_nul(&[], 0), "");
    }

    #[test]
    fn parse_propfind_handles_unicode_case_expansion_without_panicking() {
        // 'İ' (U+0130) expands from 2 bytes to 3 bytes under Unicode to_lowercase().
        let xml = r#"<d:multistatus xmlns:d="DAV:">
            <d:response>
                <d:href>/%C4%B0stanbul/rapor.pdf</d:href>
                <d:displayname>İstanbul</d:displayname>
                <d:propstat><d:prop><d:getcontentlength>42</d:getcontentlength></d:prop></d:propstat>
            </d:response>
        </d:multistatus>"#;
        let entries = parse_propfind_multistatus(xml);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].size, 42);
    }

    #[test]
    fn staging_preserves_failed_upload_on_drop_and_skips_stale_cleanup() {
        let dir = std::env::temp_dir().join(format!(
            "teledrive-mount-preserve-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let original_path = {
            let mut staging = WriteStaging::new(dir.clone());
            staging.write_at(0, false, b"unsaved-data").unwrap();
            staging.set_preserve_on_drop(true);
            staging.path().unwrap().to_path_buf()
        };
        assert!(!original_path.exists());
        let preserved_name = original_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replacen("mount-", "mount-failed-", 1);
        let preserved_path = dir.join(preserved_name);
        assert!(preserved_path.exists());
        assert_eq!(std::fs::read(&preserved_path).unwrap(), b"unsaved-data");

        cleanup_stale_staging_dir(&dir);
        assert!(preserved_path.exists());

        // Also ensure a .keep marker protects a non-renamed mount-* file from another PID.
        let kept_file = dir.join("mount-999999-1-1.tmp");
        let keep_marker = dir.join("mount-999999-1-1.tmp.keep");
        std::fs::write(&kept_file, b"keep-me").unwrap();
        std::fs::write(&keep_marker, b"failed-upload\n").unwrap();
        cleanup_stale_staging_dir(&dir);
        assert!(kept_file.exists());
        assert!(keep_marker.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
