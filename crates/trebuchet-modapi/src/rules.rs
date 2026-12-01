//! The rules the PHP API checks, applied before anything is sent, and the cleaning of the values that go out
//! (`ModApiRules`).

use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use std::net::IpAddr;
use std::sync::LazyLock;
use url::Url;

pub const MIN_KEY_LENGTH: usize = 32;
pub const MAX_KEY_LENGTH: usize = 512;
pub const MAX_NAME_LENGTH: usize = 64;
pub const MAX_TITLE_LENGTH: usize = 128;
pub const MAX_PASSWORD_LENGTH: usize = 64;
pub const MAX_HOST_LENGTH: usize = 253;
/// Longest address of a workshop picture (`ModApiRules.MaxPreviewLength`).
pub const MAX_PREVIEW_LENGTH: usize = 512;

static SERVER_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z0-9_-]{1,32}$").expect("valid pattern"));
static KEY: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[A-Za-z0-9._~+/=-]+$").expect("valid pattern"));
static HOST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?(\.[a-zA-Z0-9]([a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?)*$")
        .expect("valid pattern")
});

/// Why a push address is not used (`ModApiUrlProblem`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlProblem {
    Empty,
    Invalid,
    /// Plain http to another computer: the key would travel in clear text.
    NotHttps,
    /// A user name or password in the address.
    Credentials,
}

/// The ID of a server on the API (its key in `config.php`): a-z, 0-9, `_` and `-`, at most 32 characters.
pub fn is_valid_server_id(id: &str) -> bool {
    SERVER_ID.is_match(id)
}

/// `TryNormalizeKey`: a key as `genkey.php` makes it (base64url) or any other one of 32 to 512 characters without
/// spaces, trimmed.
pub fn normalize_key(input: &str) -> Option<String> {
    let key = input.trim();
    (MIN_KEY_LENGTH..=MAX_KEY_LENGTH).contains(&key.len()).then_some(()).filter(|()| KEY.is_match(key))?;
    Some(key.to_string())
}

/// An IP address or a host name the API accepts.
pub fn is_valid_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= MAX_HOST_LENGTH && (host.parse::<IpAddr>().is_ok() || HOST.is_match(host))
}

/// `TryValidatePushUrl`: https only, so the key never travels in clear text; http only for this computer (localhost,
/// 127.0.0.1, ::1), to try the API out. No user name or password in the address.
pub fn validate_push_url(text: &str) -> Result<Url, UrlProblem> {
    let text = text.trim();
    if text.is_empty() {
        return Err(UrlProblem::Empty);
    }
    let url = Url::parse(text).map_err(|_| UrlProblem::Invalid)?;
    if url.host_str().is_none_or(str::is_empty) || !matches!(url.scheme(), "https" | "http") {
        return Err(UrlProblem::Invalid);
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(UrlProblem::Credentials);
    }
    if url.scheme() == "http" && !is_loopback(&url) {
        return Err(UrlProblem::NotHttps);
    }
    Ok(url)
}

fn is_loopback(url: &Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    }
}

/// The address for the log: scheme, host, port and path. Never the query (it could carry a secret).
pub fn for_log(url: &Url) -> String {
    let mut shown = url.clone();
    shown.set_query(None);
    shown.set_fragment(None);
    shown.to_string()
}

/// The workshop picture of a mod for the status page (`ModApiRules.CleanPreview`): an https address without user name
/// or password, at most [`MAX_PREVIEW_LENGTH`] characters, otherwise empty. Which hosts it may come from (Steam's
/// image servers) decides push.php.
pub fn clean_preview(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return String::new();
    }
    let Ok(parsed) = Url::parse(url) else { return String::new() };
    if parsed.scheme() != "https"
        || parsed.host().is_none()
        || !parsed.username().is_empty()
        || parsed.password().is_some()
    {
        return String::new();
    }
    let text = String::from(parsed);
    if text.len() <= MAX_PREVIEW_LENGTH { text } else { String::new() }
}

/// One clean line of at most `max` UTF-16 units (as the C# version counts): control characters become spaces, a
/// character is never cut.
pub fn clean(text: &str, max: usize) -> String {
    let mut out = String::with_capacity(text.len().min(max));
    let mut units = 0;
    for c in text.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if units + c.len_utf16() > max {
            break;
        }
        units += c.len_utf16();
        out.push(c);
    }
    out.trim().to_string()
}

