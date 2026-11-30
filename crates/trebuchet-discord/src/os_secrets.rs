//! The OS side of the secrets: Windows DPAPI for the token and the webhooks (current user, [`SECRET_ENTROPY`]) and the
//! machine wide named mutex of one bot per token (`BotTokenLock`), from `trebuchet-os`. Other systems have no DPAPI:
//! there the token comes from `TREBUCHET_DISCORD_TOKEN` and the lock is the advisory file lock of `trebuchet-os`.

use crate::secrets::{BotLockGuard, BotTokenLocks, SECRET_ENTROPY, SecretError, SecretStore};

/// [`SecretStore`] on Windows DPAPI (`DpapiSecretProtector`); elsewhere every call fails, as `DataProtection`
/// does outside Windows.
#[derive(Debug, Default, Clone, Copy)]
pub struct DpapiSecretStore;

impl SecretStore for DpapiSecretStore {
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError> {
        trebuchet_os::dpapi::protect(data, SECRET_ENTROPY.as_bytes()).map_err(|_| SecretError::Protection)
    }

    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError> {
        trebuchet_os::dpapi::unprotect(data, SECRET_ENTROPY.as_bytes()).map_err(|_| SecretError::Protection)
    }
}

/// [`BotTokenLocks`] on the named mutexes of `trebuchet-os` (`Global\Trebuchet.DiscordBot.<fingerprint>`). An error
/// (e.g. a mutex of another user) counts as held, as `BotTokenLock.TryAcquire` treats it.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsTokenLocks;

impl BotTokenLocks for OsTokenLocks {
    fn try_acquire(&self, name: &str) -> Option<BotLockGuard> {
        match trebuchet_os::instance::NamedMutex::try_acquire(name) {
            Ok(Some(mutex)) => Some(BotLockGuard::new(Box::new(mutex))),
            Ok(None) => None,
            Err(e) => {
                tracing::warn!("the lock of the bot token could not be taken: {e}");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holder_per_token_lock() {
        let name = format!("trebuchet-test-{}", std::process::id());
        let first = OsTokenLocks.try_acquire(&name);
        assert!(first.is_some());
        drop(first);
        assert!(OsTokenLocks.try_acquire(&name).is_some(), "released when dropped");
    }

    #[cfg(windows)]
    #[test]
    fn dpapi_round_trip() {
        let protected = DpapiSecretStore.protect(b"secret").unwrap();
        assert_ne!(protected, b"secret");
        assert_eq!(DpapiSecretStore.unprotect(&protected).unwrap(), b"secret");
    }
}
