//! Local disk backup adapter. No Telegram login, network, source deletion or overwrite.
use cap_std::{ambient_authority, fs::Dir};
use chrono::{SecondsFormat, Utc};
use fs2::FileExt;
use re_teledrive_content::backup::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    env,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
const CHANNEL: &str = "local-backup-v1";
const MARKER: &str = "profile.json";
fn err(s: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s.to_string())
}
fn text(p: &Path) -> io::Result<&str> {
    p.to_str()
        .ok_or_else(|| err("non-UTF-8 path cannot be represented in a TeleDrive manifest"))
}
fn clean_rel(p: &Path) -> io::Result<()> {
    if p.as_os_str().is_empty()
        || !p.components().all(|s| matches!(s, Component::Normal(_)))
        || text(p)?.contains(['\0', ':'])
    {
        return Err(err(
            "expected a relative path without parent or drive components",
        ));
    }
    #[cfg(not(windows))]
    if text(p)?.contains('\\') {
        return Err(err(
            "backslashes not supported in Unix names in a cross-platform backup",
        ));
    }
    Ok(())
}
fn no_link(p: &Path) -> io::Result<()> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.file_type().is_symlink() => Err(err("refusing symlink in backup destination")),
        Ok(_) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}
fn mkdir_private(p: &Path) -> io::Result<()> {
    let mut d = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        d.mode(0o700);
    }
    d.create(p)
}
fn sync_dir(_p: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(_p)?.sync_all()?;
    }
    Ok(())
}
fn clean_dest(p: &Path) -> io::Result<PathBuf> {
    let a = std::path::absolute(p)?;
    no_link(&a)?;
    if a.exists() {
        return fs::canonicalize(a);
    }
    let parent = fs::canonicalize(
        a.parent()
            .ok_or_else(|| err("destination must have a parent"))?,
    )?;
    Ok(parent.join(
        a.file_name()
            .ok_or_else(|| err("destination requires a filename"))?,
    ))
}
fn inside_each_other(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    format: String,
    source: PathBuf,
}
fn create(source: &Path, root: &Path) -> io::Result<()> {
    if inside_each_other(source, root) {
        return Err(err(
            "source and destination must be separate, non-nested directories",
        ));
    }
    mkdir_private(root)?;
    mkdir_private(&root.join("blobs"))?;
    mkdir_private(&root.join("state"))?;
    let mut mark = tempfile::NamedTempFile::new_in(root)?;
    serde_json::to_writer(
        &mut mark,
        &Profile {
            format: "RE-TeleDrive/local-1".into(),
            source: source.to_owned(),
        },
    )
    .map_err(err)?;
    mark.as_file().sync_all()?;
    mark.persist_noclobber(root.join(MARKER))
        .map_err(|e| e.error)?;
    sync_dir(root)?;
    if let Some(p) = root.parent() {
        sync_dir(p)?
    }
    Ok(())
}
fn profile(root: &Path) -> io::Result<Profile> {
    if !root.is_dir() {
        return Err(err(
            "backup destination does not exist or is not a directory",
        ));
    }
    for p in [
        root.join(MARKER),
        root.join("blobs"),
        root.join("state"),
        root.join("state/backup_manifests"),
        root.join("vault.lock"),
    ] {
        no_link(&p)?;
    }
    if !root.join("blobs").is_dir() || !root.join("state").is_dir() {
        return Err(err(
            "destination not an initialized RE-TeleDrive local backup",
        ));
    }
    // Ledger writes only known private metadata filenames; refuse links before opening state.
    if root.join("state/backup_manifests").is_dir() {
        for e in fs::read_dir(root.join("state/backup_manifests"))? {
            no_link(&e?.path())?;
        }
    }
    let f = File::open(root.join(MARKER))?;
    if f.metadata()?.len() > 64 * 1024 {
        return Err(err("backup profile too large"));
    }
    let p: Profile = serde_json::from_reader(f).map_err(err)?;
    if p.format != "RE-TeleDrive/local-1"
        || !p.source.is_absolute()
        || inside_each_other(&p.source, root)
    {
        return Err(err("invalid or nested backup profile"));
    }
    Ok(p)
}
fn lock(root: &Path) -> io::Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("vault.lock"))?;
    FileExt::try_lock_exclusive(&f)?;
    Ok(f)
}
fn modified(t: SystemTime) -> f64 {
    t.duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.)
        .unwrap_or(0.)
}
fn scan(root: &Dir, absolute: &Path) -> io::Result<Vec<WalkedFile>> {
    let mut files = vec![];
    let mut work = vec![PathBuf::from(".")];
    let mut visited = 0usize;
    while let Some(dir) = work.pop() {
        for e in root.read_dir(&dir)? {
            let e = e?;
            let name = e.file_name();
            let rel = if dir == Path::new(".") {
                PathBuf::from(name)
            } else {
                dir.join(name)
            };
            clean_rel(&rel)?;
            if rel.components().count() > 128 {
                return Err(err(
                    "source exceeds 128-level walk limit; no missing files will be marked",
                ));
            }
            visited += 1;
            if visited > 1_000_000 {
                return Err(err(
                    "source exceeds one million directory entries; no missing files will be marked",
                ));
            }
            let m = root.symlink_metadata(&rel)?;
            if m.file_type().is_symlink() {
                continue;
            }
            if m.is_dir() {
                work.push(rel);
                continue;
            }
            if !m.is_file() {
                continue;
            }
            files.push(WalkedFile {
                abs_path: text(&absolute.join(&rel))?.into(),
                rel_path: text(&rel)?.into(),
                size: m.len(),
                mtime_ms: modified(m.modified()?.into_std()),
            });
        }
    }
    files.sort_by(|a, b| a.abs_path.cmp(&b.abs_path));
    Ok(files)
}
fn sha(raw: impl Read, dst: &mut impl Write) -> io::Result<(String, u64)> {
    let mut src = raw;
    let mut h = Sha256::new();
    let mut buf = [0u8; 128 * 1024];
    let mut size = 0u64;
    loop {
        let n = src.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        dst.write_all(&buf[..n])?;
        size = size
            .checked_add(n as u64)
            .ok_or_else(|| err("byte count overflow"))?;
    }
    Ok((format!("{:x}", h.finalize()), size))
}
fn digest_ok(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}
struct Disk {
    src: Dir,
    blobs_path: PathBuf,
    next: u64,
}
impl Disk {
    fn open(&self, f: &WalkedFile) -> io::Result<File> {
        let rel = Path::new(&f.rel_path);
        clean_rel(rel)?;
        let mut partial = PathBuf::new();
        for c in rel.components() {
            partial.push(c.as_os_str());
            if self
                .src
                .symlink_metadata(&partial)?
                .file_type()
                .is_symlink()
            {
                return Err(err("source path became a symlink"));
            }
        }
        // cap-std keeps open relative to the authorized directory, including across component races.
        let opened = self.src.open(rel)?.into_std();
        self.verify_meta(&opened, f)?;
        Ok(opened)
    }
    fn verify_meta(&self, fd: &File, f: &WalkedFile) -> io::Result<()> {
        let m = fd.metadata()?;
        if !m.is_file() || m.len() != f.size || modified(m.modified()?) != f.mtime_ms {
            return Err(err("source changed during backup; retry"));
        }
        Ok(())
    }
}
impl IncrementalBackend for Disk {
    fn hash(&mut self, f: &WalkedFile) -> io::Result<String> {
        let mut opened = self.open(f)?;
        let (h, n) = sha(&mut opened, &mut io::sink())?;
        self.verify_meta(&opened, f)?;
        if n != f.size {
            return Err(err("source size changed"));
        }
        Ok(h)
    }
    fn upload(&mut self, f: &WalkedFile, expected: Option<&str>) -> io::Result<Entry> {
        let mut src = self.open(f)?;
        let mut tmp = tempfile::NamedTempFile::new_in(&self.blobs_path)?;
        let (digest, n) = sha(&mut src, &mut tmp)?;
        self.verify_meta(&src, f)?;
        if n != f.size || expected.is_some_and(|h| h != digest) {
            return Err(err("source content changed while backing up; retry"));
        }
        tmp.as_file().sync_all()?;
        let target = self.blobs_path.join(&digest);
        no_link(&target)?;
        match tmp.persist_noclobber(&target) {
            Ok(_) => sync_dir(&self.blobs_path)?,
            Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                let old = File::open(&target)?;
                if !old.metadata()?.is_file()
                    || old.metadata()?.len() != n
                    || content_sha256(old)? != digest
                {
                    return Err(err(
                        "existing immutable blob failed integrity check; it was not overwritten",
                    ));
                }
            }
            Err(e) => return Err(e.error),
        }
        let message_id = self.next;
        self.next = self
            .next
            .checked_add(1)
            .filter(|n| *n < 9_007_199_254_740_992)
            .ok_or_else(|| err("local version id exhausted"))?;
        let folder = Path::new(&f.rel_path)
            .parent()
            .unwrap_or_else(|| Path::new(""));
        let folder_path = format!(
            "/TeleDrive Backups/Local/{}",
            text(folder)?.replace('\\', "/")
        )
        .trim_end_matches('/')
        .to_string();
        Ok(Entry {
            mtime_ms: f.mtime_ms,
            size: n,
            message_id,
            folder_path,
            uploaded_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            hash: Some(digest),
            segments: vec![],
            source_missing: false,
            previous_message_ids: vec![],
            versions: vec![],
            extra: Default::default(),
        })
    }
}
fn run(source: &Path, destination: &Path, verify_all: bool) -> io::Result<()> {
    no_link(source)?;
    let source = fs::canonicalize(source)?;
    let root = clean_dest(destination)?;
    if !source.is_dir() || inside_each_other(&source, &root) {
        return Err(err("source must be a separate, non-nested directory"));
    }
    if !root.exists() {
        create(&source, &root)?;
    }
    let p = profile(&root)?;
    if p.source != source {
        return Err(err("this vault is already bound to a different source"));
    }
    let _lock = lock(&root)?;
    let src = Dir::open_ambient_dir(&source, ambient_authority())?;
    let files = scan(&src, &source)?;
    let store = ManifestStore::new(root.join("state"));
    let m = store.load(CHANNEL)?;
    let highest = m
        .entries
        .values()
        .flat_map(|e| {
            std::iter::once(e.message_id)
                .chain(e.versions.iter().map(|v| v.message_id))
                .chain(e.previous_message_ids.iter().copied())
        })
        .chain(m.garbage.iter().map(|g| g.message_id))
        .max()
        .unwrap_or(0);
    let mut disk = Disk {
        src,
        blobs_path: root.join("blobs"),
        next: highest
            .checked_add(1)
            .ok_or_else(|| err("version id overflow"))?,
    };
    let changes = if verify_all {
        vec![text(&source)?.to_owned()]
    } else {
        vec![]
    };
    let report = store.run_incremental(
        CHANNEL,
        &files,
        RunOptions {
            changed_paths: &changes,
            hash_size_cap: if verify_all {
                u64::MAX
            } else {
                2 * 1024 * 1024 * 1024
            },
            ..Default::default()
        },
        &mut disk,
        || Utc::now().timestamp_millis() as u64,
    )?;
    println!("{}", serde_json::to_string_pretty(&report).map_err(err)?);
    if report.summary.status != Status::Success {
        return Err(err(
            "some files were not backed up; earlier versions were retained",
        ));
    }
    Ok(())
}
fn load_entry(root: &Path, relative: &Path) -> io::Result<(Profile, Entry)> {
    clean_rel(relative)?;
    let p = profile(root)?;
    let m = ManifestStore::new(root.join("state")).load(CHANNEL)?;
    let e = m
        .entries
        .get(text(&p.source.join(relative))?)
        .cloned()
        .ok_or_else(|| err("relative file not in backup manifest"))?;
    Ok((p, e))
}
fn versions(destination: &Path, rel: &Path) -> io::Result<()> {
    let root = clean_dest(destination)?;
    let (_, entry) = load_entry(&root, rel)?;
    println!("{}", serde_json::to_string_pretty(&entry).map_err(err)?);
    Ok(())
}
fn restore(destination: &Path, rel: &Path, output: &Path, id: Option<u64>) -> io::Result<()> {
    let root = clean_dest(destination)?;
    let (p, entry) = load_entry(&root, rel)?;
    let output = clean_dest(output)?;
    if output.exists() || output.starts_with(&root) || output.starts_with(&p.source) {
        return Err(err(
            "restore requires a new filename outside both source and backup directories",
        ));
    }
    let (hash, size) = if id.is_none() || id == Some(entry.message_id) {
        (entry.hash.as_deref(), entry.size)
    } else {
        let v = entry
            .versions
            .iter()
            .find(|v| Some(v.message_id) == id)
            .ok_or_else(|| err("version not retained"))?;
        (v.hash.as_deref(), v.size)
    };
    let h = hash
        .filter(|h| digest_ok(h))
        .ok_or_else(|| err("missing or invalid recorded content digest"))?;
    let bp = root.join("blobs").join(h);
    no_link(&bp)?;
    let src = File::open(&bp)?;
    if !src.metadata()?.is_file() || src.metadata()?.len() != size {
        return Err(err("backup blob size mismatch"));
    }
    let outdir = output
        .parent()
        .ok_or_else(|| err("output must have a parent"))?;
    let mut tmp = tempfile::NamedTempFile::new_in(outdir)?;
    let (actual, n) = sha(src, &mut tmp)?;
    if actual != h || n != size {
        return Err(err("backup blob checksum mismatch; output was not created"));
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(&output).map_err(|e| e.error)?;
    sync_dir(outdir)?;
    println!("Restored {n} bytes to {}", output.display());
    Ok(())
}
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct VerifyReport {
    referencing_versions: usize,
    checked_blobs: usize,
    invalid_records: usize,
    failed_blobs: usize,
}
fn audit_blobs(root: &Path, manifest: &Manifest) -> VerifyReport {
    let mut report = VerifyReport::default();
    let mut blobs = std::collections::BTreeMap::new();
    for entry in manifest.entries.values() {
        for (hash, size) in std::iter::once((entry.hash.as_deref(), entry.size))
            .chain(entry.versions.iter().map(|v| (v.hash.as_deref(), v.size)))
        {
            report.referencing_versions += 1;
            if let Some(digest) = hash.filter(|h| digest_ok(h)) {
                // Same digest references must agree on size. Count malformed metadata separately.
                let previous = blobs.entry(digest).or_insert(size);
                if *previous != size {
                    report.invalid_records += 1;
                }
            } else {
                report.invalid_records += 1;
            }
        }
    }
    for (digest, size) in blobs {
        let checked = (|| -> io::Result<()> {
            let path = root.join("blobs").join(digest);
            no_link(&path)?;
            // Reject non-regular entries before open (e.g. a pipe that would block checksum).
            let md = fs::metadata(&path)?;
            if !md.is_file() || md.len() != size {
                return Err(err("backup blob size mismatch"));
            }
            let fd = File::open(path)?;
            let (got, n) = sha(fd.take(size.saturating_add(1)), &mut io::sink())?;
            if got != digest || n != size {
                return Err(err("backup blob checksum mismatch"));
            }
            Ok(())
        })();
        report.checked_blobs += 1;
        if checked.is_err() {
            report.failed_blobs += 1;
        }
    }
    report
}
fn verify(destination: &Path) -> io::Result<()> {
    let root = clean_dest(destination)?;
    let _profile = profile(&root)?;
    let _lock = lock(&root)?;
    let m = ManifestStore::new(root.join("state")).load(CHANNEL)?;
    let report = audit_blobs(&root, &m);
    println!("{}", serde_json::to_string_pretty(&report).map_err(err)?);
    if report.invalid_records != 0 || report.failed_blobs != 0 {
        return Err(err("vault verification failed; no blobs were changed"));
    }
    Ok(())
}
fn command(a: &[OsString]) -> io::Result<()> {
    let op = a.first().and_then(|v| v.to_str());
    match(op,&a[1.min(a.len())..]){
 (Some("run"),[src,dst])=>run(src.as_ref(),dst.as_ref(),false),
 (Some("run"),[src,dst,flag]) if flag=="--verify-all"=>run(src.as_ref(),dst.as_ref(),true),
 (Some("verify"),[dst])=>verify(dst.as_ref()),
 (Some("versions"),[dst,path])=>versions(dst.as_ref(),path.as_ref()),
 (Some("restore"),[dst,path,out])=>restore(dst.as_ref(),path.as_ref(),out.as_ref(),None),
 (Some("restore"),[dst,path,out,id])=>restore(dst.as_ref(),path.as_ref(),out.as_ref(),Some(id.to_str().and_then(|s|s.parse().ok()).ok_or_else(||err("invalid version id"))?)),
 _=>Err(err("usage: backup run SOURCE NEW_OR_OWNED_DEST [--verify-all] | backup verify DEST | backup versions DEST RELATIVE_FILE | backup restore DEST RELATIVE_FILE NEW_OUTPUT [VERSION_ID]"))}
}
fn main() -> std::process::ExitCode {
    match command(&env::args_os().skip(1).collect::<Vec<_>>()) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("backup: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_end_to_end() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("in");
        fs::create_dir(&src).unwrap();
        let dest = t.path().join("vault");
        let data = src.join("report.txt");
        fs::write(&data, b"old").unwrap();
        run(&src, &dest, false).unwrap();
        let (_, v1) = load_entry(&dest, Path::new("report.txt")).unwrap();
        run(&src, &dest, false).unwrap();
        assert_eq!(
            load_entry(&dest, Path::new("report.txt"))
                .unwrap()
                .1
                .message_id,
            v1.message_id
        );
        fs::write(&data, b"new contents").unwrap();
        run(&src, &dest, false).unwrap();
        let (_, v2) = load_entry(&dest, Path::new("report.txt")).unwrap();
        assert_eq!(v2.versions[0].message_id, v1.message_id);
        let out = t.path().join("recovered-old.txt");
        restore(&dest, Path::new("report.txt"), &out, Some(v1.message_id)).unwrap();
        assert_eq!(fs::read(&out).unwrap(), b"old");
        assert!(restore(&dest, Path::new("report.txt"), &out, None).is_err());
        assert_eq!(fs::read(&data).unwrap(), b"new contents");
        verify(&dest).unwrap();
        let blob = dest.join("blobs").join(v2.hash.unwrap());
        fs::write(&blob, b"bad contents").unwrap();
        assert!(verify(&dest).is_err());
        assert_eq!(fs::read(blob).unwrap(), b"bad contents");
        let o = t.path().join("no-output");
        assert!(restore(&dest, Path::new("report.txt"), &o, None).is_err());
        assert!(!o.exists());
    }
    #[test]
    fn no_overlapping_or_foreign_destination() {
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        fs::create_dir(&src).unwrap();
        assert!(run(&src, &src.join("vault"), false).is_err());
        assert!(!src.join("vault").exists());
        let other = t.path().join("other");
        fs::create_dir(&other).unwrap();
        let sentinel = other.join("untouched");
        fs::write(&sentinel, "hello").unwrap();
        assert!(run(&src, &other, false).is_err());
        assert_eq!(fs::read(sentinel).unwrap(), b"hello");
        assert_eq!(fs::read_dir(other).unwrap().count(), 1);
    }
    #[cfg(unix)]
    #[test]
    fn symlinks_not_backed_up() {
        use std::os::unix::fs::symlink;
        let t = tempfile::tempdir().unwrap();
        let src = t.path().join("src");
        fs::create_dir(&src).unwrap();
        let other = t.path().join("outside");
        fs::write(&other, "private").unwrap();
        symlink(&other, src.join("link")).unwrap();
        let vault = t.path().join("vault");
        run(&src, &vault, false).unwrap();
        assert!(load_entry(&vault, Path::new("link")).is_err());
        assert_eq!(fs::read_dir(vault.join("blobs")).unwrap().count(), 0);
    }
}
