//! User programs the launcher runs: the scripts of the DSL style automation (port of `Services/ScriptRunner.cs`) and
//! the program of the sequence action `ExecuteProcess` (`SequenceActionExecuteProcess`).

use crate::util::expand_environment_variables;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

/// How long a script may run before the launcher goes on without it (`ScriptRunner.Run`, 10 minutes).
pub const SCRIPT_TIMEOUT: Duration = Duration::from_secs(600);

/// `CREATE_NO_WINDOW`.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The program and command line of a script: `.bat`/`.cmd` through `cmd.exe /c`, `.ps1` through PowerShell, anything
/// else directly (`ScriptRunner.CreateStartInfo`). The working directory is the folder of the script.
pub fn script_command(path: &Path, arguments: &str) -> (PathBuf, String, PathBuf) {
    let directory = path
        .parent()
        .map(Path::to_path_buf)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| PathBuf::from("."));
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let shown = path.display();
    match extension.as_str() {
        "bat" | "cmd" => (PathBuf::from("cmd.exe"), format!("/c \"\"{shown}\" {arguments}\""), directory),
        "ps1" => (
            PathBuf::from("powershell.exe"),
            format!("-NoProfile -ExecutionPolicy Bypass -File \"{shown}\" {arguments}"),
            directory,
        ),
        _ => (path.to_path_buf(), arguments.to_string(), directory),
    }
}

/// A command with the command line as one text: as it is on Windows, split at spaces outside quotes elsewhere.
fn command(program: &Path, arguments: &str) -> Command {
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        if !arguments.is_empty() {
            command.as_std_mut().raw_arg(arguments);
        }
    }
    #[cfg(not(windows))]
    command.args(crate::system::split_command_line(arguments));
    command
}

/// Runs a user script and waits for it, at most `timeout` (`ScriptRunner.Run`). Never fails: false when the script
/// is missing, could not start, did not end in time (it keeps running) or exited with an error code. An empty path
/// is nothing to run (true). The path may be quoted and contain `%VARIABLES%`.
pub async fn run_script(path: &str, arguments: &str, purpose: &str, timeout: Duration) -> bool {
    if path.trim().is_empty() {
        return true;
    }
    let path = PathBuf::from(expand_environment_variables(path.trim().trim_matches('"')));
    if !path.is_file() {
        error!("{purpose} script not found: {}", path.display());
        return false;
    }
    let (program, arguments, directory) = script_command(&path, arguments);
    info!("Running {purpose} script: {} {arguments}", program.display());
    let mut command = command(&program, &arguments);
    command.current_dir(directory).stdin(Stdio::null());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            error!("{purpose} script failed: {}: {e}", path.display());
            return false;
        }
    };
    match tokio::time::timeout(timeout, child.wait()).await {
        Err(_) => {
            warn!("{purpose} script still running after timeout, continuing: {}", path.display());
            false
        }
        Ok(Err(e)) => {
            error!("{purpose} script failed: {}: {e}", path.display());
            false
        }
        Ok(Ok(status)) if !status.success() => {
            let code = status.code().map_or_else(|| "?".to_string(), |c| c.to_string());
            warn!("{purpose} script exited with code {code}: {}", path.display());
            false
        }
        Ok(Ok(_)) => {
            info!("{purpose} script finished: {}", path.display());
            true
        }
    }
}

/// The program of an `ExecuteProcess` action.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProgramSpec {
    pub filename: String,
    /// Already expanded.
    pub arguments: String,
    pub create_no_window: bool,
    pub use_shell_execute: bool,
}

/// How an `ExecuteProcess` action failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProgramError {
    /// The sequence was cancelled while it waited.
    #[error("The operation was canceled.")]
    Cancelled,
    #[error("Failed to start process {0}")]
    Start(String),
    #[error("Process {0} did not exit within {1} minutes and was ended")]
    TimedOut(String, u64),
    #[error("Process exited with an error code {0} ({1})")]
    ExitCode(String, i32),
}

