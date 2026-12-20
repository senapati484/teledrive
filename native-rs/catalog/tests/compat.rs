use re_teledrive_catalog::*;
use serde_json::{json, Value};

fn file(i: usize) -> TeleFile {
    serde_json::from_value(json!({"id":format!("file_{i}"),"name":format!("report-{i}.pdf"),"size":1024+i,"mime":"application/pdf","folderPath":"/Documents","messageId":1000+i,"channelId":"channel_1","uploadedAt":1_700_000_000_000u64+i as u64,"starred":i%7==0,"trashed":false,"archived":false})).unwrap()
}
fn msg(
    id: i64,
    index: usize,
    total: usize,
    saved: Option<u64>,
    ids: Option<Vec<i64>>,
) -> IndexMessage {
    let mut c = IndexChunk::new(index, total, vec![file(id as usize)]);
    c.saved_at = saved;
    c.chunk_msg_ids = ids;
    IndexMessage {
        msg_id: id,
        edited_at: id as u64,
        chunk: c,
    }
}
#[test]
fn pinned_fflate_084_v3_fixture() {
    // Generated with the npm 0.8.4 file and integrity from upstream package-lock,
    // serializeChunk wire algorithm (mtime=0 only for a deterministic fixture).
    let fixture="teledrive_index gz:H4sIAAAAAAAAA2VQzUrEMBB+lzlH2yoi9CZ66UHw5kGWZUimm7BpEibTIi777k67Lgrm9P0N+WZOIBTJcVhoH5KjT+iFZzKwENeQE/T3Bqyf03G4uK0ByYLxedUq9J2Bigu5J1H82P6+n7HXehic5j52BsYQaYUnCA76je47MJBwIuVMJbPcdLfFjarW8KVq1949GJjClsBSYrAoWqy5hMYcHfEbile7ecl2nihJbd4zHxv1J6oVDzTof13balnrMSWKq3DFW4e5xIzu/x7rfoLMpAMjxqqnEcbq/3Bk6/V+V+G8O38DjfuddlYBAAA=";
    let c = decode_chunk(fixture).unwrap();
    assert_eq!(c.files[0].id(), "file_1");
    assert_eq!(c.files[0].folder_path(), "/Documents/Work");
    assert!(c.valid_manifest());
    assert_eq!(decode_chunk(&encode_chunk(&c).unwrap()).unwrap(), c);
}
#[test]
fn legacy_and_future_fields_survive() {
    let wire = json!({"teledrive_index":true,"chunkIndex":0,"totalChunks":1,"futureHeader":{"mode":99},"e2ee":{"v":2,"extraKey":{"keep":1}},"files":[null,{"name":"missing id"},{"id":"i","name":"f","folderPath":"//  Cafe\u{301} //","segments":[{"messageId":22,"offset":73}],"enc":{"v":1,"s":"sample","nested":[1,null]},"unknownProperty":true}]});
    let c = decode_chunk(&wire.to_string()).unwrap();
    assert_eq!(c.version, 1);
    assert_eq!(c.files.len(), 1);
    assert_eq!(c.files[0].folder_path(), "/Café");
    let c = decode_chunk(&encode_chunk(&c).unwrap()).unwrap();
    assert_eq!(c.extra["futureHeader"]["mode"], 99);
    assert_eq!(c.e2ee.unwrap()["extraKey"]["keep"], 1);
    assert_eq!(c.files[0].0["segments"][0]["offset"], 73);
    assert_eq!(c.files[0].0["enc"]["nested"], json!([1, null]));
    assert_eq!(c.files[0].0["unknownProperty"], true);
}
#[test]
fn refuse_corrupt_and_out_of_range() {
    for s in [
        "garbage",
        "teledrive_index gz:abcd",
        "teledrive_index gz:@@",
        r#"{"files":[],"chunkIndex":2,"totalChunks":2,"teledrive_index":true}"#,
        r#"{"files":[],"chunkIndex":0,"totalChunks":1,"teledrive_index":false}"#,
    ] {
        assert!(decode_chunk(s).is_err());
    }
    assert!(select_snapshot(&[]).is_none());
    assert!(encode_chunk(&IndexChunk::new(2, 2, vec![])).is_err());
}
#[test]
fn base36_absolute_signed_deltas() {
    for ids in [
        vec![101],
        vec![101, 102, 103],
        vec![101, 50, 9000],
        vec![1, 2, 3, 2, 1],
        vec![123456789, 123456790, 123456789],
        vec![],
    ] {
        assert_eq!(
            decode_chunk_ids(&encode_chunk_ids(&ids).unwrap()).unwrap(),
            ids
        );
    }
    assert_eq!(decode_chunk_ids("1,0,abc").unwrap(), [1, 1, 13_369]);
    for s in ["0", "1,,", "1,-", "1,zz-", "-1", "1,-2"] {
        assert!(decode_chunk_ids(s).is_err())
    }
}
#[test]
fn select_manifest_follows_exact_ids_and_accepts_retained_chunks() {
    let rows = [
        msg(50, 0, 3, Some(25), Some(vec![37, 41])),
        msg(37, 1, 3, Some(9), None),
        msg(41, 2, 3, Some(23), None),
        msg(54, 2, 3, Some(36), None),
    ];
    let ids = select_snapshot(&rows)
        .unwrap()
        .into_iter()
        .map(|m| m.msg_id)
        .collect::<Vec<_>>();
    assert_eq!(ids, [50, 37, 41]);
    let mut bad = rows.to_vec();
    bad[0].chunk.chunk_msg_ids = Some(vec![37, 42]);
    assert!(select_snapshot(&bad).is_none());
}
#[test]
fn coherent_legacy_epochs_and_newer_partial_manifest() {
    let rows = vec![
        msg(20, 0, 2, Some(10), None),
        msg(21, 1, 2, Some(10), None),
        msg(22, 1, 2, Some(15), None),
        msg(23, 0, 2, Some(15), None),
    ];
    assert_eq!(select_snapshot(&rows).unwrap()[0].msg_id, 23);
    let mut partial = rows;
    partial.push(msg(30, 0, 2, Some(20), Some(vec![32])));
    assert!(select_snapshot(&partial).is_none());
}
#[test]
fn packed_layout_is_reusable_and_within_telegram_limits() {
    let mut files = (0..465).map(file).collect::<Vec<_>>();
    for (i, f) in files.iter_mut().enumerate() {
        f.set(
            "folderPath",
            format!(
                "/TeleDrive Backups/Device/Documents/Work/Reports/2026/Q{}/Week {}",
                i % 4 + 1,
                i % 52 + 1
            ),
        );
    }
    let p = pack_chunks(&files, None, 0).unwrap();
    assert!(!p.manifest_omitted && p.chunks.len() <= 12);
    let mut restored = Vec::new();
    for (i, fs) in p.chunks.iter().enumerate() {
        assert!(fs.len() <= FILE_CAP);
        let mut c = IndexChunk::new(i, p.chunks.len(), fs.clone());
        c.saved_at = Some(1_700_000_000_000);
        let s = encode_chunk(&c).unwrap();
        assert!(s.len() <= TEXT_LIMIT);
        restored.extend(decode_chunk(&s).unwrap().files);
    }
    assert_eq!(restored, files);
    let original = p.chunks.clone();
    files[29].set("starred", true);
    files.push(file(9871));
    let q = pack_chunks(&files, Some(&original), 0).unwrap();
    assert_eq!(q.chunks[1], original[1]);
    assert_eq!(q.chunks[0][29].0["starred"], true);
    assert_eq!(pack_chunks(&[], None, 0).unwrap().chunks.len(), 1);
}
#[test]
fn refuse_oversize_or_duplicate_without_silent_data_loss() {
    let mut f = file(1);
    let mut random = String::new();
    let mut v = 55u32;
    for _ in 0..30000 {
        v ^= v << 13;
        v ^= v >> 17;
        v ^= v << 5;
        random.push((b'!' + (v % 90) as u8) as char);
    }
    f.set("variable", random);
    assert!(pack_chunks(&[f], None, 0).is_err());
    assert!(pack_chunks(&[file(1), file(1)], None, 0).is_err());
}
#[test]
fn unicode_path_parent_boundary_and_backup_namespace() {
    assert_eq!(
        normalize_path(" // Documents / Cafe\u{301} / "),
        "/Documents/Café"
    );
    assert_eq!(
        folder_id("/Documents/Café"),
        "folder_2f24e896c3b2a2af8e39e4f8fad9792e"
    );
    let mut rows = vec![
        folder_record("/", "cat", "chan", 1),
        folder_record("/cat", "nested", "chan", 2),
        folder_record("/", "catfish", "chan", 1),
        folder_record("/", "dest", "chan", 1),
        file(2),
    ];
    rows[4].set("folderPath", "/cat/nested");
    let root = rows[0].id().to_owned();
    let child = rows[1].id().to_owned();
    assert_eq!(
        move_items(&mut rows, std::slice::from_ref(&root), "/cat/nested")
            .unwrap_err()
            .0,
        "into_itself"
    );
    assert_eq!(
        move_items(&mut rows, &[root.clone(), child], "/dest").unwrap(),
        2
    );
    assert_eq!(rows[4].folder_path(), "/dest/cat/nested");
    assert_eq!(rows[2].full_path(), "/catfish");
    rename(&mut rows, &root, "new").unwrap();
    assert_eq!(rows[4].folder_path(), "/dest/new/nested");
    assert_eq!(
        create_folder(&mut rows, "/", "TeleDrive Backups", "chan", 2)
            .unwrap_err()
            .0,
        "backup_readonly"
    );
}
#[test]
fn duplicate_recovery_never_merges_unrelated_same_name_files() {
    let mut a = file(1);
    let mut b = file(2);
    b.set("name", a.name());
    b.set("size", a.number("size"));
    assert_eq!(dedupe(vec![a.clone(), b.clone()]).len(), 2);
    a.set("hash", "same");
    b.set("hash", "same");
    assert_eq!(dedupe(vec![a, b])[0].id(), "file_2");
    let mut rows = vec![file(3), file(4)];
    rows[0].set("folderPath", "/A/B/C");
    rows[1].set("folderPath", "/A/B");
    assert_eq!(reconstruct(&mut rows, "c", 123), 3);
    assert_eq!(reconstruct(&mut rows, "c", 123), 0);
}
#[test]
fn search_supports_typo_multiword_date_size_and_cap() {
    let mut rows = (0..70).map(file).collect::<Vec<_>>();
    rows[0].set("name", "final_document_v2.pdf");
    rows[0].set("folderPath", "/finance");
    rows[0].set("size", 1024 * 1024);
    rows[0].set("future", Value::Null);
    assert_eq!(
        search(&rows, "documnt", Default::default(), 0)[0].id(),
        "file_0"
    );
    assert_eq!(
        search(&rows, "finance pdf", Default::default(), 0)[0].id(),
        "file_0"
    );
    assert_eq!(
        search(&rows, "application", Default::default(), 0).len(),
        50
    );
    assert_eq!(
        search(
            &rows,
            "pdf",
            SearchFilters {
                date: DateRange::Week,
                size: SizeRange::Medium
            },
            1_700_000_000_000
        )
        .len(),
        1
    );
    assert!(search(
        &rows,
        "pdf",
        SearchFilters {
            date: DateRange::Week,
            size: SizeRange::All
        },
        1_800_000_000_000
    )
    .is_empty());
}
#[test]
fn malformed_manifest_list_is_not_an_authoritative_manifest() {
    let c=decode_chunk(r#"{"teledrive_index":true,"chunkIndex":0,"totalChunks":2,"chunkMsgIds":[1,"x"],"files":[]}"#).unwrap();
    assert!(c.chunk_msg_ids.is_none());
    assert!(!c.valid_manifest());
}
#[test]
fn archive_restore_and_trash_have_segment_boundary_recursion() {
    let folder = folder_record("/", "Reports", "c", 5);
    let id = folder.id().to_owned();
    let mut a = file(1);
    a.set("folderPath", "/Reports/2026");
    a.set("starred", true);
    a.set(
        "segments",
        json!([{"messageId":200,"size":2},{"messageId":199,"size":1},{"messageId":200,"size":2}]),
    );
    let mut b = file(2);
    b.set("folderPath", "/Reports-old");
    let mut rows = vec![folder, a, b];
    let ids = vec![id.clone()];
    apply_action(&mut rows, &ids, DriveAction::Archive);
    assert!(rows[1].flag("archived"));
    assert!(!rows[1].flag("starred"));
    assert!(!rows[2].flag("archived"));
    apply_action(&mut rows, &ids, DriveAction::Unarchive);
    apply_action(&mut rows, &ids, DriveAction::Trash);
    assert!(rows[1].flag("trashed"));
    apply_action(&mut rows, &ids, DriveAction::Restore);
    assert!(toggle_star(&mut rows, &id).unwrap());
    assert!(!rows[1].flag("starred"));
    let (live, gone) = partition_delete(rows, &ids);
    assert_eq!(live.len(), 1);
    assert_eq!(gone.len(), 2);
    assert_eq!(gone[1].message_ids(), [1001, 200, 199]);
    assert_eq!(gone[1].segments(), [(200, 2), (199, 1), (200, 2)]);
}

mod commits {
    use super::*;
    use std::{
        future::Future,
        task::{Context, Poll, Waker},
    };
    fn run<T>(f: impl Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        let mut cx = Context::from_waker(Waker::noop());
        loop {
            match f.as_mut().poll(&mut cx) {
                Poll::Ready(v) => return v,
                Poll::Pending => std::thread::yield_now(),
            }
        }
    }
    struct Store {
        rows: Vec<IndexMessage>,
        next: i64,
        reads: usize,
        posts: usize,
        pins: Vec<i64>,
        compete_at: Option<usize>,
        fail_at: Option<usize>,
        pin_fail: bool,
    }
    impl IndexStore for Store {
        async fn read_index(&mut self) -> Result<Vec<IndexMessage>, CommitError> {
            self.reads += 1;
            if self.compete_at == Some(self.reads) {
                self.next += 1;
                let mut rival = IndexChunk::new(0, 1, vec![file(800)]);
                rival.saved_at = Some(99_999);
                rival.chunk_msg_ids = Some(vec![]);
                self.rows.push(IndexMessage {
                    msg_id: self.next,
                    edited_at: 99_999,
                    chunk: rival,
                });
            }
            Ok(self.rows.clone())
        }
        async fn post_index(&mut self, text: String) -> Result<i64, CommitError> {
            self.posts += 1;
            if self.fail_at == Some(self.posts) {
                return Err(CommitError::Transport("synthetic disconnect".into()));
            }
            let chunk = decode_chunk_strict(&text).unwrap();
            self.next += 1;
            self.rows.push(IndexMessage {
                msg_id: self.next,
                edited_at: chunk.saved_at.unwrap(),
                chunk,
            });
            Ok(self.next)
        }
        async fn pin_index(&mut self, id: i64) -> Result<(), CommitError> {
            if self.pin_fail {
                Err(CommitError::Transport("pin denied".into()))
            } else {
                self.pins.push(id);
                Ok(())
            }
        }
    }
    fn seed() -> (Store, Vec<IndexMessage>, Vec<TeleFile>) {
        let mut files = (0..65).map(file).collect::<Vec<_>>();
        files[0].set("unrecognized", json!({"keep":111}));
        let mut a = IndexChunk::new(0, 2, files[..60].to_vec());
        a.saved_at = Some(10);
        a.chunk_msg_ids = Some(vec![800]);
        a.extra
            .insert("futureRoot".into(), json!({"preserve":"yes"}));
        a.e2ee = Some(
            json!({"v":2,"vaultId":"test-only","mode":"passphrase","saltB64":"ZmFrZQ==","canaryIvB64":"ZmFrZQ==","canaryCtB64":"ZmFrZQ==","opaqueFutureField":7}),
        );
        let mut b = IndexChunk::new(1, 2, files[60..].to_vec());
        b.saved_at = Some(9);
        b.extra.insert("futureSlot".into(), json!(101));
        let rows = vec![
            IndexMessage {
                msg_id: 801,
                edited_at: 10,
                chunk: a,
            },
            IndexMessage {
                msg_id: 800,
                edited_at: 9,
                chunk: b,
            },
        ];
        let s = Store {
            rows: rows.clone(),
            next: 801,
            reads: 0,
            posts: 0,
            pins: vec![],
            compete_at: None,
            fail_at: None,
            pin_fail: false,
        };
        (s, rows, files)
    }
    #[test]
    fn strict_refuses_future_missing_fields_and_not_authoritatively_empty() {
        let mut s = Store {
            rows: vec![],
            next: 0,
            reads: 0,
            posts: 0,
            pins: vec![],
            compete_at: None,
            fail_at: None,
            pin_fail: false,
        };
        assert!(matches!(
            run(commit_catalog(&mut s, &[], &[], 200)),
            Err(CommitError::NoCompleteSnapshot)
        ));
        for raw in [
            r#"{"teledrive_index":true,"version":4,"chunkIndex":0,"totalChunks":1,"files":[]}"#,
            r#"{"teledrive_index":true,"chunkIndex":0,"totalChunks":1,"files":[null]}"#,
            r#"{"teledrive_index":true,"chunkIndex":0,"totalChunks":1,"files":[{"id":"okay"}]}"#,
            r#"{"teledrive_index":true,"chunkIndex":0,"totalChunks":1,"chunkMsgIds":[4],"files":[]}"#,
        ] {
            assert!(decode_chunk_strict(raw).is_err());
        }
        assert_eq!(s.posts, 0);
        let mut empty = msg(1, 0, 1, Some(1), Some(vec![]));
        empty.chunk.files.clear();
        s.rows.push(empty.clone());
        s.next = 1;
        assert!(
            run(commit_catalog(&mut s, &[empty], &[file(1)], 5))
                .unwrap()
                .published_new
        );
    }
    #[test]
    fn no_op_and_one_satellite_reuse_retain_vault_and_unknown_fields() {
        let (mut s, base, mut files) = seed();
        assert!(
            !run(commit_catalog(&mut s, &base, &files, 200))
                .unwrap()
                .published_new
        );
        assert_eq!((s.posts, s.pins.len()), (0, 0));
        files[1].set("starred", true);
        let plan = prepare_commit(&base, &files, 200).unwrap();
        assert_eq!(plan.reuse_ids, [None, Some(800)]);
        let done = run(commit_catalog(&mut s, &base, &files, 200)).unwrap();
        assert!(done.published_new);
        assert_eq!(done.pin_state, PinState::Pinned);
        assert_eq!(s.posts, 1);
        assert_eq!(done.snapshot[0].chunk.e2ee, base[0].chunk.e2ee);
        assert_eq!(done.snapshot[0].chunk.extra, base[0].chunk.extra);
        assert_eq!(done.snapshot[1].chunk.extra, base[1].chunk.extra);
        assert_eq!(
            done.snapshot[0].chunk.files[0].0["unrecognized"],
            json!({"keep":111})
        );
        assert_eq!(s.rows[0].chunk, base[0].chunk);
        assert_eq!(s.rows[1].chunk, base[1].chunk);
    }
    #[test]
    fn stage_then_anchor_and_reload_with_pin_warning() {
        let (mut s, base, mut files) = seed();
        files[62].set("name", "edited.pdf");
        s.pin_fail = true;
        let done = run(commit_catalog(&mut s, &base, &files, 200)).unwrap();
        assert_eq!(s.posts, 2);
        assert!(matches!(done.pin_state, PinState::Failed(_)));
        let got = select_snapshot(&s.rows).unwrap();
        assert_eq!(got[0].msg_id, 803);
        assert_eq!(got[0].chunk.chunk_msg_ids, Some(vec![802]));
        assert_eq!(got[1].chunk.files[2].name(), "edited.pdf");
        assert_eq!(s.rows[1].chunk.files[2].name(), "report-62.pdf");
        assert_eq!(got[1].chunk.extra["futureSlot"], 101);
    }
    #[test]
    fn remote_edit_detected_after_staging_does_not_overwrite() {
        let (mut s, base, mut files) = seed();
        files[64].set("name", "edit");
        s.compete_at = Some(2);
        assert_eq!(
            run(commit_catalog(&mut s, &base, &files, 200)).unwrap_err(),
            CommitError::Conflict
        );
        assert_eq!(s.posts, 1);
        assert!(s.pins.is_empty());
        assert_eq!(
            select_snapshot(&s.rows).unwrap()[0].chunk.files[0].id(),
            "file_800"
        );
        assert_eq!(s.rows[0].chunk, base[0].chunk);
    }
    #[test]
    fn abandoned_staging_survives_without_publishing_and_retry_recovers() {
        let (mut s, base, mut files) = seed();
        files[62].set("name", "edited");
        s.fail_at = Some(2);
        assert!(matches!(
            run(commit_catalog(&mut s, &base, &files, 200)),
            Err(CommitError::PublicationUnknown { anchor: None, .. })
        ));
        assert_eq!(s.rows.len(), 3);
        assert_eq!(select_snapshot(&s.rows).unwrap()[0].msg_id, base[0].msg_id);
        s.fail_at = None;
        let done = run(commit_catalog(&mut s, &base, &files, 200)).unwrap();
        assert_eq!(done.snapshot[0].chunk.saved_at, Some(201));
        assert_eq!(done.snapshot[1].chunk.files[2].name(), "edited");
        assert_eq!(s.rows.len(), 5);
    }
    #[test]
    fn post_publish_conflict_is_reported_and_old_head_is_not_pinned() {
        let (mut s, base, mut files) = seed();
        files[2].set("name", "edited");
        s.compete_at = Some(3);
        assert!(matches!(
            run(commit_catalog(&mut s, &base, &files, 200)),
            Err(CommitError::Superseded { .. })
        ));
        assert!(s.pins.is_empty());
    }
    #[test]
    fn partial_future_or_dropped_metadata_are_not_safe_write_baselines() {
        let (mut s, base, mut files) = seed();
        files[0].0.remove("unrecognized");
        assert!(matches!(
            run(commit_catalog(&mut s, &base, &files, 200)),
            Err(CommitError::Invalid(_))
        ));
        assert_eq!(s.posts, 0);
        let files = base
            .iter()
            .flat_map(|r| r.chunk.files.clone())
            .collect::<Vec<_>>();
        s.rows.push(msg(850, 0, 2, Some(90), Some(vec![898])));
        assert!(run(commit_catalog(&mut s, &base, &files, 200)).is_err());
        assert_eq!(s.posts, 0);
        s.rows.pop();
        s.rows[0].chunk.version = 4;
        assert!(run(commit_catalog(&mut s, &base, &files, 200)).is_err());
        assert_eq!(s.posts, 0);
    }
}

mod views_and_batches {
    use super::*;

    fn ids<'a>(r: Vec<&'a TeleFile>) -> Vec<&'a str> {
        r.into_iter().map(TeleFile::id).collect()
    }
    #[test]
    fn scopes_do_not_leak_other_views_and_are_applied_before_search_cap() {
        let mut found = file(1);
        found.set("name", "target clean");
        let mut secret = file(2);
        secret.set("name", "target");
        secret.set("folderPath", " // TeleDrive Backups // Phone /");
        let mut archived = file(3);
        archived.set("name", "target");
        archived.set("archived", true);
        let mut trash = file(4);
        trash.set("name", "target");
        trash.set("trashed", true);
        let mut similar = file(5);
        similar.set("name", "target near prefix");
        similar.set("folderPath", "/TeleDrive Backups-letters");
        let mut rows = vec![found, secret, archived, trash, similar];
        for i in 6..=70 {
            let mut f = file(i);
            f.set("trashed", true);
            f.set("name", "target");
            rows.push(f);
        }
        assert_eq!(
            ids(list_view(
                &rows,
                ViewOptions {
                    scope: ViewScope::Search,
                    query: "target",
                    sort: ViewSort::Relevance,
                    ..Default::default()
                },
                0
            )
            .unwrap()),
            ["file_1", "file_5"]
        );
        assert_eq!(
            ids(list_view(
                &rows,
                ViewOptions {
                    scope: ViewScope::Archive,
                    ..Default::default()
                },
                0
            )
            .unwrap()),
            ["file_3"]
        );
        assert_eq!(
            ids(list_view(
                &rows,
                ViewOptions {
                    scope: ViewScope::Backups,
                    path: "// TeleDrive Backups/Phone",
                    ..Default::default()
                },
                0
            )
            .unwrap()),
            ["file_2"]
        );
        assert!(list_view(
            &rows,
            ViewOptions {
                scope: ViewScope::Backups,
                path: "/TeleDrive Backups-letters",
                ..Default::default()
            },
            0
        )
        .is_err());
        assert!(list_view(
            &rows,
            ViewOptions {
                scope: ViewScope::Drive,
                path: "/TeleDrive Backups/Phone",
                ..Default::default()
            },
            0
        )
        .is_err());
    }
    #[test]
    fn view_preserves_type_precedence_filters_size_and_folder_first_natural_numbers() {
        let f = folder_record("/", "zFolder.pdf", "t", 5);
        let folder = f.id().to_owned();
        let mut a = file(1);
        a.set("name", "café-010.MKV");
        a.set("mime", "application/octet-stream");
        a.set("folderPath", "/");
        a.set("size", 100u64 * 1024 * 1024);
        let mut b = file(2);
        b.set("name", "CAFE-2.MKV");
        b.set("mime", "application/octet-stream");
        b.set("folderPath", "/");
        b.set("size", 1024u64 * 1024);
        let mut c = file(3);
        c.set("name", "archive.zip");
        c.set("mime", "image/other");
        c.set("folderPath", "/");
        c.set("size", 1);
        let mut d = file(4);
        d.set("name", "cafe-999999999999999999999.MKV");
        d.set("mime", "application/octet-stream");
        d.set("folderPath", "/");
        d.set("size", 101u64 * 1024 * 1024);
        let rows = vec![a, b, c, d, f];
        assert_eq!(file_category(&rows[2]), FileCategory::Images);
        assert_eq!(file_category(&rows[4]), FileCategory::Other);
        assert_eq!(
            ids(list_view(&rows, Default::default(), 0).unwrap()),
            [folder.as_str(), "file_3", "file_2", "file_1", "file_4"]
        );
        let o = ViewOptions {
            sort: ViewSort::SizeDesc,
            category: Some(FileCategory::Videos),
            filters: SearchFilters {
                size: SizeRange::Medium,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(ids(list_view(&rows, o, 0).unwrap()), ["file_1", "file_2"]);
        let o = ViewOptions {
            filters: SearchFilters {
                size: SizeRange::Large,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(ids(list_view(&rows, o, 0).unwrap()), ["file_4"]);
        assert_eq!(
            "7d".parse::<DateRange>().unwrap() as u8,
            DateRange::Week as u8
        );
        assert_eq!("nameAsc".parse::<ViewSort>().unwrap(), ViewSort::NameAsc);
        assert!("typo".parse::<SizeRange>().is_err());
        assert_eq!(
            "archives".parse::<FileCategory>().unwrap().as_str(),
            "archives"
        );
    }
    #[test]
    fn date_filter_and_date_order_reproduce_distinct_upstream_timestamp_rules() {
        let now = 1_700_000_000_000u64;
        let day = 86_400_000;
        let mut a = file(1);
        a.set("folderPath", "/");
        a.set("uploadedAt", now - 3 * day);
        a.set("lastOpenedAt", now - 4 * day);
        let mut b = file(2);
        b.set("folderPath", "/");
        b.set("uploadedAt", now - 8 * day);
        b.set("lastOpenedAt", now - 2 * day);
        let mut c = file(3);
        c.set("folderPath", "/");
        c.set("uploadedAt", now - 10 * day);
        let rows = vec![a, b, c];
        let o = ViewOptions {
            scope: ViewScope::Recent,
            filters: SearchFilters {
                date: DateRange::Week,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(ids(list_view(&rows, o, now).unwrap()), ["file_2", "file_1"]);
        assert_eq!(
            ids(list_view(
                &rows,
                ViewOptions {
                    sort: ViewSort::DateAsc,
                    ..o
                },
                now
            )
            .unwrap()),
            ["file_1", "file_2"]
        );
    }
    #[test]
    fn stale_duplicate_and_mixed_readonly_batches_change_nothing() {
        let dir = folder_record("/", "a", "c", 1);
        let id = dir.id().to_owned();
        let mut child = file(1);
        child.set("folderPath", "/a");
        child.set("future", json!({"kept":[true]}));
        let mut backup = file(2);
        backup.set("folderPath", " // TeleDrive Backups//Device");
        let dest = folder_record("/", "destination", "c", 1);
        let mut rows = vec![dir, child, backup, dest];
        let orig = rows.clone();
        for ids in [
            vec![id.clone(), "missing".into()],
            vec![id.clone(), id.clone()],
            vec![id.clone(), "file_2".into()],
        ] {
            assert!(apply_bulk_action(&mut rows, &ids, DriveAction::Archive).is_err());
            assert_eq!(rows, orig);
            assert!(move_items(&mut rows, &ids, "/destination").is_err());
            assert_eq!(rows, orig);
        }
        assert!(set_star(&mut rows, "file_2", true).is_err());
        assert!(set_star(&mut rows, &id, true).unwrap());
        assert!(!rows[1].flag("starred"));
        assert_eq!(
            apply_bulk_action(&mut rows, std::slice::from_ref(&id), DriveAction::Archive).unwrap(),
            2
        );
        assert_eq!(
            apply_bulk_action(&mut rows, std::slice::from_ref(&id), DriveAction::Archive).unwrap(),
            0
        );
        assert!(rows[0].flag("archived") && rows[1].flag("archived"));
        assert!(!rows[0].flag("starred"));
        assert_eq!(rows[1].0["future"], orig[1].0["future"]);
    }
    #[test]
    fn purge_does_not_include_active_descendants_or_hidden_backups() {
        let mut dir = folder_record("/", "a", "c", 1);
        let id = dir.id().to_owned();
        dir.set("trashed", true);
        let mut restored = file(1);
        restored.set("folderPath", "/a");
        let mut b = file(2);
        b.set("trashed", true);
        b.set("folderPath", "/TeleDrive Backups/Phone");
        let rows = vec![dir, restored, b];
        assert_eq!(
            partition_trashed(rows.clone(), &[id.clone()])
                .unwrap_err()
                .0,
            "item_not_trashed"
        );
        let (kept, removed) = partition_empty_trash(rows).unwrap();
        assert_eq!(kept.len(), 2);
        assert_eq!(removed.len(), 1);
        assert_eq!(removed[0].id(), id);
        assert!(!kept[0].flag("trashed"));
        assert!(kept[1].is_backup());
    }
    #[test]
    fn file_name_validation_and_reserved_root_do_not_hide_a_file() {
        let mut f = file(1);
        f.set("folderPath", "/Documents");
        let dest = folder_record("/", "Documents", "c", 1);
        let mut rows = vec![f, dest];
        assert!(rename(&mut rows, "file_1", " .. ").is_err());
        assert!(rename(&mut rows, "file_1", "slash\\file").is_err());
        rename(&mut rows, "file_1", "TeleDrive Backups").unwrap();
        let old = rows.clone();
        assert!(move_items(&mut rows, &["file_1".into()], "/").is_err());
        assert_eq!(rows, old);
    }
}
