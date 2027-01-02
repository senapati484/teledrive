//! Native `flate2` gzip/gunzip helpers for Schema v3 index chunks & backup manifests.
//! Eliminates JS `fflate` peak allocations on desktop/mobile native paths.

use std::io::{Read, Write};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;

pub const DEFAULT_MAX_GUNZIP_BYTES: usize = 64 * 1024 * 1024;

pub fn gzip_compress(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = GzEncoder::new(
        Vec::with_capacity((bytes.len() / 4).max(64)),
        Compression::default(),
    );
    encoder
        .write_all(bytes)
        .map_err(|e| format!("gzip compress write failed: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("gzip compress finish failed: {e}"))
}

/// Decompresses gzip bytes while enforcing `max_output_bytes` to prevent gzip-bomb OOMs.
/// Uses bounded chunk reads and `try_reserve` to avoid `read_to_end` doubling spikes.
pub fn gzip_decompress_bounded(bytes: &[u8], max_output_bytes: usize) -> Result<Vec<u8>, String> {
    let limit = max_output_bytes.max(1);
    let decoder = GzDecoder::new(bytes);
    let mut limited = decoder.take((limit as u64).saturating_add(1));
    let initial_cap = bytes.len().saturating_mul(4).min(limit).max(64);
    let mut out = Vec::new();
    let _ = out.try_reserve(initial_cap);
    let mut scratch = [0u8; 32 * 1024];
    loop {
        let n = limited
            .read(&mut scratch)
            .map_err(|e| format!("gzip decompress failed: {e}"))?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > limit {
            return Err(format!(
                "Decompressed gzip payload exceeded limit ({limit} bytes)."
            ));
        }
        out.try_reserve(n)
            .map_err(|e| format!("gzip decompress OOM: {e}"))?;
        out.extend_from_slice(&scratch[..n]);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gzip_roundtrips_json_and_empty_inputs() {
        let empty_gz = gzip_compress(b"").unwrap();
        assert_eq!(gzip_decompress_bounded(&empty_gz, 64).unwrap(), b"");

        let payload = br#"{"v":3,"files":[{"name":"caf\xc3\xa9.pdf","size":12345}]}"#.repeat(20);
        let compressed = gzip_compress(&payload).unwrap();
        assert!(compressed.len() < payload.len());
        let restored = gzip_decompress_bounded(&compressed, DEFAULT_MAX_GUNZIP_BYTES).unwrap();
        assert_eq!(restored, payload);
    }

    #[test]
    fn rejects_corrupt_data_and_oversized_expansion() {
        assert!(gzip_decompress_bounded(b"not-gzip", 1024).is_err());

        let bomb = gzip_compress(&vec![b'A'; 10_000]).unwrap();
        assert!(gzip_decompress_bounded(&bomb, 1024).is_err());
    }
}
