//! The secrets of the bot: the token and the three webhook URLs, each in its own protected file, and the lock that lets
//! only one bot run per token (port of `BotTokenStore.cs`, `BotWebhookStore`, `BotWebhooks` and `BotTokenLock`).
//!
//! The protection itself is the OS layer's: on Windows DPAPI for the current user with the entropy
//! [`SECRET_ENTROPY`]. It plugs in through [`SecretStore`]. Without one (other systems) nothing is ever written as plain
//! text: the token then only comes from the environment variable [`TOKEN_ENVIRONMENT_VARIABLE`].

use crate::token::{normalize_token, redactor};
use crate::webhook::{normalize_webhook, register_webhook_secret};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

/// The entropy of the DPAPI protection (`DpapiSecretProtector.Entropy`), as UTF-8 bytes.
pub const SECRET_ENTROPY: &str = "Trebuchet.DiscordBot.Token.v1";

/// The environment variable a token may come from (`BotTokenStore.EnvironmentVariable`). It wins over the file.
pub const TOKEN_ENVIRONMENT_VARIABLE: &str = "TREBUCHET_DISCORD_TOKEN";

/// What can go wrong with a secret file.
#[derive(Debug, thiserror::Error)]
pub enum SecretError {
    /// The input is no bot token.
    #[error("This is not a Discord bot token.")]
    NotAToken,
    /// The input is no webhook URL.
    #[error("This is not a Discord webhook URL.")]
    NotAWebhook,
    /// No protection on this system: use the environment variable.
    #[error("The secret can not be stored here, set {TOKEN_ENVIRONMENT_VARIABLE}.")]
    NotSupported,
    /// The protection failed (other user, damaged data).
    #[error("The secret could not be protected or read.")]
    Protection,
    /// Reading or writing the file failed.
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// Encrypts and decrypts a secret for its file (port of `ISecretProtector`). The OS crate implements it with Windows DPAPI
/// (current user, [`SECRET_ENTROPY`]); the tests use [`ScrambleSecretStore`].
pub trait SecretStore: Send + Sync {
    /// Protects the bytes of a secret.
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError>;
    /// Reads protected bytes back. Fails for another user or damaged data.
    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError>;
}

/// A reversible scramble for tests and development only (the `ReversingProtector` of the C# checks). It is no protection.
#[derive(Debug, Default, Clone, Copy)]
pub struct ScrambleSecretStore;

impl SecretStore for ScrambleSecretStore {
    fn protect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError> {
        Ok(data.iter().rev().map(|b| b ^ 0x5A).collect())
    }

    fn unprotect(&self, data: &[u8]) -> Result<Vec<u8>, SecretError> {
        if data.len() < 8 {
            return Err(SecretError::Protection);
        }
        Ok(data.iter().map(|b| b ^ 0x5A).rev().collect())
    }
}

/// Reads an environment variable (`Func<string, string?>`), replaced in tests.
pub type EnvironmentSource = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// The process environment.
pub fn process_environment() -> EnvironmentSource {
    Arc::new(|name| std::env::var(name).ok())
}

/// Writes through a temporary file and swaps it in: a crash during the write must not leave half a secret.
fn write_swapped(path: &Path, bytes: &[u8]) -> Result<(), SecretError> {
    if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
        std::fs::create_dir_all(folder)?;
    }
    let temp = temp_path(path);
    std::fs::write(&temp, bytes)?;
    std::fs::rename(&temp, path)?;
    Ok(())
}

fn temp_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".tmp");
    PathBuf::from(name)
}

fn delete_with_temp(path: &Path) -> Result<(), SecretError> {
    for file in [path.to_path_buf(), temp_path(path)] {
        if file.exists() {
            std::fs::remove_file(file)?;
        }
    }
    Ok(())
}

/// The bot token (port of `BotTokenStore`): not part of the settings, of exports or of backups, protected in its own
/// file, never shown again after saving and never logged.
#[derive(Clone)]
pub struct BotTokenStore {
    path: PathBuf,
    protector: Option<Arc<dyn SecretStore>>,
    environment: EnvironmentSource,
}

