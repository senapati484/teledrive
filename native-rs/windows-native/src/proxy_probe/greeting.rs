// SPDX-License-Identifier: GPL-3.0-only
//! MTProxy TLS greeting adapted from TeleDrive src-tauri/src/proxy.rs.
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};
const MAX_TLS_RECORD_BYTES: usize = 16384;
fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut result = [0; 32];
    result.copy_from_slice(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), data).as_ref());
    result
}
fn fill_random(buf: &mut [u8]) -> Result<(), String> {
    SystemRandom::new()
        .fill(buf)
        .map_err(|_| "system randomness failed".into())
}
fn current_unix_secs() -> u32 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0)
}

fn push_u16_len_prefixed(dst: &mut Vec<u8>, data: &[u8]) {
    dst.extend_from_slice(&(data.len() as u16).to_be_bytes());
    dst.extend_from_slice(data);
}

fn push_tls_extension(ext: &mut Vec<u8>, ext_type: u16, body: &[u8]) {
    ext.extend_from_slice(&ext_type.to_be_bytes());
    push_u16_len_prefixed(ext, body);
}

/// Constructs an MTProxy Fake-TLS `ClientHello` packet stamped with HMAC-SHA256 + timestamp.
fn build_fake_tls_client_hello(
    secret_16: &[u8; 16],
    domain: &str,
    now_unix: u32,
) -> Result<(Vec<u8>, [u8; 32]), String> {
    let mut session_id = [0u8; 32];
    let mut key_share_pub = [0u8; 32];
    fill_random(&mut session_id)?;
    fill_random(&mut key_share_pub)?;

    let mut extensions = Vec::with_capacity(420);

    // 0x0000: SNI server_name
    let domain_bytes = domain.as_bytes();
    let mut sni_entry = Vec::with_capacity(domain_bytes.len() + 5);
    let list_len = (domain_bytes.len() + 3) as u16;
    sni_entry.extend_from_slice(&list_len.to_be_bytes());
    sni_entry.push(0x00); // host_name
    push_u16_len_prefixed(&mut sni_entry, domain_bytes);
    push_tls_extension(&mut extensions, 0x0000, &sni_entry);

    // 0x0017: extended_master_secret
    push_tls_extension(&mut extensions, 0x0017, &[]);

    // 0xff01: renegotiation_info
    push_tls_extension(&mut extensions, 0xff01, &[0x00]);

    // 0x000a: supported_groups (X25519, secp256r1, secp384r1)
    push_tls_extension(
        &mut extensions,
        0x000a,
        &[0x00, 0x06, 0x00, 0x1d, 0x00, 0x17, 0x00, 0x18],
    );

    // 0x000b: ec_point_formats (uncompressed)
    push_tls_extension(&mut extensions, 0x000b, &[0x01, 0x00]);

    // 0x0023: session_ticket
    push_tls_extension(&mut extensions, 0x0023, &[]);

    // 0x0010: ALPN (h2, http/1.1)
    push_tls_extension(
        &mut extensions,
        0x0010,
        &[
            0x00, 0x0c, 0x02, b'h', b'2', 0x08, b'h', b't', b't', b'p', b'/', b'1', b'.', b'1',
        ],
    );

    // 0x000d: signature_algorithms
    push_tls_extension(
        &mut extensions,
        0x000d,
        &[
            0x00, 0x0c, 0x04, 0x03, 0x08, 0x04, 0x04, 0x01, 0x05, 0x03, 0x08, 0x05, 0x05, 0x01,
        ],
    );

    // 0x002b: supported_versions (TLS 1.3, TLS 1.2)
    push_tls_extension(&mut extensions, 0x002b, &[0x04, 0x03, 0x04, 0x03, 0x03]);

    // 0x002d: psk_key_exchange_modes (psk_dhe_ke)
    push_tls_extension(&mut extensions, 0x002d, &[0x01, 0x01]);

    // 0x0033: key_share (X25519, 32 bytes)
    let mut key_share = Vec::with_capacity(38);
    key_share.extend_from_slice(&36u16.to_be_bytes());
    key_share.extend_from_slice(&0x001du16.to_be_bytes());
    push_u16_len_prefixed(&mut key_share, &key_share_pub);
    push_tls_extension(&mut extensions, 0x0033, &key_share);

    // Assemble ClientHello body before extensions length to measure padding to 512 bytes payload
    let cipher_suites: &[u8] = &[
        0x13, 0x01, 0x13, 0x02, 0x13, 0x03, // TLS 1.3
        0xc0, 0x2b, 0xc0, 0x2f, 0xc0, 0x2c, 0xc0, 0x30, // ECDHE
        0xcc, 0xa9, 0xcc, 0xa8,
    ];
    let base_record_payload_len =
        4 + 2 + 32 + 1 + 32 + 2 + cipher_suites.len() + 2 + 2 + extensions.len();
    if base_record_payload_len + 4 < 512 {
        let pad_len = 512 - (base_record_payload_len + 4);
        let pad_zeros = vec![0u8; pad_len];
        push_tls_extension(&mut extensions, 0x0015, &pad_zeros);
    }

    let hs_body_len = 2 + 32 + 1 + 32 + 2 + cipher_suites.len() + 2 + 2 + extensions.len();
    let record_len = 4 + hs_body_len;

    let mut packet = Vec::with_capacity(5 + record_len);
    // TLS record header: Handshake (0x16), TLS 1.0 (0x03, 0x01)
    packet.extend_from_slice(&[0x16, 0x03, 0x01]);
    packet.extend_from_slice(&(record_len as u16).to_be_bytes());

    // Handshake ClientHello header: 0x01 + uint24 len
    packet.push(0x01);
    packet.push(((hs_body_len >> 16) & 0xff) as u8);
    packet.push(((hs_body_len >> 8) & 0xff) as u8);
    packet.push((hs_body_len & 0xff) as u8);

    // ClientVersion: TLS 1.2 (0x03, 0x03)
    packet.extend_from_slice(&[0x03, 0x03]);

    // Random offset = 11..43 (zeroed for HMAC calculation)
    let random_offset = packet.len();
    packet.extend_from_slice(&[0u8; 32]);

    // Session ID (32 bytes)
    packet.push(32);
    packet.extend_from_slice(&session_id);

    // Cipher suites
    push_u16_len_prefixed(&mut packet, cipher_suites);

    // Compression methods (null)
    packet.extend_from_slice(&[0x01, 0x00]);

    // Extensions
    push_u16_len_prefixed(&mut packet, &extensions);

    // Compute Fake-TLS ClientHello random = HMAC-SHA256(secret, packet_with_zero_random)
    // with final 4 bytes XORed with little-endian Unix timestamp
    let mac = hmac_sha256(secret_16, &packet);
    let mut client_random = mac;
    let ts_le = now_unix.to_le_bytes();
    for i in 0..4 {
        client_random[28 + i] ^= ts_le[i];
    }
    packet[random_offset..random_offset + 32].copy_from_slice(&client_random);

    Ok((packet, client_random))
}

