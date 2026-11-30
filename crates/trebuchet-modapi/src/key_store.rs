//! The key of the Mod API (`ModApiKeyStore`): like the bot token it is not part of the settings, of exports or of
//! backups. It sits protected for the current Windows user (DPAPI, an entropy of its own) in its own file, is never
//! shown again after saving and never logged.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use trebuchet_discord::token::redactor;

/// Entropy of the key file (`"Trebuchet.ModApi.Key.v1"`), not the one of the bot token.
pub const KEY_ENTROPY: &[u8] = b"Trebuchet.ModApi.Key.v1";

/// Protects the key on disk (`ISecretProtector`).
pub trait KeyProtector: Send + Sync {
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>>;
    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>>;
}

/// Windows data protection for the current user (`ModApiDpapiProtector`).
pub struct DpapiProtector;

impl KeyProtector for DpapiProtector {
    fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        trebuchet_os::dpapi::protect(data, KEY_ENTROPY)
    }

    fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
        trebuchet_os::dpapi::unprotect(data, KEY_ENTROPY)
    }
}

/// Why a key was not saved.
#[derive(Debug, thiserror::Error)]
pub enum KeySaveError {
    /// Not a key the API accepts.
    #[error("This is not a Mod API key.")]
    Invalid,
    /// No protection on this system (only Windows has DPAPI).
    #[error("The key can not be stored safely on this system.")]
    Unsupported,
    #[error("{0}")]
    Io(io::Error),
}

#[derive(Clone)]
pub struct ModApiKeyStore {
    path: PathBuf,
    protector: Option<Arc<dyn KeyProtector>>,
}

impl ModApiKeyStore {
    /// The store of `path` with DPAPI on Windows; elsewhere a key can not be saved (as in the C# version).
    pub fn new(path: impl Into<PathBuf>) -> Self {
        let protector: Option<Arc<dyn KeyProtector>> =
            if cfg!(windows) { Some(Arc::new(DpapiProtector)) } else { None };
        Self { path: path.into(), protector }
    }

    pub fn with_protector(path: impl Into<PathBuf>, protector: Arc<dyn KeyProtector>) -> Self {
        Self { path: path.into(), protector: Some(protector) }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn has_key(&self) -> bool {
        self.path.is_file()
    }

    pub fn can_save(&self) -> bool {
        self.protector.is_some()
    }

    /// Saves the key (trimmed); a temp file and a swap, so a crash never leaves half a key.
    pub fn save(&self, input: &str) -> Result<(), KeySaveError> {
        let key = crate::rules::normalize_key(input).ok_or(KeySaveError::Invalid)?;
        let protector = self.protector.as_ref().ok_or(KeySaveError::Unsupported)?;
        let data = protector.protect(key.as_bytes()).map_err(KeySaveError::Io)?;
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder).map_err(KeySaveError::Io)?;
        }
        let temp = self.temp_path();
        fs::write(&temp, data).map_err(KeySaveError::Io)?;
        fs::rename(&temp, &self.path).map_err(KeySaveError::Io)?;
        redactor::register_secret(&key);
        Ok(())
    }

    /// The key; `None` when none is set or it can not be read (other user, damaged file).
    pub fn load(&self) -> Option<String> {
        let protector = self.protector.as_ref()?;
        let data = fs::read(&self.path).ok()?;
        let text = String::from_utf8(protector.unprotect(&data).ok()?).ok()?;
        let key = crate::rules::normalize_key(&text)?;
        redactor::register_secret(&key);
        Some(key)
    }

    pub fn delete(&self) -> io::Result<()> {
        for path in [self.path.clone(), self.temp_path()] {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }

    fn temp_path(&self) -> PathBuf {
        let mut name = self.path.as_os_str().to_owned();
        name.push(".tmp");
        PathBuf::from(name)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Turns the bytes around and marks them: enough to see that the file holds no clear text.
    pub struct FakeProtector;

    impl KeyProtector for FakeProtector {
        fn protect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
            Ok([b"P:".as_slice(), &data.iter().rev().map(|b| b ^ 0x5a).collect::<Vec<_>>()].concat())
        }

        fn unprotect(&self, data: &[u8]) -> io::Result<Vec<u8>> {
            let rest = data.strip_prefix(b"P:").ok_or_else(|| io::Error::other("not protected"))?;
            Ok(rest.iter().rev().map(|b| b ^ 0x5a).collect())
        }
    }

    pub const KEY: &str = "Xy0_-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789ab";

    #[test]
    fn the_key_is_stored_protected() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("modapi.enhanced.key");
        let store = ModApiKeyStore::with_protector(&path, Arc::new(FakeProtector));
        assert!(!store.has_key() && store.load().is_none(), "no key at first");
        assert!(matches!(store.save("too short"), Err(KeySaveError::Invalid)), "a wrong key is refused");
        assert!(!store.has_key());
        store.save(&format!("  {KEY}\n")).unwrap();
        assert!(store.has_key() && store.load().as_deref() == Some(KEY), "the key comes back, trimmed");
        let raw = fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&raw).contains(&KEY[..20]), "the file holds no clear text");
        assert!(!dir.path().join("modapi.enhanced.key.tmp").exists());
        fs::write(&path, b"damaged").unwrap();
        assert!(store.load().is_none(), "a damaged file is no key");
        store.delete().unwrap();
        assert!(!store.has_key(), "the key can be removed");
        store.delete().unwrap();

        if !cfg!(windows) {
            let plain = ModApiKeyStore::new(dir.path().join("x.key"));
            assert!(!plain.can_save() && matches!(plain.save(KEY), Err(KeySaveError::Unsupported)));
        }
    }
}
