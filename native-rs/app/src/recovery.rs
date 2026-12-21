//! Read-only discovery followed by an explicit, one-use, append-only restore.
use super::*;
use std::collections::{HashMap, HashSet};

pub(super) struct Preview {
    token: String,
    base: Vec<cat::IndexMessage>,
    candidates: Vec<Candidate>,
}

struct Candidate {
    file: cat::TeleFile,
    snapshot: Option<u64>,
}

impl Candidate {
    fn entry(&self) -> Value {
        json!({
            "path": self.file.full_path(),
            "bytes": self.file.number("size"),
            "snapshot": self.snapshot,
            "trashed": self.file.flag("trashed"),
        })
    }
}

fn same_head(left: &[cat::IndexMessage], right: &[cat::IndexMessage]) -> bool {
    !left.is_empty()
        && left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.msg_id == b.msg_id && a.chunk == b.chunk)
}

fn ordinary_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 255
        && !matches!(name.trim(), "." | "..")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn candidates(
    history: &[cat::IndexMessage],
    current: &[cat::TeleFile],
    mut documents: Vec<cat::TeleFile>,
    channel: &str,
) -> Vec<Candidate> {
    let by_id: HashMap<_, _> = history.iter().map(|r| (r.msg_id, r)).collect();
    let mut used: HashSet<_> = current
        .iter()
        .flat_map(cat::TeleFile::message_ids)
        .collect();
    let mut ids: HashSet<_> = current.iter().map(cat::TeleFile::id).collect();
    // Even a partial snapshot can identify a split/encrypted document: don't
    // reinterpret one of its segments as a standalone plaintext upload.
    let referenced: HashSet<_> = history
        .iter()
        .flat_map(|m| &m.chunk.files)
        .flat_map(cat::TeleFile::message_ids)
        .collect();
    let sizes: HashMap<_, _> = documents
        .iter()
        .map(|d| (d.number("messageId"), d.number("size")))
        .collect();
    let mut out = Vec::new();
    let mut anchors: Vec<_> = history
        .iter()
        .filter(|r| r.chunk.chunk_index == 0)
        .collect();
    anchors.sort_by_key(|r| std::cmp::Reverse((r.chunk.saved_at.unwrap_or(r.edited_at), r.msg_id)));
    for anchor in anchors {
        let mut parts = vec![anchor];
        if let Some(named) = &anchor.chunk.chunk_msg_ids {
            if !anchor.chunk.valid_manifest() {
                continue;
            }
            parts.extend(named.iter().filter_map(|id| by_id.get(id).copied()));
        } else if anchor.chunk.total_chunks > 1 && anchor.chunk.saved_at.is_some() {
            parts.extend(history.iter().filter(|m| {
                m.chunk.chunk_index != 0
                    && m.chunk.saved_at == anchor.chunk.saved_at
                    && m.chunk.total_chunks == anchor.chunk.total_chunks
            }));
            parts.sort_by_key(|m| m.chunk.chunk_index);
        }
        if parts.len() != anchor.chunk.total_chunks
            || !parts
                .iter()
                .enumerate()
                .all(|(i, p)| p.chunk.chunk_index == i && p.chunk.total_chunks == parts.len())
        {
            continue;
        }
        for f in parts.into_iter().flat_map(|m| &m.chunk.files) {
            let messages = f.message_ids();
            if f.is_dir()
                || f.text("channelId") != channel
                || f.0.get("enc").is_some_and(|v| !v.is_null())
                || !ordinary_name(f.name())
                || messages.is_empty()
                || messages.iter().any(|id| used.contains(id))
                || !f
                    .segments()
                    .iter()
                    .all(|(id, size)| sizes.get(id) == Some(size))
                || !ids.insert(f.id())
            {
                continue;
            }
            used.extend(messages);
            out.push(Candidate {
                file: f.clone(),
                snapshot: Some(anchor.chunk.saved_at.unwrap_or(anchor.edited_at)),
            });
        }
    }
    documents.retain(|d| {
        !referenced.contains(&d.number("messageId"))
            && used.insert(d.number("messageId"))
            && ordinary_name(d.name())
            && !d.is_dir()
    });
    out.extend(documents.into_iter().map(|file| Candidate {
        file,
        snapshot: None,
    }));
    // Keep the optional, previously trashed group last. The UI can then hide
    // it without changing any indices in the one-use restore request.
    out.sort_by_key(|candidate| candidate.file.flag("trashed"));
    out
}

fn append_unique(files: &mut Vec<cat::TeleFile>, mut item: cat::TeleFile) -> Result<(), E> {
    let name = item.name().to_owned();
    let parent = item.folder_path();
    if item.is_backup()
        || !files
            .iter()
            .any(|d| d.active() && d.is_dir() && d.full_path() == parent)
    {
        item.set("folderPath", "/");
    }
    let mut suffix = 1u32;
    while item.is_backup()
        || files
            .iter()
            .any(|f| f.full_path().to_lowercase() == item.full_path().to_lowercase())
    {
        let (stem, ext) = name
            .rfind('.')
            .filter(|i| *i > 0)
            .map_or((name.as_str(), ""), |i| name.split_at(i));
        item.set("name", format!("{stem} (recovered {suffix}){ext}"));
        suffix = suffix.checked_add(1).ok_or("too many conflicts")?;
    }
    item.set("id", uuid::Uuid::new_v4().to_string());
    item.set("trashed", false);
    item.set("archived", false);
    item.0.remove("nativeBlob");
    item.0.remove("offline");
    files.push(item);
    Ok(())
}

