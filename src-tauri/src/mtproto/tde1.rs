//! Bit-for-bit compatible Rust implementation of TeleDrive's `TDE1` AES-256-GCM
//! streaming encryption format (`src/lib/secure/e2ee.ts`).
//!
//! Wire layout:
//! - Header (32 B): `"TDE1"` (4 B) || `file_salt` (16 B) || `block_size` BE u32 (4 B) || reserved zeros (8 B)
//! - Frames: `plain_len` BE u32 (4 B) || `AES-256-GCM(key, nonce, plain, aad)` (`plain_len + 16` B)
//!   - `nonce` (12 B): `SHA-256(file_salt || block_index_be_u32)[0..12]`
//!   - `aad`   (12 B): `"TDE1" || block_index_be_u32 || plain_len_be_u32`

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use sha2::{Digest, Sha256};

pub const E2EE_MAGIC: [u8; 4] = *b"TDE1";
pub const E2EE_HEADER_BYTES: usize = 32;
pub const E2EE_DEFAULT_BLOCK_SIZE: u32 = 512 * 1024;
pub const E2EE_FRAME_OVERHEAD: u64 = 4 + 16;
pub const E2EE_MAX_BLOCK_SIZE: u32 = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tde1Header {
    pub file_salt: [u8; 16],
    pub block_size: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tde1SeekPlan {
    pub file_salt: [u8; 16],
    pub block_size: u32,
    pub start_block: u32,
    pub end_block: u32,
    pub wire_start_offset: u64,
    pub wire_end_offset: u64,
    pub first_block_skip_bytes: usize,
    pub plain_length_needed: u64,
}

pub fn encrypted_segment_wire_size(
    plain_size: u64,
    block_size: u32,
    include_header: bool,
) -> u64 {
    let header_bytes = if include_header {
        E2EE_HEADER_BYTES as u64
    } else {
        0
    };
    if plain_size == 0 {
        return header_bytes;
    }
    let bs = block_size.max(1) as u64;
    let blocks = plain_size.div_ceil(bs);
    header_bytes
        .saturating_add(blocks.saturating_mul(E2EE_FRAME_OVERHEAD))
        .saturating_add(plain_size)
}

#[allow(dead_code)]
pub fn encrypted_size_for_plain_size(plain_size: u64, block_size: u32) -> u64 {
    encrypted_segment_wire_size(plain_size, block_size, true)
}

pub fn derive_block_nonce(file_salt: &[u8; 16], block_index: u32) -> [u8; 12] {
    let mut input = [0u8; 20];
    input[..16].copy_from_slice(file_salt);
    input[16..20].copy_from_slice(&block_index.to_be_bytes());
    let digest = Sha256::digest(input);
    let mut nonce = [0u8; 12];
    nonce.copy_from_slice(&digest[..12]);
    nonce
}

pub fn build_block_aad(block_index: u32, plain_len: u32) -> [u8; 12] {
    let mut aad = [0u8; 12];
    aad[..4].copy_from_slice(&E2EE_MAGIC);
    aad[4..8].copy_from_slice(&block_index.to_be_bytes());
    aad[8..12].copy_from_slice(&plain_len.to_be_bytes());
    aad
}

pub fn parse_header(header_bytes: &[u8]) -> Result<Tde1Header, String> {
    if header_bytes.len() < E2EE_HEADER_BYTES {
        return Err("Encrypted file header is truncated.".to_string());
    }
    if header_bytes[..4] != E2EE_MAGIC {
        return Err("Encrypted file header magic mismatch.".to_string());
    }
    let mut file_salt = [0u8; 16];
    file_salt.copy_from_slice(&header_bytes[4..20]);
    let block_size = u32::from_be_bytes(header_bytes[20..24].try_into().unwrap());
    if block_size == 0 || block_size > E2EE_MAX_BLOCK_SIZE {
        return Err(format!("Invalid E2EE block size: {block_size}"));
    }
    Ok(Tde1Header {
        file_salt,
        block_size,
    })
}

pub fn compute_seek_plan(
    header_bytes: &[u8],
    plain_total_size: u64,
    range_start: u64,
    range_end: u64,
) -> Result<Tde1SeekPlan, String> {
    let header = parse_header(header_bytes)?;
    if plain_total_size == 0 {
        return Err("Plaintext size must be positive for E2EE seek.".to_string());
    }
    if range_start >= plain_total_size {
        return Err("Requested E2EE byte range starts past EOF.".to_string());
    }
    let start = range_start;
    let end = range_end.min(plain_total_size - 1).max(start);
    let bs = header.block_size as u64;
    let frame_stride = bs + E2EE_FRAME_OVERHEAD;
    let start_block_u64 = start / bs;
    let end_block_u64 = end / bs;
    let start_block = u32::try_from(start_block_u64)
        .map_err(|_| "E2EE file exceeds u32 block index limit.".to_string())?;
    let end_block = u32::try_from(end_block_u64)
        .map_err(|_| "E2EE file exceeds u32 block index limit.".to_string())?;
    let end_block_plain_start = end_block_u64 * bs;
    let end_block_plain_len = (plain_total_size - end_block_plain_start).min(bs);
    let wire_start_offset = (E2EE_HEADER_BYTES as u64) + start_block_u64 * frame_stride;
    let wire_end_offset = (E2EE_HEADER_BYTES as u64)
        + end_block_u64 * frame_stride
        + E2EE_FRAME_OVERHEAD
        + end_block_plain_len
        - 1;

    Ok(Tde1SeekPlan {
        file_salt: header.file_salt,
        block_size: header.block_size,
        start_block,
        end_block,
        wire_start_offset,
        wire_end_offset,
        first_block_skip_bytes: (start - start_block_u64 * bs) as usize,
        plain_length_needed: end - start + 1,
    })
}

pub struct Tde1StreamEncryptor {
    cipher: Aes256Gcm,
    pub header: [u8; E2EE_HEADER_BYTES],
    file_salt: [u8; 16],
    block_size: u32,
    block_index: u32,
}

impl Tde1StreamEncryptor {
    pub fn new(key: &[u8; 32], block_size: u32, file_salt: [u8; 16]) -> Result<Self, String> {
        if block_size == 0 || block_size > E2EE_MAX_BLOCK_SIZE {
            return Err(format!("Invalid E2EE block size: {block_size}"));
        }
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|_| "Invalid AES-256-GCM key length.".to_string())?;
        let mut header = [0u8; E2EE_HEADER_BYTES];
        header[..4].copy_from_slice(&E2EE_MAGIC);
        header[4..20].copy_from_slice(&file_salt);
        header[20..24].copy_from_slice(&block_size.to_be_bytes());
        Ok(Self {
            cipher,
            header,
            file_salt,
            block_size,
            block_index: 0,
        })
    }

    pub fn set_block_index(&mut self, start_block: u32) {
        self.block_index = start_block;
    }

    /// Encrypts `plain_chunk` directly into `dst` (appending the 4-byte length prefix,
    /// ciphertext, and 16-byte GCM tag) with zero intermediate heap allocations.
    pub fn encrypt_block_into(
        &mut self,
        plain_chunk: &[u8],
        dst: &mut Vec<u8>,
    ) -> Result<(), String> {
        if plain_chunk.is_empty() || plain_chunk.len() > self.block_size as usize {
            return Err(format!(
                "Invalid E2EE plaintext block size {} (expected 1..={})",
                plain_chunk.len(),
                self.block_size
            ));
        }
        let idx = self.block_index;
        self.block_index = self
            .block_index
            .checked_add(1)
            .ok_or_else(|| "E2EE block index overflow.".to_string())?;
        let plain_len = plain_chunk.len() as u32;
        let nonce_bytes = derive_block_nonce(&self.file_salt, idx);
        let aad = build_block_aad(idx, plain_len);

        dst.reserve(4 + plain_chunk.len() + 16);
        dst.extend_from_slice(&plain_len.to_be_bytes());
        let ct_start = dst.len();
        dst.extend_from_slice(plain_chunk);
        let tag = self
            .cipher
            .encrypt_in_place_detached(Nonce::from_slice(&nonce_bytes), &aad, &mut dst[ct_start..])
            .map_err(|_| {
                dst.truncate(ct_start - 4);
                "AES-256-GCM encryption failed.".to_string()
            })?;
        dst.extend_from_slice(tag.as_slice());
        Ok(())
    }

    #[cfg(test)]
    pub fn encrypt_block(&mut self, plain_chunk: &[u8]) -> Result<Vec<u8>, String> {
        let mut frame = Vec::with_capacity(4 + plain_chunk.len() + 16);
        self.encrypt_block_into(plain_chunk, &mut frame)?;
        Ok(frame)
    }
}

