//! Ctrl+C to the console of a server, the way an admin stops it by hand: Unreal servers then save and shut down
//! (port of `TrebuchetLib/Processes/ConsoleControl.cs`).
//!
//! Sending Ctrl+C means attaching to the console of the server, and the event reaches every process of that console,
//! the sender included. Done inside Trebuchet this ended Trebuchet itself. So a short-lived helper process does it:
//! the program itself, started as `<program> --send-ctrl-c <pid>`. The launcher never attaches to a console.
//!
//! * Helper side: `main` of Trebuchet and Boulder calls [`handle_helper_call`] first (before the single instance
//!   check) and exits with its code.
//! * Caller side: `main` registers the program with [`use_helper`]; [`send_ctrl_c`] starts the helper, waits up to
//!   10 s and interprets its exit code.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// First argument of the helper call: `--send-ctrl-c <process id>` (`ConsoleControl.HelperArg`).
pub const HELPER_ARG: &str = "--send-ctrl-c";
/// Exit code: the event was delivered.
pub const DELIVERED: i32 = 0;
/// Exit code: the helper could not attach to the console of the process.
pub const ATTACH_FAILED: i32 = 2;
/// Exit code: another server shares the console; nothing was sent (it would stop that server too).
pub const CONSOLE_SHARED: i32 = 3;
/// Exit code: sending failed.
pub const FAILED: i32 = 4;
/// Exit code: not possible on this system.
pub const UNSUPPORTED: i32 = 5;
/// How long the caller waits for the helper (start, attach and the short delivery wait): 10 s.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(10);

static HELPER: Mutex<Option<PathBuf>> = Mutex::new(None);

/// `ConsoleControl.IsHelperCall`: the arguments (without the program name) are exactly `--send-ctrl-c <pid>` with a
/// positive decimal process id (digits only, no sign or spaces, at most `i32::MAX`).
pub fn is_helper_call<S: AsRef<OsStr>>(args: &[S]) -> Option<u32> {
    let [flag, pid] = args else {
        return None;
    };
    if flag.as_ref() != OsStr::new(HELPER_ARG) {
        return None;
    }
    let pid = pid.as_ref().to_str()?;
    if pid.is_empty() || !pid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let pid: i32 = pid.parse().ok()?;
    (pid > 0).then_some(pid as u32)
}

/// `ConsoleControl.RunHelper`: attaches to the console of `pid`, sends Ctrl+C there and leaves again. Returns the exit
/// code of the helper process ([`UNSUPPORTED`] outside Windows).
pub fn run_helper(pid: u32) -> i32 {
    #[cfg(windows)]
    {
        if pid == 0 {
            return UNSUPPORTED;
        }
        crate::win::console::run_helper(pid)
    }
    #[cfg(not(windows))]
    {
        let _ = pid;
        UNSUPPORTED
    }
}

/// The first lines of `Main`: when this process was started as the helper, does the work and returns the exit code
/// (the caller exits with it, nothing else of the program runs).
pub fn handle_helper_call() -> Option<i32> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    is_helper_call(&args).map(run_helper)
}

/// `ConsoleControl.UseHelper`: the program that answers [`HELPER_ARG`] (normally `std::env::current_exe()`). `None`
/// switches the helper off (tests, other hosts): then nothing is sent and the stop goes on with the next way.
pub fn use_helper(program: Option<PathBuf>) {
    *HELPER.lock().unwrap_or_else(PoisonError::into_inner) = program.filter(|p| !p.as_os_str().is_empty());
}

/// `ConsoleControl.IsAvailable`: a helper is registered and this is Windows.
pub fn is_available() -> bool {
    cfg!(windows) && HELPER.lock().unwrap_or_else(PoisonError::into_inner).is_some()
}

/// What happened to a Ctrl+C.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtrlCOutcome {
    /// Delivered to the console of the server (exit code 0).
    Delivered,
    /// The helper could not attach to the console (2).
    AttachFailed,
    /// Another server shares the console, nothing was sent (3).
    ConsoleShared,
    /// Sending failed (4).
    Failed,
    /// The helper reports that it cannot do this here (5).
    Unsupported,
    /// Any other exit code of the helper.
    UnknownExitCode(i32),
    /// No helper registered, not Windows, or process id 0: nothing was started.
    NotAvailable,
    /// The helper could not be started.
    HelperNotStarted,
    /// The helper did not finish within [`HELPER_TIMEOUT`] and was killed.
    TimedOut,
}

