//! Secrets protected for the current Windows user (DPAPI), as the Discord bot keeps its token and webhook URLs
//! (`DpapiSecretProtector`, `BotTokenStore.Save`, `BotWebhookStore.Save` in `TrebuchetLib/DiscordBot`).
//!
//! A protected file is useless on another Windows account, another computer and for any program that merely reads
//! it. Files written by the C# version are read back unchanged: same API, same scope, same entropy.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Entropy of the bot token and the webhook files (`"Trebuchet.DiscordBot.Token.v1"` in UTF-8).
pub const BOT_TOKEN_ENTROPY: &[u8] = b"Trebuchet.DiscordBot.Token.v1";

/// `ProtectedData.Protect(data, entropy, DataProtectionScope.CurrentUser)`. Unsupported outside Windows.
pub fn protect(data: &[u8], entropy: &[u8]) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    return crate::win::dpapi::crypt(data, entropy, true);
    #[cfg(not(windows))]
    {
        let _ = (data, entropy);
        Err(crate::unsupported("DPAPI"))
    }
}

/// `ProtectedData.Unprotect(data, entropy, DataProtectionScope.CurrentUser)`. Fails for data of another user, another
/// entropy or a damaged file. Unsupported outside Windows.
pub fn unprotect(data: &[u8], entropy: &[u8]) -> io::Result<Vec<u8>> {
    #[cfg(windows)]
    return crate::win::dpapi::crypt(data, entropy, false);
    #[cfg(not(windows))]
    {
        let _ = (data, entropy);
        Err(crate::unsupported("DPAPI"))
    }
}

/// `ISecretProtector`: how a store encrypts its file. Tests use their own.
pub trait SecretProtector: Send + Sync {
    /// Encrypts for the file.
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>>;
    /// Decrypts what [`SecretProtector::protect`] wrote.
    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>>;
}

/// `DpapiSecretProtector`: DPAPI for the current user with a fixed entropy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DpapiProtector {
    entropy: Vec<u8>,
}

impl DpapiProtector {
    /// A protector with this entropy.
    pub fn new(entropy: impl Into<Vec<u8>>) -> Self {
        Self { entropy: entropy.into() }
    }

    /// The protector of the bot token and the webhook files ([`BOT_TOKEN_ENTROPY`]).
    pub fn bot_token() -> Self {
        Self::new(BOT_TOKEN_ENTROPY)
    }

    /// The default protector of the stores: DPAPI on Windows, none elsewhere (`OperatingSystem.IsWindows() ? new
    /// DpapiSecretProtector() : null`; without it the token only comes from the environment).
    pub fn platform_default() -> Option<Self> {
        cfg!(windows).then(Self::bot_token)
    }
}

impl SecretProtector for DpapiProtector {
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        protect(data, &self.entropy)
    }

    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        unprotect(data, &self.entropy)
    }
}

/// The temporary file next to `path`: the full file name plus `.tmp` (`_path + ".tmp"`).
pub fn temp_path(path: &Path) -> PathBuf {
    let mut name = OsString::from(path.as_os_str());
    name.push(".tmp");
    PathBuf::from(name)
}

/// Writes `bytes` to `<path>.tmp` and moves it over `path` (a crash during the write never leaves half a file). The
/// folder is created when missing.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
        fs::create_dir_all(folder)?;
    }
    let temp = temp_path(path);
    fs::write(&temp, bytes)?;
    fs::rename(&temp, path)
}

/// Protects `secret` and writes it with [`write_atomic`] (`BotTokenStore.Save` after the validation).
pub fn write_protected(path: &Path, secret: &[u8], protector: &dyn SecretProtector) -> io::Result<()> {
    let protected = protector.protect(secret)?;
    write_atomic(path, &protected)
}

/// Reads and unprotects a file written by [`write_protected`] (or by the C# version).
pub fn read_protected(path: &Path, protector: &dyn SecretProtector) -> io::Result<Vec<u8>> {
    protector.unprotect(&fs::read(path)?)
}

/// `BotTokenStore.Delete`: removes the file and a left-over temporary file.
pub fn delete_protected(path: &Path) -> io::Result<()> {
    for file in [path.to_path_buf(), temp_path(path)] {
        match fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reversible stand-in for DPAPI.
    struct Xor;

    impl SecretProtector for Xor {
        fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
            Ok(data.iter().map(|b| b ^ 0x5A).collect())
        }

        fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
            self.protect(data)
        }
    }

    #[test]
    fn protected_files_are_written_atomically_and_deleted_with_their_temp_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("discord-bot.live.token");
        write_protected(&path, b"secret", &Xor).unwrap();
        assert_ne!(fs::read(&path).unwrap(), b"secret");
        assert!(!temp_path(&path).exists());
        assert_eq!(read_protected(&path, &Xor).unwrap(), b"secret");
        write_protected(&path, b"second", &Xor).unwrap();
        assert_eq!(read_protected(&path, &Xor).unwrap(), b"second", "an existing file is replaced");
        fs::write(temp_path(&path), b"left over").unwrap();
        delete_protected(&path).unwrap();
        assert!(!path.exists() && !temp_path(&path).exists());
        delete_protected(&path).unwrap();
    }

    #[test]
    fn temp_path_appends_to_the_full_name() {
        assert_eq!(temp_path(Path::new("a/b.audit-webhook")), PathBuf::from("a/b.audit-webhook.tmp"));
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip_with_entropy() {
        let protector = DpapiProtector::bot_token();
        for secret in [&b"token-value"[..], b""] {
            let protected = protector.protect(secret).unwrap();
            assert_ne!(protected, secret);
            assert_eq!(protector.unprotect(&protected).unwrap(), secret);
        }
        let protected = protector.protect(b"token-value").unwrap();
        assert!(DpapiProtector::new(b"other".to_vec()).unprotect(&protected).is_err(), "entropy matters");
    }

    #[cfg(not(windows))]
    #[test]
    fn dpapi_is_unsupported_outside_windows() {
        assert_eq!(protect(b"x", BOT_TOKEN_ENTROPY).unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(unprotect(b"x", BOT_TOKEN_ENTROPY).unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert_eq!(DpapiProtector::platform_default(), None);
    }
}
