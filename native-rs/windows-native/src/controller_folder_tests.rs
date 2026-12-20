// SPDX-License-Identifier: GPL-3.0-only
//! Exercise the same Controller/Session boundary as the native folder picker.
//! Every path is disposable. None of these fixtures starts a Telegram session.

use super::Controller;
use crate::state::{Action, Auth, Mode, Row, Scope, TransferNotice};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const DEADLINE: Duration = Duration::from_secs(12);

fn wait(controller: &mut Controller, done: impl Fn(&Controller) -> bool) {
    let until = Instant::now() + DEADLINE;
    loop {
        controller.poll();
        if done(controller) {
            return;
        }
        assert!(
            Instant::now() < until,
            "folder actor did not settle: {}",
            controller.snapshot().status
        );
        thread::sleep(Duration::from_millis(8));
    }
}

fn complete(controller: &mut Controller) {
    wait(controller, |c| !c.has_pending() && !c.snapshot().busy);
}

fn open_offline(profile: &Path) -> Controller {
    let mut controller = Controller::start(profile.to_path_buf(), false, false).unwrap();
    wait(&mut controller, |c| {
        let s = c.snapshot();
        s.mode == Mode::Offline && s.auth == Auth::Ready && s.ready && s.catalog_loaded && !s.busy
    });
    assert!(controller.snapshot().can_import_local_folder());
    controller
}

fn shutdown(mut controller: Controller) {
    controller.request_shutdown();
    wait(&mut controller, Controller::shutdown_ready);
}

fn row<'a>(controller: &'a Controller, name: &str, folder: bool) -> &'a Row {
    let mut matches = controller
        .snapshot()
        .rows
        .iter()
        .filter(|r| r.name == name && r.is_dir == folder);
    let r = matches.next().unwrap_or_else(|| {
        panic!(
            "missing {name:?} in {:?}; status: {}",
            controller.snapshot().path(),
            controller.snapshot().status
        )
    });
    assert!(matches.next().is_none(), "duplicate visible row {name:?}");
    r
}

fn open(controller: &mut Controller, name: &str, path: &str) {
    let id = row(controller, name, true).id.clone();
    controller.dispatch(Action::Open(id)).unwrap();
    complete(controller);
    assert_eq!(controller.snapshot().path(), path);
}

fn root(controller: &mut Controller) {
    controller.dispatch(Action::Navigate(Scope::Drive)).unwrap();
    complete(controller);
    assert_eq!(controller.snapshot().path(), "/");
}

fn listed(controller: &Controller) -> Vec<(&str, bool)> {
    let mut result: Vec<_> = controller
        .snapshot()
        .rows
        .iter()
        .map(|r| (r.name.as_str(), r.is_dir))
        .collect();
    result.sort_unstable();
    result
}

fn create_folder(controller: &mut Controller, name: &str) {
    controller
        .dispatch(Action::CreateFolder(name.to_owned()))
        .unwrap();
    complete(controller);
    row(controller, name, true);
}

fn download(controller: &mut Controller, name: &str, output: &Path, bytes: &[u8]) {
    let file = row(controller, name, false);
    assert_eq!(file.size, bytes.len() as u64);
    let id = file.id.clone();
    assert!(!output.exists());
    controller
        .dispatch(Action::Download {
            id,
            path: output.to_owned(),
        })
        .unwrap();
    complete(controller);
    assert_eq!(fs::read(output).unwrap(), bytes, "wrong downloaded bytes");
    assert!(matches!(
        controller.snapshot().transfer_notice,
        Some((_, TransferNotice::Downloaded))
    ));
}

type StoredEntries = Vec<(PathBuf, Option<Vec<u8>>)>;

