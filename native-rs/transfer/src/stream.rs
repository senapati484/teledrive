//! Same-directory staged writes. Explicit replace/no-clobber policy.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};
static ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OnConflict {
    Fail,
    Replace,
}
pub struct StagedFile {
    dest: PathBuf,
    temp: PathBuf,
    owned: bool,
    file: Option<File>,
}

fn parent(path: &Path) -> io::Result<&Path> {
    path.parent()
        .map(|p| {
            if p.as_os_str().is_empty() {
                Path::new(".")
            } else {
                p
            }
        })
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination needs a filename"))
}
impl StagedFile {
    pub fn create(dest: impl AsRef<Path>) -> io::Result<Self> {
        let dest = dest.as_ref();
        if dest.file_name().is_none() {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "no filename"));
        }
        let dir = parent(dest)?;
        for _ in 0..128 {
            let temp = dir.join(format!(
                ".teledrive-part-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            if temp.file_name() == dest.file_name() {
                continue;
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            match options.open(&temp) {
                Ok(file) => {
                    return Ok(Self {
                        dest: dest.to_owned(),
                        temp,
                        owned: true,
                        file: Some(file),
                    })
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "cannot allocate staging name",
        ))
    }
    pub fn commit(mut self, policy: OnConflict) -> io::Result<()> {
        let mut file = self.file.take().expect("not committed");
        file.flush()?;
        file.sync_all()?;
        drop(file);
        match policy {
            OnConflict::Fail => {
                fs::hard_link(&self.temp, &self.dest)?;
            }
            OnConflict::Replace => {
                fs::rename(&self.temp, &self.dest)?;
                self.owned = false;
            }
        }
        // On Unix sync the directory entry after publication. Failure can mean
        // the destination exists but durability is unconfirmed.
        #[cfg(unix)]
        File::open(parent(&self.dest)?)?.sync_all()?;
        Ok(())
    }
}
impl Write for StagedFile {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.file.as_mut().expect("not committed").write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().expect("not committed").flush()
    }
}
impl Drop for StagedFile {
    fn drop(&mut self) {
        drop(self.file.take());
        if self.owned {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

const DOWNLOAD_MAGIC: &[u8; 8] = b"RETDLST1";
const MAX_STAGE_FIELD: usize = 4096;

fn stage_invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}

fn ensure_private(metadata: &fs::Metadata) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "resume staging must be owner-only",
            ));
        }
    }
    let _ = metadata;
    Ok(())
}

fn regular_private(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {
            ensure_private(&meta)?;
            Ok(true)
        }
        Ok(_) => Err(stage_invalid(
            "resume staging entry is not an ordinary file",
        )),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

fn private_options() -> OpenOptions {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts
}

fn sync_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    let _ = path;
    Ok(())
}

/// A crash-resumable, append-only download stage using a private directory per job.
///
/// The caller supplies a stable non-secret scope binding the owner's account,
/// immutable source version and other request attributes. The stage stores that
/// scope, the destination and the advertised size. It does not authenticate a
/// remote source; the caller must also validate remote identity when restarting.
///
/// `stage_dir` must be in a trusted, owner-controlled directory on the same
/// filesystem as the final path. Use a dedicated directory for each job. On
/// Windows file permissions inherit the parent ACL.
pub struct ResumableDownload {
    stage: PathBuf,
    dest: PathBuf,
    scope: String,
    total: u64,
    durable: u64,
    data: File,
    _lock: File,
}

