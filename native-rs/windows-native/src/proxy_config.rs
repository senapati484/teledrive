// SPDX-License-Identifier: GPL-3.0-only
//! Strict, local configuration for the native client's anonymous SOCKS5 route.
//! No network operation, credential storage, or fallback occurs in this module.

use cap_primitives::fs::{FollowSymlinks, OpenOptions, open_dir_nofollow};
use cap_std::{ambient_authority, fs::Dir};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fmt,
    fs::{File, Metadata},
    io::{self, ErrorKind, Read, Write},
    net::{Ipv4Addr, Ipv6Addr},
    path::{Component, Path, PathBuf},
};

const FILE_NAME: &str = "telegram-proxy.json";
const MAX_LINK_BYTES: usize = 1_024;
const MAX_FILE_BYTES: u64 = 2_048;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ProxyRoute {
    #[default]
    Environment,
    Direct,
    Socks5(ProxyEndpoint),
}

#[derive(Clone, Eq, PartialEq)]
pub struct ProxyEndpoint {
    host: String, // Canonical IPv4/IPv6 or ASCII DNS, without IPv6 brackets.
    port: u16,
}
impl fmt::Debug for ProxyEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProxyEndpoint").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProxyError {
    InvalidEndpoint,
    UnsafeProfile,
    UnsafeFile,
    InvalidConfig,
    CannotRead,
    CannotWrite,
}
impl fmt::Display for ProxyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidEndpoint => {
                "Enter a SOCKS5 link with a valid host and explicit port, without credentials"
            }
            Self::UnsafeProfile => "The local profile directory is unavailable or unsafe",
            Self::UnsafeFile => "The proxy preference file is not an ordinary private file",
            Self::InvalidConfig => "The saved proxy preference is invalid and was not changed",
            Self::CannotRead => "Could not read the saved proxy preference",
            Self::CannotWrite => "Could not save the proxy preference",
        })
    }
}
impl std::error::Error for ProxyError {}
impl ProxyError {
    /// Read errors that require preserving the existing profile/sidecar and
    /// disabling regular editing; an unreachable, valid endpoint is not one.
    pub const fn blocks_edit(self) -> bool {
        matches!(
            self,
            Self::UnsafeProfile | Self::UnsafeFile | Self::InvalidConfig | Self::CannotRead
        )
    }
}

