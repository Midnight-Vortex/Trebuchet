//! The format of a bot token, its fingerprint and how tokens are kept out of logs (port of `BotToken.cs`).

use regex::Regex;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

static TOKEN_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{20,}$").expect("token pattern")
});
static TOKEN_SEARCH_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"[A-Za-z0-9_-]{15,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{20,}").expect("token search pattern")
});

/// Takes what was pasted ("Bot " in front, quotes, spaces) and returns the token when it looks like one
/// (`BotToken.TryNormalize`).
pub fn normalize_token(input: Option<&str>) -> Option<String> {
    let input = input?;
    if input.trim().is_empty() {
        return None;
    }
    let mut text = input.trim().trim_matches(['"', '\'']).trim();
    if text.len() >= 4 && text.is_char_boundary(4) && text[..4].eq_ignore_ascii_case("Bot ") {
        text = text[4..].trim();
    }
    let text = text.trim_matches(['"', '\'']).trim();
    if !(50..=120).contains(&text.len()) || !TOKEN_PATTERN.is_match(text) {
        return None;
    }
    Some(text.to_string())
}

/// The same token gives the same name; the token itself can not be read back from it (`BotToken.Fingerprint`): the first
/// eight bytes of its SHA-256, as upper case hex.
pub fn token_fingerprint(token: &str) -> String {
    let hash = Sha256::digest(token.as_bytes());
    hash[..8].iter().map(|b| format!("{b:02X}")).collect()
}

/// The name of the machine wide lock of a token: one bot per token (`BotTokenLock`, a global Windows mutex). The OS layer
/// takes the real mutex under this name.
pub fn token_lock_name(token: &str) -> String {
    format!("Global\\Trebuchet.DiscordBot.{}", token_fingerprint(token))
}

/// Removes tokens and other registered secrets from texts before they reach a log or a message (port of
/// `BotLogRedactor`).
pub mod redactor {
    use super::*;

    /// What a removed secret is replaced with.
    pub const REPLACEMENT: &str = "[token removed]";

    static KNOWN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

    /// The token (or webhook) in use is removed even if it does not look like a token (`RegisterSecret`).
    pub fn register_secret(secret: &str) {
        if secret.is_empty() {
            return;
        }
        if let Ok(mut known) = KNOWN.lock() {
            known.insert(secret.to_string());
        }
    }

    /// The text without any registered secret and without anything that looks like a token (`Redact`).
    pub fn redact(text: Option<&str>) -> String {
        let Some(text) = text.filter(|t| !t.is_empty()) else {
            return String::new();
        };
        let known: Vec<String> = KNOWN.lock().map(|k| k.iter().cloned().collect()).unwrap_or_default();
        let mut text = text.to_string();
        for secret in known {
            if text.contains(&secret) {
                text = text.replace(&secret, REPLACEMENT);
            }
        }
        TOKEN_SEARCH_PATTERN.replace_all(&text, REPLACEMENT).into_owned()
    }

    /// Shorthand of [`redact`] for a plain text.
    pub fn redact_str(text: &str) -> String {
        redact(Some(text))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Made up, put together at run time so secret scanners do not take the source for a real token. A different token
    /// every time: the lock of a token is a machine wide name.
    pub(crate) fn sample_token() -> String {
        let mut random = [0u8; 4];
        getrandom::fill(&mut random).expect("random");
        let suffix: String = random.iter().map(|b| format!("{b:02x}")).collect();
        ["MTIzNDU2Nzg5MDEyMzQ1Njc4", "GabcDE", &format!("abcdefghijklmnopqrstuvwxyz0123456789ABCD{suffix}")].join(".")
    }

    #[test]
    fn tokens_are_recognized_and_redacted() {
        let token = sample_token();
        assert!(normalize_token(Some("abc")).is_none());
        assert!(normalize_token(None).is_none());
        assert!(normalize_token(Some(&format!("{token} x"))).is_none());
        assert!(normalize_token(Some(&"a".repeat(130))).is_none());
        assert_eq!(normalize_token(Some(&format!("  {token}\n"))).as_deref(), Some(token.as_str()));
        assert_eq!(normalize_token(Some(&format!("Bot \"{token}\""))).as_deref(), Some(token.as_str()));
        let other = token.replace("GabcDE", "GzzzZZ");
        let fingerprint = token_fingerprint(&token);
        assert!(!fingerprint.contains("GabcDE") && fingerprint == token_fingerprint(&token));
        assert_ne!(fingerprint, token_fingerprint(&other));
        assert_eq!(fingerprint.len(), 16);
        assert!(token_lock_name(&token).starts_with("Global\\Trebuchet.DiscordBot."));
        redactor::register_secret("short-secret-value");
        assert_eq!(
            redactor::redact(Some(&format!("login {token} failed, short-secret-value too"))),
            format!("login {} failed, {} too", redactor::REPLACEMENT, redactor::REPLACEMENT)
        );
        assert_eq!(redactor::redact(None), "");
        assert_eq!(redactor::redact(Some("nothing here")), "nothing here");
    }
}
