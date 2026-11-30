//! One Trebuchet per installation, one bot per token: named mutexes (`Program.Main`, `BotHostCommand.
//! TryLockInstallation`, `BotTokenLock.TryAcquire`) and the focus of the window that already runs.

use std::io;

/// The mutex of the window and of `boulder bot` (`"TotTrebuchet"`): shared by all editions, the window or the bot
/// host, never both.
pub const INSTALLATION_MUTEX_NAME: &str = "TotTrebuchet";

/// Argument of a self restart (`AppConstants.RestartArg`): it bypasses the single instance check, the old process may
/// still hold the mutex.
pub const RESTART_ARG: &str = "--restart";

/// `BotTokenLock`: the machine-wide mutex of one bot token, named after the token's fingerprint
/// (`Global\Trebuchet.DiscordBot.<fingerprint>`; the fingerprint is computed by the bot crate).
pub fn bot_token_mutex_name(fingerprint: &str) -> String {
    format!(r"Global\Trebuchet.DiscordBot.{fingerprint}")
}

/// `Program.Main`: this process may open its window when it created the installation mutex or was started as a
/// restart.
pub fn may_start<S: AsRef<str>>(created_new: bool, args: &[S]) -> bool {
    created_new || args.iter().any(|a| a.as_ref() == RESTART_ARG)
}

/// A named mutex held by this process. Only its existence counts (nobody waits for it); dropping it releases it.
///
/// Windows: a kernel mutex (`Global\` names are machine-wide, others per session). Linux: an advisory `flock` on
/// `<temp>/trebuchet-<name>.lock` (what .NET does for named mutexes on Unix, in its own folder).
#[derive(Debug)]
pub struct NamedMutex {
    #[cfg(windows)]
    _handle: std::os::windows::io::OwnedHandle,
    #[cfg(unix)]
    _file: std::fs::File,
}

impl NamedMutex {
    /// `new Mutex(…, name, out createdNew)`: `Ok(Some)` when this call created it, `Ok(None)` when another holder
    /// has it. On Windows an existing mutex of another user or elevation level is an `ERROR_ACCESS_DENIED` error
    /// (`BotHostCommand.TryLockInstallation` treats every error as "held").
    pub fn try_acquire(name: &str) -> io::Result<Option<Self>> {
        #[cfg(windows)]
        return Ok(crate::win::mutex::create(name)?.map(|handle| Self { _handle: handle }));
        #[cfg(unix)]
        {
            let path = lock_file_path(name);
            let file = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(path)?;
            Ok(crate::unix::lock::try_lock_exclusive(&file)?.then_some(Self { _file: file }))
        }
        #[cfg(not(any(windows, unix)))]
        {
            let _ = name;
            Err(crate::unsupported("Named mutexes"))
        }
    }
}

/// The lock file of a mutex name: unsafe characters (the `\` of `Global\`) become `_`.
#[cfg(unix)]
fn lock_file_path(name: &str) -> std::path::PathBuf {
    let safe: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    std::env::temp_dir().join(format!("trebuchet-{safe}.lock"))
}

/// The second start of `Program.Main`: brings the window of the running instance (same program, another process) to
/// the front. False when none was found or outside Windows.
pub fn focus_running_instance() -> bool {
    crate::process::focus_other_instance()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(bot_token_mutex_name("0123456789ABCDEF"), r"Global\Trebuchet.DiscordBot.0123456789ABCDEF");
        assert!(may_start::<&str>(true, &[]));
        assert!(!may_start(false, &["--live"]));
        assert!(may_start(false, &["--live", "--restart"]));
    }

    #[test]
    fn a_mutex_has_one_holder_at_a_time() {
        let name = format!("TrebuchetOsTest.{}.{}", std::process::id(), uuid::Uuid::new_v4().simple());
        let first = NamedMutex::try_acquire(&name).unwrap();
        assert!(first.is_some(), "created new");
        assert!(NamedMutex::try_acquire(&name).unwrap().is_none(), "held by the first");
        drop(first);
        assert!(NamedMutex::try_acquire(&name).unwrap().is_some(), "free again after the drop");
    }

    #[cfg(unix)]
    #[test]
    fn global_names_become_file_names() {
        let path = lock_file_path(r"Global\Trebuchet.DiscordBot.ABC");
        assert_eq!(path.file_name().unwrap(), "trebuchet-Global_Trebuchet.DiscordBot.ABC.lock");
    }
}
