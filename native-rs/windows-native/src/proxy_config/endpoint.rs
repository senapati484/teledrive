// SPDX-License-Identifier: GPL-3.0-only
//! One validation boundary for pasted links, manual entry and decrypted profiles.
use super::ProxyError::{self, InvalidEndpoint};
use base64::{Engine, engine::general_purpose as b64};
use serde::{Deserialize, Serialize};
use std::{
    fmt,
    net::{Ipv4Addr, Ipv6Addr},
};
use zeroize::Zeroizing;

/// Supported native proxy transports.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyKind {
    /// SOCKS version 5, optionally authenticated.
    Socks5,
    /// HTTP CONNECT.
    Http,
    /// HTTP CONNECT inside a verified TLS connection to the proxy.
    Https,
    /// Telegram MTProxy.
    MtProto,
}

impl ProxyKind {
    /// Protocol name for native controls.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Socks5 => "SOCKS5",
            Self::Http => "HTTP",
            Self::Https => "HTTPS",
            Self::MtProto => "MTProto",
        }
    }

    /// Default from the original proxy form.
    pub const fn default_port(self) -> u16 {
        match self {
            Self::Socks5 => 1080,
            Self::Http => 8080,
            Self::Https | Self::MtProto => 443,
        }
    }
}

/// A validated endpoint. Never format user input in diagnostics.
#[derive(Clone, Eq, PartialEq)]
pub struct ProxyEndpoint {
    host: String,
    port: u16,
    kind: ProxyKind,
    user: Zeroizing<String>,
    password: Zeroizing<String>,
    pub(crate) mt: Option<MtSecret>,
}

#[derive(Clone, Eq, PartialEq)]
pub(crate) struct MtSecret {
    pub key: Zeroizing<[u8; 16]>,
    pub padded: bool,
    pub domain: Option<String>,
}

impl MtSecret {
    fn parse(raw: &str) -> Result<Self, ProxyError> {
        if raw.len() > 540 {
            return Err(InvalidEndpoint);
        }
        let bytes = Zeroizing::new(
            if raw.len() >= 32
                && raw.len().is_multiple_of(2)
                && raw.bytes().all(|b| b.is_ascii_hexdigit())
            {
                hex::decode(raw).map_err(|_| InvalidEndpoint)?
            } else {
                [
                    b64::STANDARD,
                    b64::STANDARD_NO_PAD,
                    b64::URL_SAFE,
                    b64::URL_SAFE_NO_PAD,
                ]
                .iter()
                .find_map(|codec| codec.decode(raw).ok())
                .ok_or(InvalidEndpoint)?
            },
        );
        let (key, domain) = match bytes.as_slice() {
            key if key.len() == 16 => (key, None),
            [0xdd, key @ ..] if key.len() == 16 => (key, None),
            [0xee, rest @ ..] if rest.len() > 16 => {
                let domain = std::str::from_utf8(&rest[16..])
                    .map_err(|_| InvalidEndpoint)?
                    .trim_end_matches('\0');
                let domain = normalize_host(domain)?;
                if domain.len() > 253 || domain.parse::<std::net::IpAddr>().is_ok() {
                    return Err(InvalidEndpoint);
                }
                (&rest[..16], Some(domain))
            }
            _ => return Err(InvalidEndpoint),
        };
        Ok(Self {
            key: Zeroizing::new(key.try_into().map_err(|_| InvalidEndpoint)?),
            padded: bytes.len() != 16,
            domain,
        })
    }
}