impl CtrlCOutcome {
    /// The meaning of a helper exit code.
    pub fn from_exit_code(code: i32) -> Self {
        match code {
            DELIVERED => Self::Delivered,
            ATTACH_FAILED => Self::AttachFailed,
            CONSOLE_SHARED => Self::ConsoleShared,
            FAILED => Self::Failed,
            UNSUPPORTED => Self::Unsupported,
            other => Self::UnknownExitCode(other),
        }
    }

    /// Ctrl+C reached the console (`TrySendCtrlC` returned true); anything else hands over to the next way of
    /// stopping at once.
    pub fn delivered(self) -> bool {
        self == Self::Delivered
    }
}

/// `ConsoleControl.TrySendCtrlC` with the registered helper. Blocks up to 10 s: call it from a background thread or
/// use [`send_ctrl_c_async`].
pub fn send_ctrl_c(pid: u32) -> CtrlCOutcome {
    let program = HELPER.lock().unwrap_or_else(PoisonError::into_inner).clone();
    match program {
        Some(program) if cfg!(windows) => send_ctrl_c_with(&program, pid, HELPER_TIMEOUT),
        _ => CtrlCOutcome::NotAvailable,
    }
}

/// `ConsoleControl.TrySendCtrlCAsync`: [`send_ctrl_c`] on the blocking thread pool of Tokio.
pub async fn send_ctrl_c_async(pid: u32) -> CtrlCOutcome {
    tokio::task::spawn_blocking(move || send_ctrl_c(pid)).await.unwrap_or(CtrlCOutcome::Failed)
}

/// Starts `program --send-ctrl-c <pid>` without a window and without attaching this process to anything, waits up to
/// `timeout` (then kills it) and interprets its exit code. Works on every system; only the Windows helper can deliver.
pub fn send_ctrl_c_with(program: &Path, pid: u32, timeout: Duration) -> CtrlCOutcome {
    if pid == 0 {
        return CtrlCOutcome::NotAvailable;
    }
    let mut command = Command::new(program);
    command.arg(HELPER_ARG).arg(pid.to_string()).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        /// `CREATE_NO_WINDOW` (`CreateNoWindow = true`).
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let Ok(mut helper) = command.spawn() else {
        return CtrlCOutcome::HelperNotStarted;
    };
    let deadline = Instant::now() + timeout;
    let outcome = loop {
        match helper.try_wait() {
            Ok(Some(status)) => {
                return status.code().map_or(CtrlCOutcome::Failed, CtrlCOutcome::from_exit_code);
            }
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Ok(None) => break CtrlCOutcome::TimedOut,
            Err(_) => break CtrlCOutcome::Failed,
        }
    };
    let _ = crate::process::kill_process_tree(helper.id());
    let _ = helper.kill();
    let _ = helper.wait();
    outcome
}

