//! Win32 implementations. Every module that calls into Win32 allows `unsafe_code` for itself only, and every unsafe
//! block carries a `SAFETY:` comment.

pub(crate) mod console;
pub(crate) mod dpapi;
pub(crate) mod drive;
pub(crate) mod junction;
pub(crate) mod metrics;
pub(crate) mod mutex;
pub(crate) mod opengl;
pub(crate) mod power;
pub(crate) mod process;
pub(crate) mod registry;
pub(crate) mod security;
pub(crate) mod shell;
pub(crate) mod window;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use windows_sys::Win32::Foundation::FILETIME;

/// NUL-terminated UTF-16 for the `W` functions.
pub(crate) fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// The 64-bit value of a `FILETIME` (100 ns units).
pub(crate) fn filetime_ticks(time: &FILETIME) -> u64 {
    (u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)
}

/// A duration given as `FILETIME` (kernel and user times).
pub(crate) fn filetime_duration(time: &FILETIME) -> Duration {
    let ticks = filetime_ticks(time);
    Duration::from_secs(ticks / 10_000_000) + Duration::from_nanos((ticks % 10_000_000) * 100)
}

/// A point in time given as `FILETIME` (100 ns since 1601-01-01 UTC). `None` before 1970 (never for a process).
pub(crate) fn filetime_to_system_time(time: &FILETIME) -> Option<SystemTime> {
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let ticks = filetime_ticks(time).checked_sub(UNIX_EPOCH_TICKS)?;
    if ticks == 0 {
        return None;
    }
    Some(UNIX_EPOCH + Duration::from_secs(ticks / 10_000_000) + Duration::from_nanos((ticks % 10_000_000) * 100))
}
