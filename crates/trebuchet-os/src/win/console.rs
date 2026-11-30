#![allow(unsafe_code)]
//! The helper side of `ConsoleControl`: attach to the console of a server, refuse when another server shares it,
//! send Ctrl+C, leave again.

use crate::ctrl_c::{ATTACH_FAILED, CONSOLE_SHARED, DELIVERED, FAILED, is_only_server};
use std::time::Duration;
use windows_sys::Win32::System::Console::{
    AttachConsole, CTRL_C_EVENT, FreeConsole, GenerateConsoleCtrlEvent, GetConsoleProcessList, SetConsoleCtrlHandler,
};

/// Room for the process ids of the console (`new uint[64]`).
const MAX_CONSOLE_PROCESSES: usize = 64;
/// Time the event gets to reach the console before the helper leaves it.
const DELIVERY_WAIT: Duration = Duration::from_millis(500);

/// `ConsoleControl.RunHelper` for `pid`; returns the exit code of the helper.
pub(crate) fn run_helper(pid: u32) -> i32 {
    // A console program (Boulder) starts with a console of its own: leave it first, a process has only one.
    // SAFETY: no arguments; failing (no console) is fine.
    unsafe { FreeConsole() };
    // SAFETY: plain call with a process id.
    if unsafe { AttachConsole(pid) } == 0 {
        return ATTACH_FAILED;
    }
    let code = if !is_only_server_of_console(pid) {
        CONSOLE_SHARED
    } else {
        // This helper ends a moment later anyway: it ignores the event it sends.
        // SAFETY: a null handler with "add" set makes this process ignore Ctrl+C.
        unsafe { SetConsoleCtrlHandler(None, 1) };
        // SAFETY: plain call; process group 0 is every process of the attached console.
        let sent = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) } != 0;
        // Leaving the console at once could take the event with it before it was delivered.
        std::thread::sleep(DELIVERY_WAIT);
        if sent { DELIVERED } else { FAILED }
    };
    // SAFETY: no arguments.
    unsafe { FreeConsole() };
    code
}

/// `IsOnlyServerOfConsole`: no other server process is attached to the console this process is attached to.
fn is_only_server_of_console(pid: u32) -> bool {
    let mut ids = [0u32; MAX_CONSOLE_PROCESSES];
    // SAFETY: `ids` is writable and holds the given number of entries.
    let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) } as usize;
    if count == 0 || count > ids.len() {
        return false;
    }
    let names = super::process::snapshot().unwrap_or_default();
    is_only_server(&ids[..count], pid, std::process::id(), |id| {
        names.iter().find(|e| e.pid == id).map(|e| e.name.clone())
    })
}
