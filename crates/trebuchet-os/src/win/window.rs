#![allow(unsafe_code)]
//! Main windows of processes: `Process.MainWindowHandle`, `Process.Responding`, `Process.CloseMainWindow` and
//! `FocusWindow` (`SetForegroundWindow`) of the C# version.

use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GWL_STYLE, GetWindow, GetWindowLongW, GetWindowThreadProcessId, IsWindowVisible,
    PostMessageW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetForegroundWindow, WM_CLOSE, WM_NULL, WS_DISABLED,
};
use windows_sys::core::BOOL;

/// A modal error box without an owner window (`MessageBoxW`), for a program that has no window of its own to say it
/// in. Returns when the user closed it.
pub(crate) fn error_box(title: &str, text: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    let (title, text) = (super::wide(title), super::wide(text));
    // SAFETY: both strings are NUL terminated and outlive the call; a null owner is allowed.
    unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
}

/// How long `Process.Responding` waits for the window (5 s).
const RESPONDING_TIMEOUT_MS: u32 = 5000;

struct Search {
    pid: u32,
    found: HWND,
}

unsafe extern "system" fn visit(window: HWND, state: LPARAM) -> BOOL {
    // SAFETY: `state` is the address of the `Search` that `main_window` keeps alive during `EnumWindows`.
    let search = unsafe { &mut *(state as *mut Search) };
    let mut owner_pid = 0u32;
    // SAFETY: `window` comes from EnumWindows, `owner_pid` is writable.
    unsafe { GetWindowThreadProcessId(window, &mut owner_pid) };
    if owner_pid != search.pid {
        return 1;
    }
    // `MainWindowFinder.IsMainWindow`: no owner and visible.
    // SAFETY: plain query on a window handle given by EnumWindows.
    let unowned = unsafe { GetWindow(window, GW_OWNER) }.is_null();
    // SAFETY: plain query on a window handle given by EnumWindows.
    let visible = unsafe { IsWindowVisible(window) } != 0;
    if unowned && visible {
        search.found = window;
        return 0;
    }
    1
}

/// `Process.MainWindowHandle`: the first visible top-level window without owner of the process.
pub(crate) fn main_window(pid: u32) -> Option<HWND> {
    let mut search = Search { pid, found: std::ptr::null_mut() };
    // SAFETY: `visit` matches WNDENUMPROC and only uses `search` during this synchronous call.
    unsafe { EnumWindows(Some(visit), &mut search as *mut Search as LPARAM) };
    (!search.found.is_null()).then_some(search.found)
}

/// `Process.Responding`: true without a main window, otherwise whether the window answers `WM_NULL` within 5 s.
pub(crate) fn is_responding(pid: u32) -> bool {
    let Some(window) = main_window(pid) else {
        return true;
    };
    let mut result = 0usize;
    // SAFETY: `window` is a window handle (a stale one makes the call fail, not crash), `result` is writable.
    let answered = unsafe {
        SendMessageTimeoutW(
            window,
            WM_NULL,
            0 as WPARAM,
            0 as LPARAM,
            SMTO_ABORTIFHUNG,
            RESPONDING_TIMEOUT_MS,
            &mut result,
        )
    };
    answered != 0
}

/// `Process.CloseMainWindow`: posts `WM_CLOSE` to the main window. False without one or when it is disabled (a modal
/// dialog is open).
pub(crate) fn close_main_window(pid: u32) -> bool {
    let Some(window) = main_window(pid) else {
        return false;
    };
    // SAFETY: plain query on a window handle.
    let style = unsafe { GetWindowLongW(window, GWL_STYLE) } as u32;
    if style & WS_DISABLED != 0 {
        return false;
    }
    // SAFETY: posting a message to a window handle; a stale handle only makes the call fail.
    unsafe { PostMessageW(window, WM_CLOSE, 0, 0) };
    true
}

/// `FocusWindow` of the second start: brings the main window of `pid` to the front.
pub(crate) fn focus_main_window(pid: u32) -> bool {
    match main_window(pid) {
        // SAFETY: plain call on a window handle.
        Some(window) => unsafe { SetForegroundWindow(window) != 0 },
        None => false,
    }
}
