//! Discord webhooks: server notifications of a save and the Discord action of sequences.
//!
//! Port of `TrebuchetLib/DiscordWebHooks.cs`, `ServerProfile.GetDiscordWebHooks`, `Launcher.NotifyDiscordSafe`,
//! `Sequences/SequenceActionDiscordWebHook.cs` and the templates of `UserDefinedNotifications.cs`. The C# code sends
//! through Discord.Net's `DiscordWebhookClient`; its behaviour that matters here is kept: the webhook id and token
//! are taken from the URL and the message is posted to `/api/v10/webhooks/{id}/{token}?wait=true`, message length
//! limits are checked before sending, and rate limits (HTTP 429), 502 answers and request timeouts are retried.

use std::sync::LazyLock;
use std::time::{Duration, SystemTime};

use regex::Regex;
use reqwest::StatusCode;
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde_json::{Map, Value, json};

use crate::http_body::{MAX_SHORT_BODY, read_text_limited};
use crate::text::{fold_ignore_case, utf16_len};
use crate::time_fmt::iso8601_utc;

/// Discord API the messages are posted to (Discord.Net uses API version 10).
pub const DISCORD_API_BASE: &str = "https://discord.com/api/v10";

/// Limit for one server notification to every webhook of a save (C# `Launcher.DiscordTimeout`, 15 s): a slow or rate
/// limited webhook must never hold a stop or restart.
pub const NOTIFICATION_TIMEOUT: Duration = Duration::from_secs(15);

/// Limit of the sequence action `DiscordWebhook` (C# `WaitAsync(TimeSpan.FromSeconds(30))`).
pub const SEQUENCE_WEBHOOK_TIMEOUT: Duration = Duration::from_secs(30);

/// Timeout of one HTTP request (Discord.Net's default request timeout, 15 s).
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Longest message text (Discord.Net `DiscordConfig.MaxMessageSize`).
pub const MAX_CONTENT_LENGTH: usize = 2000;

/// Longest embed description (Discord.Net `EmbedBuilder.MaxDescriptionLength`).
pub const MAX_DESCRIPTION_LENGTH: usize = 4096;

/// Attempts per message when Discord asks to retry (rate limit, 502, timeout); the callers' timeouts end it sooner.
const MAX_ATTEMPTS: u32 = 5;

/// Longest wait for a rate limit before the next attempt.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(60);

/// Wait before retrying a 502 answer or a timed out request.
const RETRY_DELAY: Duration = Duration::from_millis(500);

const USER_AGENT: &str = concat!("DiscordBot (", env!("CARGO_PKG_REPOSITORY"), ", ", env!("CARGO_PKG_VERSION"), ")");

static WEBHOOK_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"https://(?:\w+\.)?discord(?:app)?\.com/api/webhooks/([0-9]+)/([\w-]+)").expect("valid webhook pattern")
});

// The URL check of Discord.Net's `DiscordWebhookClient.ParseWebhookUrl`.
static CLIENT_URL_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^.*(discord|discordapp)\.com/api/webhooks/([\d]+)/([a-z0-9_-]+)$").expect("valid webhook pattern")
});

/// Whether the text contains a Discord webhook URL (C# `DiscordWebHooksRegex().IsMatch`).
pub fn is_webhook_url(text: &str) -> bool {
    WEBHOOK_REGEX.is_match(text)
}

/// The webhook URLs of a save (C# `ServerProfile.GetDiscordWebHooks`): split at line breaks, commas, semicolons and
/// spaces, trimmed, empty entries dropped, duplicates (any case) removed keeping the first.
pub fn split_webhooks(text: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    text.split(['\n', '\r', ',', ';', ' '])
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .filter(|entry| seen.insert(fold_ignore_case(entry)))
        .map(str::to_owned)
        .collect()
}

/// The webhook URLs of a save that match the webhook pattern; the others (placeholders) are never called.
pub fn valid_webhooks(text: &str) -> Vec<String> {
    split_webhooks(text).into_iter().filter(|hook| is_webhook_url(hook)).collect()
}

