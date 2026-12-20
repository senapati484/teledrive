use re_teledrive_content::{
    archive,
    backup::*,
    preview::{preview, Preview},
    schedule::*,
};
use serde_json::json;
use std::io::{Cursor, Write};
fn entry(id: u64) -> Entry {
    serde_json::from_value(json!({"mtimeMs":1,"size":4,"messageId":id,"folderPath":"/TeleDrive Backups/Desktop","uploadedAt":"2026-01-01T00:00:00Z","hash":"abc"})).unwrap()
}
fn summary(status: Status, failed: u64) -> RunSummary {
    RunSummary {
        status,
        failed,
        uploaded: 1,
        skipped: 0,
        missing_roots: vec![],
    }
}
fn zipfiles(files: &[(&str, &str)]) -> Vec<u8> {
    let mut z = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (p, s) in files {
        z.start_file(*p, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(s.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}
#[test]
fn persisted_restart_and_generation_guard() {
    let tmp = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(tmp.path());
    let mut m = s.load("-10017").unwrap();
    s.save(&mut m).unwrap();
    s.append("-10017", 1, "/a", &entry(7)).unwrap();
    assert!(s.save(&mut m).is_err());
    let mut m = s.load("-10017").unwrap();
    assert_eq!(m.entries["/a"].message_id, 7);
    s.save(&mut m).unwrap();
    assert_eq!(m.generation, 2);
    assert!(s.append("-10017", 1, "/b", &entry(8)).is_err());
    assert_eq!(s.load("-10017").unwrap().entries.len(), 1);
}
#[test]
fn journal_without_base_and_torn_tail() {
    let t = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(t.path());
    s.append("42", 0, "/a", &entry(11)).unwrap();
    let p = t
        .path()
        .join("backup_manifests")
        .join(format!("{}.journal.jsonl", manifest_segment("42")));
    let mut f = std::fs::OpenOptions::new().append(true).open(p).unwrap();
    f.write_all(b"{incomplete").unwrap();
    drop(f);
    s.append("42", 0, "/b", &entry(12)).unwrap();
    assert_eq!(s.load("42").unwrap().entries.len(), 2);
    assert_eq!(s.load("-10042").unwrap().entries["/b"].message_id, 12);
    assert_eq!(s.load("42").unwrap().entries.len(), 2)
}
#[test]
fn stale_journal_lines_discarded() {
    let t = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(t.path());
    let mut m = s.load("11").unwrap();
    s.save(&mut m).unwrap();
    let p = t
        .path()
        .join("backup_manifests")
        .join(format!("{}.journal.jsonl", manifest_segment("11")));
    let stale = json!({"generation":0,"absPath":"/z","entry":entry(2)});
    std::fs::write(&p, format!("{stale}\n")).unwrap();
    assert!(s.load("11").unwrap().entries.is_empty())
}
#[test]
fn corruption_fails_closed() {
    let t = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(t.path());
    let mut m = s.load("11").unwrap();
    s.save(&mut m).unwrap();
    let p = t
        .path()
        .join("backup_manifests")
        .join(format!("{}.json", manifest_segment("11")));
    std::fs::write(&p, "broken").unwrap();
    assert!(s.load("11").is_err());
    assert!(s.save(&mut m).is_err());
    assert_eq!(std::fs::read_to_string(p).unwrap(), "broken");
}
#[test]
fn v1_no_migration_without_verified_membership() {
    let t = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(t.path());
    let v = json!({"version":1,"lastRunAt":12,"entries":{"/a":entry(1)}}).to_string();
    assert!(s.import_v1("42", &v, |_| Ok(Default::default())).is_err());
    let m = s
        .import_v1("42", &v, |ids| Ok(ids.iter().copied().collect()))
        .unwrap();
    assert_eq!(m.entries["/a"].message_id, 1);
    assert_eq!(m.last_success_at, Some(12));
}
#[test]
fn changed_path_hash_and_incomplete_rescan() {
    let mut m = Manifest::empty("42");
    let path = r"C:\User\Docs\a";
    m.entries.insert(path.into(), entry(1));
    m.entries.insert("/else".into(), entry(2));
    let w = vec![WalkedFile {
        abs_path: path.into(),
        rel_path: "a".into(),
        size: 4,
        mtime_ms: 1.,
    }];
    let d = diff(&m, &w, &["c:/user/doc".into()], true);
    assert_eq!(d.unchanged.len(), 1);
    assert_eq!(
        diff(&m, &w, &["C:/User/Docs".into()], true).to_upload.len(),
        1
    );
    m.mark_missing(&w, false);
    assert!(!m.entries["/else"].source_missing);
    m.mark_missing(&w, true);
    assert!(m.entries["/else"].source_missing);
    assert_eq!(
        content_sha256(&b"abc"[..]).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}
#[test]
fn keeps_five_restore_versions_and_retired_parts() {
    let mut p = entry(1);
    p.segments.push(Segment {
        message_id: 100,
        size: 2,
    });
    for i in 2..=7 {
        p = record_upload(Some(&p), entry(i));
    }
    assert_eq!(
        p.versions.iter().map(|v| v.message_id).collect::<Vec<_>>(),
        vec![6, 5, 4, 3, 2]
    );
    assert_eq!(p.previous_message_ids, vec![1, 100]);
}
#[test]
fn schedule_retry_guards() {
    const H: u64 = 3600000;
    let mut i = DueInput {
        now: 100 * H,
        last_success_at: Some(98 * H),
        last_attempt_at: Some(98 * H),
        schedule_enabled_at: Some(H),
        last_result: None,
        interval_minutes: Some(1440),
    };
    assert!(!is_due(&i));
    i.last_result = Some(summary(Status::Partial, 1));
    assert!(is_due(&i));
    i.last_result = Some(summary(Status::Partial, 0));
    assert!(!is_due(&i));
    i.interval_minutes = Some(60);
    i.last_attempt_at = Some(i.now - H / 4);
    i.last_result = Some(summary(Status::Failed, 1));
    assert!(!is_due(&i));
    i.last_attempt_at = Some(i.now - H / 2);
    assert!(is_due(&i));
    i.interval_minutes = None;
    assert!(!is_due(&i));
    assert_eq!(effective_interval(Some(0)), Some(360));
}
#[test]
fn watcher_batches_and_backoff() {
    let mut q = WatchQueue::default();
    q.changed(0, Some("a".into()));
    q.changed(1, Some("a".into()));
    assert!(q.take_due(3000, true).is_none());
    let b = q.take_due(3001, true).unwrap();
    assert_eq!(b.paths, vec!["a"]);
    q.finish(3001, b, &summary(Status::Failed, 1));
    q.changed(4000, Some("b".into()));
    assert_eq!(q.next_wake(), Some(63001));
    let b = q.take_due(63001, true).unwrap();
    assert_eq!(b.paths, vec!["a", "b"]);
    q.finish(63001, b, &summary(Status::Success, 0));
    assert_eq!(q.next_wake(), None);
}
#[test]
fn csv_quoted_and_plaintext_inert() {
    let p = preview("a.csv", b"a,\"b,c\"\n1,\"two\nlines\"").unwrap();
    let Preview::Spreadsheet { sheets } = p else {
        panic!()
    };
    assert_eq!(sheets[0].rows[1], ["1", "two\nlines"]);
    let Preview::Text { content } = preview("x.html", b"<script>foo</script>").unwrap() else {
        panic!()
    };
    assert_eq!(content, "<script>foo</script>");
}
#[test]
fn docx_bold_escape_and_odt_heading() {
    let data = zipfiles(&[(
        "word/document.xml",
        "<doc><p><r><rPr><b/></rPr><t>&lt;safe&gt;</t></r></p></doc>",
    )]);
    let Preview::Document { html } = preview("a.docx", &data).unwrap() else {
        panic!()
    };
    assert_eq!(html, "<p><strong>&lt;safe&gt;</strong></p>");
    let data = zipfiles(&[("content.xml", "<d><h>Title</h><p>one<br/>two</p></d>")]);
    let Preview::Document { html } = preview("doc.odt", &data).unwrap() else {
        panic!()
    };
    assert!(html.starts_with("<h2>Title</h2>"));
}
#[test]
fn csv_xlsx_shared_strings_sparse_and_ods() {
    let data = zipfiles(&[
        ("xl/workbook.xml", "<w><sheet name='Revenue' id='r2'/></w>"),
        (
            "xl/_rels/workbook.xml.rels",
            "<r><Relationship Id='r2' Target='worksheets/sheet7.xml'/></r>",
        ),
        ("xl/sharedStrings.xml", "<sst><si><t>cost</t></si></sst>"),
        (
            "xl/worksheets/sheet7.xml",
            "<sheet><row><c r='A1' t='s'><v>0</v></c><c r='C1'><v>42</v></c></row></sheet>",
        ),
    ]);
    let Preview::Spreadsheet { sheets } = preview("q.xlsx", &data).unwrap() else {
        panic!()
    };
    assert_eq!(sheets[0].name, "Revenue");
    assert_eq!(sheets[0].rows[0], ["cost", "", "42"]);
    let ods=zipfiles(&[("content.xml","<d><table name='Demo'><table-row><table-cell number-columns-repeated='2'><p>Hello</p></table-cell></table-row></table></d>")]);
    let Preview::Spreadsheet { sheets } = preview("q.ods", &ods).unwrap() else {
        panic!()
    };
    assert_eq!(sheets[0].rows[0], ["Hello", "Hello"]);
}
#[test]
fn pptx_notes_order_odp() {
    let b = zipfiles(&[
        ("ppt/slides/slide10.xml", "<s><p><t>ten</t></p></s>"),
        ("ppt/slides/slide2.xml", "<s><p><t>two</t></p></s>"),
        ("ppt/notesSlides/notesSlide2.xml", "<n><t>notes</t></n>"),
    ]);
    let Preview::Presentation { slides } = preview("a.pptx", &b).unwrap() else {
        panic!()
    };
    assert_eq!(slides[0].index, 2);
    assert_eq!(slides[0].notes.as_deref(), Some("notes"));
    assert_eq!(slides[1].lines, ["ten"]);
    let b = zipfiles(&[("content.xml", "<d><page><p>A</p></page></d>")]);
    let Preview::Presentation { slides } = preview("a.odp", &b).unwrap() else {
        panic!()
    };
    assert_eq!(slides[0].lines, ["A"]);
}
#[test]
fn epub_order_escaped_and_no_resources() {
    let b=zipfiles(&[("META-INF/container.xml","<container><rootfile full-path='book/a.opf'/></container>"),("book/a.opf","<p><item href='ch.xhtml' id='x'/><itemref idref='x'/></p>"),("book/ch.xhtml","<html><body><p>hi &amp; bye<script>not shown</script><img src='https://example.com'/></p></body></html>")]);
    let Preview::Document { html } = preview("b.epub", &b).unwrap() else {
        panic!()
    };
    assert_eq!(html, "<section><p>hi &amp; bye</p></section>");
}
#[test]
fn rtf_skips_hidden_data() {
    let Preview::Text { content } =
        preview("a.rtf", br"{\rtf1{\fonttbl junk}hello\par world \u1040?}").unwrap()
    else {
        panic!()
    };
    assert_eq!(content, "hello\nworld А");
}
#[test]
fn archive_list_read_only_and_safe_paths() {
    let b = zipfiles(&[("a/ok", "file"), ("b", "bytes")]);
    assert_eq!(archive::list("c.zip", &b).unwrap().len(), 2);
    assert_eq!(archive::member("c.zip", &b, "a/ok").unwrap(), b"file");
    let bad = zipfiles(&[("../escape", "bytes")]);
    assert!(archive::list("c.zip", &bad).is_err());
    assert!(archive::member("c.zip", &b, "/abs").is_err());
    assert!(archive::member("c.zip", &b, "missing").is_err());
}
#[test]
fn gzip_and_tar_read_selected() {
    let mut tar = tar::Builder::new(Vec::new());
    let mut h = tar::Header::new_gnu();
    h.set_mode(0o644);
    h.set_size(2);
    h.set_cksum();
    tar.append_data(&mut h, "hello", &b"hi"[..]).unwrap();
    let tar = tar.into_inner().unwrap();
    let mut gz = flate2::write::GzEncoder::new(vec![], Default::default());
    gz.write_all(&tar).unwrap();
    let tgz = gz.finish().unwrap();
    assert_eq!(archive::member("a.tgz", &tgz, "hello").unwrap(), b"hi");
    assert_eq!(archive::member("a.tar", &tar, "hello").unwrap(), b"hi");
    assert_eq!(archive::member("a.gz", &tgz, "a").unwrap(), tar);
}

#[test]
fn incremental_runs_survive_restart_and_verify_watcher_updates() {
    struct Backend {
        hash: String,
        uploads: u64,
        fail: bool,
    }
    impl IncrementalBackend for Backend {
        fn hash(&mut self, _: &WalkedFile) -> std::io::Result<String> {
            Ok(self.hash.clone())
        }
        fn upload(&mut self, _: &WalkedFile, _: Option<&str>) -> std::io::Result<Entry> {
            if self.fail {
                return Err(std::io::Error::other("simulated outage"));
            }
            self.uploads += 1;
            Ok(entry(self.uploads))
        }
    }
    let t = tempfile::tempdir().unwrap();
    let s = ManifestStore::new(t.path());
    let mut b = Backend {
        hash: "abc".into(),
        uploads: 0,
        fail: false,
    };
    let w = vec![WalkedFile {
        abs_path: "/a".into(),
        rel_path: "a".into(),
        size: 4,
        mtime_ms: 1.,
    }];
    let changes = vec!["/a".into()];
    let opts = || RunOptions {
        changed_paths: &changes,
        ..Default::default()
    };
    assert_eq!(
        s.run_incremental("42", &w, opts(), &mut b, || 1)
            .unwrap()
            .summary
            .uploaded,
        1
    );
    assert_eq!(
        s.run_incremental("42", &w, opts(), &mut b, || 2)
            .unwrap()
            .summary
            .skipped,
        1
    );
    assert_eq!(b.uploads, 1);
    b.hash = "def".into();
    b.fail = true;
    assert_eq!(
        s.run_incremental("42", &w, opts(), &mut b, || 3)
            .unwrap()
            .summary
            .status,
        Status::Failed
    );
    b.fail = false;
    assert_eq!(
        s.run_incremental("42", &w, opts(), &mut b, || 4)
            .unwrap()
            .summary
            .uploaded,
        1
    );
    let m = ManifestStore::new(t.path()).load("42").unwrap();
    assert_eq!(m.entries["/a"].versions[0].message_id, 1);
    assert_eq!(m.entries["/a"].message_id, 2);
    assert_eq!(m.last_success_at, Some(4));
}
#[test]
fn text_handles_boms_and_binary() {
    use re_teledrive_content::preview::decode_text;
    assert_eq!(decode_text(&[0xff, 0xfe, 65, 0, 0x10, 4]).unwrap(), "AА");
    assert_eq!(decode_text(&[0xfe, 0xff, 0, 65]).unwrap(), "A");
    assert_eq!(decode_text(&[0xef, 0xbb, 0xbf, 65]).unwrap(), "A");
    assert!(decode_text(b"a\0b").is_err());
}

#[test]
fn formatted_html_is_inert_and_preserves_structure() {
    use re_teledrive_content::preview::render_markup;
    let source=br#"<h1 style="color:red" id="abc">Hello &amp; bye</h1><form method="post" action="/send"><input name="q"></form><p onfocus="x()"><a href="https://example.test" target="_blank">link words</a> and <strong>bold</strong><img src="/private"></p><script>not here</script><style>css not here</style><iframe srcdoc="secret"></iframe><svg><text>no SVG</text></svg><link rel="stylesheet" href="x"><meta http-equiv="refresh" content="0;URL=/next"><table><tr><td>Cell</td></tr></table>"#;
    let html = render_markup("a.HTML", source).unwrap().unwrap();
    assert!(html.contains("<h1>Hello &amp; bye</h1>"));
    assert!(html.contains("<a>link words</a> and <strong>bold</strong>"));
    assert!(html.contains("<td>Cell</td>"));
    for word in [
        "style=",
        "id=",
        "href=",
        "target=",
        "onfocus",
        "src",
        "img",
        "form",
        "script",
        "not here",
        "no SVG",
        "http-equiv",
        "ssheet",
    ] {
        assert!(!html.contains(word), "{word}: {html}");
    }
}

#[test]
fn formatted_markdown_is_inert_and_bounded() {
    use re_teledrive_content::preview::{render_markup, MAX_MARKUP_BYTES};
    let text=b"# Title\n\n**strong** and `code`\n\n[link](/app/path)\n\n| H |\n|---|\n| 4 |\n\n- [x] checked\n\n<iframe src='/somewhere'></iframe>";
    let html = render_markup("a.md", text).unwrap().unwrap();
    assert!(html.contains("<h1>Title</h1>"));
    assert!(html.contains("<strong>strong</strong> and <code>code</code>"));
    assert!(html.contains("<a>link</a>"));
    assert!(html.contains("<td>4</td>"));
    assert!(html.contains("☑ checked"));
    assert!(html.contains("&lt;iframe"));
    assert!(!html.contains("<iframe"));
    assert!(render_markup("a.md", &vec![b'x'; MAX_MARKUP_BYTES + 1]).is_err());
    assert!(render_markup("sample.txt", b"# header").unwrap().is_none());
}

#[test]
fn text_edit_is_strict_revision_checked_and_encoding_preserved() {
    use re_teledrive_content::preview::{
        editable_text, replacement_text, TextEncoding, MAX_EDIT_BYTES,
    };
    let old = [0xfe, 0xff, 0, 65, 0, 10];
    let opened = editable_text("report.txt", "text/plain", &old).unwrap();
    assert_eq!(opened.text, "A\n");
    assert_eq!(opened.encoding, TextEncoding::Utf16Be);
    assert_eq!(
        replacement_text("report.txt", "text/plain", &old, &opened.revision, "Б!").unwrap(),
        vec![0xfe, 0xff, 4, 17, 0, 33]
    );
    assert_eq!(
        replacement_text("report.txt", "text/plain", b"other", &opened.revision, "X")
            .unwrap_err()
            .kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert!(editable_text("f.pdf", "text/plain", b"%PDF").is_err());
    assert!(editable_text("f.txt", "text/plain", b"a\0b").is_err());
    assert!(editable_text("f.txt", "text/plain", b"\xff").is_err());
    assert!(editable_text("f.txt", "text/plain", &[0xff, 0xfe, 0]).is_err());
    assert!(replacement_text(
        "report.txt",
        "text/plain",
        &old,
        &opened.revision,
        &"x".repeat(MAX_EDIT_BYTES)
    )
    .is_err());
    assert!(editable_text(".gitignore", "application/octet-stream", b"/build\n").is_ok());
}

#[test]
fn duplicate_zip_paths_are_not_an_extraction_choice() {
    let mut bytes = zipfiles(&[("a", "one"), ("b", "two")]);
    let directory_headers: Vec<_> = memchr::memmem::find_iter(&bytes, b"PK\x01\x02").collect();
    assert_eq!(directory_headers.len(), 2);
    bytes[directory_headers[1] + 46] = b'a';
    assert!(archive::list("ambiguous.zip", &bytes).is_err());
    assert!(archive::member("ambiguous.zip", &bytes, "a").is_err());
}

#[test]
fn filesystem_root_watcher_events_reverify_nested_files() {
    let mut manifest = Manifest::empty("42");
    manifest.entries.insert("/home/sample".into(), entry(7));
    let file = WalkedFile {
        abs_path: "/home/sample".into(),
        rel_path: "home/sample".into(),
        size: 4,
        mtime_ms: 1.,
    };
    assert_eq!(
        diff(&manifest, &[file], &["/".into()], false)
            .to_upload
            .len(),
        1
    );
}