/// Fixture files are small. Snapshot bytes as well as names so a replacement,
/// leaking temp file, or partly staged payload cannot pass an unchanged count.
fn entries(dir: &Path) -> StoredEntries {
    fn scan(base: &Path, at: &Path, entries: &mut StoredEntries) {
        let children = match fs::read_dir(at) {
            Ok(children) => children,
            Err(e) if e.kind() == ErrorKind::NotFound && at == base => return,
            Err(e) => panic!("cannot enumerate fixture directory: {e}"),
        };
        for child in children {
            let child = child.unwrap();
            let ty = child.file_type().unwrap();
            let path = child.path();
            let relative = path.strip_prefix(base).unwrap().to_owned();
            if ty.is_dir() {
                entries.push((relative, None));
                scan(base, &path, entries);
            } else {
                assert!(ty.is_file(), "unexpected staged entry {relative:?}");
                entries.push((relative, Some(fs::read(&path).unwrap())));
            }
        }
    }
    let mut observed = Vec::new();
    scan(dir, dir, &mut observed);
    observed.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    observed
}

fn storage(profile: &Path) -> (Vec<u8>, StoredEntries, Vec<PathBuf>) {
    let mut names: Vec<_> = fs::read_dir(profile)
        .unwrap()
        .map(|child| PathBuf::from(child.unwrap().file_name()))
        // An empty object container is not a committed/staged payload.
        .filter(|child| child != Path::new("objects"))
        .collect();
    names.sort_unstable();
    (
        fs::read(profile.join("catalog.json")).unwrap(),
        entries(&profile.join("objects")),
        names,
    )
}

fn rejected(controller: &mut Controller, profile: &Path, selected: PathBuf) {
    let before = storage(profile);
    let notices = controller.snapshot().transfer_notice;
    let previous: Vec<_> = listed(controller)
        .into_iter()
        .map(|(name, is_dir)| (name.to_owned(), is_dir))
        .collect();
    let candidate = selected.file_name().unwrap().to_owned();
    if controller.dispatch(Action::UploadFolder(selected)).is_ok() {
        complete(controller);
    }
    assert_eq!(
        controller.snapshot().transfer_notice,
        notices,
        "rejected synthetic folder {candidate:?} was reported as uploaded"
    );
    assert_eq!(
        listed(controller),
        previous
            .iter()
            .map(|(name, is_dir)| (name.as_str(), *is_dir))
            .collect::<Vec<_>>()
    );
    assert_eq!(
        storage(profile),
        before,
        "rejection changed the catalog or left staged payloads"
    );
}

