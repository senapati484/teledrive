use grammers_session::types::DcOption;
use grammers_session::SessionData;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddrV4, SocketAddrV6};

/// Decoded GramJS / Telethon v1 `StringSession` payload (read-only import; never
/// mutates the saved GramJS session string so rollback remains lossless).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSession {
    pub dc_id: i32,
    pub server_address: String,
    pub port: u16,
    pub auth_key: [u8; 256],
}

/// Canonical Telegram production DC IPv4 endpoints (mirrors `src/lib/telegram/proxy.ts`).
pub fn canonical_dc_ipv4(dc_id: i32) -> Option<SocketAddrV4> {
    match dc_id {
        1 => Some(SocketAddrV4::new(Ipv4Addr::new(149, 154, 175, 53), 443)),
        2 => Some(SocketAddrV4::new(Ipv4Addr::new(149, 154, 167, 51), 443)),
        3 => Some(SocketAddrV4::new(Ipv4Addr::new(149, 154, 175, 100), 443)),
        4 => Some(SocketAddrV4::new(Ipv4Addr::new(149, 154, 167, 91), 443)),
        5 => Some(SocketAddrV4::new(Ipv4Addr::new(91, 108, 56, 130), 443)),
        _ => None,
    }
}

/// Maps GramJS WebSocket hostnames (`zws4.web.telegram.org`, `venus-1.web.telegram.org`, ...)
/// back to their numeric Telegram DC ID.
pub fn web_host_to_dc(host: &str) -> Option<i32> {
    let lower = host.trim().to_ascii_lowercase();
    let rest = lower.strip_suffix(".web.telegram.org")?;
    let prefix = rest.split('.').next()?.trim_end_matches("-1");
    match prefix {
        "zws1" | "pluto" => Some(1),
        "zws2" | "venus" => Some(2),
        "zws3" | "aurora" => Some(3),
        "zws4" | "vesta" => Some(4),
        "zws5" | "flora" => Some(5),
        _ => None,
    }
}

/// Parses a GramJS or Telethon v1 `StringSession`.
///
/// Mirrors `node_modules/telegram/sessions/StringSession.js`:
/// - Leading version byte must be `'1'`.
/// - Telethon IPv4 (`b64.len() == 352`): `dc[1] + ipv4[4] + port[2] + key[256]`.
/// - Telethon IPv6 (`i16be(bytes[1..3]) > 100`): `dc[1] + ipv6[16] + port[2] + key[256]`.
/// - GramJS string (`0 < i16be(bytes[1..3]) <= 100`): `dc[1] + len[2] + utf8_addr[len] + port[2] + key[256]`.
pub fn decode_gramjs_string_session(raw: &str) -> Result<ImportedSession, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Session string is empty.".to_string());
    }
    let payload = trimmed
        .strip_prefix('1')
        .ok_or_else(|| "Unsupported StringSession version (expected '1').".to_string())?;
    let bytes = crate::decode_base64(payload)?;
    if bytes.len() < 1 + 2 + 2 + 256 {
        return Err("StringSession payload is too short.".to_string());
    }

    let dc_id = bytes[0] as i32;
    if !(1..=5).contains(&dc_id) {
        return Err(format!("Invalid Telegram DC id in StringSession: {dc_id}"));
    }

    let (server_address, mut offset) = if payload.len() == 352 {
        // Telethon raw IPv4 format: dc(1) + ipv4(4) + port(2) + key(256) = 263 bytes.
        if bytes.len() != 263 {
            return Err(format!(
                "Invalid Telethon IPv4 StringSession byte length: {}",
                bytes.len()
            ));
        }
        let ip = Ipv4Addr::new(bytes[1], bytes[2], bytes[3], bytes[4]);
        (ip.to_string(), 5usize)
    } else {
        let addr_len = i16::from_be_bytes([bytes[1], bytes[2]]);
        if addr_len > 100 {
            // Raw 16-byte IPv6 format (rewinds the 2-byte length peek).
            if bytes.len() < 1 + 16 + 2 + 256 {
                return Err("Invalid raw IPv6 StringSession byte length.".to_string());
            }
            let octets: [u8; 16] = bytes[1..17]
                .try_into()
                .map_err(|_| "Failed to slice IPv6 octets.".to_string())?;
            (Ipv6Addr::from(octets).to_string(), 17usize)
        } else if addr_len > 0 {
            let len = addr_len as usize;
            let end = 3usize
                .checked_add(len)
                .ok_or_else(|| "StringSession address length overflow.".to_string())?;
            if bytes.len() < end + 2 + 256 {
                return Err("StringSession truncated inside server address.".to_string());
            }
            let addr = std::str::from_utf8(&bytes[3..end])
                .map_err(|_| "StringSession server address is not valid UTF-8.".to_string())?
                .trim()
                .to_string();
            if addr.is_empty() {
                return Err("StringSession server address is empty.".to_string());
            }
            (addr, end)
        } else {
            return Err("Invalid server address length in StringSession.".to_string());
        }
    };

    if bytes.len() < offset + 2 {
        return Err("StringSession truncated before port.".to_string());
    }
    let port = u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
    offset += 2;
    if port == 0 {
        return Err("StringSession contains invalid port 0.".to_string());
    }

    let key_slice = &bytes[offset..];
    if key_slice.len() != 256 {
        return Err(format!(
            "StringSession auth key must be 256 bytes (got {}).",
            key_slice.len()
        ));
    }
    let mut auth_key = [0u8; 256];
    auth_key.copy_from_slice(key_slice);

    Ok(ImportedSession {
        dc_id,
        server_address,
        port,
        auth_key,
    })
}