impl App {
    pub(crate) async fn scan_recovery(&mut self) -> Result<Value, E> {
        self.recovery = None;
        self.check_ready()?;
        let binding = self
            .native_write_binding
            .filter(|b| b.level == NativeWriteLevel::Full)
            .ok_or("writable drive required")?;
        let tg = self.telegram.as_deref().ok_or("not connected")?;
        let channel = crate::commit::owned_native_channel(tg, binding.channel_id).await?;
        if tg.account_identity().await?.id != binding.account_id {
            return Err("account changed".into());
        }
        let mut docs = Vec::new();
        let channel_id = channel.id.to_string();
        let history = crate::commit::Backend {
            tg,
            channel: &channel,
        }
        .history(|m| {
            if let Some(doc) = &m.file
                && m.id > 0
            {
                let mut f = native_folder::file_record(
                    "/",
                    &doc.name,
                    &format!("orphan-{}", m.id),
                    doc.size,
                    u64::try_from(m.date_unix)
                        .unwrap_or_default()
                        .saturating_mul(1000),
                );
                f.0.remove("nativeBlob");
                f.set("messageId", m.id);
                f.set("channelId", channel_id.as_str());
                docs.push(f);
            }
        })
        .await?;
        let base = cat::current_write_snapshot(&history)?;
        if !same_head(&base, &self.snapshot) {
            return Err("sync before scanning".into());
        }
        let candidates = candidates(&history, &self.files, docs, &channel_id);
        let token = uuid::Uuid::new_v4().to_string();
        let entries = Value::Array(candidates.iter().map(Candidate::entry).collect());
        let result = json!({"token":token,"entries":entries});
        self.recovery = Some(Preview {
            token,
            base,
            candidates,
        });
        Ok(result)
    }

    pub(crate) async fn restore_missing(&mut self, request: &Value) -> Result<Value, E> {
        self.check_ready()?;
        let preview = self.recovery.take().ok_or("scan first")?;
        let binding = self
            .native_write_binding
            .filter(|b| b.level == NativeWriteLevel::Full)
            .ok_or("writable drive required")?;
        if request["token"].as_str() != Some(&preview.token)
            || !same_head(&self.snapshot, &preview.base)
        {
            return Err("stale preview".into());
        }
        let tg = self.telegram.as_deref().ok_or("not connected")?;
        let (channel, head) = Self::verify_native_bound_catalog(tg, binding).await?;
        if !same_head(&head, &preview.base) {
            return Err("catalog changed".into());
        }
        let mut next = self.files.clone();
        let selected: HashSet<usize> = serde_json::from_value(request["selected"].clone())?;
        if selected.is_empty() || selected.iter().any(|i| *i >= preview.candidates.len()) {
            return Err("invalid selection".into());
        }
        for (index, candidate) in preview.candidates.into_iter().enumerate() {
            if !selected.contains(&index) {
                continue;
            }
            let f = candidate.file;
            for (id, size) in f.segments() {
                let message = tg.message(&channel, i32::try_from(id)?).await?;
                if message.and_then(|m| m.file).is_none_or(|d| d.size != size) {
                    return Err("document changed".into());
                }
            }
            append_unique(&mut next, f)?;
        }
        self.save(next).await?;
        Ok(json!({"restored":selected.len()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(id: i32) -> cat::TeleFile {
        let mut f = native_folder::file_record("/", "same.txt", &id.to_string(), 20, 100);
        f.set("messageId", id);
        f.set("channelId", "42");
        f
    }
    #[test]
    fn scans_complete_history_and_orphans_but_not_partial_or_known_documents() {
        let history = [
            cat::IndexMessage {
                msg_id: 10,
                edited_at: 1,
                chunk: cat::IndexChunk::new(0, 1, vec![file(1), file(2)]),
            },
            cat::IndexMessage {
                msg_id: 11,
                edited_at: 2,
                chunk: cat::IndexChunk::new(0, 2, vec![file(3)]),
            },
        ];
        let found = candidates(&history, &[file(1)], (1..=4).map(file).collect(), "42");
        assert_eq!(
            found
                .iter()
                .map(|c| c.file.number("messageId"))
                .collect::<Vec<_>>(),
            [2, 4]
        );
        assert_eq!(
            found[0].entry(),
            json!({
                "path": "/same.txt", "bytes": 20, "snapshot": 1, "trashed": false
            })
        );
        assert_eq!(found[1].snapshot, None);
    }
    #[test]
    fn newest_complete_snapshot_wins_and_trashed_files_follow_channel_documents() {
        let mut trashed = file(2);
        trashed.set("trashed", true);
        let mut recent = cat::IndexChunk::new(0, 1, vec![trashed, file(1)]);
        recent.saved_at = Some(500);
        let history = [
            cat::IndexMessage {
                msg_id: 10,
                edited_at: 100,
                chunk: cat::IndexChunk::new(0, 1, vec![file(2)]),
            },
            cat::IndexMessage {
                msg_id: 11,
                edited_at: 200,
                chunk: recent,
            },
        ];
        let found = candidates(&history, &[], (1..=3).map(file).collect(), "42");

        assert_eq!(found.len(), 3);
        assert_eq!(found[0].snapshot, Some(500));
        assert_eq!(found[1].file.number("messageId"), 3);
        assert!(found[2].file.flag("trashed"));
        assert_eq!(found[2].snapshot, Some(500));
    }
    #[test]
    fn restore_keeps_current_file_and_extension_on_conflict() {
        let mut files = vec![file(1)];
        append_unique(&mut files, file(2)).unwrap();
        assert_eq!(files[0], file(1));
        assert_eq!(files[1].name(), "same (recovered 1).txt");
        assert_eq!(files[1].number("messageId"), 2);
    }
}
