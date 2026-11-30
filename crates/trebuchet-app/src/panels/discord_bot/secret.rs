//! A write-only secret of the panel: the bot token and the three webhooks (port of `SecretField`, `ISecretStore`,
//! `BotTokenSecretStore` and `BotWebhookSecretStore`). The masked input is handed over only when it is saved and
//! cleared right then; the secret is never kept, never shown again and never read back from the store. Once saved, the
//! field only says so and offers to replace or remove it.

use crate::i18n::Lang;
use std::sync::Mutex;
use trebuchet_discord::secrets::{
    BotTokenStore, BotWebhookStore, EnvironmentSource, SecretError, TOKEN_ENVIRONMENT_VARIABLE,
};
use trebuchet_discord::token::{normalize_token, redactor};
use trebuchet_discord::webhook::normalize_webhook;

/// Where a [`SecretField`] keeps its secret (`ISecretStore`). Nothing here hands the secret back.
pub trait SecretAccess: Send + Sync {
    /// A secret is available (stored or from the environment).
    fn has_secret(&self) -> bool;
    /// The secret comes from an environment variable and is not managed by the field.
    fn is_from_environment(&self) -> bool;
    /// False when the secret can not be stored on this system (only the environment works).
    fn can_save(&self) -> bool;
    fn save(&self, secret: &str) -> Result<(), SecretError>;
    fn delete(&self) -> Result<(), SecretError>;
}

/// The bot token behind the field; it never loads the token (`BotTokenSecretStore`).
pub struct BotTokenSecretStore {
    store: BotTokenStore,
    environment: EnvironmentSource,
}

impl BotTokenSecretStore {
    pub fn new(store: BotTokenStore, environment: EnvironmentSource) -> Self {
        Self { store, environment }
    }
}

impl SecretAccess for BotTokenSecretStore {
    fn has_secret(&self) -> bool {
        self.store.has_token()
    }

    /// Same rule as [`BotTokenStore`]: a valid token in the variable wins over the file.
    fn is_from_environment(&self) -> bool {
        normalize_token((self.environment)(TOKEN_ENVIRONMENT_VARIABLE).as_deref()).is_some()
    }

    fn can_save(&self) -> bool {
        self.store.can_save()
    }

    fn save(&self, secret: &str) -> Result<(), SecretError> {
        self.store.save(secret)
    }

    fn delete(&self) -> Result<(), SecretError> {
        self.store.delete()
    }
}

/// A webhook URL behind the field; it never loads the URL and never comes from the environment
/// (`BotWebhookSecretStore`).
pub struct BotWebhookSecretStore(pub BotWebhookStore);

impl SecretAccess for BotWebhookSecretStore {
    fn has_secret(&self) -> bool {
        self.0.has_webhook()
    }

    fn is_from_environment(&self) -> bool {
        false
    }

    fn can_save(&self) -> bool {
        self.0.can_save()
    }

    fn save(&self, secret: &str) -> Result<(), SecretError> {
        self.0.save(secret)
    }

    fn delete(&self) -> Result<(), SecretError> {
        self.0.delete()
    }
}

/// A secret of the sample data: only whether it is set, in memory. It checks the format like the real stores.
pub struct SampleSecretStore {
    kind: SecretKind,
    set: Mutex<bool>,
}

impl SampleSecretStore {
    pub fn new(kind: SecretKind, set: bool) -> Self {
        Self { kind, set: Mutex::new(set) }
    }

    fn set(&self, value: bool) {
        if let Ok(mut set) = self.set.lock() {
            *set = value;
        }
    }
}

impl SecretAccess for SampleSecretStore {
    fn has_secret(&self) -> bool {
        self.set.lock().map(|s| *s).unwrap_or(false)
    }

    fn is_from_environment(&self) -> bool {
        false
    }

    fn can_save(&self) -> bool {
        true
    }

    fn save(&self, secret: &str) -> Result<(), SecretError> {
        match self.kind {
            SecretKind::Token if normalize_token(Some(secret)).is_none() => Err(SecretError::NotAToken),
            SecretKind::Webhook if normalize_webhook(Some(secret)).is_none() => Err(SecretError::NotAWebhook),
            _ => {
                self.set(true);
                Ok(())
            }
        }
    }

    fn delete(&self) -> Result<(), SecretError> {
        self.set(false);
        Ok(())
    }
}

/// Which texts a field shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretKind {
    Token,
    Webhook,
}

