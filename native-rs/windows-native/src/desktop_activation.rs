//! A local, one-bit request to show an already-running native window.
//!
//! This is a UI rendezvous, not the profile lock or proof of application identity.
//! A process running as the same user can also request a show or hold the name.
//! IPC here never carries a command, path, window handle, PID, or profile data.
use std::{
    io,
    mem::{size_of, size_of_val},
    os::windows::{
        ffi::OsStrExt,
        io::{AsRawHandle, FromRawHandle, OwnedHandle},
    },
    path::{Component, Path, PathBuf, Prefix},
    ptr::{self, null_mut},
    slice,
};

use windows_sys::Win32::{
    Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, SetLastError},
    Security::{
        ACL_REVISION, AddAccessAllowedAce, EqualSid, GetKernelObjectSecurity, GetLengthSid,
        GetSecurityDescriptorOwner, GetTokenInformation, InitializeAcl,
        InitializeSecurityDescriptor, OWNER_SECURITY_INFORMATION, PSID, SE_DACL_PROTECTED,
        SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE,
        SetSecurityDescriptorControl, SetSecurityDescriptorDacl, SetSecurityDescriptorOwner,
        TOKEN_QUERY, TOKEN_USER, TokenUser,
    },
    Storage::FileSystem::{GetDriveTypeW, READ_CONTROL, SYNCHRONIZE},
    System::Threading::{
        CreateEventExW, EVENT_MODIFY_STATE, GetCurrentProcess, OpenProcessToken, SetEvent,
    },
};

const RIGHTS: u32 = READ_CONTROL | SYNCHRONIZE | EVENT_MODIFY_STATE;

pub(crate) enum Claim {
    Primary(Event),
    Existing,
}

pub(crate) struct Event(OwnedHandle);
impl Event {
    pub(crate) fn raw(&self) -> HANDLE {
        self.0.as_raw_handle()
    }
}

fn checked(ok: i32) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

// Do not open a UNC path or a mapped network drive to set up local UI IPC.
// Keep unusual paths working under the existing storage lock instead.
fn local_drive(path: &Path) -> bool {
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        return false;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return false;
    };
    let root = [u16::from(letter), b':' as u16, b'\\' as u16, 0];
    path.is_absolute() && matches!(unsafe { GetDriveTypeW(root.as_ptr()) }, 2 | 3 | 6)
}

fn canonical_profile(profile: &Path) -> io::Result<PathBuf> {
    if !local_drive(profile) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let path = match std::fs::symlink_metadata(profile) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => profile.canonicalize()?,
        Ok(_) => return Err(io::ErrorKind::InvalidInput.into()),
        // Do not create the directory here; the profile initializer must create
        // and seed an entirely new offline directory itself.
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            let parent = profile.parent().ok_or(io::ErrorKind::InvalidInput)?;
            parent
                .canonicalize()?
                .join(profile.file_name().ok_or(io::ErrorKind::InvalidInput)?)
        }
        Err(err) => return Err(err),
    };
    if !local_drive(&path) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    Ok(path)
}

fn name(profile: &Path, sid: &[u8]) -> io::Result<Vec<u16>> {
    let path = canonical_profile(profile)?;
    // Length-prefixed SID, then exact little-endian UTF-16. No lossy Unicode
    // conversions, case-folding of case-sensitive directories, or raw paths in
    // kernel object names. Local\\ separates interactive Windows sessions.
    let mut input = (sid.len() as u32).to_le_bytes().to_vec();
    input.extend_from_slice(sid);
    input.extend(path.as_os_str().encode_wide().flat_map(u16::to_le_bytes));
    let digest = re_teledrive_content::backup::content_sha256(input.as_slice())?;
    Ok(format!("Local\\RE-TeleDrive.Native.Show.v1.{digest}")
        .encode_utf16()
        .chain(Some(0))
        .collect())
}

// Allocate space for TOKEN_USER + its SID, or a self-relative descriptor +
// its owner SID. Kernel APIs require the output to be suitably aligned.
#[repr(align(8))]
struct SecurityBuffer([u8; 256]);

fn current_user(buffer: &mut SecurityBuffer) -> io::Result<PSID> {
    let mut token = null_mut();
    checked(unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) })?;
    // SAFETY: OpenProcessToken just returned a new, non-null owned handle.
    let token = unsafe { OwnedHandle::from_raw_handle(token) };
    let mut used = 0;
    checked(unsafe {
        GetTokenInformation(
            token.as_raw_handle(),
            TokenUser,
            buffer.0.as_mut_ptr().cast(),
            buffer.0.len() as u32,
            &mut used,
        )
    })?;
    // The SID points into the caller's aligned buffer, which stays in place
    // through descriptor construction and (if needed) owner verification.
    Ok(unsafe { (*buffer.0.as_ptr().cast::<TOKEN_USER>()).User.Sid })
}