impl fmt::Debug for ProxyEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyEndpoint")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl ProxyEndpoint {
    /// Construct an endpoint from the manual fields. MTProto uses the password field for its secret.
    ///
    /// # Errors
    /// Rejects invalid hosts, ports, credentials and incompatible protocol fields.
    pub fn manual(
        kind: ProxyKind,
        host: &str,
        port: &str,
        user: &str,
        password: &str,
    ) -> Result<Self, ProxyError> {
        let port = if port.is_empty() {
            kind.default_port()
        } else {
            parse_port(port)?
        };
        let host = normalize_host(host)?;
        let mt = match kind {
            ProxyKind::MtProto if user.is_empty() => Some(MtSecret::parse(password)?),
            ProxyKind::MtProto => return Err(InvalidEndpoint),
            ProxyKind::Socks5 | ProxyKind::Http | ProxyKind::Https => {
                if user.len() > 255
                    || password.len() > 255
                    || user.chars().chain(password.chars()).any(char::is_control)
                    || (user.is_empty() && !password.is_empty())
                    || (kind == ProxyKind::Socks5 && !user.is_empty() && password.is_empty())
                    || (kind != ProxyKind::Socks5 && user.contains(':'))
                {
                    return Err(InvalidEndpoint);
                }
                None
            }
        };
        Ok(Self {
            host,
            port,
            kind,
            user: Zeroizing::new(user.into()),
            password: Zeroizing::new(password.into()),
            mt,
        })
    }

    /// Import a proxy URI without opening it.
    ///
    /// # Errors
    /// Rejects ambiguous links, invalid encodings and unsupported parameters.
    pub fn parse(input: &str) -> Result<Self, ProxyError> {
        if input.len() > 2048 || input.chars().any(char::is_control) || input.contains('#') {
            return Err(InvalidEndpoint);
        }
        let input = input.trim_matches(' ');
        if let Some((base, query)) = input.split_once('?') {
            let base = base.to_ascii_lowercase();
            let path = [
                "tg://",
                "https://t.me/",
                "http://t.me/",
                "https://telegram.me/",
                "http://telegram.me/",
                "t.me/",
                "telegram.me/",
            ]
            .iter()
            .find_map(|p| base.strip_prefix(p))
            .ok_or(InvalidEndpoint)?;
            let kind = match path {
                "proxy" => ProxyKind::MtProto,
                "socks" => ProxyKind::Socks5,
                _ => return Err(InvalidEndpoint),
            };
            let (mut host, mut port, mut user, mut pass) = (None, None, None, None);
            for pair in query.split('&') {
                let (key, value) = pair.split_once('=').ok_or(InvalidEndpoint)?;
                let slot = match key {
                    "server" => &mut host,
                    "port" => &mut port,
                    "user" if kind == ProxyKind::Socks5 => &mut user,
                    "pass" if kind == ProxyKind::Socks5 => &mut pass,
                    "secret" if kind == ProxyKind::MtProto => &mut pass,
                    _ => return Err(InvalidEndpoint),
                };
                if slot.is_some() || value.is_empty() {
                    return Err(InvalidEndpoint);
                }
                *slot = Some(decode_query(value)?);
            }
            return Self::manual(
                kind,
                host.as_deref().ok_or(InvalidEndpoint)?,
                port.as_deref().unwrap_or_default(),
                user.as_deref().unwrap_or_default(),
                pass.as_deref().unwrap_or_default(),
            );
        }
        let (scheme, authority) = input.split_once("://").ok_or(InvalidEndpoint)?;
        let kind = match scheme.to_ascii_lowercase().as_str() {
            "socks" | "socks5" | "socks5h" => ProxyKind::Socks5,
            "http" => ProxyKind::Http,
            "https" => ProxyKind::Https,
            _ => return Err(InvalidEndpoint),
        };
        let authority = authority.strip_suffix('/').unwrap_or(authority);
        if authority.contains(['/', '\\']) {
            return Err(InvalidEndpoint);
        }
        let (user, pass, address) = if let Some((auth, host)) = authority.split_once('@') {
            let (user, pass) = auth.split_once(':').ok_or(InvalidEndpoint)?;
            if user.is_empty() {
                return Err(InvalidEndpoint);
            }
            (decode_query(user)?, decode_query(pass)?, host)
        } else {
            (String::new(), String::new(), authority)
        };
        let (host, port) = if !address.contains(':') || address.ends_with(']') {
            (address, "")
        } else {
            let (host, port) = split_authority(address)?;
            if port.is_empty() {
                return Err(InvalidEndpoint);
            }
            (host, port)
        };
        Self::manual(kind, host, port, &user, &pass)
    }

    /// Normalized host, without IPv6 brackets.
    pub fn host(&self) -> &str {
        &self.host
    }
    /// TCP port.
    pub fn port(&self) -> u16 {
        self.port
    }
    /// Protocol selected for this endpoint.
    pub fn kind(&self) -> ProxyKind {
        self.kind
    }
    /// Username for the native editor and connection handshake.
    pub fn username(&self) -> &str {
        &self.user
    }
    /// Password or secret, for the masked native field only.
    pub fn password(&self) -> &str {
        &self.password
    }
    /// Always excludes credentials; only anonymous SOCKS5 is stored as a plain URI.
    pub fn url(&self) -> String {
        let scheme = self.kind.label().to_ascii_lowercase();
        if self.host.contains(':') {
            format!("{scheme}://[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}://{}:{}", self.host, self.port)
        }
    }
}

fn remove_ascii_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let first = s.get(..prefix.len())?;
    first
        .eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

fn split_authority(s: &str) -> Result<(&str, &str), ProxyError> {
    if let Some(ip) = s.strip_prefix('[') {
        let (ip, port) = ip.split_once(']').ok_or(ProxyError::InvalidEndpoint)?;
        // Port delimiters must not be ambiguous in an IPv6 authority.
        if ip.parse::<Ipv6Addr>().is_err() {
            return Err(ProxyError::InvalidEndpoint);
        }
        Ok((
            ip,
            port.strip_prefix(':').ok_or(ProxyError::InvalidEndpoint)?,
        ))
    } else {
        let (host, port) = s.split_once(':').ok_or(ProxyError::InvalidEndpoint)?;
        if host.contains(['[', ']']) {
            return Err(ProxyError::InvalidEndpoint);
        }
        Ok((host, port))
    }
}

