//! Wire compatibility with upstream TeleDrive TDE1 and its vault canary.
//! All cryptographic operations use ring; callers supply an authorized key.
use crate::stream::{OnConflict, StagedFile};
use base64::{engine::general_purpose::STANDARD, Engine};
use ring::{
    aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM},
    digest::{digest, SHA256},
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use std::io::{self, Read, Write};
use std::{num::NonZeroU32, path::Path};

const MAGIC: &[u8; 4] = b"TDE1";
pub const HEADER_BYTES: u64 = 32;
pub const FRAME_OVERHEAD: u64 = 4 + 16;
pub const BLOCK_SIZE: u32 = 512 * 1024;
const MAX_BLOCK_SIZE: u32 = 8 * 1024 * 1024;
const CANARY: &[u8] = b"TELEDRIVE_E2EE_V1_OK";

/// Corresponds to the existing config fields saltB64/canaryIvB64/canaryCtB64.
/// This record does not store a passphrase or raw key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultCanary {
    pub salt_b64: String,
    pub canary_iv_b64: String,
    pub canary_ct_b64: String,
}

/// An in-memory AES-256-GCM key, available only after authorized unlock.
pub struct VaultKey(LessSafeKey);

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}
fn auth_failed() -> io::Error {
    invalid("TDE1 authentication failed")
}
fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut a = [0; N];
    SystemRandom::new()
        .fill(&mut a)
        .map_err(|_| io::Error::other("system randomness unavailable"))?;
    Ok(a)
}
fn decode<const N: usize>(text: &str) -> io::Result<[u8; N]> {
    let mut out = [0; N];
    let n = STANDARD
        .decode_slice(text, &mut out)
        .map_err(|_| invalid("invalid vault canary encoding"))?;
    if n != N {
        return Err(invalid("invalid vault canary field size"));
    }
    Ok(out)
}

impl VaultKey {
    fn raw(raw: &[u8; 32]) -> io::Result<Self> {
        UnboundKey::new(&AES_256_GCM, raw)
            .map(LessSafeKey::new)
            .map(Self)
            .map_err(|_| auth_failed())
    }
    fn derive(passphrase: &str, salt: &[u8; 16]) -> io::Result<Self> {
        if passphrase.is_empty() {
            return Err(invalid("passphrase cannot be empty"));
        }
        let mut raw = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(150_000).unwrap(),
            salt,
            passphrase.as_bytes(),
            &mut raw,
        );
        Self::raw(&raw)
    }
    fn verify(&self, check: &VaultCanary) -> io::Result<()> {
        let iv = decode::<12>(&check.canary_iv_b64)?;
        let mut bytes = decode::<{ CANARY.len() + 16 }>(&check.canary_ct_b64)?;
        let plain = self
            .0
            .open_in_place(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut bytes)
            .map_err(|_| auth_failed())?;
        if plain == CANARY {
            Ok(())
        } else {
            Err(auth_failed())
        }
    }
    /// Unlock existing canary using the owner's passphrase. No key is persisted.
    pub fn unlock(passphrase: &str, check: &VaultCanary) -> io::Result<Self> {
        let key = Self::derive(passphrase, &decode::<16>(&check.salt_b64)?)?;
        key.verify(check)?;
        Ok(key)
    }
    /// Import only an authorized raw key, with the original canary check.
    pub fn unlock_raw(raw: &[u8; 32], check: &VaultCanary) -> io::Result<Self> {
        decode::<16>(&check.salt_b64)?;
        let key = Self::raw(raw)?;
        key.verify(check)?;
        Ok(key)
    }
    /// Create a passphrase vault using random OS-supplied salt and canary IV.
    pub fn new_passphrase(passphrase: &str) -> io::Result<(Self, VaultCanary)> {
        let salt = random::<16>()?;
        let iv = random::<12>()?;
        let key = Self::derive(passphrase, &salt)?;
        let mut ct = CANARY.to_vec();
        key.0
            .seal_in_place_append_tag(Nonce::assume_unique_for_key(iv), Aad::empty(), &mut ct)
            .map_err(|_| auth_failed())?;
        Ok((
            key,
            VaultCanary {
                salt_b64: STANDARD.encode(salt),
                canary_iv_b64: STANDARD.encode(iv),
                canary_ct_b64: STANDARD.encode(ct),
            },
        ))
    }
}