/// Webhook id and token of a URL, as Discord.Net reads them (`ParseWebhookUrl`: the URL must end with the token).
pub fn parse_webhook_url(url: &str) -> Result<(u64, String), WebhookError> {
    if url.trim().is_empty() {
        return Err(WebhookError::EmptyUrl);
    }
    let captures = CLIENT_URL_REGEX
        .captures(url)
        .ok_or_else(|| WebhookError::UrlFormat("The webhook Id could not be parsed.".to_owned()))?;
    let id = captures[2]
        .parse::<u64>()
        .map_err(|_| WebhookError::UrlFormat("The webhook Id could not be parsed.".to_owned()))?;
    Ok((id, captures[3].to_owned()))
}

/// Errors of one webhook message; texts as in C# and Discord.Net where they exist. They never contain the URL (its
/// token is a secret).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WebhookError {
    /// No URL (sequence action).
    #[error("Webhook is empty")]
    EmptyUrl,
    /// The URL does not match the webhook pattern (sequence action).
    #[error("Webhook URL is invalid")]
    InvalidUrl,
    /// Discord.Net could not read id and token from the URL.
    #[error("The given webhook Url was not in a valid format. {0}")]
    UrlFormat(String),
    /// More than 2000 characters of text.
    #[error("Message content is too long, length must be less or equal to 2000.")]
    ContentTooLong,
    /// More than 4096 characters in the embed (time stamp mode).
    #[error("Description length must be less than or equal to 4096.")]
    DescriptionTooLong,
    /// Discord answered with an error.
    #[error("The server responded with error {status}: {message}")]
    Status {
        /// HTTP status code.
        status: u16,
        /// Discord's error message, or the status reason.
        message: String,
    },
    /// Still rate limited after every attempt.
    #[error("Discord rate limit: the message could not be sent after {0} attempts")]
    RateLimited(u32),
    /// No answer in time.
    #[error("The Discord webhook request timed out")]
    Timeout,
    /// Connection or protocol error.
    #[error("{0}")]
    Http(String),
}

/// Errors of a notification to several webhooks (C# `AggregateException("Failed to send Discord notification")`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebhookNotifyError {
    /// One error per failed webhook.
    pub errors: Vec<WebhookError>,
}

impl std::fmt::Display for WebhookNotifyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Failed to send Discord notification")?;
        for error in &self.errors {
            write!(f, " ({error})")?;
        }
        Ok(())
    }
}

impl std::error::Error for WebhookNotifyError {}

/// Posts messages to Discord webhooks (C# `DiscordWebHooks` with Discord.Net's `DiscordWebhookClient`).
#[derive(Debug, Clone)]
pub struct DiscordWebhookClient {
    http: reqwest::Client,
    api_base: String,
}

impl Default for DiscordWebhookClient {
    fn default() -> Self {
        Self::new()
    }
}

impl DiscordWebhookClient {
    /// A client for the Discord API.
    pub fn new() -> Self {
        let http = reqwest::Client::builder().user_agent(USER_AGENT).build().unwrap_or_default();
        Self::with_http_client(http, DISCORD_API_BASE)
    }

    /// A client using `http` and posting to `api_base` instead of [`DISCORD_API_BASE`] (tests, proxies).
    pub fn with_http_client(http: reqwest::Client, api_base: impl Into<String>) -> Self {
        Self { http, api_base: api_base.into().trim_end_matches('/').to_owned() }
    }

    /// Posts one message to one webhook (Discord.Net `SendMessageAsync`). With `embed_timestamp` the text is sent as an
    /// embed with the current time so Discord shows it (C# `DiscordTimestamp`). `username` replaces the webhook's name
    /// (already macro-expanded; `None`, empty or blank keeps the name set in Discord).
    pub async fn send(
        &self,
        webhook_url: &str,
        message: &str,
        username: Option<&str>,
        embed_timestamp: bool,
    ) -> Result<(), WebhookError> {
        let (id, token) = parse_webhook_url(webhook_url)?;
        let mut payload = Map::new();
        if embed_timestamp {
            if utf16_len(message) > MAX_DESCRIPTION_LENGTH {
                return Err(WebhookError::DescriptionTooLong);
            }
            payload.insert(
                "embeds".to_owned(),
                json!([{ "type": "rich", "description": message, "timestamp": iso8601_utc(SystemTime::now()) }]),
            );
        } else {
            if utf16_len(message) > MAX_CONTENT_LENGTH {
                return Err(WebhookError::ContentTooLong);
            }
            payload.insert("content".to_owned(), Value::from(message));
        }
        payload.insert("tts".to_owned(), Value::Bool(false));
        if let Some(name) = username.filter(|name| !name.trim().is_empty()) {
            payload.insert("username".to_owned(), Value::from(name));
        }
        let body = Value::Object(payload).to_string();
        let url = format!("{}/webhooks/{id}/{token}?wait=true", self.api_base);
        self.post_with_retries(&url, body).await
    }