pub struct Tde1StreamDecryptor {
    cipher: Aes256Gcm,
    buffer: Vec<u8>,
    read_offset: usize,
    header_parsed: bool,
    file_salt: [u8; 16],
    block_size: u32,
    block_index: u32,
    saw_short_frame: bool,
    failed: bool,
}

impl Tde1StreamDecryptor {
    pub fn new(key: &[u8; 32]) -> Result<Self, String> {
        let cipher = Aes256Gcm::new_from_slice(key)
            .map_err(|_| "Invalid AES-256-GCM key length.".to_string())?;
        Ok(Self {
            cipher,
            buffer: Vec::new(),
            read_offset: 0,
            header_parsed: false,
            file_salt: [0u8; 16],
            block_size: E2EE_DEFAULT_BLOCK_SIZE,
            block_index: 0,
            saw_short_frame: false,
            failed: false,
        })
    }

    pub fn init_seek_state(&mut self, file_salt: [u8; 16], block_size: u32, start_block: u32) {
        self.file_salt = file_salt;
        self.block_size = block_size;
        self.block_index = start_block;
        self.header_parsed = true;
        self.saw_short_frame = false;
        self.failed = false;
        self.buffer.clear();
        self.read_offset = 0;
    }

    fn append(&mut self, chunk: &[u8]) {
        if chunk.is_empty() {
            return;
        }
        if self.read_offset >= self.buffer.len() {
            self.buffer.clear();
            self.read_offset = 0;
        } else if self.read_offset > 0 && self.read_offset >= self.buffer.len() / 2 {
            self.buffer.drain(..self.read_offset);
            self.read_offset = 0;
        }
        self.buffer.extend_from_slice(chunk);
    }

