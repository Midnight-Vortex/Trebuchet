#![allow(unsafe_code)]
//! `Process.Start` with `UseShellExecute = true` (and the `runas` verb for a restart as administrator).

use super::wide;
use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::path::Path;
use std::ptr::null;
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Starts `file` with the already quoted `parameters` through the shell; with `verb` `runas` Windows asks for
/// elevation (a refusal is `ERROR_CANCELLED`).
pub(crate) fn execute(file: &Path, parameters: &str, verb: Option<&str>) -> io::Result<()> {
    let file = wide(file);
    let parameters = wide(parameters);
    let verb = verb.map(wide);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: verb.as_ref().map_or(null(), |v| v.as_ptr()),
        lpFile: file.as_ptr(),
        lpParameters: parameters.as_ptr(),
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY: every string is NUL-terminated UTF-16 that outlives the call, `info` is writable with `cbSize` set.
    if unsafe { ShellExecuteExW(&mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if !info.hProcess.is_null() {
        // SAFETY: with SEE_MASK_NOCLOSEPROCESS the process handle belongs to the caller; it is closed here.
        drop(unsafe { OwnedHandle::from_raw_handle(info.hProcess) });
    }
    Ok(())
}
