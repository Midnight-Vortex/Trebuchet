//! Elevation: is Trebuchet running as administrator (`OsPlatformWindows.IsProcessElevated`), and the self restart,
//! optionally through UAC (`App.RestartProcess(asAdmin)`).

use crate::instance::RESTART_ARG;
use std::io;
use std::path::Path;
use trebuchet_core::GameEdition;

/// `IsProcessElevated`: the process runs with the Administrators group enabled (elevated under UAC). Always false
/// outside Windows (`OsPlatformLinux`).
pub fn is_process_elevated() -> bool {
    #[cfg(windows)]
    return crate::win::security::is_elevated();
    #[cfg(not(windows))]
    false
}

/// The arguments of the restarted process (`App.RestartProcess`): the current ones, plus the switches of `edition`
/// and `--restart` when they are missing (the restart passes the single instance check).
pub fn restart_arguments<S: AsRef<str>>(current: &[S], edition: GameEdition) -> Vec<String> {
    let mut arguments: Vec<String> = current.iter().map(|a| a.as_ref().to_string()).collect();
    for switch in edition.cli_args() {
        if !arguments.iter().any(|a| a == switch) {
            arguments.push((*switch).to_string());
        }
    }
    if !arguments.iter().any(|a| a == RESTART_ARG) {
        arguments.push(RESTART_ARG.to_string());
    }
    arguments
}

/// Starts `executable` with `arguments` through the shell; `as_admin` uses the `runas` verb, so Windows asks for
/// elevation (refusing it returns `ERROR_CANCELLED`). The caller then ends its own process. Outside Windows the
/// program is started directly and `as_admin` is unsupported.
///
/// The C# version joined the arguments with spaces; here each one is quoted when it needs it.
pub fn restart_process(executable: &Path, arguments: &[String], as_admin: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        let parameters = arguments.iter().map(|a| quote_windows_argument(a)).collect::<Vec<_>>().join(" ");
        crate::win::shell::execute(executable, &parameters, as_admin.then_some("runas"))
    }
    #[cfg(not(windows))]
    {
        if as_admin {
            return Err(crate::unsupported("Restarting as administrator"));
        }
        std::process::Command::new(executable).args(arguments).spawn().map(|_| ())
    }
}

/// [`restart_process`] for this program with its own arguments and the edition switches ([`restart_arguments`]).
pub fn restart_current(edition: GameEdition, as_admin: bool) -> io::Result<()> {
    let executable = std::env::current_exe()?;
    let current: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    restart_process(&executable, &restart_arguments(&current, edition), as_admin)
}

/// Quotes one argument for a Windows command line (the rules of `CommandLineToArgvW`): no quotes when not needed,
/// backslashes doubled only in front of a quote or the closing quote.
pub fn quote_windows_argument(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '\n', '\u{b}', '"']) {
        return argument.to_string();
    }
    let mut quoted = String::from('"');
    let mut backslashes = 0usize;
    for c in argument.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            other => {
                quoted.extend(std::iter::repeat_n('\\', backslashes));
                quoted.push(other);
                backslashes = 0;
            }
        }
    }
    quoted.extend(std::iter::repeat_n('\\', backslashes * 2));
    quoted.push('"');
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restart_adds_edition_switches_and_restart_once() {
        assert_eq!(restart_arguments::<&str>(&[], GameEdition::Legacy), ["--live", "--restart"]);
        assert_eq!(
            restart_arguments(&["--catapult", "--ptc"], GameEdition::EnhancedPtc),
            ["--catapult", "--ptc", "--enhanced", "--restart"]
        );
        assert_eq!(restart_arguments(&["--enhanced", "--restart"], GameEdition::Enhanced), ["--enhanced", "--restart"]);
    }

    #[test]
    fn windows_argument_quoting() {
        assert_eq!(quote_windows_argument("--live"), "--live");
        assert_eq!(quote_windows_argument(""), "\"\"");
        assert_eq!(quote_windows_argument(r"C:\Program Files\x"), r#""C:\Program Files\x""#);
        assert_eq!(quote_windows_argument(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote_windows_argument(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_windows_argument(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(quote_windows_argument(r"a\b"), r"a\b");
    }

    #[cfg(not(windows))]
    #[test]
    fn not_elevated_and_no_runas_outside_windows() {
        assert!(!is_process_elevated());
        let error = restart_process(Path::new("/bin/true"), &[], true).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Unsupported);
        restart_process(Path::new("/bin/true"), &["--restart".to_string()], false).unwrap();
    }
}
