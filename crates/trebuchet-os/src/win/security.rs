#![allow(unsafe_code)]
//! Elevation check (`WindowsPrincipal.IsInRole(Administrator)`) and the "Everyone: full control" ACL of the legacy
//! upgrade (`TrebuchetOsWindows.SetEveryoneAccess`).

use super::wide;
use std::io;
use std::path::Path;
use std::ptr::null_mut;
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE, SE_FILE_OBJECT, SetEntriesInAclW,
    SetNamedSecurityInfoW, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP, TRUSTEE_W,
};
use windows_sys::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, CheckTokenMembership, CreateWellKnownSid, DACL_SECURITY_INFORMATION,
    NO_INHERITANCE, NO_PROPAGATE_INHERIT_ACE, OBJECT_INHERIT_ACE, PSECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE,
    WELL_KNOWN_SID_TYPE, WinBuiltinAdministratorsSid, WinWorldSid,
};

/// `FileSystemRights.FullControl`.
const FULL_CONTROL: u32 = 0x001F_01FF;

/// A well-known SID in a 4-byte aligned buffer.
struct Sid([u32; SECURITY_MAX_SID_SIZE as usize / 4]);

impl Sid {
    fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<Self> {
        let mut sid = Sid([0; SECURITY_MAX_SID_SIZE as usize / 4]);
        let mut size = SECURITY_MAX_SID_SIZE;
        // SAFETY: the buffer holds `size` writable bytes; no domain SID is needed for these well-known SIDs.
        if unsafe { CreateWellKnownSid(kind, null_mut(), sid.0.as_mut_ptr().cast(), &mut size) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(sid)
    }

    fn as_psid(&mut self) -> *mut core::ffi::c_void {
        self.0.as_mut_ptr().cast()
    }
}

/// The token of this process is a member of the Administrators group, which with UAC means: elevated.
pub(crate) fn is_elevated() -> bool {
    let Ok(mut admins) = Sid::well_known(WinBuiltinAdministratorsSid) else {
        return false;
    };
    let mut member = 0;
    // SAFETY: a null token means the token of the calling thread/process; the SID buffer is valid, `member` writable.
    let ok = unsafe { CheckTokenMembership(null_mut(), admins.as_psid(), &mut member) };
    ok != 0 && member != 0
}

/// Adds an "Everyone: full control" allow entry to the DACL of `path`. Folders get it with object and container
/// inheritance that does not propagate further (`NoPropagateInherit`), files without inheritance.
pub(crate) fn grant_everyone_full_control(path: &Path, is_directory: bool) -> io::Result<()> {
    let mut everyone = Sid::well_known(WinWorldSid)?;
    let name = wide(path);
    let mut old_dacl: *mut ACL = null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
    // SAFETY: `name` is NUL-terminated UTF-16; the out pointers are writable; the descriptor is freed below.
    let code = unsafe {
        GetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut old_dacl,
            null_mut(),
            &mut descriptor,
        )
    };
    if code != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(code as i32));
    }
    let access = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FULL_CONTROL,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: if is_directory {
            OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE | NO_PROPAGATE_INHERIT_ACE
        } else {
            NO_INHERITANCE
        },
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: everyone.as_psid().cast(),
        },
    };
    let mut new_dacl: *mut ACL = null_mut();
    // SAFETY: `access` and `old_dacl` (owned by `descriptor`) are valid; `new_dacl` receives a LocalAlloc buffer.
    let code = unsafe { SetEntriesInAclW(1, &access, old_dacl, &mut new_dacl) };
    let result = if code != ERROR_SUCCESS {
        Err(io::Error::from_raw_os_error(code as i32))
    } else {
        // SAFETY: `name` is NUL-terminated, `new_dacl` is the ACL built above.
        let code = unsafe {
            SetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                new_dacl,
                null_mut(),
            )
        };
        if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
    };
    // SAFETY: both buffers were allocated by the API with LocalAlloc (or are null) and are not used afterwards.
    unsafe {
        if !new_dacl.is_null() {
            LocalFree(new_dacl.cast());
        }
        if !descriptor.is_null() {
            LocalFree(descriptor);
        }
    }
    result
}