#[test]
fn uploads_unicode_tree_in_the_actor_selected_folder_and_reopens_exact_bytes() {
    let temp = tempfile::tempdir().unwrap();
    // The fixture itself is known ordinary; use the same normalized DOS path
    // that a successful modern Windows picker supplies. The dedicated test
    // below still exercises a raw alias and the deliberate refusal separately.
    let canonical = temp.path().canonicalize().unwrap();
    let profile = canonical.join("private-profile");
    let selected = canonical.join("Проект");
    let nested = selected.join("Вложено");
    fs::create_dir_all(nested.join("Пусто")).unwrap();
    fs::create_dir(selected.join("Пустая папка")).unwrap();
    let main = [b'R', 0, 0xff, b'D', 0x7f];
    let text = "Содержимое вложенного документа.
"
    .as_bytes();
    fs::write(selected.join("raw.bin"), main).unwrap();
    fs::write(selected.join("zero.dat"), []).unwrap();
    fs::write(nested.join("данные.txt"), text).unwrap();

    let mut actor = open_offline(&profile);
    create_folder(&mut actor, "Соседняя");
    create_folder(&mut actor, "Назначение");
    open(&mut actor, "Соседняя", "/Соседняя");
    assert!(actor.snapshot().rows.is_empty());
    root(&mut actor);

    // Deliberately queue the upload without waiting for the Open snapshot.
    // The authoritative actor must use the newly entered folder, never the
    // frontend's still-visible root nor the previously visited sibling.
    let target = row(&actor, "Назначение", true).id.clone();
    actor.dispatch(Action::Open(target)).unwrap();
    assert_eq!(actor.snapshot().path(), "/");
    actor
        .dispatch(Action::UploadFolder(selected.clone()))
        .unwrap();
    wait(&mut actor, |c| {
        if c.snapshot().busy {
            assert!(!c.snapshot().rows.iter().any(|r| r.name == "Проект"));
        }
        !c.has_pending() && !c.snapshot().busy
    });
    assert_eq!(
        actor.snapshot().path(),
        "/Назначение",
        "positive Unicode folder import: {}",
        actor.snapshot().status
    );
    assert_eq!(
        listed(&actor),
        [("Проект", true)],
        "positive Unicode folder import: {}; transfer notice: {:?}",
        actor.snapshot().status,
        actor.snapshot().transfer_notice
    );
    assert!(matches!(
        actor.snapshot().transfer_notice,
        Some((_, TransferNotice::Uploaded))
    ));

    open(&mut actor, "Проект", "/Назначение/Проект");
    assert_eq!(
        listed(&actor),
        [
            ("raw.bin", false),
            ("zero.dat", false),
            ("Вложено", true),
            ("Пустая папка", true),
        ]
    );
    let project_id = actor.snapshot().breadcrumbs.last().unwrap().path.clone();
    open(
        &mut actor,
        "Пустая папка",
        "/Назначение/Проект/Пустая папка",
    );
    assert!(actor.snapshot().rows.is_empty());
    root(&mut actor);
    assert_eq!(listed(&actor), [("Назначение", true), ("Соседняя", true)]);
    open(&mut actor, "Соседняя", "/Соседняя");
    assert!(actor.snapshot().rows.is_empty());
    let saved = storage(&profile);
    shutdown(actor);
    assert_eq!(fs::read(selected.join("raw.bin")).unwrap(), main);

    // Removal of only the disposable fixture proves the reopened Drive reads
    // its private protected copies, not the original paths or an in-memory icon.
    fs::remove_dir_all(selected).unwrap();
    let mut reopened = open_offline(&profile);
    assert_eq!(storage(&profile), saved);
    open(&mut reopened, "Назначение", "/Назначение");
    open(&mut reopened, "Проект", &project_id);
    download(
        &mut reopened,
        "raw.bin",
        &temp.path().join("raw.out"),
        &main,
    );
    download(
        &mut reopened,
        "zero.dat",
        &temp.path().join("zero.out"),
        b"",
    );
    open(&mut reopened, "Вложено", "/Назначение/Проект/Вложено");
    download(
        &mut reopened,
        "данные.txt",
        &temp.path().join("encoded.out"),
        text,
    );
    open(&mut reopened, "Пусто", "/Назначение/Проект/Вложено/Пусто");
    assert!(reopened.snapshot().rows.is_empty());
    shutdown(reopened);
}

#[test]
fn rejects_case_and_exact_root_collisions_without_replacing_original_payload() {
    let temp = tempfile::tempdir().unwrap();
    let canonical = temp.path().canonicalize().unwrap();
    let profile = canonical.join("private-profile");
    let original = canonical.join("original").join("Package");
    let exact = canonical.join("same").join("Package");
    let folded = canonical.join("different").join("pAcKaGe");
    for (folder, bytes) in [
        (&original, b"Unchanged original".as_slice()),
        (&exact, b"Conflicting exact replacement".as_slice()),
        (&folded, b"Conflicting case replacement".as_slice()),
    ] {
        fs::create_dir_all(folder.join("New nested child")).unwrap();
        fs::write(folder.join("payload.bin"), bytes).unwrap();
    }

    let mut actor = open_offline(&profile);
    create_folder(&mut actor, "Target");
    open(&mut actor, "Target", "/Target");
    actor.dispatch(Action::UploadFolder(original)).unwrap();
    complete(&mut actor);
    assert_eq!(
        listed(&actor),
        [("Package", true)],
        "positive ASCII folder import before checking collisions: {}; transfer notice: {:?}",
        actor.snapshot().status,
        actor.snapshot().transfer_notice
    );
    let id = row(&actor, "Package", true).id.clone();
    rejected(&mut actor, &profile, exact);
    rejected(&mut actor, &profile, folded);
    assert_eq!(row(&actor, "Package", true).id, id);
    open(&mut actor, "Package", "/Target/Package");
    download(
        &mut actor,
        "payload.bin",
        &temp.path().join("original-download"),
        b"Unchanged original",
    );
    shutdown(actor);
}

