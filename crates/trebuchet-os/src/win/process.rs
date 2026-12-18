#![allow(unsafe_code)]
//! Processes on Windows: a Toolhelp snapshot for names and parents, `QueryFullProcessImageName` and
//! `GetProcessTimes` for path and start (what the C# version asked WMI `Win32_Process` for), and the process handle
//! operations behind `System.Diagnostics.Process` (kill, priority, affinity, memory, CPU time).

use super::{filetime_duration, filetime_to_system_time};
use std::collections::HashSet;
use std::ffi::OsString;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::PathBuf;
use std::time::{Duration, SystemTime};
use windows_sys::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER, ERROR_INVALID_PARAMETER, FILETIME, INVALID_HANDLE_VALUE,
    STILL_ACTIVE, WAIT_OBJECT_0,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, GetPriorityClass, GetProcessAffinityMask, GetProcessTimes, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    PROCESS_VM_READ, QueryFullProcessImageNameW, SetPriorityClass, SetProcessAffinityMask, TerminateProcess,
    WaitForSingleObject,
};

/// One row of the process snapshot.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub pid: u32,
    pub parent_pid: u32,
    /// Image name, e.g. `ConanSandboxServer-Win64-Shipping.exe` (the `Name` of `Win32_Process`).
    pub name: String,
}

/// All processes of the system (`CreateToolhelp32Snapshot`).
pub(crate) fn snapshot() -> io::Result<Vec<Entry>> {
    // SAFETY: plain call with constant flags; the result is checked below.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `raw` is a valid snapshot handle that nothing else owns.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(raw) };
    let mut entry = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
    let mut entries = Vec::new();
    // SAFETY: `snapshot` is open and `entry` is a writable PROCESSENTRY32W with `dwSize` set.
    let mut ok = unsafe { Process32FirstW(snapshot.as_raw_handle(), &mut entry) };
    while ok != 0 {
        let length = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
        entries.push(Entry {
            pid: entry.th32ProcessID,
            parent_pid: entry.th32ParentProcessID,
            name: OsString::from_wide(&entry.szExeFile[..length]).to_string_lossy().into_owned(),
        });
        // SAFETY: `snapshot` is open and `entry` is a writable PROCESSENTRY32W with `dwSize` set.
        ok = unsafe { Process32NextW(snapshot.as_raw_handle(), &mut entry) };
    }
    Ok(entries)
}

/// An open process handle with `access`; `Ok(None)` when no such process exists any more.
pub(crate) fn open(pid: u32, access: u32) -> io::Result<Option<OwnedHandle>> {
    // SAFETY: plain call; a null result is checked below.
    let raw = unsafe { OpenProcess(access, 0, pid) };
    if raw.is_null() {
        let error = io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_INVALID_PARAMETER as i32) {
            return Ok(None);
        }
        return Err(error);
    }
    // SAFETY: `raw` is a valid process handle that nothing else owns.
    Ok(Some(unsafe { OwnedHandle::from_raw_handle(raw) }))
}

/// Full path of the image (`QueryFullProcessImageNameW`, Win32 format).
pub(crate) fn image_path(handle: &OwnedHandle) -> Option<PathBuf> {
    let mut capacity = 1024usize;
    loop {
        let mut buffer = vec![0u16; capacity];
        let mut size = capacity as u32;
        // SAFETY: `handle` is open with query rights, `buffer` holds `size` UTF-16 units.
        let ok = unsafe { QueryFullProcessImageNameW(handle.as_raw_handle(), 0, buffer.as_mut_ptr(), &mut size) };
        if ok != 0 {
            return Some(PathBuf::from(OsString::from_wide(&buffer[..size as usize])));
        }
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_INSUFFICIENT_BUFFER as i32) || capacity >= 32 * 1024 {
            return None;
        }
        capacity = 32 * 1024;
    }
}