    async fn post_with_retries(&self, url: &str, body: String) -> Result<(), WebhookError> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            let sent = self
                .http
                .post(url)
                .header(CONTENT_TYPE, "application/json")
                .timeout(REQUEST_TIMEOUT)
                .body(body.clone())
                .send()
                .await;
            let response = match sent {
                Ok(response) => response,
                Err(error) if error.is_timeout() => {
                    if attempt >= MAX_ATTEMPTS {
                        return Err(WebhookError::Timeout);
                    }
                    tokio::time::sleep(RETRY_DELAY).await;
                    continue;
                }
                Err(error) => return Err(WebhookError::Http(error.without_url().to_string())),
            };
            let status = response.status();
            if status.is_success() {
                return Ok(());
            }
            if status == StatusCode::TOO_MANY_REQUESTS {
                let header_wait = retry_after_header(response.headers());
                let text = read_text_limited(response, MAX_SHORT_BODY).await.unwrap_or_default();
                if attempt >= MAX_ATTEMPTS {
                    return Err(WebhookError::RateLimited(attempt));
                }
                let wait = header_wait.or_else(|| retry_after_body(&text)).unwrap_or(Duration::from_secs(1));
                tokio::time::sleep(wait.min(MAX_RETRY_WAIT)).await;
                continue;
            }
            // Only a short error answer is read: a longer one is not Discord's and its message is not shown.
            let text = read_text_limited(response, MAX_SHORT_BODY).await.unwrap_or_default();
            if status == StatusCode::BAD_GATEWAY && attempt < MAX_ATTEMPTS {
                tokio::time::sleep(RETRY_DELAY).await;
                continue;
            }
            let message = serde_json::from_str::<Value>(&text)
                .ok()
                .and_then(|value| value.get("message").and_then(Value::as_str).map(str::to_owned))
                .unwrap_or_else(|| status.canonical_reason().unwrap_or_default().to_owned());
            return Err(WebhookError::Status { status: status.as_u16(), message });
        }
    }

    /// Sends a notification to every webhook of a save (C# `DiscordWebHooks.Notify`). A blank message sends nothing,
    /// URLs that do not match the webhook pattern are skipped, every webhook is tried and the errors are collected.
    /// `webhooks` is the save's webhook text (several URLs, see [`split_webhooks`]).
    pub async fn notify(
        &self,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        embed_timestamp: bool,
    ) -> Result<(), WebhookNotifyError> {
        if message.trim().is_empty() {
            return Ok(());
        }
        let mut errors = Vec::new();
        for hook in valid_webhooks(webhooks) {
            if let Err(error) = self.send(&hook, message, username, embed_timestamp).await {
                errors.push(error);
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(WebhookNotifyError { errors }) }
    }

    /// [`Self::notify`] that never fails and never takes longer than 15 s (C# `Launcher.NotifyDiscordSafe`): errors
    /// are only logged. Returns whether the notification went out without error.
    pub async fn notify_safe(
        &self,
        instance: i32,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        embed_timestamp: bool,
    ) -> bool {
        self.notify_within(NOTIFICATION_TIMEOUT, instance, webhooks, message, username, embed_timestamp).await
    }

    async fn notify_within(
        &self,
        limit: Duration,
        instance: i32,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        embed_timestamp: bool,
    ) -> bool {
        match tokio::time::timeout(limit, self.notify(webhooks, message, username, embed_timestamp)).await {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                tracing::warn!(instance, %error, "Discord notification failed for instance {instance}");
                false
            }
            Err(_) => {
                tracing::warn!(instance, "Discord notification failed for instance {instance}: timed out");
                false
            }
        }
    }

    /// The sequence action `DiscordWebhook` (C# `SequenceActionDiscordWebHook.Execute`): one URL, plain text, no user
    /// name, at most 30 s. A blank message sends nothing; an empty or invalid URL is an error.
    pub async fn send_sequence_message(&self, webhook_url: &str, message: &str) -> Result<(), WebhookError> {
        if message.trim().is_empty() {
            return Ok(());
        }
        if webhook_url.is_empty() {
            return Err(WebhookError::EmptyUrl);
        }
        if !is_webhook_url(webhook_url) {
            return Err(WebhookError::InvalidUrl);
        }
        tokio::time::timeout(SEQUENCE_WEBHOOK_TIMEOUT, self.send(webhook_url, message, None, false))
            .await
            .map_err(|_| WebhookError::Timeout)?
    }
}