/// Why the last input was not taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretProblem {
    /// Not a token or webhook URL; nothing was saved.
    Invalid,
    /// No safe storage on this system.
    NoStorage,
    /// Writing or deleting failed (see the log).
    Failed,
}

/// What a submit or remove did (the `Saved`, `Removed` and `SaveFailed` events of the original).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretOutcome {
    Nothing,
    Saved,
    Removed,
    /// For the log only: the type of the error and its cleaned message; never the secret.
    Failed(String),
}

/// A write-only secret (`SecretField`).
pub struct SecretField {
    store: Box<dyn SecretAccess>,
    pub kind: SecretKind,
    is_set: bool,
    from_environment: bool,
    can_save: bool,
    is_editing: bool,
    problem: Option<SecretProblem>,
    /// The masked input. Taken (and so cleared) when it is submitted, cleared when the panel is shown again.
    pub input: String,
}

impl SecretField {
    pub fn new(store: Box<dyn SecretAccess>, kind: SecretKind) -> Self {
        let mut field = Self {
            store,
            kind,
            is_set: false,
            from_environment: false,
            can_save: false,
            is_editing: false,
            problem: None,
            input: String::new(),
        };
        field.refresh();
        field
    }

    /// Looks at the store again (`Refresh`).
    pub fn refresh(&mut self) {
        self.is_set = self.store.has_secret();
        self.from_environment = self.store.is_from_environment();
        self.can_save = self.store.can_save();
        // Nothing to type when the environment provides it or nothing can be stored.
        self.is_editing = self.can_save && !self.from_environment && (self.is_editing || !self.is_set);
    }

    pub fn is_set(&self) -> bool {
        self.is_set
    }

    #[cfg(test)]
    pub fn is_from_environment(&self) -> bool {
        self.from_environment
    }

    /// The input box is shown.
    pub fn is_editing(&self) -> bool {
        self.is_editing
    }

    /// A stored secret can be replaced or removed (not one from the environment).
    pub fn can_replace(&self) -> bool {
        self.is_set && !self.from_environment && self.can_save
    }

    #[cfg(test)]
    pub fn problem(&self) -> Option<SecretProblem> {
        self.problem
    }

    /// Takes the typed text: it goes to the store and nowhere else (`Submit`).
    pub fn submit(&mut self) -> SecretOutcome {
        let text = std::mem::take(&mut self.input);
        self.submit_text(&text)
    }

    fn submit_text(&mut self, text: &str) -> SecretOutcome {
        self.problem = None;
        if text.trim().is_empty() || !self.can_save || self.from_environment {
            return SecretOutcome::Nothing;
        }
        if let Err(error) = self.store.save(text) {
            return self.failed(error);
        }
        self.is_editing = false;
        self.refresh();
        SecretOutcome::Saved
    }

    pub fn start_replace(&mut self) {
        self.problem = None;
        self.is_editing = true;
    }

    pub fn cancel_replace(&mut self) {
        self.problem = None;
        self.input.clear();
        self.is_editing = !self.is_set;
    }

    /// There is something to remove (the panel asks before [`SecretField::remove`]).
    pub fn can_remove(&self) -> bool {
        self.is_set && !self.from_environment
    }

    /// Removes the secret once the user confirmed (`Remove`).
    pub fn remove(&mut self) -> SecretOutcome {
        if !self.can_remove() {
            return SecretOutcome::Nothing;
        }
        if let Err(error) = self.store.delete() {
            self.problem = Some(SecretProblem::Failed);
            return SecretOutcome::Failed(describe(&error));
        }
        self.problem = None;
        self.refresh();
        SecretOutcome::Removed
    }

    fn failed(&mut self, error: SecretError) -> SecretOutcome {
        match error {
            SecretError::NotAToken | SecretError::NotAWebhook => {
                self.problem = Some(SecretProblem::Invalid);
                SecretOutcome::Nothing
            }
            SecretError::NotSupported => {
                self.problem = Some(SecretProblem::NoStorage);
                SecretOutcome::Nothing
            }
            other => {
                self.problem = Some(SecretProblem::Failed);
                SecretOutcome::Failed(describe(&other))
            }
        }
    }