fn decode_query(input: &str) -> Result<String, ProxyError> {
    fn hex(c: u8) -> Result<u8, ProxyError> {
        match c {
            b'0'..=b'9' => Ok(c - b'0'),
            b'a'..=b'f' => Ok(c - b'a' + 10),
            b'A'..=b'F' => Ok(c - b'A' + 10),
            _ => Err(ProxyError::InvalidEndpoint),
        }
    }
    let mut decoded = Vec::with_capacity(input.len());
    let mut bytes = input.bytes();
    while let Some(byte) = bytes.next() {
        decoded.push(match byte {
            b'%' => {
                let hi = hex(bytes.next().ok_or(ProxyError::InvalidEndpoint)?)?;
                let lo = hex(bytes.next().ok_or(ProxyError::InvalidEndpoint)?)?;
                hi * 16 + lo
            }
            byte => byte,
        });
    }
    String::from_utf8(decoded).map_err(|_| ProxyError::InvalidEndpoint)
}

fn parse_port(input: &str) -> Result<u16, ProxyError> {
    if input.is_empty() || input.len() > 5 || !input.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ProxyError::InvalidEndpoint);
    }
    match input.parse::<u16>() {
        Ok(port) if port != 0 => Ok(port),
        _ => Err(ProxyError::InvalidEndpoint),
    }
}

fn normalize_host(input: &str) -> Result<String, ProxyError> {
    if input.starts_with('[') || input.ends_with(']') {
        return input
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<Ipv6Addr>().ok())
            .map(|ip| ip.to_string())
            .ok_or(ProxyError::InvalidEndpoint);
    }
    if let Ok(ip) = input.parse::<Ipv4Addr>() {
        return Ok(ip.to_string());
    }
    if let Ok(ip) = input.parse::<Ipv6Addr>() {
        return Ok(ip.to_string());
    }

    let wire = input.strip_suffix('.').unwrap_or(input);
    if wire.is_empty() || wire.len() > 253 {
        return Err(ProxyError::InvalidEndpoint);
    }
    let is_numeric_alias = |label: &str| {
        label.bytes().all(|b| b.is_ascii_digit())
            || remove_ascii_prefix(label, "0x")
                .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    // Don't allow alternate textual spellings of IPv4 to fall through to a
    // resolver as if they were DNS names (127.1, 0177..., 0x7f000001).
    if wire.split('.').all(is_numeric_alias)
        || wire
            .rsplit('.')
            .next()
            .is_some_and(|label| label.bytes().all(|b| b.is_ascii_digit()))
    {
        return Err(ProxyError::InvalidEndpoint);
    }
    for label in wire.split('.') {
        if label.is_empty()
            || label.len() > 63
            || label.starts_with('-')
            || label.ends_with('-')
            || !label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(ProxyError::InvalidEndpoint);
        }
    }
    // Preserve the trailing dot: an absolute DNS name must not pick up a local
    // search suffix. International DNS names may use their ASCII A-labels.
    Ok(input.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn authenticated_links_match_manual_entry_and_are_redacted() {
        for link in [
            "socks5h://some%40one:private%3Apass@Host",
            "tg://socks?server=host&user=some%40one&pass=private%3Apass",
        ] {
            let endpoint = ProxyEndpoint::parse(link).unwrap();
            assert_eq!(
                endpoint,
                ProxyEndpoint::manual(
                    ProxyKind::Socks5,
                    "host",
                    "1080",
                    "some@one",
                    "private:pass"
                )
                .unwrap()
            );
            assert_eq!(endpoint.url(), "socks5://host:1080");
            assert!(!format!("{endpoint:?}").contains("private"));
        }
        assert_eq!(
            ProxyEndpoint::parse("https://me:pw@[::1]").unwrap().url(),
            "https://[::1]:443"
        );
        assert_eq!(
            ProxyEndpoint::parse("http://example.com").unwrap().port(),
            8080
        );
        for bad in [
            "http://a%3Ab:p@host",
            "http://u:%0d%0a@host",
            "tg://socks?server=h&user=a&user=b&pass=p",
            "tg://proxy?server=h&secret=AA",
            "socks://a:b@c@host",
        ] {
            assert!(ProxyEndpoint::parse(bad).is_err());
        }
    }
    #[test]
    fn standard_padded_and_tls_keys_accept_hex_and_base64() {
        for prefix in ["", "dd", "ee"] {
            let domain = if prefix == "ee" {
                "6578616d706c652e6f7267"
            } else {
                ""
            };
            let raw = format!("{prefix}00112233445566778899aabbccddeeff{domain}");
            let bytes = hex::decode(&raw).unwrap();
            for key in [
                raw,
                b64::URL_SAFE_NO_PAD.encode(&bytes),
                b64::STANDARD.encode(&bytes),
            ] {
                let ep =
                    ProxyEndpoint::parse(&format!("https://t.me/proxy?server=host&secret={key}"))
                        .unwrap();
                assert_eq!(ep.port(), 443);
                let mt = ep.mt.unwrap();
                assert_eq!(mt.key[15], 255);
                assert_eq!(mt.padded, !prefix.is_empty());
                assert_eq!(
                    mt.domain.as_deref(),
                    (prefix == "ee").then_some("example.org")
                );
            }
        }
    }
}
