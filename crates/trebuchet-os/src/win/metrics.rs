#![allow(unsafe_code)]
//! `GetSystemTimes` and `GlobalMemoryStatusEx` of `CopySystemLoad`.

use super::filetime_ticks;
use windows_sys::Win32::Foundation::FILETIME;
use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows_sys::Win32::System::Threading::GetSystemTimes;

/// Idle, kernel and user time of all processors in 100 ns units (kernel time includes idle time).
pub(crate) fn system_times() -> Option<(u64, u64, u64)> {
    let mut idle = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: the three out pointers are valid and writable.
    let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) };
    (ok != 0).then(|| (filetime_ticks(&idle), filetime_ticks(&kernel), filetime_ticks(&user)))
}

/// Memory load in percent, total and available physical memory in bytes.
pub(crate) fn memory_status() -> Option<(u32, u64, u64)> {
    let mut status = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: `status` is writable and `dwLength` holds its size.
    let ok = unsafe { GlobalMemoryStatusEx(&mut status) };
    (ok != 0).then_some((status.dwMemoryLoad, status.ullTotalPhys, status.ullAvailPhys))
}
