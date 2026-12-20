// SPDX-License-Identifier: GPL-3.0-only
//! User-scoped Windows DPAPI. Bind the address and protocol to the credentials.
use super::{ProxyEndpoint, ProxyError, ProxyKind};
use base64::{Engine, engine::general_purpose::STANDARD};
use zeroize::Zeroizing;

pub(super) fn seal(ep: &ProxyEndpoint) -> Result<String, ProxyError> {
    let bytes = Zeroizing::new(
        serde_json::to_vec(&(
            ep.kind(),
            ep.host(),
            ep.port(),
            ep.username(),
            ep.password(),
        ))
        .map_err(|_| ProxyError::CannotWrite)?,
    );
    Ok(STANDARD.encode(crypt(&bytes, true).ok_or(ProxyError::CannotWrite)?))
}

pub(super) fn open(data: &str) -> Result<ProxyEndpoint, ProxyError> {
    let bytes = STANDARD
        .decode(data)
        .map_err(|_| ProxyError::InvalidConfig)?;
    let plain = crypt(&bytes, false).ok_or(ProxyError::InvalidConfig)?;
    let (kind, host, port, user, password): (ProxyKind, String, u16, String, String) =
        serde_json::from_slice(&plain).map_err(|_| ProxyError::InvalidConfig)?;
    ProxyEndpoint::manual(
        kind,
        &host,
        &port.to_string(),
        &Zeroizing::new(user),
        &Zeroizing::new(password),
    )
    .map_err(|_| ProxyError::InvalidConfig)
}

#[cfg(not(windows))]
fn crypt(_: &[u8], _: bool) -> Option<Zeroizing<Vec<u8>>> {
    None
}

#[cfg(windows)]
fn crypt(data: &[u8], protect: bool) -> Option<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::Zeroize;

    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len().try_into().ok()?,
        pbData: data.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input borrows the checked byte slice for this synchronous call.
    // DPAPI reads it and initializes the output blob on success.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 || output.pbData.is_null() {
        return None;
    }
    // SAFETY: DPAPI returned exclusive ownership of cbData bytes on our x64 target.
    let bytes = unsafe { std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize) };
    let copy = Zeroizing::new(bytes.to_vec());
    bytes.zeroize();
    // SAFETY: release the LocalAlloc buffer exactly once after its last use.
    unsafe { LocalFree(output.pbData.cast()) };
    Some(copy)
}