/// Wait asked by the rate limit headers (`X-RateLimit-Reset-After` or `Retry-After`, seconds), at most
/// [`MAX_RETRY_WAIT`].
fn retry_after_header(headers: &HeaderMap) -> Option<Duration> {
    ["x-ratelimit-reset-after", "retry-after"]
        .iter()
        .filter_map(|name| headers.get(*name)?.to_str().ok()?.trim().parse::<f64>().ok())
        .find(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(retry_wait)
}

/// Wait asked in the body of a 429 answer (`retry_after`, seconds), at most [`MAX_RETRY_WAIT`].
fn retry_after_body(body: &str) -> Option<Duration> {
    let seconds = serde_json::from_str::<Value>(body).ok()?.get("retry_after")?.as_f64()?;
    (seconds.is_finite() && seconds >= 0.0).then(|| retry_wait(seconds))
}

/// A finite, non-negative number of seconds as a wait, limited before the conversion (a huge number would overflow it).
fn retry_wait(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds.min(MAX_RETRY_WAIT.as_secs_f64()))
}

/// Crash notice (C# `GetCrashNotification`): `{serverName}` replaced.
pub fn crash_notification(template: &str, server_name: &str) -> String {
    template.replace("{serverName}", server_name)
}

/// Online notice (C# `GetOnlineNotification`): `{serverName}` replaced.
pub fn online_notification(template: &str, server_name: &str) -> String {
    template.replace("{serverName}", server_name)
}

/// Reason of a mod update restart (C# `GetReasonModUpdate`): `{modList}` replaced with the titles, comma separated.
pub fn mod_update_reason<S: AsRef<str>>(template: &str, mod_titles: &[S]) -> String {
    let titles: Vec<&str> = mod_titles.iter().map(AsRef::as_ref).collect();
    template.replace("{modList}", &titles.join(", "))
}

