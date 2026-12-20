//! Same-directory staged writes. Explicit replace/no-clobber policy.
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Write},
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
