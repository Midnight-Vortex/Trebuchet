//! The command line of a self-restart (port of `App.RestartProcess` and of the argument list of
//! `App.TryRestartAfterCrash`).
//!
//! The new process gets the same arguments plus the switches of the running edition and `--restart` (which lets it
//! pass the single instance check while this one is still running). A switch that is already there is not added a
//! second time. Starting the process (and `runas` for an elevated restart) is the job of the OS crate; this module
//! stops at the command line.

use std::path::PathBuf;
use trebuchet_core::GameEdition;

/// Lets a restarted Trebuchet pass the single instance check (`AppConstants.RestartArg`).
pub const RESTART_ARG: &str = "--restart";

/// Marks a single retry after the automatic OpenGL startup failed.
pub const SOFTWARE_FALLBACK_ARG: &str = "--software-fallback";

/// Keep the same entry point, including the edition picker. The old instance has released its mutex.
pub fn software_restart_arguments(current: &[String]) -> Vec<String> {
    // The first renderer wins, even if an unrecognized value was supplied originally.
    let mut args = vec!["--renderer".into(), "software".into(), SOFTWARE_FALLBACK_ARG.into()];
    args.extend(current.iter().filter(|arg| *arg != RESTART_ARG).cloned());
    args
}

/// True when the command line carries [`RESTART_ARG`] (`args.Contains(AppConstants.RestartArg)` in `Program.Main`).
pub fn has_restart_arg<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| arg.as_ref() == RESTART_ARG)
}

/// The arguments of a restart: the current arguments (without the program and without empty ones), then every
/// switch of `edition` that is missing, then `--restart` when it is missing. Existing arguments keep their order.
pub fn restart_arguments<I, S>(current: I, edition: GameEdition) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut arguments: Vec<String> =
        current.into_iter().map(|arg| arg.as_ref().to_owned()).filter(|arg| !arg.trim().is_empty()).collect();
    for switch in edition.cli_args() {
        if !arguments.iter().any(|arg| arg == switch) {
            arguments.push((*switch).to_owned());
        }
    }
    if !arguments.iter().any(|arg| arg == RESTART_ARG) {
        arguments.push(RESTART_ARG.to_owned());
    }
    arguments
}

/// The arguments of the running process without the program (`Environment.GetCommandLineArgs().Skip(1)`); an
/// argument that is no valid Unicode is converted lossily instead of failing.
pub fn current_arguments() -> Vec<String> {
    std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect()
}

/// What to start for a restart.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestartCommand {
    /// The executable (the running one).
    pub program: PathBuf,
    /// Its arguments, see [`restart_arguments`].
    pub arguments: Vec<String>,
    /// Start it elevated (`runas` verb, UAC prompt).
    pub run_as_admin: bool,
}

impl RestartCommand {
    /// The restart of `program` running with `current_args` (without the program) for `edition`.
    pub fn new<I, S>(program: impl Into<PathBuf>, current_args: I, edition: GameEdition, run_as_admin: bool) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        Self { program: program.into(), arguments: restart_arguments(current_args, edition), run_as_admin }
    }

    /// The restart of the running process: [`std::env::current_exe`] and [`current_arguments`].
    pub fn for_current_process(edition: GameEdition, run_as_admin: bool) -> std::io::Result<Self> {
        Ok(Self::new(std::env::current_exe()?, current_arguments(), edition, run_as_admin))
    }

    /// The arguments as one Windows command line (for `ShellExecute` with `runas`), quoted where needed.
    pub fn command_line(&self) -> String {
        windows_command_line(&self.arguments)
    }
}

/// Quotes one argument the way the Microsoft C runtime splits command lines (and .NET's `ArgumentList` quotes them).
pub fn quote_windows_argument(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\u{0B}', '"']) {
        return arg.to_owned();
    }
    let mut quoted = String::with_capacity(arg.len() + 2);
    quoted.push('"');
    let mut backslashes = 0usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(c);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

/// Arguments joined to one Windows command line with [`quote_windows_argument`].
pub fn windows_command_line<S: AsRef<str>>(args: &[S]) -> String {
    args.iter().map(|arg| quote_windows_argument(arg.as_ref())).collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_retry_keeps_the_entry_point_and_rechecks_the_mutex() {
        let picker = software_restart_arguments(&[]);
        assert_eq!(GameEdition::parse_args(&picker), None);
        assert_eq!(picker, ["--renderer", "software", SOFTWARE_FALLBACK_ARG]);
        let current = ["--enhanced", "--ptc", "--restart", "--panel", "servers", "--catapult"].map(String::from);
        let retry = software_restart_arguments(&current);
        assert_eq!(GameEdition::parse_args(&retry), Some(GameEdition::EnhancedPtc));
        assert_eq!(&retry[3..], ["--enhanced", "--ptc", "--panel", "servers", "--catapult"]);
        assert!(!has_restart_arg(&retry));
        let crash = restart_arguments(retry, GameEdition::EnhancedPtc);
        assert_eq!(&crash[..3], ["--renderer", "software", SOFTWARE_FALLBACK_ARG]);
        assert!(has_restart_arg(&crash));
    }

    #[test]
    fn the_edition_switches_and_restart_are_added_once() {
        assert_eq!(restart_arguments(Vec::<String>::new(), GameEdition::Legacy), ["--live", "--restart"]);
        assert_eq!(restart_arguments(["--enhanced"], GameEdition::Enhanced), ["--enhanced", "--restart"]);
        // Enhanced PTC has two switches: neither is doubled when the process already had them.
        assert_eq!(
            restart_arguments(["--enhanced", "--ptc", "--restart"], GameEdition::EnhancedPtc),
            ["--enhanced", "--ptc", "--restart"]
        );
        assert_eq!(restart_arguments(["--ptc"], GameEdition::EnhancedPtc), ["--ptc", "--enhanced", "--restart"]);
        assert_eq!(
            restart_arguments(["--catapult", "", "  ", "--ptc", "--enhanced"], GameEdition::EnhancedPtc),
            ["--catapult", "--ptc", "--enhanced", "--restart"]
        );
        // The edition of the session is what the new process opens.
        for edition in GameEdition::ALL {
            let args = restart_arguments(["--experiment"], edition);
            assert_eq!(GameEdition::parse_args(&args), Some(edition));
            assert!(has_restart_arg(&args));
            assert_eq!(args.iter().filter(|a| *a == RESTART_ARG).count(), 1);
        }
    }

    #[test]
    fn restart_commands_keep_the_program_and_quote_for_windows() {
        let command =
            RestartCommand::new(r"C:\Program Files\Trebuchet\Trebuchet.exe", ["--live"], GameEdition::Legacy, true);
        assert_eq!(command.arguments, ["--live", "--restart"]);
        assert!(command.run_as_admin);
        assert_eq!(command.command_line(), "--live --restart");
        assert_eq!(quote_windows_argument("a b"), "\"a b\"");
        assert_eq!(quote_windows_argument(""), "\"\"");
        assert_eq!(quote_windows_argument(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_windows_argument(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote_windows_argument(r"C:\plain\"), r"C:\plain\");
        assert_eq!(windows_command_line(&["--modlist", "my list.json"]), "--modlist \"my list.json\"");
    }
}
