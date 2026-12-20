//! Native checkpoint format. Scope must bind the account, destination and a
//! stable source fingerprint. Checkpoints contain no session keys or credentials.
use crate::stream::{OnConflict, StagedFile};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::Path,
};
const MAGIC: &[u8; 8] = b"RETDCPT1";
const MAX_SCOPE: usize = 4096;
pub const MAX_AGE_SECS: u64 = 24 * 60 * 60;
fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    /// Non-secret identity of the transfer, including source fingerprint.
    pub scope: String,
    /// The transport's unique file/segment upload handle, never an auth key.
    pub upload_id: i64,
    pub size: u64,
    pub chunk_size: u32,
    pub completed_parts: u64,
    pub updated_at_secs: u64,
}
impl Checkpoint {
    fn valid(&self) -> io::Result<()> {
        if self.scope.is_empty() || self.scope.len() > MAX_SCOPE {
            return Err(invalid("scope length"));
        }
        if !(4096..=524288).contains(&self.chunk_size) || 524288 % self.chunk_size != 0 {
            return Err(invalid("chunk size"));
        }
        let chunk = u64::from(self.chunk_size);
        if self.completed_parts > self.size / chunk + u64::from(self.size % chunk != 0) {
            return Err(invalid("prefix exceeds part count"));
        }
        Ok(())
    }
    pub fn persist(&self, path: impl AsRef<Path>) -> io::Result<()> {
        self.valid()?;
        let mut tmp = StagedFile::create(path)?;
        tmp.write_all(MAGIC)?;
        tmp.write_all(&(self.scope.len() as u16).to_le_bytes())?;
        tmp.write_all(self.scope.as_bytes())?;
        tmp.write_all(&self.upload_id.to_le_bytes())?;
        tmp.write_all(&self.size.to_le_bytes())?;
        tmp.write_all(&self.chunk_size.to_le_bytes())?;
        tmp.write_all(&self.completed_parts.to_le_bytes())?;
        tmp.write_all(&self.updated_at_secs.to_le_bytes())?;
        tmp.commit(OnConflict::Replace)
    }
    /// Missing, expired or mismatched checkpoints are not resumed. Corrupt,
    /// truncated and unknown-format records are reported as errors.
    pub fn load(
        path: impl AsRef<Path>,
        scope: &str,
        size: u64,
        chunk_size: u32,
        now_secs: u64,
    ) -> io::Result<Option<Self>> {
        let mut f = match File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        fn field<const N: usize>(f: &mut File) -> io::Result<[u8; N]> {
            let mut b = [0; N];
            f.read_exact(&mut b)?;
            Ok(b)
        }
        if &field::<8>(&mut f)? != MAGIC {
            return Err(invalid("unrecognized checkpoint version"));
        }
        let n = u16::from_le_bytes(field(&mut f)?) as usize;
        if n == 0 || n > MAX_SCOPE {
            return Err(invalid("scope length"));
        }
        let mut text = vec![0; n];
        f.read_exact(&mut text)?;
        let row = Self {
            scope: String::from_utf8(text).map_err(|_| invalid("scope encoding"))?,
            upload_id: i64::from_le_bytes(field(&mut f)?),
            size: u64::from_le_bytes(field(&mut f)?),
            chunk_size: u32::from_le_bytes(field(&mut f)?),
            completed_parts: u64::from_le_bytes(field(&mut f)?),
            updated_at_secs: u64::from_le_bytes(field(&mut f)?),
        };
        row.valid()?;
        if f.read(&mut [0])? != 0 {
            return Err(invalid("unexpected trailing data"));
        }
        if row.scope != scope
            || row.size != size
            || row.chunk_size != chunk_size
            || now_secs
                .checked_sub(row.updated_at_secs)
                .map_or(true, |d| d >= MAX_AGE_SECS)
        {
            return Ok(None);
        }
        Ok(Some(row))
    }
}