impl ProxyEndpoint {
    /// Recognizes only endpoint-only URLs and the two documented Telegram
    /// aliases; a URL is never opened. Telegram links may percent-encode the
    /// host and port. Userinfo, secrets, and any other query keys are rejected.
    pub fn parse(input: &str) -> Result<Self, ProxyError> {
        if input.len() > MAX_LINK_BYTES
            || !input.is_ascii()
            || input.bytes().any(|b| b.is_ascii_control())
        {
            return Err(ProxyError::InvalidEndpoint);
        }
        let input = input.trim_matches(' ');
        let (host, port) = if let Some(authority) = remove_ascii_prefix(input, "socks5://") {
            let authority = authority.strip_suffix('/').unwrap_or(authority);
            let (host, port) = split_authority(authority)?;
            (normalize_host(host)?, parse_port(port)?)
        } else {
            let (base, query) = input.split_once('?').ok_or(ProxyError::InvalidEndpoint)?;
            if !base.eq_ignore_ascii_case("tg://socks")
                && !base.eq_ignore_ascii_case("https://t.me/socks")
            {
                return Err(ProxyError::InvalidEndpoint);
            }
            let mut host = None;
            let mut port = None;
            for pair in query.split('&') {
                let (key, value) = pair.split_once('=').ok_or(ProxyError::InvalidEndpoint)?;
                match key {
                    "server" if host.is_none() => {
                        host = Some(normalize_host(&decode_query(value)?)?)
                    }
                    "port" if port.is_none() => port = Some(parse_port(&decode_query(value)?)?),
                    _ => return Err(ProxyError::InvalidEndpoint),
                }
            }
            (
                host.ok_or(ProxyError::InvalidEndpoint)?,
                port.ok_or(ProxyError::InvalidEndpoint)?,
            )
        };
        Ok(Self { host, port })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        if self.host.contains(':') {
            format!("socks5://[{}]:{}", self.host, self.port)
        } else {
            format!("socks5://{}:{}", self.host, self.port)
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
            b'+' => return Err(ProxyError::InvalidEndpoint),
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

#[derive(Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "lowercase", deny_unknown_fields)]
enum Stored {
    Environment { version: u8 },
    Direct { version: u8 },
    Socks5 { version: u8, endpoint: String },
}
impl Stored {
    fn route(self) -> Result<ProxyRoute, ProxyError> {
        match self {
            Self::Environment { version: 1 } => Ok(ProxyRoute::Environment),
            Self::Direct { version: 1 } => Ok(ProxyRoute::Direct),
            Self::Socks5 {
                version: 1,
                endpoint,
            } => {
                let parsed =
                    ProxyEndpoint::parse(&endpoint).map_err(|_| ProxyError::InvalidConfig)?;
                if parsed.url() != endpoint {
                    return Err(ProxyError::InvalidConfig);
                }
                Ok(ProxyRoute::Socks5(parsed))
            }
            _ => Err(ProxyError::InvalidConfig),
        }
    }
}
impl From<&ProxyRoute> for Stored {
    fn from(route: &ProxyRoute) -> Self {
        match route {
            ProxyRoute::Environment => Self::Environment { version: 1 },
            ProxyRoute::Direct => Self::Direct { version: 1 },
            ProxyRoute::Socks5(endpoint) => Self::Socks5 {
                version: 1,
                endpoint: endpoint.url(),
            },
        }
    }
}

impl ProxyRoute {
    /// Missing preference (including a not-yet-created final profile folder)
    /// inherits the preexisting environment policy. A filesystem, parsing, or
    /// validation failure is not a request to use another proxy or go direct.
    pub fn load(profile: &Path) -> Result<Self, ProxyError> {
        let Some(dir) = open_profile(profile, true)? else {
            return Ok(Self::Environment);
        };
        read_existing(&dir).map(|route| route.unwrap_or_default())
    }

    /// Change this one preference in an existing application-owned profile.
    /// The caller holds the application's profile lock. Corrupt/unsafe prior
    /// state is preserved for explicit recovery, not silently replaced.
    pub fn save(&self, profile: &Path) -> Result<(), ProxyError> {
        let dir = open_profile(profile, false)?.ok_or(ProxyError::UnsafeProfile)?;
        read_existing(&dir)?;
        let bytes = serde_json::to_vec(&Stored::from(self)).map_err(|_| ProxyError::CannotWrite)?;
        if bytes.len() as u64 > MAX_FILE_BYTES {
            return Err(ProxyError::CannotWrite);
        }

        // Use tempfile's randomized names, but open/create/rename/remove only
        // relative to the verified directory handle. Do not use TempPath's
        // ambient-path cleanup in this capability-relative transaction.
        let temp = tempfile::Builder::new()
            .prefix(".telegram-proxy-")
            .disable_cleanup(true)
            .make_in(profile, |p| {
                let leaf = p
                    .file_name()
                    .ok_or_else(|| io::Error::other("invalid temp name"))?;
                let mut options = OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use cap_primitives::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                dir.open_with(leaf, &options)
            })
            .map_err(|_| ProxyError::CannotWrite)?;
        let (mut file, temp_path) = temp.into_parts();
        let name = temp_path.file_name().ok_or(ProxyError::CannotWrite)?;
        let written = file.write_all(&bytes).and_then(|_| file.sync_all());
        drop(file);
        let result = written
            .map_err(|_| ProxyError::CannotWrite)
            // Revalidate the destination as late as possible before replace.
            .and_then(|_| read_existing(&dir).map(|_| ()))
            .and_then(|_| {
                dir.rename(name, &dir, FILE_NAME)
                    .map_err(|_| ProxyError::CannotWrite)
            });
        if result.is_err() {
            let _ = dir.remove_file(name);
        }
        result?;
        #[cfg(unix)]
        dir.open(".")
            .and_then(|d| d.sync_all())
            .map_err(|_| ProxyError::CannotWrite)?;
        Ok(())
    }
}

fn read_existing(dir: &Dir) -> Result<Option<ProxyRoute>, ProxyError> {
    let prior = match dir.symlink_metadata(FILE_NAME) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(ProxyError::CannotRead),
    };
    if !prior.is_file() || prior.is_symlink() {
        return Err(ProxyError::UnsafeFile);
    }
    #[cfg(windows)]
    {
        use cap_std::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if prior.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(ProxyError::UnsafeFile);
        }
    }
    let mut options = OpenOptions::new();
    options.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_primitives::fs::OpenOptionsExt;
        // A racing FIFO or character device must not block or become our tty.
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    #[cfg(windows)]
    {
        use cap_primitives::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;
        // Keep the opened sidecar stable while bounded read/validation runs.
        options.share_mode(FILE_SHARE_READ);
    }
    let file = dir
        .open_with(FILE_NAME, &options)
        .map_err(|_| ProxyError::CannotRead)?
        .into_std();
    let metadata = file.metadata().map_err(|_| ProxyError::CannotRead)?;
    safe_sidecar(&file, &metadata)?;
    if metadata.len() > MAX_FILE_BYTES {
        return Err(ProxyError::InvalidConfig);
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    (&file)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| ProxyError::CannotRead)?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(ProxyError::InvalidConfig);
    }
    safe_sidecar(&file, &file.metadata().map_err(|_| ProxyError::CannotRead)?)?;
    let wire = serde_json::from_slice::<Stored>(&data).map_err(|_| ProxyError::InvalidConfig)?;
    wire.route().map(Some)
}