/// Creation time, kernel time and user time (`GetProcessTimes`).
fn times(handle: &OwnedHandle) -> Option<(Option<SystemTime>, Duration)> {
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle` is open with query rights, all four out pointers are valid.
    let ok = unsafe { GetProcessTimes(handle.as_raw_handle(), &mut creation, &mut exit, &mut kernel, &mut user) };
    (ok != 0).then(|| (filetime_to_system_time(&creation), filetime_duration(&kernel) + filetime_duration(&user)))
}

/// Executable and start time of a process, when it can be opened for queries.
pub(crate) fn details(pid: u32) -> (Option<PathBuf>, Option<SystemTime>) {
    match open(pid, PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(Some(handle)) => (image_path(&handle), times(&handle).and_then(|(start, _)| start)),
        _ => (None, None),
    }
}

/// Check liveness and identity on the same handle, without another snapshot.
pub(crate) fn live_details(pid: u32) -> (Option<PathBuf>, Option<SystemTime>) {
    match open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE) {
        Ok(Some(handle)) if !has_exited(&handle) => (image_path(&handle), handle_start_time(&handle)),
        _ => (None, None),
    }
}

/// Start time only.
pub(crate) fn start_time(pid: u32) -> Option<SystemTime> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()??;
    times(&handle)?.0
}

/// Total processor time (`Process.TotalProcessorTime`).
pub(crate) fn cpu_time(pid: u32) -> Option<Duration> {
    let handle = open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()??;
    Some(times(&handle)?.1)
}

/// Working set and peak working set in bytes.
pub(crate) fn memory(pid: u32) -> Option<(u64, u64)> {
    let handle = match open(pid, PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ) {
        Ok(Some(handle)) => handle,
        Ok(None) => return None,
        Err(_) => open(pid, PROCESS_QUERY_LIMITED_INFORMATION).ok()??,
    };
    let mut counters =
        PROCESS_MEMORY_COUNTERS { cb: size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    // SAFETY: `handle` is open with query rights and `counters` is writable with `cb` set to its size.
    let ok = unsafe { K32GetProcessMemoryInfo(handle.as_raw_handle(), &mut counters, counters.cb) };
    (ok != 0).then_some((counters.WorkingSetSize as u64, counters.PeakWorkingSetSize as u64))
}

/// The process has not exited (a process that exists but cannot be opened counts as alive, like `IsPidAlive`).
pub(crate) fn is_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION) {
        Ok(Some(handle)) => !has_exited(&handle),
        Ok(None) => false,
        Err(error) => error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32),
    }
}

/// The handle's process has exited (`WaitForSingleObject` with no wait, or the exit code is set).
pub(crate) fn has_exited(handle: &OwnedHandle) -> bool {
    // SAFETY: `handle` is an open process handle.
    let wait = unsafe { WaitForSingleObject(handle.as_raw_handle(), 0) };
    if wait == WAIT_OBJECT_0 {
        return true;
    }
    exit_code(handle).is_some()
}

/// Exit code, `None` while it runs.
pub(crate) fn exit_code(handle: &OwnedHandle) -> Option<u32> {
    let mut code = 0u32;
    // SAFETY: `handle` is an open process handle and `code` is writable.
    let ok = unsafe { GetExitCodeProcess(handle.as_raw_handle(), &mut code) };
    (ok != 0 && code != STILL_ACTIVE as u32).then_some(code)
}

/// Waits up to `timeout` for the process to exit.
pub(crate) fn wait(handle: &OwnedHandle, timeout: Duration) -> bool {
    let millis = timeout.as_millis().min(u128::from(u32::MAX - 1)) as u32;
    // SAFETY: `handle` is an open process handle.
    unsafe { WaitForSingleObject(handle.as_raw_handle(), millis) == WAIT_OBJECT_0 }
}

/// `TerminateProcess(handle, -1)` like `Process.Kill`; a process that already exited is not an error.
pub(crate) fn terminate(handle: &OwnedHandle) -> io::Result<()> {
    // SAFETY: `handle` is an open process handle.
    if unsafe { TerminateProcess(handle.as_raw_handle(), u32::MAX) } != 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    if exit_code(handle).is_some() { Ok(()) } else { Err(error) }
}

/// Kills one process. A process that is gone is not an error.
pub(crate) fn kill(pid: u32) -> io::Result<()> {
    match open(pid, PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION)? {
        Some(handle) => terminate(&handle),
        None => Ok(()),
    }
}

/// `Process.Kill(entireProcessTree: true)`: the process first (no new children), then every descendant that started
/// after its parent (a reused parent id is not a child). Returns the first error, after trying all of them.
pub(crate) fn kill_tree(pid: u32) -> io::Result<()> {
    let mut first_error = None;
    let root_start = start_time(pid);
    if let Err(error) = kill(pid) {
        first_error = Some(error);
    }
    let entries = snapshot()?;
    let mut visited = HashSet::from([pid]);
    let mut pending = vec![(pid, root_start)];
    while let Some((parent, parent_start)) = pending.pop() {
        for child in entries.iter().filter(|e| e.parent_pid == parent && e.pid != 0) {
            if !visited.insert(child.pid) {
                continue;
            }
            let child_start = start_time(child.pid);
            match (parent_start, child_start) {
                (Some(parent_start), Some(child_start)) if parent_start < child_start => {}
                _ => continue,
            }
            if let Err(error) = kill(child.pid) {
                first_error.get_or_insert(error);
            }
            pending.push((child.pid, child_start));
        }
    }
    first_error.map_or(Ok(()), Err)
}

fn open_for_settings(pid: u32) -> io::Result<OwnedHandle> {
    open(pid, PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION)?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("Process {pid} is not running")))
}

/// `GetPriorityClass`.
pub(crate) fn priority_class(pid: u32) -> io::Result<u32> {
    let handle = open_for_settings(pid)?;
    // SAFETY: `handle` is an open process handle with query rights.
    let class = unsafe { GetPriorityClass(handle.as_raw_handle()) };
    if class == 0 { Err(io::Error::last_os_error()) } else { Ok(class) }
}

/// `SetPriorityClass`.
pub(crate) fn set_priority_class(pid: u32, class: u32) -> io::Result<()> {
    let handle = open_for_settings(pid)?;
    // SAFETY: `handle` is an open process handle with set-information rights.
    if unsafe { SetPriorityClass(handle.as_raw_handle(), class) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// `GetProcessAffinityMask` (the process mask).
pub(crate) fn affinity(pid: u32) -> io::Result<u64> {
    let handle = open_for_settings(pid)?;
    let mut process_mask = 0usize;
    let mut system_mask = 0usize;
    // SAFETY: `handle` is open with query rights, both out pointers are valid.
    if unsafe { GetProcessAffinityMask(handle.as_raw_handle(), &mut process_mask, &mut system_mask) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(process_mask as u64)
}

/// `SetProcessAffinityMask`. A mask of 0 is refused by Windows (`ERROR_INVALID_PARAMETER`).
pub(crate) fn set_affinity(pid: u32, mask: u64) -> io::Result<()> {
    let handle = open_for_settings(pid)?;
    // SAFETY: `handle` is an open process handle with set-information rights.
    if unsafe { SetProcessAffinityMask(handle.as_raw_handle(), mask as usize) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// A handle kept on a process to watch it without being fooled by a reused process id.
pub(crate) fn open_watch(pid: u32) -> io::Result<Option<OwnedHandle>> {
    match open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE) {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
            open(pid, PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION)
        }
        other => other,
    }
}

/// Start time of an open handle.
pub(crate) fn handle_start_time(handle: &OwnedHandle) -> Option<SystemTime> {
    times(handle)?.0
}