impl BotTokenStore {
    /// A store for the file at `path`. Without a protector the token can only come from the environment.
    pub fn new(
        path: impl Into<PathBuf>,
        protector: Option<Arc<dyn SecretStore>>,
        environment: EnvironmentSource,
    ) -> Self {
        Self { path: path.into(), protector, environment }
    }

    /// The file of the token.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A token is stored in the file, or comes from the environment (`HasToken`).
    pub fn has_token(&self) -> bool {
        self.path.exists() || self.environment_token().is_some()
    }

    /// A token can be stored here (`CanSave`).
    pub fn can_save(&self) -> bool {
        self.protector.is_some()
    }

    /// Stores what was pasted when it is a token (`Save`).
    pub fn save(&self, input: &str) -> Result<(), SecretError> {
        let token = normalize_token(Some(input)).ok_or(SecretError::NotAToken)?;
        let protector = self.protector.as_ref().ok_or(SecretError::NotSupported)?;
        let protected = protector.protect(token.as_bytes())?;
        write_swapped(&self.path, &protected)?;
        redactor::register_secret(&token);
        Ok(())
    }

    /// The token, `None` when none is set or it can not be read (other user, damaged file) (`Load`). The environment
    /// variable wins.
    pub fn load(&self) -> Option<String> {
        let mut token = self.environment_token();
        if token.is_none()
            && let Some(protector) = &self.protector
            && self.path.exists()
        {
            token = std::fs::read(&self.path)
                .ok()
                .and_then(|bytes| protector.unprotect(&bytes).ok())
                .and_then(|plain| String::from_utf8(plain).ok())
                .and_then(|text| normalize_token(Some(&text)));
        }
        if let Some(token) = &token {
            redactor::register_secret(token);
        }
        token
    }

    /// Removes the token file (`Delete`).
    pub fn delete(&self) -> Result<(), SecretError> {
        delete_with_temp(&self.path)
    }

    fn environment_token(&self) -> Option<String> {
        normalize_token((self.environment)(TOKEN_ENVIRONMENT_VARIABLE).as_deref())
    }
}

/// A webhook URL, kept like the token (port of `BotWebhookStore`): anybody with it can write into its channel.
#[derive(Clone)]
pub struct BotWebhookStore {
    path: PathBuf,
    protector: Option<Arc<dyn SecretStore>>,
}

/// Where a log reads its webhook from, again and again (`Func<string?>`).
pub type WebhookSource = Arc<dyn Fn() -> Option<String> + Send + Sync>;

impl BotWebhookStore {
    /// A store for the file at `path`.
    pub fn new(path: impl Into<PathBuf>, protector: Option<Arc<dyn SecretStore>>) -> Self {
        Self { path: path.into(), protector }
    }

    /// The file of the webhook.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A webhook is saved (`HasWebhook`).
    pub fn has_webhook(&self) -> bool {
        self.path.exists()
    }

    /// A webhook can be stored here (`CanSave`).
    pub fn can_save(&self) -> bool {
        self.protector.is_some()
    }

    /// Stores what was pasted when it is a webhook URL (`Save`).
    pub fn save(&self, input: &str) -> Result<(), SecretError> {
        let normalized = normalize_webhook(Some(input)).ok_or(SecretError::NotAWebhook)?;
        let protector = self.protector.as_ref().ok_or(SecretError::NotSupported)?;
        let protected = protector.protect(normalized.url.as_bytes())?;
        write_swapped(&self.path, &protected)?;
        register_webhook_secret(&normalized.url);
        Ok(())
    }

    /// The URL, `None` when none is set or it can not be read (`Load`).
    pub fn load(&self) -> Option<String> {
        let protector = self.protector.as_ref()?;
        if !self.path.exists() {
            return None;
        }
        let bytes = std::fs::read(&self.path).ok()?;
        let text = String::from_utf8(protector.unprotect(&bytes).ok()?).ok()?;
        let normalized = normalize_webhook(Some(&text))?;
        register_webhook_secret(&normalized.url);
        Some(normalized.url)
    }