fn frame_count(size: u64, block: u32) -> io::Result<u64> {
    if block == 0 || block > MAX_BLOCK_SIZE {
        return Err(invalid("TDE1 block size outside configured limit"));
    }
    let n = size.div_ceil(u64::from(block));
    if n > u64::from(u32::MAX) + 1 {
        return Err(invalid("TDE1 frame count outside format limit"));
    }
    Ok(n)
}
pub fn wire_size(plain_size: u64, block: u32) -> io::Result<u64> {
    HEADER_BYTES
        .checked_add(frame_count(plain_size, block)? * FRAME_OVERHEAD)
        .and_then(|n| n.checked_add(plain_size))
        .ok_or_else(|| invalid("TDE1 file size overflow"))
}

fn params(salt: &[u8; 16], index: u32, len: u32) -> (Nonce, Aad<[u8; 12]>) {
    let mut s = [0; 20];
    let i = index.to_be_bytes();
    s[..16].copy_from_slice(salt);
    s[16..].copy_from_slice(&i);
    let d = digest(&SHA256, &s);
    let mut iv = [0; 12];
    iv.copy_from_slice(&d.as_ref()[..12]);
    let mut aad = [0; 12];
    aad[..4].copy_from_slice(MAGIC);
    aad[4..8].copy_from_slice(&i);
    aad[8..].copy_from_slice(&len.to_be_bytes());
    (Nonce::assume_unique_for_key(iv), Aad::from(aad))
}
fn exact_eof(r: &mut impl Read) -> io::Result<()> {
    loop {
        match r.read(&mut [0; 1]) {
            Ok(0) => return Ok(()),
            Ok(_) => return Err(invalid("unexpected bytes beyond advertised TDE1 length")),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

/// Encrypt exactly the advertised plaintext length into a staged file and
/// publish only after EOF. Fresh cryptographic randomness for each invocation.
pub fn encrypt_file(
    key: &VaultKey,
    mut reader: impl Read,
    plain_size: u64,
    block_size: u32,
    dest: impl AsRef<Path>,
    conflict: OnConflict,
) -> io::Result<()> {
    wire_size(plain_size, block_size)?;
    let salt = random::<16>()?;
    let mut header = [0; HEADER_BYTES as usize];
    header[..4].copy_from_slice(MAGIC);
    header[4..20].copy_from_slice(&salt);
    header[20..24].copy_from_slice(&block_size.to_be_bytes());
    let mut staged = StagedFile::create(dest)?;
    staged.write_all(&header)?;
    let mut buf = vec![0; plain_size.min(u64::from(block_size)) as usize];
    let mut left = plain_size;
    for index in 0..frame_count(plain_size, block_size)? {
        let len = left.min(u64::from(block_size)) as u32;
        let bytes = &mut buf[..len as usize];
        reader.read_exact(bytes)?;
        let (nonce, aad) = params(&salt, index as u32, len);
        let tag = key
            .0
            .seal_in_place_separate_tag(nonce, aad, bytes)
            .map_err(|_| auth_failed())?;
        staged.write_all(&len.to_be_bytes())?;
        staged.write_all(bytes)?;
        staged.write_all(tag.as_ref())?;
        left -= u64::from(len);
    }
    exact_eof(&mut reader)?;
    staged.commit(conflict)
}

/// Authenticate each TDE1 frame and verify exactly the expected plaintext size.
/// The expected size must come from the owner's trusted file descriptor. No
/// partial contents are published on length, authentication or I/O errors.
pub fn decrypt_file(
    key: &VaultKey,
    mut reader: impl Read,
    plain_size: u64,
    dest: impl AsRef<Path>,
    conflict: OnConflict,
) -> io::Result<()> {
    let mut header = [0; HEADER_BYTES as usize];
    reader.read_exact(&mut header)?;
    if &header[..4] != MAGIC {
        return Err(invalid("unrecognized TDE1 header"));
    }
    let salt: [u8; 16] = header[4..20].try_into().expect("header salt");
    let block = u32::from_be_bytes(header[20..24].try_into().expect("header size"));
    wire_size(plain_size, block)?;
    let mut staged = StagedFile::create(dest)?;
    let mut left = plain_size;
    let mut buf = vec![0; plain_size.min(u64::from(block)) as usize + 16];
    for index in 0..frame_count(plain_size, block)? {
        let mut size = [0; 4];
        reader.read_exact(&mut size)?;
        let len = u32::from_be_bytes(size);
        if u64::from(len) != left.min(u64::from(block)) {
            return Err(invalid("unexpected TDE1 plaintext block length"));
        }
        let bytes = &mut buf[..len as usize + 16];
        reader.read_exact(bytes)?;
        let (nonce, aad) = params(&salt, index as u32, len);
        let plain = key
            .0
            .open_in_place(nonce, aad, bytes)
            .map_err(|_| auth_failed())?;
        staged.write_all(plain)?;
        left -= u64::from(len);
    }
    exact_eof(&mut reader)?;
    staged.commit(conflict)
}