    /// "Token saved", "Webhook saved".
    pub fn saved_text(&self, l: Lang) -> &'static str {
        match self.kind {
            SecretKind::Token => l.tr("DiscordBotTokenSaved"),
            SecretKind::Webhook => l.tr("DiscordBotWebhookSaved"),
        }
    }

    /// Where the secret comes from, or why it can not be stored here (`Note`).
    pub fn note(&self, l: Lang) -> Option<String> {
        let text = match (self.kind, self.from_environment, self.can_save) {
            (SecretKind::Token, true, _) => l.tf("DiscordBotTokenFromEnvironment", &[&TOKEN_ENVIRONMENT_VARIABLE]),
            (SecretKind::Webhook, true, _) => l.tr("DiscordBotWebhookSaved").to_owned(),
            (_, false, true) => return None,
            (SecretKind::Token, false, false) => {
                l.tf("DiscordBotTokenNeedsEnvironment", &[&TOKEN_ENVIRONMENT_VARIABLE])
            }
            (SecretKind::Webhook, false, false) => l.tr("DiscordBotWebhookNeedsWindows").to_owned(),
        };
        Some(text)
    }

    /// Why the last input was not taken (`Error`).
    pub fn problem_text(&self, l: Lang) -> Option<String> {
        let problem = self.problem?;
        Some(match (self.kind, problem) {
            (SecretKind::Token, SecretProblem::Invalid) => l.tr("DiscordBotTokenInvalid").to_owned(),
            (SecretKind::Token, SecretProblem::Failed) => l.tr("DiscordBotTokenSaveFailed").to_owned(),
            (SecretKind::Webhook, SecretProblem::Invalid) => l.tr("DiscordBotWebhookInvalid").to_owned(),
            (SecretKind::Webhook, SecretProblem::Failed) => l.tr("DiscordBotWebhookSaveFailed").to_owned(),
            (_, SecretProblem::NoStorage) => self.note(l).unwrap_or_default(),
        })
    }

    /// The placeholder of the input.
    pub fn watermark(&self, l: Lang) -> &'static str {
        match self.kind {
            SecretKind::Token => l.tr("DiscordBotTokenWatermark"),
            SecretKind::Webhook => l.tr("DiscordBotWebhookWatermark"),
        }
    }
}