/// The decision of `IsOnlyServerOfConsole` without the system calls: none of the console processes `ids` other than
/// the server `pid` and the helper `own` is a dedicated server (`ConanSandboxServer-Win64-Shipping`, compared without
/// extension and case). Processes whose name is unknown (gone meanwhile) do not count.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_only_server(ids: &[u32], pid: u32, own: u32, name_of: impl Fn(u32) -> Option<String>) -> bool {
    let server = Path::new(trebuchet_core::constants::FILE_SERVER_BIN).file_stem().unwrap_or_default();
    !ids.iter().filter(|&&id| id != pid && id != own).any(|&id| {
        name_of(id).is_some_and(|name| {
            Path::new(&name).file_stem().is_some_and(|stem| stem.eq_ignore_ascii_case(server))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_call_needs_exactly_flag_and_positive_pid() {
        assert_eq!(is_helper_call(&["--send-ctrl-c", "1234"]), Some(1234));
        assert_eq!(is_helper_call(&["--send-ctrl-c", "0001"]), Some(1));
        assert_eq!(is_helper_call(&["--send-ctrl-c", "2147483647"]), Some(i32::MAX as u32));
        assert_eq!(is_helper_call(&["--send-ctrl-c", "2147483648"]), None, "larger than an int");
        assert_eq!(is_helper_call(&["--send-ctrl-c", "0"]), None);
        assert_eq!(is_helper_call(&["--send-ctrl-c", "-5"]), None);
        assert_eq!(is_helper_call(&["--send-ctrl-c", "+5"]), None);
        assert_eq!(is_helper_call(&["--send-ctrl-c", " 5"]), None);
        assert_eq!(is_helper_call(&["--send-ctrl-c", ""]), None);
        assert_eq!(is_helper_call(&["--SEND-CTRL-C", "5"]), None, "ordinal comparison");
        assert_eq!(is_helper_call(&["--send-ctrl-c"]), None);
        assert_eq!(is_helper_call(&["--send-ctrl-c", "5", "--live"]), None);
        assert_eq!(is_helper_call::<&str>(&[]), None);
    }

    #[test]
    fn exit_codes() {
        assert_eq!(CtrlCOutcome::from_exit_code(0), CtrlCOutcome::Delivered);
        assert_eq!(CtrlCOutcome::from_exit_code(2), CtrlCOutcome::AttachFailed);
        assert_eq!(CtrlCOutcome::from_exit_code(3), CtrlCOutcome::ConsoleShared);
        assert_eq!(CtrlCOutcome::from_exit_code(4), CtrlCOutcome::Failed);
        assert_eq!(CtrlCOutcome::from_exit_code(5), CtrlCOutcome::Unsupported);
        assert_eq!(CtrlCOutcome::from_exit_code(1), CtrlCOutcome::UnknownExitCode(1));
        assert!(CtrlCOutcome::Delivered.delivered());
        assert!(!CtrlCOutcome::ConsoleShared.delivered());
        assert!(!CtrlCOutcome::TimedOut.delivered());
    }

    #[test]
    fn other_servers_on_the_console_block_the_event() {
        let names = |id: u32| match id {
            10 => Some("ConanSandboxServer-Win64-Shipping.exe".to_string()),
            11 => Some("conansandboxserver-win64-shipping.EXE".to_string()),
            12 => Some("cmd.exe".to_string()),
            13 => Some("ConanSandboxServer.exe".to_string()),
            _ => None,
        };
        assert!(is_only_server(&[10, 12, 13, 99], 10, 99, names), "the proxy and a shell are no servers");
        assert!(!is_only_server(&[10, 11, 99], 10, 99, names));
        assert!(is_only_server(&[10, 14], 10, 99, names), "gone processes do not count");
    }

    #[cfg(not(windows))]
    #[test]
    fn unsupported_outside_windows() {
        assert_eq!(run_helper(1234), UNSUPPORTED);
        use_helper(Some(PathBuf::from("/bin/true")));
        assert!(!is_available());
        assert_eq!(send_ctrl_c(1234), CtrlCOutcome::NotAvailable);
        use_helper(None);
    }

    #[cfg(unix)]
    #[test]
    fn caller_interprets_exit_codes_and_timeouts() {
        let dir = tempfile::tempdir().unwrap();
        let script = |name: &str, body: &str| {
            use std::os::unix::fs::PermissionsExt;
            let path = dir.path().join(name);
            std::fs::write(&path, format!("#!/bin/sh\n[ \"$1\" = \"--send-ctrl-c\" ] || exit 9\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let ok = script("ok.sh", "[ \"$2\" = \"77\" ] && exit 0; exit 8");
        let shared = script("shared.sh", "exit 3");
        let slow = script("slow.sh", "sleep 5");
        assert_eq!(send_ctrl_c_with(&ok, 77, HELPER_TIMEOUT), CtrlCOutcome::Delivered);
        assert_eq!(send_ctrl_c_with(&shared, 77, HELPER_TIMEOUT), CtrlCOutcome::ConsoleShared);
        let started = Instant::now();
        assert_eq!(send_ctrl_c_with(&slow, 77, Duration::from_millis(200)), CtrlCOutcome::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(send_ctrl_c_with(&dir.path().join("missing"), 77, HELPER_TIMEOUT), CtrlCOutcome::HelperNotStarted);
        assert_eq!(send_ctrl_c_with(&ok, 0, HELPER_TIMEOUT), CtrlCOutcome::NotAvailable);
    }
}