fn safe_sidecar(file: &File, metadata: &Metadata) -> Result<(), ProxyError> {
    if !metadata.is_file() || reparse_or_link(metadata) || link_count(file, metadata)? != 1 {
        return Err(ProxyError::UnsafeFile);
    }
    Ok(())
}

#[cfg(unix)]
fn link_count(_file: &File, meta: &Metadata) -> Result<u64, ProxyError> {
    use std::os::unix::fs::MetadataExt;
    Ok(meta.nlink())
}

#[cfg(windows)]
fn link_count(file: &File, _meta: &Metadata) -> Result<u64, ProxyError> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut out = BY_HANDLE_FILE_INFORMATION::default();
    // A live borrowed File handle and correctly sized writable structure.
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut out) } == 0 {
        return Err(ProxyError::CannotRead);
    }
    Ok(u64::from(out.nNumberOfLinks))
}

fn reparse_or_link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

fn open_profile(path: &Path, may_be_missing: bool) -> Result<Option<Dir>, ProxyError> {
    if !path.is_absolute() || path.as_os_str().as_encoded_bytes().len() > 32_768 {
        return Err(ProxyError::UnsafeProfile);
    }
    let (root, parts) = split_volume_root(path)?;
    if parts.is_empty() || parts.len() > 128 {
        return Err(ProxyError::UnsafeProfile);
    }
    let mut parent = cap_primitives::fs::open_ambient_dir(&root, ambient_authority())
        .map(Dir::from_std_file)
        .map_err(|_| ProxyError::UnsafeProfile)?;
    let end = parts.len() - 1;
    for (index, part) in parts.into_iter().enumerate() {
        let Component::Normal(leaf) = part else {
            return Err(ProxyError::UnsafeProfile);
        };
        if !valid_path_component(leaf) {
            return Err(ProxyError::UnsafeProfile);
        }
        let meta = match parent.symlink_metadata(leaf) {
            Ok(m) => m,
            Err(e) if e.kind() == ErrorKind::NotFound && may_be_missing && index == end => {
                return Ok(None);
            }
            Err(_) => return Err(ProxyError::UnsafeProfile),
        };
        if !meta.is_dir() || meta.is_symlink() {
            return Err(ProxyError::UnsafeProfile);
        }
        #[cfg(windows)]
        {
            use cap_std::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
                return Err(ProxyError::UnsafeProfile);
            }
        }
        let raw_parent = parent.into_std_file();
        let child = open_dir_nofollow(&raw_parent, Path::new(leaf))
            .map_err(|_| ProxyError::UnsafeProfile)?;
        let actual = child.metadata().map_err(|_| ProxyError::UnsafeProfile)?;
        if !actual.is_dir() || reparse_or_link(&actual) {
            return Err(ProxyError::UnsafeProfile);
        }
        #[cfg(unix)]
        if index == end {
            use std::os::unix::fs::PermissionsExt;
            if actual.permissions().mode() & 0o077 != 0 {
                return Err(ProxyError::UnsafeProfile);
            }
        }
        parent = Dir::from_std_file(child);
    }
    Ok(Some(parent))
}