fn synthetic_error(error: &(dyn std::error::Error + 'static), temp: &Path) -> String {
    use re_teledrive::native_session::LocalFolderImportError;
    let mut cause = Some(error);
    let mut clues = Vec::new();
    let fixture = temp.to_string_lossy();
    let portable_fixture = fixture.replace('\\', "/");
    let extended_fixture = format!(r"\\?\{fixture}");
    while let Some(e) = cause.filter(|_| clues.len() < 6) {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            clues.push(format!(
                "io kind={:?}, raw_os_error={:?}",
                io.kind(),
                io.raw_os_error()
            ));
        } else if let Some(stage) = e.downcast_ref::<LocalFolderImportError>() {
            clues.push(format!("typed profile error={stage:?}"));
        } else {
            let msg = e
                .to_string()
                .replace(&extended_fixture, "<synthetic-fixture>")
                .replace(fixture.as_ref(), "<synthetic-fixture>")
                .replace(&portable_fixture, "<synthetic-fixture>");
            clues.push(msg.chars().filter(|c| !c.is_control()).take(200).collect());
        }
        cause = e.source();
    }
    clues.join(" → ")
}

#[test]
fn direct_local_folder_import_identifies_synthetic_stage_boundaries() {
    use crate::folder_source;
    use re_teledrive::native_session::{LocalFolderEntry, LocalFolderTree, Session};

    let temp = tempfile::tempdir().unwrap();
    let canonical = temp.path().canonicalize().unwrap();
    let profile = canonical.join("offline-profile");
    let selected_no_payload = canonical.join("DirectoriesOnly");
    let selected_plain = canonical.join("PlainReadHandle");
    let selected_cap = canonical.join("Избранное для диагностики");
    fs::create_dir_all(selected_no_payload.join("Empty")).unwrap();
    fs::create_dir(&selected_plain).unwrap();
    fs::create_dir(&selected_cap).unwrap();
    let bytes = b"Synthetic folder stage payload, no account state";
    let ordinary = selected_plain.join("payload.bin");
    fs::write(&ordinary, bytes).unwrap();
    fs::write(selected_cap.join("байты.bin"), bytes).unwrap();

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let mut s = Session::open(profile.clone(), false, false)
            .await
            .unwrap_or_else(|e| {
                panic!(
                    "synthetic profile open: {}",
                    synthetic_error(e.as_ref(), temp.path())
                )
            });
        s.command(serde_json::json!({"action":"create_folder","name":"Known destination"}))
            .await
            .unwrap_or_else(|e| {
                panic!(
                    "synthetic destination publication: {}",
                    synthetic_error(e.as_ref(), temp.path())
                )
            });
        let dest = s
            .files()
            .iter()
            .find(|f| f.is_dir() && f.name() == "Known destination")
            .expect("synthetic destination visible")
            .id()
            .to_owned();

        let legacy = temp.path().join("Избранное для диагностики");
        let long = selected_cap.canonicalize().unwrap();
        let path_parts = |path: &Path| {
            path.components().filter_map(|part| match part {
                std::path::Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
                _ => None, // Drive/verbatim spelling itself isn't an 8.3 alias.
            }).collect::<Vec<_>>()
        };
        let same_components = path_parts(&legacy) == path_parts(&long);
        let raw_preflight = folder_source::preflight(&legacy, &profile).map(|_| ());
        #[cfg(windows)]
        if !same_components {
            assert!(
                raw_preflight.is_err(),
                "an alternate raw DOS path spelling must not be accepted"
            );
        }
        let mut dot_alias = long.as_os_str().to_owned();
        let sep = std::path::MAIN_SEPARATOR;
        // Append to OsString rather than PathBuf: pushing onto a verbatim
        // Windows path may otherwise normalize the test's literal '..'.
        dot_alias.push(format!("{sep}..{sep}Избранное для диагностики"));
        assert!(
            matches!(folder_source::preflight(Path::new(&dot_alias), &profile),
                Err(folder_source::FolderSourceError::UnsafeSource)),
            "raw dot-dot spelling of the synthetic source must be refused"
        );

        let no_payload = folder_source::preflight(&selected_no_payload, &profile)
            .map_err(|e| format!("preflight={e:?}"));
        let plain_payload = fs::File::open(ordinary)
            .map(|source| LocalFolderTree {
                root: "PlainReadHandle".into(),
                entries: vec![LocalFolderEntry::File {
                    components: vec!["payload.bin".into()],
                    source,
                    expected_len: bytes.len() as u64,
                }],
            })
            .map_err(|e| {
                format!(
                    "ordinary source open kind={:?}, raw_os_error={:?}",
                    e.kind(),
                    e.raw_os_error()
                )
            });
        let capability_payload = folder_source::preflight(&long, &profile)
            .map_err(|e| format!("preflight={e:?}"));

        let mut stage_results = Vec::new();
        for (stage, tree, expected) in [
            (
                "preflight/directory-only plan+catalog",
                no_payload,
                (2, 0, 0),
            ),
            (
                "plain-read-handle plan+stage+catalog",
                plain_payload,
                (1, 1, bytes.len() as u64),
            ),
            (
                "preflight-handle plan+stage+catalog",
                capability_payload,
                (1, 1, bytes.len() as u64),
            ),
        ] {
            let report = match tree {
                Ok(tree) => s
                    .import_local_folder(tree, Some(&dest))
                    .await
                    .map(|r| (r.folders, r.files, r.bytes))
                    .map_err(|e| synthetic_error(e.as_ref(), temp.path())),
                Err(e) => Err(e),
            };
            let count = s.files().len();
            let staged = fs::read_dir(profile.join("objects"))
                .map(|entries| entries.count())
                .unwrap_or(0);
            stage_results.push((stage, report, expected, count, staged));
        }
        assert!(
            stage_results
                .iter()
                .all(|(_, result, expected, _, _)| result.as_ref() == Ok(expected)),
            "same raw/canonical path components={same_components}, raw preflight={raw_preflight:?}; synthetic stage results (catalog rows, object entries): {stage_results:#?}"
        );
        assert_eq!(s.files().len(), 7);
        assert_eq!(entries(&profile.join("objects")).len(), 2);
    });
}