impl ResumableDownload {
    pub fn open(
        stage_dir: impl AsRef<Path>,
        destination: impl AsRef<Path>,
        scope: &str,
        total: u64,
    ) -> io::Result<Self> {
        if scope.is_empty() || scope.len() > MAX_STAGE_FIELD {
            return Err(stage_invalid("resume identity length"));
        }
        let destination = destination.as_ref();
        let name = destination
            .file_name()
            .ok_or_else(|| stage_invalid("download destination needs a filename"))?;
        let dest = parent(destination)?.canonicalize()?.join(name);
        if dest.as_os_str().as_encoded_bytes().len() > MAX_STAGE_FIELD {
            return Err(stage_invalid("download destination path too long"));
        }
        match fs::symlink_metadata(&dest) {
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ))
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        let stage_input = stage_dir.as_ref();
        let stage_name = stage_input
            .file_name()
            .ok_or_else(|| stage_invalid("resume staging requires a directory name"))?;
        let stage_dir = parent(stage_input)?.canonicalize()?.join(stage_name);
        if dest.starts_with(&stage_dir) {
            return Err(stage_invalid(
                "destination must be outside the staging directory",
            ));
        }
        let mut dir_builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            dir_builder.mode(0o700);
        }
        match dir_builder.create(&stage_dir) {
            Ok(()) => sync_directory(parent(&stage_dir)?)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
        let meta = fs::symlink_metadata(&stage_dir)?;
        if !meta.is_dir() || meta.file_type().is_symlink() {
            return Err(stage_invalid("resume staging requires a real directory"));
        }
        ensure_private(&meta)?;
        let stage = stage_dir.canonicalize()?;
        if dest.starts_with(&stage) {
            return Err(stage_invalid(
                "destination must be outside the staging directory",
            ));
        }
        let lock_path = stage.join("lock");
        regular_private(&lock_path)?;
        let lock = private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path)?;
        lock.try_lock().map_err(io::Error::from)?;

        let state_path = stage.join("state");
        let existing = regular_private(&state_path)?;
        let durable = if existing {
            Self::read_state(&state_path, &dest, scope, total)?
        } else {
            0
        };
        let data_path = stage.join("data");
        let data = if regular_private(&data_path)? {
            private_options().read(true).write(true).open(&data_path)?
        } else if existing {
            return Err(stage_invalid("resume staging data is missing"));
        } else {
            private_options()
                .read(true)
                .write(true)
                .create_new(true)
                .open(&data_path)?
        };
        let data_meta = data.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if data_meta.nlink() != 1 {
                return Err(stage_invalid(
                    "staged data already has a published or external link",
                ));
            }
        }
        let len = data_meta.len();
        if len < durable || (!existing && len != 0) {
            return Err(stage_invalid(
                "resume staging does not match its checkpoint",
            ));
        }
        if len > durable {
            // A crash can leave a completed write absent from the durable
            // checkpoint. Discard it instead of guessing where to resume.
            data.set_len(durable)?;
            data.sync_all()?;
        }
        let staged = Self {
            stage,
            dest,
            scope: scope.to_owned(),
            total,
            durable,
            data,
            _lock: lock,
        };
        if !existing {
            staged.data.sync_all()?;
            staged.write_state(0, OnConflict::Fail)?;
        }
        Ok(staged)
    }

    fn read_state(path: &Path, dest: &Path, scope: &str, total: u64) -> io::Result<u64> {
        let mut file = File::open(path)?;
        fn field<const N: usize>(r: &mut File) -> io::Result<[u8; N]> {
            let mut bytes = [0; N];
            r.read_exact(&mut bytes)?;
            Ok(bytes)
        }
        fn match_bytes(r: &mut File, expected: &[u8]) -> io::Result<()> {
            let n = u16::from_le_bytes(field(r)?) as usize;
            if n != expected.len() || n > MAX_STAGE_FIELD {
                return Err(stage_invalid("staged download identity changed"));
            }
            let mut actual = vec![0; n];
            r.read_exact(&mut actual)?;
            if actual != expected {
                return Err(stage_invalid("staged download identity changed"));
            }
            Ok(())
        }
        if &field::<8>(&mut file)? != DOWNLOAD_MAGIC {
            return Err(stage_invalid("invalid resume state version"));
        }
        match_bytes(&mut file, dest.as_os_str().as_encoded_bytes())?;
        match_bytes(&mut file, scope.as_bytes())?;
        let saved_total = u64::from_le_bytes(field(&mut file)?);
        let durable = u64::from_le_bytes(field(&mut file)?);
        if saved_total != total || durable > total || file.read(&mut [0])? != 0 {
            return Err(stage_invalid("staged download length or state changed"));
        }
        Ok(durable)
    }

    fn write_state(&self, durable: u64, conflict: OnConflict) -> io::Result<()> {
        let mut file = StagedFile::create(self.stage.join("state"))?;
        file.write_all(DOWNLOAD_MAGIC)?;
        for key in [
            self.dest.as_os_str().as_encoded_bytes(),
            self.scope.as_bytes(),
        ] {
            file.write_all(&(key.len() as u16).to_le_bytes())?;
            file.write_all(key)?;
        }
        file.write_all(&self.total.to_le_bytes())?;
        file.write_all(&durable.to_le_bytes())?;
        file.commit(conflict)
    }

    pub fn durable_bytes(&self) -> u64 {
        self.durable
    }

    /// Open a single append handle. Drop/flush before checkpoint/publication.
    /// Do not keep this handle past the stage's lifetime or use writers concurrently.
    pub fn writer(&self) -> io::Result<File> {
        if self.data.metadata()?.len() != self.durable {
            return Err(stage_invalid(
                "reopen staging to discard uncheckpointed data",
            ));
        }
        private_options().append(true).open(self.stage.join("data"))
    }

    /// After the writer is flushed, record the absolute verified prefix. Only
    /// contiguous bytes that the caller has established as valid may be counted.
    pub fn checkpoint(&mut self, known_good: u64) -> io::Result<()> {
        if known_good < self.durable
            || known_good > self.total
            || self.data.metadata()?.len() < known_good
        {
            return Err(stage_invalid("resume checkpoint outside written prefix"));
        }
        self.data.sync_all()?;
        self.write_state(known_good, OnConflict::Replace)?;
        self.durable = known_good;
        Ok(())
    }

    /// Publish a complete, durable file without overwriting any destination.
    /// Cleanup is best-effort after publication; the job lock remains reusable.
    pub fn publish(self) -> io::Result<()> {
        if self.durable != self.total || self.data.metadata()?.len() != self.total {
            return Err(stage_invalid(
                "cannot publish incomplete or oversized download",
            ));
        }
        fs::hard_link(self.stage.join("data"), &self.dest)?;
        sync_directory(parent(&self.dest)?)?;
        let _ = fs::remove_file(self.stage.join("state"));
        let _ = fs::remove_file(self.stage.join("data"));
        let _ = sync_directory(&self.stage);
        Ok(())
    }
}