fn valid_path_component(name: &OsStr) -> bool {
    #[cfg(windows)]
    {
        name.to_str().is_some_and(|s| {
            !s.ends_with([' ', '.']) && !s.contains(':') && !s.chars().any(char::is_control)
        })
    }
    #[cfg(not(windows))]
    {
        !name.as_encoded_bytes().contains(&0)
    }
}

#[cfg(unix)]
fn split_volume_root(path: &Path) -> Result<(PathBuf, Vec<Component<'_>>), ProxyError> {
    let mut parts = path.components();
    if parts.next() != Some(Component::RootDir) {
        return Err(ProxyError::UnsafeProfile);
    }
    Ok((PathBuf::from("/"), parts.collect()))
}

#[cfg(windows)]
fn split_volume_root(path: &Path) -> Result<(PathBuf, Vec<Component<'_>>), ProxyError> {
    use std::{os::windows::ffi::OsStrExt, path::Prefix};
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let mut parts = path.components();
    let drive = match parts.next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(b) | Prefix::VerbatimDisk(b) if b.is_ascii_alphabetic() => b,
            _ => return Err(ProxyError::UnsafeProfile),
        },
        _ => return Err(ProxyError::UnsafeProfile),
    };
    if parts.next() != Some(Component::RootDir) {
        return Err(ProxyError::UnsafeProfile);
    }
    let root = PathBuf::from(format!("{}:\\", char::from(drive.to_ascii_uppercase())));
    let wide: Vec<_> = root.as_os_str().encode_wide().chain(Some(0)).collect();
    // A NUL-terminated drive-root buffer; only ordinary local drive types
    // (removable/fixed/RAM) are allowed, not mapped/UNC/network profiles.
    if !matches!(unsafe { GetDriveTypeW(wide.as_ptr()) }, 2 | 3 | 6) {
        return Err(ProxyError::UnsafeProfile);
    }
    Ok((root, parts.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn profile() -> (tempfile::TempDir, PathBuf) {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().canonicalize().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // Match the application's real profile directory creation policy.
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        }
        (temp, path)
    }

    #[test]
    fn exact_supported_forms_round_trip_without_credentials() {
        let expected = [
            (
                "socks5://192.0.2.5:1080",
                "192.0.2.5",
                1080,
                "socks5://192.0.2.5:1080",
            ),
            (
                "SOCKS5://Proxy.Example.:65535/",
                "proxy.example.",
                65535,
                "socks5://proxy.example.:65535",
            ),
            (
                "socks5://[2001:0db8:0::0001]:9050",
                "2001:db8::1",
                9050,
                "socks5://[2001:db8::1]:9050",
            ),
            (
                "tg://socks?port=00080&server=Proxy.Example",
                "proxy.example",
                80,
                "socks5://proxy.example:80",
            ),
            (
                "https://t.me/socks?server=%5B2001%3Adb8%3A%3A1%5D&port=%31",
                "2001:db8::1",
                1,
                "socks5://[2001:db8::1]:1",
            ),
            (
                "tg://socks?server=::1&port=1080",
                "::1",
                1080,
                "socks5://[::1]:1080",
            ),
            (
                "socks5://xn--bcher-kva.example:1080",
                "xn--bcher-kva.example",
                1080,
                "socks5://xn--bcher-kva.example:1080",
            ),
            (
                "socks5://localhost:1080",
                "localhost",
                1080,
                "socks5://localhost:1080",
            ),
        ];
        for (input, host, port, url) in expected {
            let endpoint = ProxyEndpoint::parse(input).unwrap();
            assert_eq!(endpoint.host(), host);
            assert_eq!(endpoint.port(), port);
            assert_eq!(endpoint.url(), url);
            assert_eq!(ProxyEndpoint::parse(url), Ok(endpoint));
        }
    }

    #[test]
    fn rejects_junk_credentials_ambiguity_and_oversize_with_static_errors() {
        for input in [
            "socks5://account:sentinel-secret@proxy.example:1080",
            "socks5://sentinel-secret%40proxy.example:1080",
            "socks5://proxy.example:1080?sentinel-secret=1",
            "socks5://proxy.example:1080#sentinel-secret",
            "socks5://proxy.example:1080/path",
            "socks5://proxy.example:1080//",
            "socks5://proxy.example:1080\\suffix",
            "socks5://proxy.example",
            "socks5://proxy.example:0",
            "socks5://proxy.example:+1080",
            "socks5://proxy.example:65536",
            "socks5://:1080",
            "socks5://-proxy.example:1080",
            "socks5://proxy..example:1080",
            "socks5://user_domain.example:1080",
            "socks5://例.example:1080",
            "socks5://2001:db8::1:1080",
            "socks5://[fe80::1%25eth0]:1080",
            "socks5://[192.0.2.1]:1080",
            "socks5://[::1]junk:1080",
            "socks5://127.1:1080",
            "socks5://0x7f000001:1080",
            "socks5://0177.0.0.1:1080",
            "socks5://192.0.2.1.:1080",
            "socks5://proxy.123:1080",
            "tg://socks?server=a&server=b&port=1080",
            "tg://socks?server=a&port=1080&port=1080",
            "tg://socks?server=a&port=1080&",
            "tg://socks?server=a&port=1080#fragment",
            "tg://socks?server=a&port=1080&user=sentinel-secret",
            "tg://socks?server=a&port=1080&pass=",
            "tg://socks?server=a&port=1080&secret=sentinel-secret",
            "tg://socks?server=sentinel-secret%40a&port=1080",
            "tg://socks?server=a%00&port=1080",
            "tg://socks?server=a%2&port=1080",
            "tg://socks?server=a%252ecom&port=1080",
            "tg://socks?server=a+example&port=1080",
            "tg://socks?server=a",
            "tg://socks?port=1080",
            "tg://socks/?server=a&port=1080",
            "tg://proxy?server=a&port=1080&secret=sentinel-secret",
            "https://t.me.evil/socks?server=a&port=1080",
            "https://t.me:443/socks?server=a&port=1080",
            "https://t.me@proxy.example/socks?server=a&port=1080",
            "http://t.me/socks?server=a&port=1080",
            "https://t.me/socks-suffix?server=a&port=1080",
            "socks5h://proxy.example:1080",
            "socks5://proxy.example:1080\n",
        ] {
            let error = ProxyEndpoint::parse(input).expect_err("malformed endpoint was accepted");
            assert_eq!(error, ProxyError::InvalidEndpoint);
            assert!(!error.to_string().contains("sentinel-secret"));
            assert!(!format!("{error:?}").contains("sentinel-secret"));
            assert!(!error.blocks_edit());
        }
        let too_long = format!("tg://socks?server={}&port=1080", "example".repeat(300));
        assert_eq!(
            ProxyEndpoint::parse(&too_long),
            Err(ProxyError::InvalidEndpoint)
        );
        let endpoint = ProxyEndpoint::parse("socks5://private-route.example:1080").unwrap();
        assert!(!format!("{endpoint:?}").contains("private-route"));
    }

    #[test]
    fn preference_round_trips_and_atomic_replacements_leave_only_one_file() {
        let (_temp, profile) = profile();
        assert_eq!(ProxyRoute::load(&profile), Ok(ProxyRoute::Environment));
        assert!(!profile.join(FILE_NAME).exists());
        for route in [
            ProxyRoute::Direct,
            ProxyRoute::Socks5(
                ProxyEndpoint::parse("tg://socks?server=a.example&port=1080").unwrap(),
            ),
            ProxyRoute::Environment,
        ] {
            route.save(&profile).unwrap();
            assert_eq!(ProxyRoute::load(&profile), Ok(route));
            assert_eq!(profile.read_dir().unwrap().count(), 1);
        }
    }

    #[test]
    fn no_profile_creation_or_default_on_an_invalid_profile_path() {
        let (_temp, profile) = profile();
        let absent = profile.join("not-yet-created");
        assert_eq!(ProxyRoute::load(&absent), Ok(ProxyRoute::Environment));
        assert_eq!(
            ProxyRoute::Direct.save(&absent),
            Err(ProxyError::UnsafeProfile)
        );
        assert!(!absent.exists());
        assert_eq!(
            ProxyRoute::load(&absent.join("nested")),
            Err(ProxyError::UnsafeProfile)
        );
        assert_eq!(
            ProxyRoute::load(Path::new("relative")),
            Err(ProxyError::UnsafeProfile)
        );
        let file = profile.join("ordinary-file");
        fs::write(&file, b"keep").unwrap();
        assert_eq!(ProxyRoute::load(&file), Err(ProxyError::UnsafeProfile));
        assert_eq!(fs::read(file).unwrap(), b"keep");
    }

    #[test]
    fn corrupt_and_over_limit_sidecars_fail_closed_and_stay_byte_identical() {
        let (_temp, profile) = profile();
        let sidecar = profile.join(FILE_NAME);
        let cases = [
            b"{malformed".as_slice(),
            br#"{"version":2,"mode":"direct"}"#,
            br#"{"version":1,"mode":"direct","endpoint":"socks5://should-not-appear:1080"}"#,
            br#"{"version":1,"mode":"socks5","endpoint":"socks5://user:sentinel-secret@proxy.example:1080"}"#,
            br#"{"version":1,"mode":"socks5","endpoint":"tg://socks?server=a&port=1080"}"#,
            br#"{"version":1,"mode":"socks5","endpoint":"socks5://a.example"}"#,
            br#"{"version":1,"mode":"socks5","endpoint":"socks5://a.example:1080","mode":"socks5"}"#,
        ];
        for bytes in cases {
            fs::write(&sidecar, bytes).unwrap();
            let error = ProxyRoute::load(&profile).unwrap_err();
            assert_eq!(error, ProxyError::InvalidConfig);
            assert!(error.blocks_edit());
            assert!(!error.to_string().contains("sentinel-secret"));
            assert_eq!(ProxyRoute::Direct.save(&profile), Err(error));
            assert_eq!(fs::read(&sidecar).unwrap(), bytes);
        }
        let large = vec![b' '; MAX_FILE_BYTES as usize + 1];
        fs::write(&sidecar, &large).unwrap();
        assert_eq!(ProxyRoute::load(&profile), Err(ProxyError::InvalidConfig));
        assert_eq!(
            ProxyRoute::Environment.save(&profile),
            Err(ProxyError::InvalidConfig)
        );
        assert_eq!(fs::read(&sidecar).unwrap(), large);
        assert_eq!(profile.read_dir().unwrap().count(), 1);
    }

    #[test]
    fn nonregular_and_hard_linked_sidecar_is_not_opened_for_write() {
        let (_temp, profile) = profile();
        let file = profile.join(FILE_NAME);
        let target = profile.join("linked-target");
        let bytes = br#"{"version":1,"mode":"direct"}"#;
        fs::write(&target, bytes).unwrap();
        fs::hard_link(&target, &file).unwrap();
        assert_eq!(ProxyRoute::load(&profile), Err(ProxyError::UnsafeFile));
        assert_eq!(
            ProxyRoute::Environment.save(&profile),
            Err(ProxyError::UnsafeFile)
        );
        assert_eq!(fs::read(&target).unwrap(), bytes);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        assert_eq!(ProxyRoute::load(&profile), Err(ProxyError::UnsafeFile));
        assert_eq!(
            ProxyRoute::Environment.save(&profile),
            Err(ProxyError::UnsafeFile)
        );
        assert!(file.is_dir());
    }

    #[cfg(unix)]
    #[test]
    fn publicly_accessible_profile_is_not_used() {
        use std::os::unix::fs::PermissionsExt;
        let (_temp, profile) = profile();
        fs::set_permissions(&profile, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(ProxyRoute::load(&profile), Err(ProxyError::UnsafeProfile));
        assert_eq!(
            ProxyRoute::Direct.save(&profile),
            Err(ProxyError::UnsafeProfile)
        );
        assert!(!profile.join(FILE_NAME).exists());
    }

    #[cfg(unix)]
    #[test]
    fn never_follows_loaded_sidecar_or_profile_links_even_when_dangling() {
        use std::os::unix::fs::symlink;
        let (_temp, profile) = profile();
        let sidecar = profile.join(FILE_NAME);
        let nowhere = profile.join("real-config");
        symlink(&nowhere, &sidecar).unwrap();
        assert_eq!(ProxyRoute::load(&profile), Err(ProxyError::UnsafeFile));
        assert_eq!(
            ProxyRoute::Direct.save(&profile),
            Err(ProxyError::UnsafeFile)
        );
        assert!(!nowhere.exists());
        let path = profile.join("linked-profile");
        symlink(&profile, &path).unwrap();
        assert_eq!(ProxyRoute::load(&path), Err(ProxyError::UnsafeProfile));
        assert_eq!(
            ProxyRoute::Direct.save(&path),
            Err(ProxyError::UnsafeProfile)
        );
        fs::remove_file(&path).unwrap();
        symlink(&nowhere, &path).unwrap();
        assert_eq!(ProxyRoute::load(&path), Err(ProxyError::UnsafeProfile));
    }
}
