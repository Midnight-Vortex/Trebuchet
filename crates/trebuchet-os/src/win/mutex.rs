#![allow(unsafe_code)]
//! Named mutexes (`new Mutex(…, name, out createdNew)`): only their existence counts, nobody waits for them.

use super::wide;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::null;
use windows_sys::Win32::Foundation::ERROR_ALREADY_EXISTS;
use windows_sys::Win32::System::Threading::CreateMutexW;

/// Creates the mutex; `Ok(None)` when it already existed (another holder). An existing mutex that this process may
/// not open (another user, another elevation) is `ERROR_ACCESS_DENIED`.
pub(crate) fn create(name: &str) -> io::Result<Option<OwnedHandle>> {
    let name = wide(name);
    // SAFETY: `name` is NUL-terminated UTF-16 that outlives the call; default security, not owned.
    let raw = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
    let error = io::Error::last_os_error();
    if raw.is_null() {
        return Err(error);
    }
    // SAFETY: `raw` is a valid mutex handle that nothing else owns.
    let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
    if error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) {
        return Ok(None);
    }
    Ok(Some(handle))
}