pub(crate) fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Encodes `(dc_id, server_address, port, auth_key)` into a GramJS v1 `StringSession`
/// string so logins completed natively stay 100% compatible with GramJS and vault storage.
pub fn encode_gramjs_string_session(
    dc_id: i32,
    server_address: &str,
    port: u16,
    auth_key: &[u8; 256],
) -> Result<String, String> {
    if !(1..=5).contains(&dc_id) {
        return Err(format!("Invalid Telegram DC id: {dc_id}"));
    }
    let addr = server_address.trim();
    if addr.is_empty() || addr.len() > 100 {
        return Err("Invalid server address length for StringSession.".to_string());
    }
    if port == 0 {
        return Err("Invalid port 0 for StringSession.".to_string());
    }
    let mut buf = Vec::with_capacity(1 + 2 + addr.len() + 2 + 256);
    buf.push(dc_id as u8);
    buf.extend_from_slice(&(addr.len() as i16).to_be_bytes());
    buf.extend_from_slice(addr.as_bytes());
    buf.extend_from_slice(&port.to_be_bytes());
    buf.extend_from_slice(auth_key);
    Ok(format!("1{}", encode_base64(&buf)))
}

/// Converts an imported GramJS/Telethon session into a seeded `grammers_session::SessionData`
/// without losing canonical DC endpoints or re-authenticating.
pub fn to_session_data(imported: &ImportedSession) -> SessionData {
    let mut data = SessionData::default();
    let mapped_dc = web_host_to_dc(&imported.server_address).unwrap_or(imported.dc_id);
    data.home_dc = mapped_dc;

    let mut dc_opt = data.dc_options.get(&mapped_dc).cloned().unwrap_or_else(|| {
        let ipv4 = canonical_dc_ipv4(mapped_dc)
            .unwrap_or_else(|| SocketAddrV4::new(Ipv4Addr::new(149, 154, 167, 91), 443));
        DcOption {
            id: mapped_dc,
            ipv4,
            ipv6: SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 443, 0, 0),
            auth_key: None,
        }
    });

    if web_host_to_dc(&imported.server_address).is_some() {
        if let Some(canon) = canonical_dc_ipv4(mapped_dc) {
            dc_opt.ipv4 = canon;
        }
    } else if let Ok(ip) = imported.server_address.parse::<IpAddr>() {
        match ip {
            IpAddr::V4(v4) if v4.is_loopback() => {
                if let Some(canon) = canonical_dc_ipv4(mapped_dc) {
                    dc_opt.ipv4 = canon;
                }
            }
            IpAddr::V4(v4) => dc_opt.ipv4 = SocketAddrV4::new(v4, imported.port),
            IpAddr::V6(v6) => dc_opt.ipv6 = SocketAddrV6::new(v6, imported.port, 0, 0),
        }
    } else if let Some(canon) = canonical_dc_ipv4(mapped_dc) {
        dc_opt.ipv4 = canon;
    }

    dc_opt.auth_key = Some(imported.auth_key);
    data.dc_options.insert(mapped_dc, dc_opt);
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real vectors produced directly by `node_modules/telegram/sessions/StringSession.js`
    // with sequential auth key bytes `[0u8..=255]`.
    const GRAMJS_V4: &str = "1BAAOMTQ5LjE1NC4xNjcuOTEBuwABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj9AQUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVpbXF1eX2BhYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5ent8fX5/gIGCg4SFhoeIiYqLjI2Oj5CRkpOUlZaXmJmam5ydnp+goaKjpKWmp6ipqqusra6vsLGys7S1tre4ubq7vL2+v8DBwsPExcbHyMnKy8zNzs/Q0dLT1NXW19jZ2tvc3d7f4OHi4+Tl5ufo6err7O3u7/Dx8vP09fb3+Pn6+/z9/v8=";
    const GRAMJS_V6: &str = "1AgAVMjAwMTpiMjg6ZjIzZDpmMDAxOjphAbsAAQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyAhIiMkJSYnKCkqKywtLi8wMTIzNDU2Nzg5Ojs8PT4/QEFCQ0RFRkdISUpLTE1OT1BRUlNUVVZXWFlaW1xdXl9gYWJjZGVmZ2hpamtsbW5vcHFyc3R1dnd4eXp7fH1+f4CBgoOEhYaHiImKi4yNjo+QkZKTlJWWl5iZmpucnZ6foKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr/AwcLDxMXGx8jJysvMzc7P0NHS09TV1tfY2drb3N3e3+Dh4uPk5ebn6Onq6+zt7u/w8fLz9PX29/j5+vv8/f7/";
    const TELETHON_V4: &str = "1BJWap1sBuwABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4fICEiIyQlJicoKSorLC0uLzAxMjM0NTY3ODk6Ozw9Pj9AQUJDREVGR0hJSktMTU5PUFFSU1RVVldYWVpbXF1eX2BhYmNkZWZnaGlqa2xtbm9wcXJzdHV2d3h5ent8fX5/gIGCg4SFhoeIiYqLjI2Oj5CRkpOUlZaXmJmam5ydnp+goaKjpKWmp6ipqqusra6vsLGys7S1tre4ubq7vL2+v8DBwsPExcbHyMnKy8zNzs/Q0dLT1NXW19jZ2tvc3d7f4OHi4+Tl5ufo6err7O3u7/Dx8vP09fb3+Pn6+/z9/v8=";

    fn expected_key() -> [u8; 256] {
        let mut key = [0u8; 256];
        for (i, slot) in key.iter_mut().enumerate() {
            *slot = i as u8;
        }
        key
    }

    #[test]
    fn decodes_gramjs_ipv4_vector_and_seeds_session_data() {
        let imported = decode_gramjs_string_session(GRAMJS_V4).expect("decode gramjs v4");
        assert_eq!(imported.dc_id, 4);
        assert_eq!(imported.server_address, "149.154.167.91");
        assert_eq!(imported.port, 443);
        assert_eq!(imported.auth_key, expected_key());

        let data = to_session_data(&imported);
        assert_eq!(data.home_dc, 4);
        assert_eq!(data.dc_options.len(), 5);
        let dc4 = data.dc_options.get(&4).unwrap();
        assert_eq!(dc4.ipv4, SocketAddrV4::new(Ipv4Addr::new(149, 154, 167, 91), 443));
        assert_eq!(dc4.auth_key, Some(expected_key()));
    }

    #[test]
    fn decodes_gramjs_ipv6_vector() {
        let imported = decode_gramjs_string_session(GRAMJS_V6).expect("decode gramjs v6");
        assert_eq!(imported.dc_id, 2);
        assert_eq!(imported.server_address, "2001:b28:f23d:f001::a");
        assert_eq!(imported.port, 443);
        assert_eq!(imported.auth_key, expected_key());

        let data = to_session_data(&imported);
        assert_eq!(data.home_dc, 2);
        let dc2 = data.dc_options.get(&2).unwrap();
        assert_eq!(
            dc2.ipv6,
            SocketAddrV6::new("2001:b28:f23d:f001::a".parse().unwrap(), 443, 0, 0)
        );
        assert_eq!(dc2.auth_key, Some(expected_key()));
    }

    #[test]
    fn decodes_telethon_raw_ipv4_vector() {
        let imported = decode_gramjs_string_session(TELETHON_V4).expect("decode telethon v4");
        assert_eq!(imported.dc_id, 4);
        assert_eq!(imported.server_address, "149.154.167.91");
        assert_eq!(imported.port, 443);
        assert_eq!(imported.auth_key, expected_key());
    }

    #[test]
    fn encodes_gramjs_string_session_byte_identically() {
        let v4 = encode_gramjs_string_session(4, "149.154.167.91", 443, &expected_key()).unwrap();
        assert_eq!(v4, GRAMJS_V4);
        let v6 =
            encode_gramjs_string_session(2, "2001:b28:f23d:f001::a", 443, &expected_key()).unwrap();
        assert_eq!(v6, GRAMJS_V6);
        assert!(encode_gramjs_string_session(0, "1.2.3.4", 443, &expected_key()).is_err());
        assert!(encode_gramjs_string_session(4, "", 443, &expected_key()).is_err());
    }

    #[test]
    fn normalizes_web_host_sessions_to_canonical_dc_ipv4() {
        let host = b"vesta-1.web.telegram.org";
        let mut raw = Vec::with_capacity(1 + 2 + host.len() + 2 + 256);
        raw.push(4);
        raw.extend_from_slice(&(host.len() as i16).to_be_bytes());
        raw.extend_from_slice(host);
        raw.extend_from_slice(&443u16.to_be_bytes());
        raw.extend_from_slice(&expected_key());

        let encoded = format!("1{}", encode_base64(&raw));
        let imported = decode_gramjs_string_session(&encoded).expect("decode web host session");
        assert_eq!(imported.server_address, "vesta-1.web.telegram.org");

        let data = to_session_data(&imported);
        assert_eq!(data.home_dc, 4);
        assert_eq!(
            data.dc_options.get(&4).unwrap().ipv4,
            canonical_dc_ipv4(4).unwrap()
        );
    }

    #[test]
    fn heals_loopback_proxy_sessions_to_canonical_dc_ipv4() {
        let host = b"127.0.0.1";
        let mut raw = Vec::with_capacity(1 + 2 + host.len() + 2 + 256);
        raw.push(2);
        raw.extend_from_slice(&(host.len() as i16).to_be_bytes());
        raw.extend_from_slice(host);
        raw.extend_from_slice(&51234u16.to_be_bytes());
        raw.extend_from_slice(&expected_key());

        let encoded = format!("1{}", encode_base64(&raw));
        let imported = decode_gramjs_string_session(&encoded).expect("decode loopback session");
        assert_eq!(imported.server_address, "127.0.0.1");
        assert_eq!(imported.port, 51234);

        let data = to_session_data(&imported);
        assert_eq!(data.home_dc, 2);
        let dc2 = data.dc_options.get(&2).unwrap();
        assert!(!dc2.ipv4.ip().is_loopback());
        assert_eq!(dc2.ipv4, canonical_dc_ipv4(2).unwrap());
        assert_eq!(dc2.auth_key, Some(expected_key()));
    }

    #[test]
    fn rejects_invalid_versions_dc_ids_and_key_lengths() {
        assert!(decode_gramjs_string_session("").is_err());
        assert!(decode_gramjs_string_session("2AAAA").is_err());
        assert!(decode_gramjs_string_session("1AAAA").is_err());

        let mut bad_dc = vec![9u8, 0, 7];
        bad_dc.extend_from_slice(b"1.2.3.4");
        bad_dc.extend_from_slice(&443u16.to_be_bytes());
        bad_dc.extend_from_slice(&expected_key());
        assert!(decode_gramjs_string_session(&format!("1{}", encode_base64(&bad_dc))).is_err());

        let mut short_key = vec![4u8, 0, 7];
        short_key.extend_from_slice(b"1.2.3.4");
        short_key.extend_from_slice(&443u16.to_be_bytes());
        short_key.extend_from_slice(&[0u8; 255]);
        assert!(decode_gramjs_string_session(&format!("1{}", encode_base64(&short_key))).is_err());
    }
}