    /// The webhook as a log reads it again and again (`AsSource`). A file that exists but can not be read (another Windows
    /// user, a damaged file) is told once, at the second look in a row.
    pub fn as_source(&self, name: &str) -> WebhookSource {
        let store = self.clone();
        let name = name.to_string();
        let failures = Arc::new(AtomicU32::new(0));
        Arc::new(move || {
            if let Some(url) = store.load() {
                failures.store(0, Ordering::Relaxed);
                return Some(url);
            }
            if store.has_webhook() && failures.fetch_add(1, Ordering::Relaxed) + 1 == 2 {
                tracing::warn!(
                    "Discord bot: the {name} webhook is saved but can not be read here (another Windows user, or a damaged file): save it again in the settings"
                );
            }
            None
        })
    }

    /// Removes the webhook file (`Delete`).
    pub fn delete(&self) -> Result<(), SecretError> {
        delete_with_temp(&self.path)
    }
}

/// The files next to the token (port of `BotWebhooks.ForTokenPath`): the three webhooks, the remembered mod versions and
/// the picture of the bot account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotSecretPaths {
    /// `discord-bot.<edition>.audit-webhook`.
    pub audit_webhook: PathBuf,
    /// `discord-bot.<edition>.community-webhook`.
    pub community_webhook: PathBuf,
    /// `discord-bot.<edition>.modupdates-webhook`.
    pub mod_updates_webhook: PathBuf,
    /// `discord-bot.<edition>.mod-versions` (not a secret).
    pub mod_versions: PathBuf,
    /// `discord-bot.<edition>.identity` (not a secret).
    pub identity: PathBuf,
}

impl BotSecretPaths {
    /// The files next to the file of the token (same folder, same edition).
    pub fn for_token_path(token_path: &Path) -> Self {
        Self {
            audit_webhook: token_path.with_extension("audit-webhook"),
            community_webhook: token_path.with_extension("community-webhook"),
            mod_updates_webhook: token_path.with_extension("modupdates-webhook"),
            mod_versions: token_path.with_extension("mod-versions"),
            identity: token_path.with_extension("identity"),
        }
    }
}

/// The three webhook stores of the bot (port of `BotWebhooks`).
#[derive(Clone)]
pub struct BotWebhooks {
    /// The audit channel.
    pub audit: BotWebhookStore,
    /// The community channel.
    pub community: BotWebhookStore,
    /// The mod update channel.
    pub mod_updates: BotWebhookStore,
    /// Where the files are.
    pub paths: BotSecretPaths,
}

impl BotWebhooks {
    /// The stores next to the token file.
    pub fn for_token_path(token_path: &Path, protector: Option<Arc<dyn SecretStore>>) -> Self {
        let paths = BotSecretPaths::for_token_path(token_path);
        Self {
            audit: BotWebhookStore::new(&paths.audit_webhook, protector.clone()),
            community: BotWebhookStore::new(&paths.community_webhook, protector.clone()),
            mod_updates: BotWebhookStore::new(&paths.mod_updates_webhook, protector),
            paths,
        }
    }
}

