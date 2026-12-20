//! Local application API settings via the signed-in Windows user's Credential
//! Manager. No Telegram sign-in code, phone or password goes into this entry.
use re_teledrive::native_session::{NativeConnectIssue, TelegramApplication};
use std::path::Path;

#[cfg(windows)]
fn target(profile: &Path) -> Result<Vec<u16>, NativeConnectIssue> {
    use std::os::windows::ffi::OsStrExt;
    let path = profile
        .canonicalize()
        .map_err(|_| NativeConnectIssue::ConfigurationUnavailable)?;
    let name_bytes: Vec<u8> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    let scope = re_teledrive_content::backup::content_sha256(name_bytes.as_slice())
        .map_err(|_| NativeConnectIssue::ConfigurationUnavailable)?;
    Ok(
        format!("RE-TeleDrive.Native.TelegramApplication.v1.{scope}")
            .encode_utf16()
            .chain(Some(0))
            .collect(),
    )
}

pub(crate) fn load(profile: &Path) -> Result<TelegramApplication, NativeConnectIssue> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            Foundation::{ERROR_NOT_FOUND, GetLastError},
            Security::Credentials::{CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW},
        };
        struct Owned(*mut CREDENTIALW);
        impl Drop for Owned {
            fn drop(&mut self) {
                // SAFETY: non-null CredReadW allocation, free exactly once.
                unsafe {
                    CredFree(self.0.cast());
                }
            }
        }
        let key = target(profile)?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: terminated key; output pointer valid through the call.
        let success = unsafe { CredReadW(key.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) };
        if success != 0 && !raw.is_null() {
            let owner = Owned(raw);
            // SAFETY: the owner keeps the Windows credential alive.
            let record = unsafe { &*owner.0 };
            let n = record.CredentialBlobSize as usize;
            if !(1..=64).contains(&n) || record.CredentialBlob.is_null() {
                return Err(NativeConnectIssue::InvalidConfiguration);
            }
            let data = unsafe { std::slice::from_raw_parts(record.CredentialBlob, n) };
            let text =
                std::str::from_utf8(data).map_err(|_| NativeConnectIssue::InvalidConfiguration)?;
            return TelegramApplication::parse(text);
        }
        if success == 0 && unsafe { GetLastError() } != ERROR_NOT_FOUND {
            return Err(NativeConnectIssue::ConfigurationUnavailable);
        }
    }
    let _ = profile;
    TelegramApplication::from_environment()
}

pub(crate) fn save(
    profile: &Path,
    settings: &TelegramApplication,
) -> Result<(), NativeConnectIssue> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };
        let mut key = target(profile)?;
        let mut blob = settings
            .for_credential_store()
            .ok_or(NativeConnectIssue::InvalidConfiguration)?
            .into_bytes();
        let mut user = "Telegram application"
            .encode_utf16()
            .chain(Some(0))
            .collect::<Vec<_>>();
        let value = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: key.as_mut_ptr(),
            UserName: user.as_mut_ptr(),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            // Per Windows user, persistent on this computer, not roaming.
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // SAFETY: owned key/blob remain alive; CredWrite copies the value.
        let ok = unsafe { CredWriteW(&value, 0) } != 0;
        return if ok {
            Ok(())
        } else {
            Err(NativeConnectIssue::ConfigurationUnavailable)
        };
    }
    #[cfg(not(windows))]
    {
        let _ = (profile, settings);
        Err(NativeConnectIssue::ConfigurationUnavailable)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};

    #[test]
    fn isolated_windows_credential_round_trip_uses_a_fresh_target_without_network() {
        // Never touch an ordinary account or Credential Manager entry on a
        // developer PC. The hosted fixture uses a disposable GUID profile.
        if std::env::var_os("RE_TELEDRIVE_CI_CREDENTIAL_BOUNDARY").as_deref()
            != Some(std::ffi::OsStr::new("1"))
        {
            return;
        }
        let temporary = tempfile::tempdir().expect("isolated credential profile");
        let scoped = target(temporary.path()).expect("valid credential target");
        // Clean up only our exact test credential, including during unwinding.
        struct Revoke(Vec<u16>);
        impl Drop for Revoke {
            fn drop(&mut self) {
                unsafe {
                    CredDeleteW(self.0.as_ptr(), CRED_TYPE_GENERIC, 0);
                }
            }
        }
        let revoke = Revoke(scoped);
        let example = TelegramApplication::parse("123:00000000000000000000000000000000")
            .expect("synthetic pair");
        save(temporary.path(), &example).expect("write disposable host credential");
        let retrieved = load(temporary.path()).expect("read disposable host credential");
        assert!(retrieved.for_credential_store() == example.for_credential_store());
        assert!(unsafe { CredDeleteW(revoke.0.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0);
    }
}