/// Verifies ServerHello HMAC for a Fake-TLS MTProxy greeting (`ServerHello` [+ `CCS` + `AppData`]).
fn verify_fake_tls_greeting_hmac(
    secret_16: &[u8; 16],
    client_random: &[u8; 32],
    full_greeting: &[u8],
    server_hello_only_len: usize,
) -> Result<(), String> {
    if !(43..=full_greeting.len()).contains(&server_hello_only_len)
        || full_greeting[0] != 0x16
        || full_greeting[5] != 0x02
    {
        return Err(
            "Fake-TLS handshake failed: proxy did not respond with a valid TLS ServerHello."
                .to_string(),
        );
    }

    let mut server_random = [0u8; 32];
    server_random.copy_from_slice(&full_greeting[11..43]);

    let matches_with = |slice: &[u8]| -> bool {
        let mut msg = Vec::with_capacity(32 + slice.len());
        msg.extend_from_slice(client_random);
        msg.extend_from_slice(slice);
        msg[32 + 11..32 + 43].fill(0);
        hmac::verify(
            &hmac::Key::new(hmac::HMAC_SHA256, secret_16),
            &msg,
            &server_random,
        )
        .is_ok()
    };

    if matches_with(full_greeting) || matches_with(&full_greeting[..server_hello_only_len]) {
        Ok(())
    } else {
        Err(
            "Fake-TLS handshake failed: wrong MTProxy secret or remote server is not an MTProxy."
                .to_string(),
        )
    }
}
async fn read_tls_record(stream: &mut TcpStream) -> Result<(u8, Vec<u8>), String> {
    let mut hdr = [0u8; 5];
    stream
        .read_exact(&mut hdr)
        .await
        .map_err(|e| format!("Fake-TLS handshake read failed: {e}"))?;
    let rec_len = u16::from_be_bytes([hdr[3], hdr[4]]) as usize;
    if rec_len > MAX_TLS_RECORD_BYTES + 2048 {
        return Err(format!(
            "Fake-TLS handshake failed: oversized TLS record ({rec_len} bytes)"
        ));
    }
    let mut full = Vec::with_capacity(5 + rec_len);
    full.extend_from_slice(&hdr);
    full.resize(5 + rec_len, 0);
    stream
        .read_exact(&mut full[5..])
        .await
        .map_err(|e| format!("Fake-TLS handshake body read failed: {e}"))?;
    Ok((hdr[0], full))
}