/// Shutdown notice (C# `GetServerShutdownNotification`): `{Reason}` replaced.
pub fn shutdown_notification(template: &str, reason: &str) -> String {
    template.replace("{Reason}", reason)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_http::{Reply, client, serve};
    use std::time::Instant;

    const HOOK_A: &str = "https://discord.com/api/webhooks/123/tok-en_A";
    const HOOK_B: &str = "https://ptb.discordapp.com/api/webhooks/456/tokenB";

    fn local_client(address: std::net::SocketAddr) -> DiscordWebhookClient {
        DiscordWebhookClient::with_http_client(client(), format!("http://{address}/api/v10/"))
    }

    #[test]
    fn webhook_urls_are_recognised() {
        assert!(is_webhook_url(HOOK_A) && is_webhook_url(HOOK_B));
        assert!(is_webhook_url("https://canary.discord.com/api/webhooks/1/a"));
        // Placeholders of the example save and of the sequence action are never called.
        assert!(!is_webhook_url("https://discord.com/api/webhooks/YOUR_WEBHOOK_ID/YOUR_WEBHOOK_TOKEN"));
        assert!(!is_webhook_url("hhttps://discord.com/api/webhooks/..."));
        assert!(!is_webhook_url("http://discord.com/api/webhooks/1/a"));
        assert_eq!(parse_webhook_url(HOOK_A).unwrap(), (123, "tok-en_A".to_owned()));
        assert_eq!(parse_webhook_url(HOOK_B).unwrap(), (456, "tokenB".to_owned()));
        assert!(matches!(
            parse_webhook_url("https://discord.com/api/webhooks/1/a?x=1"),
            Err(WebhookError::UrlFormat(_))
        ));
        assert_eq!(parse_webhook_url(" "), Err(WebhookError::EmptyUrl));
    }

    // ConsoleHotkeyChecks (ServerStabilityChecks): "Webhooks are split per line/comma and deduplicated".
    #[test]
    fn webhooks_are_split_and_deduplicated() {
        let text = "https://discord.com/api/webhooks/1/a\r\nhttps://discord.com/api/webhooks/2/b, https://discord.com/api/webhooks/1/a";
        assert_eq!(
            split_webhooks(text),
            ["https://discord.com/api/webhooks/1/a", "https://discord.com/api/webhooks/2/b"]
        );
        assert_eq!(split_webhooks("x;Y y ;; X"), ["x", "Y"]);
        assert!(valid_webhooks("https://discord.com/api/webhooks/YOUR_WEBHOOK_ID/YOUR_WEBHOOK_TOKEN").is_empty());
    }

    #[test]
    fn notification_templates() {
        assert_eq!(crash_notification("Server {serverName} has crashed", "Exiles"), "Server Exiles has crashed");
        assert_eq!(online_notification("Server {serverName} is now online", "Exiles"), "Server Exiles is now online");
        assert_eq!(mod_update_reason("Mod update detected: {modList}", &["A", "B"]), "Mod update detected: A, B");
        assert_eq!(shutdown_notification("Server Shutdown: {Reason}", "Update"), "Server Shutdown: Update");
        assert_eq!(shutdown_notification("{reason}", "x"), "{reason}", "Templates are case-sensitive");
    }

    #[tokio::test]
    async fn posts_text_and_embeds() {
        let (address, requests) = serve(|_, _| Reply::status(200, "{}")).await;
        let discord = local_client(address);
        discord.send(HOOK_A, "Server Exiles 🔥 is now online", Some("Exiles Bot"), false).await.unwrap();
        discord.send(HOOK_B, "Restart", Some("  "), true).await.unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        let text = &requests[0];
        assert_eq!((text.method.as_str(), text.target.as_str()), ("POST", "/api/v10/webhooks/123/tok-en_A?wait=true"));
        assert_eq!(text.header("content-type"), Some("application/json"));
        let body = text.json();
        assert_eq!(body["content"], "Server Exiles 🔥 is now online");
        assert_eq!(body["username"], "Exiles Bot");
        assert_eq!(body["tts"], false);
        assert!(body.get("embeds").is_none());

        let embed = requests[1].json();
        assert_eq!(requests[1].target, "/api/v10/webhooks/456/tokenB?wait=true");
        assert!(embed.get("content").is_none() && embed.get("username").is_none(), "Blank names keep the webhook name");
        assert_eq!(embed["embeds"][0]["description"], "Restart");
        assert_eq!(embed["embeds"][0]["type"], "rich");
        let stamp = embed["embeds"][0]["timestamp"].as_str().unwrap();
        assert!(stamp.ends_with("+00:00") && stamp.len() == 29, "{stamp}");
    }

    #[tokio::test]
    async fn length_limits_are_checked_before_sending() {
        let (address, requests) = serve(|_, _| Reply::status(200, "{}")).await;
        let discord = local_client(address);
        assert_eq!(discord.send(HOOK_A, &"x".repeat(2001), None, false).await, Err(WebhookError::ContentTooLong));
        assert_eq!(discord.send(HOOK_A, &"x".repeat(4097), None, true).await, Err(WebhookError::DescriptionTooLong));
        discord.send(HOOK_A, &"x".repeat(4096), None, true).await.unwrap();
        assert_eq!(requests.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn rate_limits_are_retried() {
        let (address, requests) = serve(|_, index| match index {
            0 => Reply::status(429, r#"{"message":"You are being rate limited.","retry_after":0.05,"global":false}"#),
            1 => Reply::status(429, "{}").with_header("Retry-After", "0.05"),
            2 => Reply::status(502, ""),
            _ => Reply::status(204, ""),
        })
        .await;
        let started = Instant::now();
        local_client(address).send(HOOK_A, "hello", None, false).await.unwrap();
        assert_eq!(requests.lock().unwrap().len(), 4);
        assert!(started.elapsed() >= Duration::from_millis(100));
    }

    #[tokio::test]
    async fn errors_are_collected_and_only_logged() {
        let (address, requests) = serve(|request, _| {
            if request.target.contains("/456/") {
                Reply::status(404, r#"{"message": "Unknown Webhook", "code": 10015}"#)
            } else {
                Reply::status(200, "{}")
            }
        })
        .await;
        let discord = local_client(address);
        let hooks = format!("{HOOK_A}\n{HOOK_B}; not-a-hook");
        let error = discord.notify(&hooks, "Server crashed", None, false).await.unwrap_err();
        assert_eq!(error.errors, [WebhookError::Status { status: 404, message: "Unknown Webhook".to_owned() }]);
        assert_eq!(
            error.to_string(),
            "Failed to send Discord notification (The server responded with error 404: Unknown Webhook)"
        );
        assert_eq!(requests.lock().unwrap().len(), 2, "Every valid webhook is tried");
        assert!(!discord.notify_safe(0, &hooks, "Server crashed", None, false).await);
        assert!(discord.notify_safe(0, HOOK_A, "Server online", None, false).await);
        assert!(discord.notify(&hooks, "  ", None, false).await.is_ok(), "A blank message sends nothing");
        assert_eq!(requests.lock().unwrap().len(), 5);
    }

    #[tokio::test]
    async fn slow_webhooks_never_block() {
        let (address, _) = serve(|_, _| Reply::status(200, "{}").delayed(Duration::from_secs(5))).await;
        let started = Instant::now();
        assert!(!local_client(address).notify_within(Duration::from_millis(300), 1, HOOK_A, "x", None, false).await);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn sequence_messages() {
        let (address, requests) = serve(|_, _| Reply::status(200, "{}")).await;
        let discord = local_client(address);
        assert_eq!(discord.send_sequence_message("", "hello").await, Err(WebhookError::EmptyUrl));
        assert_eq!(
            discord.send_sequence_message("hhttps://discord.com/api/webhooks/...", "hello").await,
            Err(WebhookError::InvalidUrl)
        );
        assert_eq!(discord.send_sequence_message("", " ").await, Ok(()), "A blank message is skipped first");
        discord.send_sequence_message(HOOK_A, "Players: 3").await.unwrap();
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].json()["content"], "Players: 3");
    }

    #[test]
    fn retry_waits() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "2".parse().unwrap());
        assert_eq!(retry_after_header(&headers), Some(Duration::from_secs(2)));
        headers.insert("x-ratelimit-reset-after", "0.25".parse().unwrap());
        assert_eq!(retry_after_header(&headers), Some(Duration::from_millis(250)));
        assert_eq!(retry_after_body(r#"{"retry_after": 1.5}"#), Some(Duration::from_millis(1500)));
        assert_eq!(retry_after_body("not json"), None);
    }

    #[test]
    fn huge_retry_waits_are_limited_instead_of_overflowing() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", "1e300".parse().unwrap());
        assert_eq!(retry_after_header(&headers), Some(MAX_RETRY_WAIT));
        headers.insert("retry-after", "inf".parse().unwrap());
        assert_eq!(retry_after_header(&headers), None);
        assert_eq!(retry_after_body(r#"{"retry_after": 1e300}"#), Some(MAX_RETRY_WAIT));
        assert_eq!(retry_after_body(r#"{"retry_after": 1.7976931348623157e308}"#), Some(MAX_RETRY_WAIT));
        assert_eq!(retry_after_body(r#"{"retry_after": -1}"#), None);
    }

    #[tokio::test]
    async fn long_error_answers_are_not_read() {
        let padded = format!(r#"{{"message": "Not Discord", "padding": "{}"}}"#, "x".repeat(MAX_SHORT_BODY));
        let (address, _) = serve(move |_, _| Reply::status(400, &padded)).await;
        let error = local_client(address).send(HOOK_A, "hello", None, false).await.unwrap_err();
        assert_eq!(
            error,
            WebhookError::Status { status: 400, message: "Bad Request".to_owned() },
            "Only the status reason"
        );
    }
}