/// UTC as the API wants it: `2026-11-30T18:00:00Z`.
pub fn format_utc(time: Option<DateTime<Utc>>) -> Option<String> {
    time.map(|t| t.to_rfc3339_opts(SecondsFormat::Secs, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    // ModApiChecks: pictures only over https, without credentials, not too long.
    #[test]
    fn previews_are_https_addresses_without_credentials() {
        assert_eq!(clean_preview(""), "");
        assert_eq!(clean_preview("http://images.steamusercontent.com/ugc/1/A/"), "");
        assert_eq!(clean_preview("https://user:pw@images.steamusercontent.com/ugc/1/A/"), "");
        assert_eq!(clean_preview(&format!("https://images.steamusercontent.com/ugc/{}", "a".repeat(600))), "");
        assert_eq!(clean_preview("not an address"), "");
        assert_eq!(
            clean_preview(" https://images.steamusercontent.com/ugc/1/A/ "),
            "https://images.steamusercontent.com/ugc/1/A/"
        );
        let steam = "https://images.steamusercontent.com/ugc/12850125736474467432/9F2D4C0E/?imw=64&imh=64";
        assert_eq!(clean_preview(steam), steam, "kept as Steam gives it");
    }
    use chrono::TimeZone;

    #[test]
    fn addresses_keys_and_ids() {
        assert!(validate_push_url("https://example.org/modapi/push.php").is_ok(), "https is accepted");
        assert_eq!(validate_push_url("http://example.org/modapi/push.php"), Err(UrlProblem::NotHttps));
        assert!(
            validate_push_url("http://127.0.0.1:8099/push.php").is_ok()
                && validate_push_url("http://localhost/x").is_ok()
        );
        assert!(validate_push_url("http://[::1]/push.php").is_ok(), "http only for this computer");
        assert_eq!(validate_push_url("https://user:pass@example.org/push.php"), Err(UrlProblem::Credentials));
        assert_eq!(validate_push_url("ftp://example.org/push.php"), Err(UrlProblem::Invalid));
        assert_eq!(validate_push_url("not an address"), Err(UrlProblem::Invalid));
        assert_eq!(validate_push_url("  "), Err(UrlProblem::Empty));
        let url = Url::parse("https://example.org/modapi/push.php?token=secret#x").unwrap();
        assert_eq!(for_log(&url), "https://example.org/modapi/push.php", "the log never shows the query");

        assert_eq!(normalize_key(&"a".repeat(31)), None);
        assert_eq!(normalize_key(&format!(" {} ", "a".repeat(32))).map(|k| k.len()), Some(32), "trimmed");
        assert_eq!(normalize_key(&format!("{} b", "a".repeat(40))), None, "no spaces inside");
        assert_eq!(normalize_key(&"a".repeat(513)), None);
        assert!(
            normalize_key("Xy0_-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789").is_some(),
            "base64url as genkey.php makes it"
        );

        assert!(is_valid_server_id("sul") && is_valid_server_id("a_b-9"));
        assert!(!is_valid_server_id("SUL") && !is_valid_server_id("") && !is_valid_server_id(&"a".repeat(33)));
        assert!(is_valid_host("54.38.92.192") && is_valid_host("play.example.org") && is_valid_host("::1"));
        assert!(!is_valid_host("not a host!") && !is_valid_host("") && !is_valid_host("-bad.example"));
    }

    #[test]
    fn values_are_cleaned_and_times_are_utc() {
        let long = clean(&format!("{}\n{}", "x".repeat(40), "y".repeat(40)), MAX_NAME_LENGTH);
        assert_eq!(long.chars().count(), 64);
        assert!(!long.chars().any(char::is_control), "one line");
        assert_eq!(clean("ab\u{1F600}", 3), "ab", "a surrogate pair is never cut");
        assert_eq!(clean("  Second\nmod ", 128), "Second mod");
        let time = Utc.with_ymd_and_hms(2026, 11, 30, 18, 0, 0).unwrap();
        assert_eq!(format_utc(Some(time)).as_deref(), Some("2026-11-30T18:00:00Z"));
        assert_eq!(format_utc(None), None);
    }
}
