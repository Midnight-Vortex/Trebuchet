#![allow(unsafe_code)]
//! String values below `HKEY_CURRENT_USER` (the `Run` key of `OsPlatformWindows`).

use super::wide;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ, RegCloseKey, RegDeleteValueW,
    RegGetValueW, RegOpenKeyExW, RegSetValueExW,
};

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: the key was opened by `open` and is closed once.
        unsafe { RegCloseKey(self.0) };
    }
}

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(code as i32)) }
}

fn open(sub_key: &str, access: u32) -> io::Result<Key> {
    let name = wide(sub_key);
    let mut key: HKEY = null_mut();
    // SAFETY: `name` is NUL-terminated UTF-16 that outlives the call, `key` is writable.
    check(unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, name.as_ptr(), 0, access, &mut key) })?;
    Ok(Key(key))
}

/// A `REG_SZ` (or expanded `REG_EXPAND_SZ`) value; `Ok(None)` when it does not exist.
pub(crate) fn get_string(sub_key: &str, value: &str) -> io::Result<Option<String>> {
    let key = open(sub_key, KEY_QUERY_VALUE)?;
    let name = wide(value);
    let mut size = 0u32;
    loop {
        let mut buffer = vec![0u16; (size as usize).div_ceil(2).max(1)];
        let mut bytes = (buffer.len() * 2) as u32;
        // SAFETY: `name` is NUL-terminated, `buffer` holds `bytes` writable bytes, `bytes` is writable.
        let code = unsafe {
            RegGetValueW(
                key.0,
                null(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        match code {
            ERROR_SUCCESS => {
                let units = (bytes as usize / 2).min(buffer.len());
                let text = &buffer[..units];
                let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
                return Ok(Some(OsString::from_wide(&text[..end]).to_string_lossy().into_owned()));
            }
            ERROR_FILE_NOT_FOUND => return Ok(None),
            ERROR_MORE_DATA if bytes > size => size = bytes,
            other => return Err(io::Error::from_raw_os_error(other as i32)),
        }
    }
}

/// Writes a `REG_SZ` value.
pub(crate) fn set_string(sub_key: &str, value: &str, data: &str) -> io::Result<()> {
    let key = open(sub_key, KEY_SET_VALUE)?;
    let name = wide(value);
    let data = wide(data);
    // SAFETY: `name` and `data` are NUL-terminated UTF-16 that outlive the call; the size includes the NUL.
    check(unsafe { RegSetValueExW(key.0, name.as_ptr(), 0, REG_SZ, data.as_ptr().cast(), (data.len() * 2) as u32) })
}

/// Deletes a value; a missing value is not an error (`throwOnMissingValue: false`).
pub(crate) fn delete(sub_key: &str, value: &str) -> io::Result<()> {
    let key = open(sub_key, KEY_SET_VALUE)?;
    let name = wide(value);
    // SAFETY: `name` is NUL-terminated UTF-16 that outlives the call.
    match unsafe { RegDeleteValueW(key.0, name.as_ptr()) } {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        other => Err(io::Error::from_raw_os_error(other as i32)),
    }
}