#[test]
fn rejects_profile_source_overlap_and_link_without_partial_entries() {
    let temp = tempfile::tempdir().unwrap();
    let owner = temp.path().join("owner");
    fs::create_dir(&owner).unwrap();
    let profile = owner.join("private-profile");
    let mut actor = open_offline(&profile);
    let inside = profile.join("inside-fixture");
    fs::create_dir(&inside).unwrap();
    fs::write(inside.join("must-not-copy.bin"), b"Inside profile").unwrap();
    fs::write(owner.join("sibling.txt"), b"An unrelated synthetic file").unwrap();
    rejected(&mut actor, &profile, owner.clone());
    rejected(&mut actor, &profile, profile.clone());
    rejected(&mut actor, &profile, inside);

    let selected = owner.join("SelectedFolder");
    fs::create_dir(&selected).unwrap();
    fs::write(
        selected.join("aaa-legitimate.txt"),
        b"Must not be partially copied",
    )
    .unwrap();
    let target = owner.join("sibling.txt");
    let link = selected.join("zzz-link.txt");
    #[cfg(unix)]
    let created = std::os::unix::fs::symlink(&target, &link);
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(&target, &link);
    #[cfg(any(unix, windows))]
    match created {
        Ok(()) => rejected(&mut actor, &profile, selected),
        // Hosted Windows runners may have neither Developer Mode nor the
        // symbolic-link privilege. No escalation or system change in tests.
        #[cfg(windows)]
        Err(e) if e.kind() == ErrorKind::PermissionDenied || e.raw_os_error() == Some(1314) => {}
        Err(e) => panic!("synthetic symbolic link could not be created: {e}"),
    }
    // On Windows a synthetic hard link usually requires no elevated
    // symbolic-link privilege; verify the independent file-identity guard.
    let selected = owner.join("SelectedHardlink");
    fs::create_dir(&selected).unwrap();
    fs::write(selected.join("aaa-legitimate.txt"), b"No partial copy").unwrap();
    match fs::hard_link(&target, selected.join("zzz-alias.txt")) {
        Ok(()) => rejected(&mut actor, &profile, selected),
        Err(e) if e.kind() == ErrorKind::Unsupported => {}
        Err(e) => panic!("synthetic hard link could not be created: {e}"),
    }
    assert_eq!(fs::read(target).unwrap(), b"An unrelated synthetic file");
    assert!(actor.snapshot().rows.is_empty());
    shutdown(actor);
}