    pub fn push_chunk_into(
        &mut self,
        cipher_chunk: &[u8],
        out: &mut Vec<u8>,
    ) -> Result<(), String> {
        if self.failed {
            return Err("E2EE decryptor is in a failed state.".to_string());
        }
        self.append(cipher_chunk);
        if !self.header_parsed {
            if self.buffer.len() - self.read_offset < E2EE_HEADER_BYTES {
                return Ok(());
            }
            let header = match parse_header(&self.buffer[self.read_offset..]) {
                Ok(h) => h,
                Err(e) => {
                    self.failed = true;
                    return Err(e);
                }
            };
            self.file_salt = header.file_salt;
            self.block_size = header.block_size;
            self.read_offset += E2EE_HEADER_BYTES;
            self.header_parsed = true;
        }

        while self.buffer.len() - self.read_offset >= 4 {
            if self.saw_short_frame {
                self.failed = true;
                return Err("Unexpected trailing E2EE block after final short frame.".to_string());
            }
            let start = self.read_offset;
            let plain_len =
                u32::from_be_bytes(self.buffer[start..start + 4].try_into().unwrap());
            if plain_len == 0 || plain_len > self.block_size {
                self.failed = true;
                return Err(format!("Invalid E2EE block length: {plain_len}"));
            }
            let frame_len = 4 + (plain_len as usize) + 16;
            if self.buffer.len() - start < frame_len {
                break;
            }
            let ct_start = start + 4;
            let ct_end = ct_start + (plain_len as usize);
            let tag_end = start + frame_len;
            self.read_offset += frame_len;

            let idx = self.block_index;
            self.block_index = match self.block_index.checked_add(1) {
                Some(next) => next,
                None => {
                    self.failed = true;
                    return Err("E2EE block index overflow.".to_string());
                }
            };
            let nonce_bytes = derive_block_nonce(&self.file_salt, idx);
            let aad = build_block_aad(idx, plain_len);
            let mut tag = [0u8; 16];
            tag.copy_from_slice(&self.buffer[ct_end..tag_end]);
            // Decrypt in place inside `self.buffer` with zero 512 KiB intermediate allocation.
            if self
                .cipher
                .decrypt_in_place_detached(
                    Nonce::from_slice(&nonce_bytes),
                    &aad,
                    &mut self.buffer[ct_start..ct_end],
                    tag.as_slice().into(),
                )
                .is_err()
            {
                self.failed = true;
                return Err(
                    "Unable to decrypt file: incorrect key or corrupted data.".to_string(),
                );
            }
            if plain_len < self.block_size {
                self.saw_short_frame = true;
            }
            out.extend_from_slice(&self.buffer[ct_start..ct_end]);
        }

        if self.read_offset >= self.buffer.len() {
            self.buffer.clear();
            self.read_offset = 0;
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn push_chunk(&mut self, cipher_chunk: &[u8]) -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        self.push_chunk_into(cipher_chunk, &mut out)?;
        Ok(out)
    }

    pub fn finish(&self) -> Result<(), String> {
        if self.failed || !self.header_parsed || self.read_offset < self.buffer.len() {
            return Err("Encrypted file stream ended unexpectedly (truncated).".to_string());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real multi-block golden vector produced by Node WebCrypto using `e2ee.ts` framing:
    // key = [1..=32], salt = [0xa0..=0xaf], block_size = 64, plain_len = 152 (blocks: 64, 64, 24)
    const GOLDEN_WIRE_HEX: &str = "54444531a0a1a2a3a4a5a6a7a8a9aaabacadaeaf0000004000000000000000000000004027f36b592bb103c4a11ffcb79e617bc833aa0c9dd2f9b31f83cfa98e2b3a0a4d249c38a829a24988bc4beaca8d6bde17ce04198873eb029354ee2db0f7ac236f8055c79a49ffcea71dbac2745c59179d00000040d62962607cc348af8b398fdf477bfcec7b0eb47b7d3dd920e8071c1d52c063a0c82530e5dd93b63df71d9b0090f771911781408279f70623ed6157ba7ae8bf0b6397e9bb77d98d1f6d0c522479f67cf7000000185f7f6aa2c5c39f857f333f8490752bcedc132eadae6870aa87d152ea6cb81aa29216ecc923217ec0";
    const GOLDEN_PLAIN: &[u8] = b"TeleDrive TDE1 cross-language golden vector: 0123456789abcdef! Multi-block AES-256-GCM framing with SHA-256 nonce derivation and AAD binding check. END!";

    fn test_key() -> [u8; 32] {
        let mut k = [0u8; 32];
        for (i, b) in k.iter_mut().enumerate() {
            *b = (i as u8) + 1;
        }
        k
    }

    fn from_hex(s: &str) -> Vec<u8> {
        let bytes = s.as_bytes();
        let mut out = Vec::with_capacity(bytes.len() / 2);
        for i in (0..bytes.len()).step_by(2) {
            let pair = std::str::from_utf8(&bytes[i..i + 2]).unwrap();
            out.push(u8::from_str_radix(pair, 16).unwrap());
        }
        out
    }

    #[test]
    fn decrypts_webcrypto_golden_vector_across_arbitrary_splits() {
        let wire = from_hex(GOLDEN_WIRE_HEX);
        assert_eq!(
            wire.len() as u64,
            encrypted_size_for_plain_size(GOLDEN_PLAIN.len() as u64, 64)
        );
        let mut dec = Tde1StreamDecryptor::new(&test_key()).unwrap();
        let mut plain = Vec::new();
        // Feed awkward unaligned 17-byte slices to stress header & frame reassembly.
        for chunk in wire.chunks(17) {
            plain.extend_from_slice(&dec.push_chunk(chunk).unwrap());
        }
        dec.finish().unwrap();
        assert_eq!(plain, GOLDEN_PLAIN);
    }

    #[test]
    fn random_access_seek_plan_decrypts_mid_file_range_byte_identically() {
        let wire = from_hex(GOLDEN_WIRE_HEX);
        let plan =
            compute_seek_plan(&wire[..E2EE_HEADER_BYTES], GOLDEN_PLAIN.len() as u64, 70, 140)
                .unwrap();
        assert_eq!(plan.start_block, 1);
        assert_eq!(plan.end_block, 2);
        assert_eq!(plan.first_block_skip_bytes, 6);
        assert_eq!(plan.plain_length_needed, 71);

        let mut dec = Tde1StreamDecryptor::new(&test_key()).unwrap();
        dec.init_seek_state(plan.file_salt, plan.block_size, plan.start_block);
        let slice = &wire[plan.wire_start_offset as usize..=plan.wire_end_offset as usize];
        let decrypted = dec.push_chunk(slice).unwrap();
        dec.finish().unwrap();
        let trimmed =
            &decrypted[plan.first_block_skip_bytes..plan.first_block_skip_bytes + plan.plain_length_needed as usize];
        assert_eq!(trimmed, &GOLDEN_PLAIN[70..=140]);
    }

    #[test]
    fn rust_encryptor_produces_byte_identical_webcrypto_ciphertext() {
        let mut salt = [0u8; 16];
        for (i, b) in salt.iter_mut().enumerate() {
            *b = 0xa0 + (i as u8);
        }
        let mut enc = Tde1StreamEncryptor::new(&test_key(), 64, salt).unwrap();
        let mut wire = Vec::from(enc.header);
        for chunk in GOLDEN_PLAIN.chunks(64) {
            wire.extend_from_slice(&enc.encrypt_block(chunk).unwrap());
        }
        assert_eq!(wire, from_hex(GOLDEN_WIRE_HEX));
    }

    #[test]
    fn rejects_wrong_key_tampering_bad_magic_and_truncation() {
        let wire = from_hex(GOLDEN_WIRE_HEX);

        // Wrong key
        let mut bad_key = test_key();
        bad_key[0] ^= 0xff;
        let mut dec = Tde1StreamDecryptor::new(&bad_key).unwrap();
        assert!(dec.push_chunk(&wire).is_err());

        // Tampered ciphertext byte
        let mut tampered = wire.clone();
        tampered[45] ^= 0x01;
        let mut dec2 = Tde1StreamDecryptor::new(&test_key()).unwrap();
        assert!(dec2.push_chunk(&tampered).is_err());

        // Bad magic
        let mut bad_magic = wire.clone();
        bad_magic[0] = b'X';
        assert!(parse_header(&bad_magic).is_err());

        // Truncated stream
        let mut dec3 = Tde1StreamDecryptor::new(&test_key()).unwrap();
        let _ = dec3.push_chunk(&wire[..wire.len() - 5]).unwrap();
        assert!(dec3.finish().is_err());
    }
}
