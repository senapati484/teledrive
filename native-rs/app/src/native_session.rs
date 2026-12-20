//! Direct desktop session. No listener, URL, WebView, or runtime asset bundle.
pub use crate::storage::SyncInterval;
#[cfg(feature = "native-thumbnails")]
#[path = "native_thumbnail.rs"]
mod native_thumbnail;
use crate::{host::App, storage};
#[cfg(feature = "native-thumbnails")]
pub use native_thumbnail::Thumbnail;
use re_teledrive_catalog::TeleFile;
use re_teledrive_content::preview::{self, Preview};
use serde_json::{Value, json};
use std::{
    io::ErrorKind,
    path::{Path, PathBuf},
};
use tokio::io::AsyncWriteExt;

pub type SessionError = Box<dyn std::error::Error + Send + Sync>;

/// Non-sensitive diagnostics for opening a profile. Only a conflicting
/// operating-system lock may be retried automatically by a frontend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProfileOpenIssue {
    InUse,
    AccessDenied,
    InvalidMetadata,
    Unavailable,
}

pub fn classify_profile_open(error: &(dyn std::error::Error + 'static)) -> ProfileOpenIssue {
    let mut cause = Some(error);
    while let Some(e) = cause {
        if matches!(
            e.downcast_ref::<storage::ProfileLockError>(),
            Some(storage::ProfileLockError::InUse)
        ) {
            return ProfileOpenIssue::InUse;
        }
        if e.downcast_ref::<std::io::Error>()
            .is_some_and(|e| e.kind() == ErrorKind::PermissionDenied)
        {
            return ProfileOpenIssue::AccessDenied;
        }
        if e.downcast_ref::<serde_json::Error>()
            .is_some_and(|e| e.is_syntax() || e.is_data() || e.is_eof())
        {
            return ProfileOpenIssue::InvalidMetadata;
        }
        cause = e.source();
    }
    ProfileOpenIssue::Unavailable
}
/// An exclusive view of a dedicated local or Telegram profile. Call on an
/// application-owned Tokio runtime, never on the Windows drawing thread.
pub struct Session {
    app: App,
    #[cfg(feature = "native-thumbnails")]
    offline: bool,
}

impl Session {
    /// Offline never consults Telegram configuration or contacts a remote service.
    /// Use a new profile under the caller's private application-data directory.
    /// Live write access is an explicit opt-in plus existing channel ownership.
    pub async fn open(profile: PathBuf, live: bool, writable: bool) -> Result<Self, SessionError> {
        if !live && !writable {
            match std::fs::symlink_metadata(&profile) {
                Err(e) if e.kind() == ErrorKind::NotFound => storage::create(&profile, Vec::new())?,
                Err(e) => return Err(e.into()),
                Ok(_) => {}
            }
        }
        Ok(Self {
            app: App::open(profile, live, writable).await?,
            #[cfg(feature = "native-thumbnails")]
            offline: !live && !writable,
        })
    }

    /// Snapshot of the current catalog. Until an explicit live sync, it may be empty.
    pub fn files(&self) -> &[TeleFile] {
        self.app.native_files()
    }

    /// Shared core actions for auth, snapshot, listing, operations and preferences.
    /// No web tickets are created and no browser URLs are returned.
    pub async fn command(&mut self, request: Value) -> Result<Value, SessionError> {
        match request["action"].as_str() {
            Some("windows_settings") => return self.app.native_windows_settings(),
            Some("set_windows_setting") => return self.app.native_set_windows_setting(&request),
            Some("windows_storage_summary") => {
                return Ok(self.app.native_windows_storage_summary());
            }
            Some("preview") => {
                let id = request["id"]
                    .as_str()
                    .filter(|id| !id.is_empty() && id.len() <= 4096)
                    .ok_or("invalid item identity")?;
                return self.preview(id).await;
            }
            Some("download_url" | "media_url") => {
                return Err("select a new output file and call download_path".into());
            }
            _ => {}
        }
        let mut out = self.app.run(&request).await?;
        if let Some(caps) = out.get_mut("capabilities").and_then(Value::as_array_mut) {
            for c in caps.iter_mut() {
                if c.as_str() == Some("download_url") {
                    *c = json!("download_path");
                }
            }
        }
        Ok(out)
    }

    /// Copies from the selected regular file, then commits its catalog entry.
    /// Does not change the source. None means the drive root.
    pub async fn upload_path(
        &mut self,
        local_read_path: &Path,
        folder_id: Option<&str>,
    ) -> Result<Value, SessionError> {
        self.app.native_upload(local_read_path, folder_id).await
    }

    /// Streams to a disposable file in the chosen directory then publishes
    /// it only once complete. A symlink or existing destination is never replaced.
    pub async fn download_path(
        &mut self,
        id: &str,
        new_destination: &Path,
    ) -> Result<(), SessionError> {
        let name = new_destination
            .file_name()
            .ok_or("select a new output file")?;
        let dir = new_destination
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        if dir.starts_with(self.app.native_profile().canonicalize()?) {
            return Err("select a destination outside the private drive profile".into());
        }
        let destination = dir.join(name);
        match std::fs::symlink_metadata(&destination) {
            Ok(_) => return Err("destination already exists".into()),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let item = self.app.native_file(id).await?;
        let tmp = tempfile::NamedTempFile::new_in(&dir)?;
        let mut output = tokio::fs::File::from_std(tmp.reopen()?);
        self.app.native_copy(&item, &mut output, None).await?;
        output.flush().await?;
        output.sync_all().await?;
        drop(output);
        tmp.persist_noclobber(destination)?;
        #[cfg(unix)]
        std::fs::File::open(&dir)?.sync_all()?;
        Ok(())
    }

    /// Decode a small still thumbnail of a protected, already-local object.
    ///
    /// Deliberately unavailable in every live mode, before any catalog lookup
    /// or file read. This API never accepts paths, URLs, Telegram files or keys.
    /// A failed/unsupported decode produces no thumbnail and no side effects.
    #[cfg(feature = "native-thumbnails")]
    pub async fn thumbnail(&mut self, id: &str) -> Option<Thumbnail> {
        if !self.offline || id.is_empty() || id.len() > 4096 {
            return None;
        }
        let item = self.app.native_file(id).await.ok()?;
        let format = native_thumbnail::eligible(&item)?;
        let size = item.number("size");
        let expected = usize::try_from(size).ok()?;
        let mut encoded = Vec::new();
        encoded.try_reserve_exact(expected).ok()?;
        let actual = self
            .app
            .native_copy(&item, &mut encoded, Some(size))
            .await
            .ok()?;
        if actual != size || encoded.len() != expected {
            return None;
        }
        tokio::task::spawn_blocking(move || native_thumbnail::decode(&encoded, format))
            .await
            .ok()
            .flatten()
    }

    /// Allows bounded inert text and document summaries, or file metadata for
    /// unsupported formats. Does not render a document, request remote assets,
    /// construct a media URL, execute formulas, or open an external application.
    pub async fn preview(&mut self, id: &str) -> Result<Value, SessionError> {
        const TEXT_BYTES: u64 = 256 * 1024;
        const DOCUMENT_BYTES: u64 = 8 * 1024 * 1024;
        let item = self.app.native_file(id).await?;
        let size = item.number("size");
        let metadata = |reason: &str| json!({"kind":"metadata","name":item.name(),"mime":item.mime(),"size":size,"reason":reason});
        if item.is_encrypted() {
            return Ok(metadata("encrypted"));
        }
        let extension = item
            .name()
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase())
            .unwrap_or_default();
        let rich = matches!(
            extension.as_str(),
            "csv"
                | "tsv"
                | "zip"
                | "tar"
                | "tgz"
                | "gz"
                | "docx"
                | "odt"
                | "rtf"
                | "epub"
                | "xlsx"
                | "ods"
                | "pptx"
                | "odp"
        );
        let textual = item.mime().starts_with("text/")
            || matches!(item.mime(), "application/json" | "application/xml")
            || matches!(
                extension.as_str(),
                "md" | "toml" | "yaml" | "yml" | "rs" | "py" | "js" | "ts" | "log" | "txt"
            );
        if !rich && !textual {
            return Ok(metadata("native preview not available for this format"));
        }
        if rich && size > DOCUMENT_BYTES {
            return Ok(metadata("document exceeds the preview limit"));
        }
        let limit = if rich { DOCUMENT_BYTES } else { TEXT_BYTES };
        let mut data = Vec::new();
        self.app.native_copy(&item, &mut data, Some(limit)).await?;
        let partial = size > data.len() as u64;
        let info = if rich {
            let name = item.name().to_owned();
            match tokio::task::spawn_blocking(move || document_text(&name, &data)).await? {
                Ok(data) => data,
                Err(_) => return Ok(metadata("document could not be previewed safely")),
            }
        } else {
            let text = decode_text(&data);
            ("text", text, false)
        };
        let (plain, limited) = safe_text(&info.1);
        let truncated = partial || limited || info.2;
        Ok(
            json!({"kind":info.0,"text":plain,"name":item.name(),"mime":item.mime(),"size":size,"truncated":truncated}),
        )
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let units: Vec<_> = bytes[2..]
            .chunks_exact(2)
            .map(|v| {
                let pair = [v[0], v[1]];
                if bytes[0] == 0xff {
                    u16::from_le_bytes(pair)
                } else {
                    u16::from_be_bytes(pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes))
            .into_owned()
    }
}
fn safe_text(text: &str) -> (String, bool) {
    const MAX: usize = 256 * 1024;
    let mut data = String::with_capacity(text.len().min(MAX));
    for c in text.chars() {
        let c = if c.is_control() && !matches!(c, '\n' | '\t' | '\r') {
            '\u{fffd}'
        } else {
            c
        };
        if data.len() + c.len_utf8() > MAX {
            return (data, true);
        }
        data.push(c);
    }
    (data, false)
}
fn document_text(name: &str, data: &[u8]) -> Result<(&'static str, String, bool), SessionError> {
    use std::fmt::Write;
    let mut text = String::new();
    match preview::preview(name, data)? {
        Preview::Text { content } => Ok(("text", content, false)),
        Preview::Document { html } => {
            let mut tag = false;
            for c in html.chars() {
                match c {
                    '<' => tag = true,
                    '>' if tag => {
                        tag = false;
                        if !text.ends_with('\n') {
                            text.push('\n')
                        }
                    }
                    c if !tag => text.push(c),
                    _ => {}
                }
            }
            Ok((
                "documentText",
                text.replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&#39;", "'")
                    .replace("&amp;", "&"),
                false,
            ))
        }
        Preview::Spreadsheet { sheets } => {
            let mut limited = sheets.len() > 16;
            for sheet in sheets.iter().take(16) {
                writeln!(text, "{}", sheet.name)?;
                limited |= sheet.rows.len() > 256;
                for row in sheet.rows.iter().take(256) {
                    limited |= row.len() > 32;
                    writeln!(
                        text,
                        "{}",
                        row.iter()
                            .take(32)
                            .map(String::as_str)
                            .collect::<Vec<_>>()
                            .join("\t")
                    )?;
                }
                text.push('\n');
            }
            Ok(("documentText", text, limited))
        }
        Preview::Presentation { slides } => {
            let limited = slides.len() > 100;
            for s in slides.iter().take(100) {
                writeln!(text, "#{}\n{}\n", s.index, s.lines.join("\n"))?;
            }
            Ok(("documentText", text, limited))
        }
        Preview::Archive { entries } => {
            // Only metadata from the read-only archive parser; never extract files.
            let limited = entries.len() > 512;
            for entry in entries.iter().take(512) {
                let label = if entry.is_dir {
                    "folder".to_owned()
                } else {
                    format!("{} B", entry.size)
                };
                writeln!(text, "{}  {}", entry.path, label)?;
            }
            Ok(("documentText", text, limited))
        }
    }
}

#[cfg(all(test, feature = "native-thumbnails"))]
mod thumbnail_session_tests {
    use super::*;

    #[tokio::test]
    async fn thumbnail_session_reads_only_the_stored_offline_image() {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("profile");
        let mut session = Session::open(profile, false, false).await.unwrap();
        let picture = root.path().join("synthetic.png");
        let mut encoded = Vec::new();
        use image::ImageEncoder;
        image::codecs::png::PngEncoder::new(&mut encoded)
            .write_image(&[50, 100, 150, 255], 1, 1, image::ExtendedColorType::Rgba8)
            .unwrap();
        std::fs::write(&picture, &encoded).unwrap();
        let item = session.upload_path(&picture, None).await.unwrap();
        assert_eq!(std::fs::read(&picture).unwrap(), encoded);
        let id = item["id"].as_str().unwrap();
        std::fs::write(&picture, b"the original is not the stored payload").unwrap();
        assert_eq!(
            session.thumbnail(id).await,
            Some(Thumbnail {
                width: 1,
                height: 1,
                bgra: vec![150, 100, 50, 255]
            }),
        );
        assert!(session.thumbnail("").await.is_none());
        assert!(session.thumbnail("missing").await.is_none());
        assert_eq!(
            std::fs::read(&picture).unwrap(),
            b"the original is not the stored payload"
        );

        // Exercise the live-mode gate without opening any live session,
        // network connection, application ID, or real account.
        session.offline = false;
        assert!(session.thumbnail(id).await.is_none());
    }
}