#[test]
fn read_only_unavailable_live_profile_refuses_local_folder_before_account_open() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("unavailable-profile");
    fs::create_dir(&profile).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o700)).unwrap();
    }
    let proxy = profile.join("telegram-proxy.json");
    let invalid = b"intentionally invalid configuration; no route can be selected";
    fs::write(&proxy, invalid).unwrap();
    let selected = temp.path().join("local-source");
    fs::create_dir(&selected).unwrap();
    fs::write(selected.join("untouched.txt"), b"Do not open an account").unwrap();
    // Route selection deterministically fails before an application ID, SQLite
    // account, or network route is consulted. No environment changes required.
    let mut actor = Controller::start(profile.clone(), true, false).unwrap();
    wait(&mut actor, |c| {
        c.snapshot().auth == Auth::Unavailable && !c.snapshot().busy
    });
    assert_eq!(actor.snapshot().mode, Mode::TelegramReadOnly);
    assert!(!actor.snapshot().can_import_local_folder());
    assert!(!profile.join("account").exists());
    if actor.dispatch(Action::UploadFolder(selected)).is_ok() {
        complete(&mut actor);
    }
    assert!(actor.snapshot().transfer_notice.is_none());
    assert!(actor.snapshot().rows.is_empty());
    assert_eq!(fs::read(proxy).unwrap(), invalid);
    for relative in ["account", "catalog.json", "objects"] {
        assert!(!profile.join(relative).exists());
    }
    shutdown(actor);
}

#[test]
fn create_folder_reveals_verified_folder_without_changing_parent_sort_or_date() {
    use re_teledrive_catalog::{DateRange, FileCategory, SearchFilters, SizeRange, ViewSort};
    let work = tempfile::tempdir().unwrap();
    let profile = work.path().join("offline-create-and-reopen");
    let mut actor = open_offline(&profile);
    create_folder(&mut actor, "Заметки");
    open(&mut actor, "Заметки", "/Заметки");
    let parent = actor.capture_folder_create_target().unwrap();
    actor.dispatch(Action::SetSort(ViewSort::NameDesc)).unwrap();
    actor
        .dispatch(Action::SetCategory(Some(FileCategory::Images)))
        .unwrap();
    actor
        .dispatch(Action::SetFilters(SearchFilters {
            date: DateRange::Week,
            size: SizeRange::Large,
        }))
        .unwrap();
    complete(&mut actor);
    let name = "За неделю 📁";
    actor
        .dispatch_folder_create_at(parent, name.into())
        .unwrap();
    complete(&mut actor);
    assert!(actor.snapshot().catalog_loaded);
    assert_eq!(actor.snapshot().path(), "/Заметки");
    assert_eq!(actor.snapshot().category, None);
    assert!(matches!(actor.snapshot().filters.size, SizeRange::All));
    assert!(matches!(actor.snapshot().filters.date, DateRange::Week));
    assert!(matches!(actor.snapshot().sort, ViewSort::NameDesc));
    let id = row(&actor, name, true).id.clone();
    shutdown(actor);

    let mut reopened = open_offline(&profile);
    open(&mut reopened, "Заметки", "/Заметки");
    assert_eq!(row(&reopened, name, true).id, id);
    shutdown(reopened);
}