/// Only the kind and the cleaned message: the error never carries the secret, but nothing is left to chance.
fn describe(error: &SecretError) -> String {
    let kind = match error {
        SecretError::Io(_) => "Io",
        SecretError::Protection => "Protection",
        SecretError::NotSupported => "NotSupported",
        SecretError::NotAToken => "NotAToken",
        SecretError::NotAWebhook => "NotAWebhook",
    };
    format!("{kind}: {}", redactor::redact_str(&error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::discord_bot::editor::tests::sample_token;
    use std::sync::Arc;
    use trebuchet_discord::secrets::ScrambleSecretStore;

    /// A store that can not save safely and counts what reached it anyway.
    struct Unsafe(Mutex<u32>);

    impl SecretAccess for Unsafe {
        fn has_secret(&self) -> bool {
            false
        }
        fn is_from_environment(&self) -> bool {
            false
        }
        fn can_save(&self) -> bool {
            false
        }
        fn save(&self, _: &str) -> Result<(), SecretError> {
            if let Ok(mut saves) = self.0.lock() {
                *saves += 1;
            }
            Ok(())
        }
        fn delete(&self) -> Result<(), SecretError> {
            Ok(())
        }
    }

    #[test]
    fn the_token_is_write_only() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("bot.token");
        let token = sample_token();
        let environment = Arc::new(Mutex::new(None::<String>));
        let source = environment.clone();
        let read: EnvironmentSource = Arc::new(move |_| source.lock().ok().and_then(|e| e.clone()));
        let tokens = BotTokenStore::new(&path, Some(Arc::new(ScrambleSecretStore)), read.clone());
        let mut field = SecretField::new(Box::new(BotTokenSecretStore::new(tokens.clone(), read)), SecretKind::Token);
        let l = Lang::En;
        assert!(!field.is_set() && field.is_editing() && field.note(l).is_none(), "Without a token the input is shown");

        field.input = "not a token".into();
        assert_eq!(field.submit(), SecretOutcome::Nothing);
        assert!(field.problem() == Some(SecretProblem::Invalid) && !path.exists() && field.is_editing());
        assert!(field.input.is_empty(), "The input is cleared whatever happens");

        field.input = format!("  Bot {token}\n");
        assert_eq!(field.submit(), SecretOutcome::Saved);
        assert!(field.is_set() && !field.is_editing() && field.problem().is_none() && path.exists());
        assert_eq!(tokens.load().as_deref(), Some(token.as_str()), "The token is stored");
        let bytes = std::fs::read(&path).unwrap();
        assert!(!bytes.windows(token.len()).any(|w| w == token.as_bytes()), "The file holds no plain token");
        assert!(field.input.is_empty() && !field.saved_text(l).contains("GabcDE"), "Nothing of the field holds it");

        field.start_replace();
        assert!(field.is_editing() && field.can_replace(), "A saved token can be replaced");
        field.cancel_replace();
        assert!(!field.is_editing(), "Replacing can be cancelled");
        assert_eq!(field.remove(), SecretOutcome::Removed);
        assert!(!field.is_set() && !path.exists() && field.is_editing(), "The token can be removed");

        if let Ok(mut e) = environment.lock() {
            *e = Some(token.clone());
        }
        field.refresh();
        assert!(
            field.is_set() && field.is_from_environment() && !field.can_replace() && !field.is_editing(),
            "A token from the environment variable is shown as such and is not managed here"
        );
        assert_eq!(field.note(l), Some(l.tf("DiscordBotTokenFromEnvironment", &[&TOKEN_ENVIRONMENT_VARIABLE])));
        assert_eq!(field.remove(), SecretOutcome::Nothing, "It is not removed here");

        let unsafe_store = Arc::new(Unsafe(Mutex::new(0)));
        struct Shared(Arc<Unsafe>);
        impl SecretAccess for Shared {
            fn has_secret(&self) -> bool {
                self.0.has_secret()
            }
            fn is_from_environment(&self) -> bool {
                self.0.is_from_environment()
            }
            fn can_save(&self) -> bool {
                self.0.can_save()
            }
            fn save(&self, secret: &str) -> Result<(), SecretError> {
                self.0.save(secret)
            }
            fn delete(&self) -> Result<(), SecretError> {
                self.0.delete()
            }
        }
        let mut no_storage = SecretField::new(Box::new(Shared(unsafe_store.clone())), SecretKind::Token);
        assert!(!no_storage.is_editing());
        assert_eq!(no_storage.note(l), Some(l.tf("DiscordBotTokenNeedsEnvironment", &[&TOKEN_ENVIRONMENT_VARIABLE])));
        no_storage.input = token;
        assert_eq!(no_storage.submit(), SecretOutcome::Nothing);
        assert_eq!(*unsafe_store.0.lock().unwrap(), 0, "Nothing is stored where it can not be stored safely");
    }

    #[test]
    fn webhooks_are_write_only_and_never_from_the_environment() {
        let root = tempfile::tempdir().unwrap();
        let store = BotWebhookStore::new(root.path().join("bot.audit-webhook"), Some(Arc::new(ScrambleSecretStore)));
        let secret = BotWebhookSecretStore(store.clone());
        assert!(!secret.has_secret() && !secret.is_from_environment() && secret.can_save());
        let mut field = SecretField::new(Box::new(secret), SecretKind::Webhook);
        field.input =
            "https://discord.com/api/webhooks/123456789012345678/abcdefghijklmnopqrstuvwxyz0123456789ABCD".into();
        assert_eq!(field.submit(), SecretOutcome::Saved);
        assert!(field.is_set() && store.load().is_some(), "The webhook is saved through the field");
        field.start_replace();
        field.input = "https://example.org/not-a-webhook".into();
        assert_eq!(field.submit(), SecretOutcome::Nothing);
        assert_eq!(field.problem_text(Lang::En).as_deref(), Some(Lang::En.tr("DiscordBotWebhookInvalid")));
        assert_eq!(field.remove(), SecretOutcome::Removed);
        assert!(!field.is_set() && !store.has_webhook(), "The field can remove it");
    }

    #[test]
    fn sample_secrets_stay_in_memory() {
        let mut field = SecretField::new(Box::new(SampleSecretStore::new(SecretKind::Token, true)), SecretKind::Token);
        assert!(field.is_set() && field.can_replace() && !field.is_editing());
        field.start_replace();
        field.input = "nope".into();
        assert_eq!(field.submit(), SecretOutcome::Nothing);
        assert_eq!(field.problem(), Some(SecretProblem::Invalid));
        assert_eq!(field.remove(), SecretOutcome::Removed);
        assert!(!field.is_set() && field.is_editing());
    }
}