pub(super) async fn negotiate(
    stream: &mut TcpStream,
    secret_16: &[u8; 16],
    domain: &str,
) -> Result<(), String> {
    let (client_hello, client_random) =
        build_fake_tls_client_hello(secret_16, domain, current_unix_secs())?;
    stream
        .write_all(&client_hello)
        .await
        .map_err(|e| format!("Fake-TLS ClientHello write failed: {e}"))?;
    stream
        .flush()
        .await
        .map_err(|e| format!("Fake-TLS ClientHello flush failed: {e}"))?;

    let (t1, rec1) = read_tls_record(stream).await?;
    if t1 == 0x15 {
        return Err(
            "Fake-TLS handshake rejected with TLS alert (check SNI domain or secret).".to_string(),
        );
    }
    if t1 != 0x16 || rec1.len() < 43 || rec1[5] != 0x02 {
        return Err(
            "Fake-TLS handshake failed: proxy did not return a TLS ServerHello.".to_string(),
        );
    }

    let rec1_len = rec1.len();
    let mut full_greeting = rec1;

    // MTProxy Fake-TLS proxies send ChangeCipherSpec (0x14) + dummy AppData (0x17) right after ServerHello
    let (t2, rec2) = read_tls_record(stream).await?;
    full_greeting.extend_from_slice(&rec2);
    if t2 == 0x14 {
        let (t3, rec3) = read_tls_record(stream).await?;
        if t3 != 0x17 {
            return Err(
                "Fake-TLS handshake failed: unexpected TLS record after ChangeCipherSpec."
                    .to_string(),
            );
        }
        full_greeting.extend_from_slice(&rec3);
    } else if t2 != 0x17 {
        return Err("Fake-TLS handshake failed: unexpected server handshake sequence.".to_string());
    }

    verify_fake_tls_greeting_hmac(secret_16, &client_random, &full_greeting, rec1_len)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hmac_sha256_matches_rfc4231_vector_1() {
        let key = [0x0bu8; 20];
        let data = b"Hi There";
        let got = hmac_sha256(&key, data);
        let expected =
            hex::decode("b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7")
                .unwrap();
        assert_eq!(got.as_slice(), expected.as_slice());
    }

    #[test]
    fn fake_tls_client_hello_contains_valid_hmac_timestamp() {
        let secret = [0x42u8; 16];
        let ts = 1_700_000_123u32;
        let (pkt, random) = build_fake_tls_client_hello(&secret, "google.com", ts).unwrap();
        assert_eq!(pkt[0], 0x16);
        assert_eq!(pkt.len(), 517);

        let mut zeroed = pkt.clone();
        zeroed[11..43].fill(0);
        let expected_mac = hmac_sha256(&secret, &zeroed);
        assert_eq!(&random[0..28], &expected_mac[0..28]);
        let recovered_ts = u32::from_le_bytes([
            random[28] ^ expected_mac[28],
            random[29] ^ expected_mac[29],
            random[30] ^ expected_mac[30],
            random[31] ^ expected_mac[31],
        ]);
        assert_eq!(recovered_ts, ts);
    }
}