#[test]
fn captured_folder_destination_cannot_follow_an_already_queued_navigation() {
    let work = tempfile::tempdir().unwrap();
    let profile = work.path().join("offline-create-with-queued-navigation");
    let mut actor = open_offline(&profile);
    create_folder(&mut actor, "Original");
    open(&mut actor, "Original", "/Original");
    let target = actor.capture_folder_create_target().unwrap();
    actor.dispatch(Action::Navigate(Scope::Drive)).unwrap();
    // The rendered snapshot has not been polled; the actor must apply the
    // navigation first, then refuse the captured target, not use the root.
    assert_eq!(actor.snapshot().path(), "/Original");
    actor
        .dispatch_folder_create_at(target, "Wrong parent".into())
        .unwrap();
    complete(&mut actor);
    assert_eq!(actor.snapshot().path(), "/");
    assert_eq!(
        actor.snapshot().status,
        super::folder_target_changed(actor.snapshot().language)
    );
    assert_eq!(listed(&actor), vec![("Original", true)]);
    open(&mut actor, "Original", "/Original");
    assert!(listed(&actor).is_empty());
    shutdown(actor);
}

#[test]
fn local_folder_rejections_report_reason_without_changing_catalog_or_filters() {
    use re_teledrive_catalog::{DateRange, SearchFilters, SizeRange};
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("offline-validation");
    let mut actor = open_offline(&profile);
    create_folder(&mut actor, "Unique");
    let original = fs::read(profile.join("catalog.json")).unwrap();
    actor
        .dispatch(Action::SetFilters(SearchFilters {
            date: DateRange::All,
            size: SizeRange::Small,
        }))
        .unwrap();
    complete(&mut actor);
    for (name, expected) in [
        ("Unique", "already exists"),
        ("/wrong", "valid folder name"),
    ] {
        actor.dispatch(Action::CreateFolder(name.into())).unwrap();
        complete(&mut actor);
        assert!(
            actor.snapshot().status.contains(expected),
            "{}",
            actor.snapshot().status
        );
        assert!(actor.snapshot().catalog_loaded);
        assert!(matches!(actor.snapshot().filters.size, SizeRange::Small));
        assert!(actor.snapshot().rows.is_empty());
        assert_eq!(fs::read(profile.join("catalog.json")).unwrap(), original);
    }
    shutdown(actor);
}

#[test]
fn synthetic_live_folder_capabilities_and_known_rejections_do_not_turn_off_verified_catalog() {
    use crate::state::{Language, Model};
    use re_teledrive_catalog as cat;
    let mut model = Model::new(Mode::TelegramReadOnly);
    model.refresh_state(&serde_json::json!({"auth":"ready","language":"en",
        "capabilities":["create_folder","move"]}));
    model.frame.catalog_loaded = true;
    assert!(
        super::folder_creation_allowed(&model.frame)
            .unwrap_err()
            .contains("read-only")
    );
    assert!(!model.frame.capabilities.create_folder);

    let mut model = Model::new(Mode::TelegramWritable);
    model.refresh_state(&serde_json::json!({"auth":"ready","language":"en",
        "capabilities":["create_folder","move"]}));
    model.frame.catalog_loaded = true;
    let parent = super::FolderCreateTarget {
        mode: Mode::TelegramWritable,
        path: "/".into(),
        id: None,
    };
    assert!(super::validate_folder_target(&model.frame, &[], &parent).is_ok());
    model.frame.language = Language::Russian;
    assert!(
        super::folder_creation_error(&mut model, &cat::Error("already_exists"))
            .contains("уже есть")
    );
    assert!(model.frame.catalog_loaded);
    assert!(
        super::folder_creation_error(&mut model, &cat::Error("invalid_name"))
            .contains("допустимое")
    );
    assert!(model.frame.catalog_loaded);
    let err = std::io::Error::other("synthetic opaque commit failure");
    let error = super::folder_creation_error(&mut model, &err);
    assert!(error.contains("подтвердить") && !error.contains("synthetic"));
    assert!(!model.frame.catalog_loaded);
}