fn check_owner(event: &Event, sid: PSID) -> io::Result<()> {
    let mut buffer = SecurityBuffer([0; 256]);
    let sd = buffer.0.as_mut_ptr().cast();
    let mut used = 0;
    checked(unsafe {
        GetKernelObjectSecurity(
            event.raw(),
            OWNER_SECURITY_INFORMATION,
            sd,
            buffer.0.len() as u32,
            &mut used,
        )
    })?;
    let mut owner = null_mut();
    let mut defaulted = 0;
    checked(unsafe { GetSecurityDescriptorOwner(sd, &mut owner, &mut defaulted) })?;
    if owner.is_null() || unsafe { EqualSid(owner, sid) } == 0 {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(())
}

/// Call BEFORE starting the profile controller and retain the primary Event
/// until its UI exits. An error means "activation unavailable": the ordinary
/// profile checks/lock remain authoritative. Autostart passes false so it
/// cannot restore a window deliberately hidden by its owner.
pub(crate) fn claim(profile: &Path, request_foreground: bool) -> io::Result<Claim> {
    let mut user = SecurityBuffer([0; 256]);
    let sid = current_user(&mut user)?;
    let sid_len = unsafe { GetLengthSid(sid) };
    if sid_len == 0 || sid_len > SECURITY_MAX_SID_SIZE {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // TokenUser supplied a valid SID inside the live 'user' buffer.
    let key = name(profile, unsafe {
        slice::from_raw_parts(sid.cast::<u8>(), sid_len as usize)
    })?;

    // Only the token's user is allowed to query ownership, wait, or signal.
    // Set the owner explicitly (an elevated token's default may be a group).
    let mut acl_words = [0u32; 32]; // ACL + one ACCESS_ALLOWED_ACE + max SID
    let acl = acl_words.as_mut_ptr().cast();
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let sd = ptr::from_mut(&mut descriptor).cast();
    checked(unsafe { InitializeAcl(acl, size_of_val(&acl_words) as u32, ACL_REVISION) })?;
    checked(unsafe { AddAccessAllowedAce(acl, ACL_REVISION, RIGHTS, sid) })?;
    checked(unsafe { InitializeSecurityDescriptor(sd, 1) })?;
    checked(unsafe { SetSecurityDescriptorOwner(sd, sid, 0) })?;
    checked(unsafe { SetSecurityDescriptorDacl(sd, 1, acl, 0) })?;
    checked(unsafe { SetSecurityDescriptorControl(sd, SE_DACL_PROTECTED, SE_DACL_PROTECTED) })?;
    let attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd,
        bInheritHandle: 0,
    };

    // One atomic create-or-open. 0 flags = initially clear, AUTO-reset (two
    // clicks may coalesce until the UI enters its next message/handle wait).
    let (raw, status) = unsafe {
        SetLastError(0);
        let raw = CreateEventExW(&attributes, key.as_ptr(), 0, RIGHTS);
        (raw, GetLastError())
    };
    if raw.is_null() {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    // SAFETY: CreateEventExW transfers a handle on BOTH success paths.
    let event = Event(unsafe { OwnedHandle::from_raw_handle(raw) });
    if status != ERROR_ALREADY_EXISTS {
        return Ok(Claim::Primary(event));
    }
    check_owner(&event, sid)?;
    if request_foreground {
        checked(unsafe { SetEvent(event.raw()) })?;
    }
    Ok(Claim::Existing)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::Threading::WaitForSingleObject,
    };

    #[test]
    fn named_activation_is_one_bit_local_and_independent_of_profile_creation() {
        let temp = tempfile::tempdir().unwrap();
        let a = temp.path().join("profile-a");
        let b = temp.path().join("profile-b");
        let Claim::Primary(primary) = claim(&a, false).unwrap() else {
            panic!("new profile has no existing window");
        };
        assert!(!a.exists(), "activation must not seed or modify a profile");
        std::fs::create_dir(&a).unwrap();
        let wait = || unsafe { WaitForSingleObject(primary.raw(), 0) };
        assert!(matches!(claim(&a, false).unwrap(), Claim::Existing));
        assert_eq!(wait(), WAIT_TIMEOUT, "autostart must not show the UI");
        let Claim::Primary(other) = claim(&b, true).unwrap() else {
            panic!("different profile rendezvous");
        };
        for _ in 0..2 {
            assert!(matches!(claim(&a, true).unwrap(), Claim::Existing));
        }
        assert_eq!(wait(), WAIT_OBJECT_0);
        assert_eq!(wait(), WAIT_TIMEOUT, "restore requests coalesce");
        assert_eq!(unsafe { WaitForSingleObject(other.raw(), 0) }, WAIT_TIMEOUT);
        drop(primary);
        assert!(matches!(claim(&a, true).unwrap(), Claim::Primary(_)));
    }
}