/// Starts the program of an `ExecuteProcess` action and, with `wait`, waits for it: at most `max_wait` (then its
/// process tree is killed), or until `cancel` (stop, kill, pause). With `fail_on_error_code` an exit code other than
/// 0 is an error. `UseShellExecute` opens the file with its program (on Windows through `start`).
pub async fn execute_program(
    spec: &ProgramSpec,
    wait: bool,
    fail_on_error_code: bool,
    max_wait: Duration,
    cancel: &CancellationToken,
) -> Result<(), ProgramError> {
    let mut command = if spec.use_shell_execute && cfg!(windows) {
        let wait_flag = if wait { "/wait " } else { "" };
        command(Path::new("cmd.exe"), &format!("/c start \"\" {wait_flag}\"{}\" {}", spec.filename, spec.arguments))
    } else {
        command(Path::new(&spec.filename), &spec.arguments)
    };
    command.stdin(Stdio::null());
    #[cfg(windows)]
    if spec.create_no_window || spec.use_shell_execute {
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|_| ProgramError::Start(spec.filename.clone()))?;
    if !wait {
        return Ok(());
    }
    let status = tokio::select! {
        () = cancel.cancelled() => return Err(ProgramError::Cancelled),
        status = tokio::time::timeout(max_wait, child.wait()) => status,
    };
    match status {
        Err(_) => {
            // A hung program could still hold the save or backup files the next steps need.
            if let Some(pid) = child.id() {
                let _ = tokio::task::spawn_blocking(move || trebuchet_os::process::kill_process_tree(pid)).await;
            }
            let _ = child.kill().await;
            Err(ProgramError::TimedOut(spec.filename.clone(), max_wait.as_secs() / 60))
        }
        Ok(Err(_)) => Err(ProgramError::Start(spec.filename.clone())),
        Ok(Ok(status)) => {
            let code = status.code().unwrap_or(-1);
            if code != 0 && fail_on_error_code {
                return Err(ProgramError::ExitCode(spec.filename.clone(), code));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_commands() {
        let (program, arguments, directory) = script_command(Path::new(r"C:\s\a b.bat"), "x");
        assert_eq!(program, PathBuf::from("cmd.exe"));
        assert!(arguments.starts_with("/c \"\"") && arguments.ends_with("\" x\""));
        assert!(!directory.as_os_str().is_empty());
        let (program, arguments, _) = script_command(Path::new("run.PS1"), "-a");
        assert_eq!(program, PathBuf::from("powershell.exe"));
        assert_eq!(arguments, "-NoProfile -ExecutionPolicy Bypass -File \"run.PS1\" -a");
        let (program, arguments, directory) = script_command(Path::new("tool.exe"), "-v");
        assert_eq!((program, arguments, directory), (PathBuf::from("tool.exe"), "-v".to_string(), PathBuf::from(".")));
    }

    #[tokio::test]
    async fn missing_and_empty_scripts() {
        assert!(run_script("  ", "", "Test", SCRIPT_TIMEOUT).await);
        assert!(!run_script("/no/such/script-trebuchet.sh", "", "Test", SCRIPT_TIMEOUT).await);
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scripts_run_with_arguments_and_exit_codes() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("out.txt");
        let ok = script(dir.path(), "ok.sh", &format!("echo \"$1 $2\" > '{}'", out.display()));
        assert!(run_script(&format!("\"{}\"", ok.display()), "one \"two words\"", "Test", SCRIPT_TIMEOUT).await);
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "one two words");
        let fail = script(dir.path(), "fail.sh", "exit 3");
        assert!(!run_script(&fail.to_string_lossy(), "", "Test", SCRIPT_TIMEOUT).await);
        let slow = script(dir.path(), "slow.sh", "sleep 5");
        assert!(!run_script(&slow.to_string_lossy(), "", "Test", Duration::from_millis(100)).await);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn programs_wait_time_out_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let fail = script(dir.path(), "fail.sh", "exit 2");
        // Through the shell: executing a script that was just written can fail with "text file busy" while other
        // tests start processes at the same time (a forked child still holds the write handle).
        let spec = |path: &Path| ProgramSpec {
            filename: "/bin/sh".into(),
            arguments: format!("\"{}\"", path.display()),
            ..Default::default()
        };
        let never = CancellationToken::new();
        assert_eq!(execute_program(&spec(&fail), true, false, SCRIPT_TIMEOUT, &never).await, Ok(()));
        assert!(matches!(
            execute_program(&spec(&fail), true, true, SCRIPT_TIMEOUT, &never).await,
            Err(ProgramError::ExitCode(_, 2))
        ));
        assert_eq!(execute_program(&spec(&fail), false, true, SCRIPT_TIMEOUT, &never).await, Ok(()));
        let slow = script(dir.path(), "slow.sh", "sleep 30");
        assert!(matches!(
            execute_program(&spec(&slow), true, false, Duration::from_millis(200), &never).await,
            Err(ProgramError::TimedOut(_, 0))
        ));
        let cancel = CancellationToken::new();
        cancel.cancel();
        assert_eq!(
            execute_program(&spec(&slow), true, false, SCRIPT_TIMEOUT, &cancel).await,
            Err(ProgramError::Cancelled)
        );
        assert!(matches!(
            execute_program(
                &ProgramSpec {
                    filename: dir.path().join("missing").to_string_lossy().into_owned(),
                    ..Default::default()
                },
                true,
                false,
                SCRIPT_TIMEOUT,
                &never
            )
            .await,
            Err(ProgramError::Start(_))
        ));
    }
}