/// Holds a lock until it is dropped.
pub struct BotLockGuard(#[allow(dead_code)] Box<dyn Send + Sync>);

impl BotLockGuard {
    /// Wraps whatever keeps the lock (a mutex handle of the OS, a file).
    pub fn new(holder: Box<dyn Send + Sync>) -> Self {
        Self(holder)
    }
}

/// One bot per token (port of `BotTokenLock`). The OS crate takes a machine wide named mutex
/// ([`crate::token::token_lock_name`], `Global\Trebuchet.DiscordBot.<fingerprint>`); [`ProcessTokenLocks`] is the
/// in-process stand-in.
pub trait BotTokenLocks: Send + Sync {
    /// The lock of this name, `None` when another bot holds it.
    fn try_acquire(&self, name: &str) -> Option<BotLockGuard>;
}

static PROCESS_LOCKS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// Named locks within this process (tests, and other systems until the OS layer gives a machine wide one).
#[derive(Debug, Default, Clone, Copy)]
pub struct ProcessTokenLocks;

struct ProcessLock(String);

impl Drop for ProcessLock {
    fn drop(&mut self) {
        if let Ok(mut locks) = PROCESS_LOCKS.lock() {
            locks.remove(&self.0);
        }
    }
}

impl BotTokenLocks for ProcessTokenLocks {
    fn try_acquire(&self, name: &str) -> Option<BotLockGuard> {
        let mut locks = PROCESS_LOCKS.lock().ok()?;
        if !locks.insert(name.to_string()) {
            return None;
        }
        Some(BotLockGuard::new(Box::new(ProcessLock(name.to_string()))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::tests::sample_token;
    use crate::token::token_lock_name;

    fn no_environment() -> EnvironmentSource {
        Arc::new(|_| None)
    }

    #[test]
    fn the_token_is_stored_protected() {
        let folder = tempfile::tempdir().unwrap();
        let token = sample_token();
        let path = folder.path().join("bot.token");
        let store = BotTokenStore::new(&path, Some(Arc::new(ScrambleSecretStore)), no_environment());
        assert!(!store.has_token() && store.load().is_none());
        store.save(&format!("Bot \"{token}\"")).unwrap();
        assert!(store.has_token() && store.load().as_deref() == Some(token.as_str()));
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()), "The token file holds no plain token");
        let empty: EnvironmentSource = Arc::new(|_| Some(String::new()));
        assert_eq!(
            BotTokenStore::new(&path, Some(Arc::new(ScrambleSecretStore)), empty).load().as_deref(),
            Some(token.as_str())
        );
        let other = token.replace("GabcDE", "GzzzZZ");
        let from_env = other.clone();
        let environment: EnvironmentSource = Arc::new(move |_| Some(from_env.clone()));
        assert_eq!(BotTokenStore::new(&path, Some(Arc::new(ScrambleSecretStore)), environment).load(), Some(other));
        std::fs::write(&path, [1, 2, 3, 4]).unwrap();
        assert!(store.load().is_none() && store.has_token(), "A token that can not be decrypted is no token");
        store.delete().unwrap();
        assert!(!store.has_token());
        assert!(matches!(store.save("not a token"), Err(SecretError::NotAToken)) && !path.exists());
        let plain = BotTokenStore::new(folder.path().join("x.token"), None, no_environment());
        assert!(matches!(plain.save(&token), Err(SecretError::NotSupported)), "Never written as plain text");
    }

    #[test]
    fn webhooks_are_stored_protected() {
        let folder = tempfile::tempdir().unwrap();
        let webhooks = BotWebhooks::for_token_path(
            &folder.path().join("discord-bot.legacy.token"),
            Some(Arc::new(ScrambleSecretStore)),
        );
        assert!(webhooks.paths.audit_webhook.ends_with("discord-bot.legacy.audit-webhook"));
        assert!(webhooks.paths.mod_versions.ends_with("discord-bot.legacy.mod-versions"));
        let hook = "https://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheChecks_0123456789-QRSTUV";
        assert!(matches!(webhooks.community.save("nonsense"), Err(SecretError::NotAWebhook)));
        webhooks.community.save(&format!(" {hook}?wait=true ")).unwrap();
        assert_eq!(webhooks.community.load().as_deref(), Some(hook));
        let source = webhooks.community.as_source("community");
        assert_eq!(source().as_deref(), Some(hook));
        std::fs::write(webhooks.community.path(), b"broken").unwrap();
        assert!(source().is_none() && source().is_none());
        webhooks.community.delete().unwrap();
        assert!(!webhooks.community.has_webhook());
    }

    #[test]
    fn one_bot_per_token() {
        let token = sample_token();
        let other = token.replace("GabcDE", "GzzzZZ");
        let locks = ProcessTokenLocks;
        {
            let first = locks.try_acquire(&token_lock_name(&token));
            assert!(first.is_some(), "The first bot gets the token");
            assert!(
                locks.try_acquire(&token_lock_name(&token)).is_none(),
                "A second bot with the same token does not start"
            );
            assert!(locks.try_acquire(&token_lock_name(&other)).is_some(), "Another token is free");
        }
        assert!(locks.try_acquire(&token_lock_name(&token)).is_some(), "The token is free again when the bot ended");
    }
}
