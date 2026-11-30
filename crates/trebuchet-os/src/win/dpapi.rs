#![allow(unsafe_code)]
//! `ProtectedData.Protect`/`Unprotect` with `DataProtectionScope.CurrentUser`: `CryptProtectData` and
//! `CryptUnprotectData` with `CRYPTPROTECT_UI_FORBIDDEN`, no description, the given entropy.

use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

/// Protects (`protect = true`) or unprotects `data` for the current user.
pub(crate) fn crypt(data: &[u8], entropy: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    // The API cannot take an empty buffer with a null pointer: .NET passes the address of a dummy byte.
    let dummy = 0u8;
    let input = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: if data.is_empty() { (&dummy as *const u8).cast_mut() } else { data.as_ptr().cast_mut() },
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: entropy.len() as u32,
        pbData: if entropy.is_empty() { null_mut() } else { entropy.as_ptr().cast_mut() },
    };
    let mut output = CRYPT_INTEGER_BLOB { cbData: 0, pbData: null_mut() };
    // SAFETY: the input blobs point at buffers that outlive the call and are only read; `output` is writable and
    // receives a LocalAlloc buffer that is freed below.
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, null(), &entropy_blob, null(), null(), CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                &entropy_blob,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let result = if output.pbData.is_null() || output.cbData == 0 {
        Vec::new()
    } else {
        // SAFETY: on success `output` describes `cbData` readable bytes owned by the system until freed.
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec()
    };
    if !output.pbData.is_null() {
        // SAFETY: the buffer was allocated by the API with LocalAlloc and is not used after this.
        unsafe { LocalFree(output.pbData.cast()) };
    }
    Ok(result)
}
