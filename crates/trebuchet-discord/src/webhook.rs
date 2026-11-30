//! Discord webhooks: the format of a webhook URL and how it is kept out of logs, the messages sent through one, and the
//! client that sends them (port of `BotWebhook.cs`: `BotWebhook`, `BotWebhookEmbed`, `BotWebhookMessage`,
//! `IBotWebhookClient`, `SendWithinAsync`, `HttpBotWebhookClient`).

use crate::discord_log::describe_error;
use crate::input_rules::sanitize_for_log;
use crate::token::redactor;
use crate::util::{UtcTime, cut_utf16, utf16_len};
use async_trait::async_trait;
use regex::Regex;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// For `expected_guild_id`: the webhook may belong to any Discord server (`BotWebhook.AnyServer`). Only for what the
/// players read (community log, mod updates); what is only for the team (the audit log) stays on the server of the bot.
pub const ANY_SERVER: u64 = u64::MAX;

static URL_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^https://(?:(?:canary|ptb)\.)?discord(?:app)?\.com/api/webhooks/([0-9]{17,20})/([A-Za-z0-9_-]{20,120})/?$",
    )
    .expect("webhook pattern")
});
static SEARCH_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)discord(?:app)?\.com/api(?:/v\d+)?/webhooks/[0-9]{17,20}/[A-Za-z0-9_-]{20,}")
        .expect("webhook search")
});
static THREAD_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|&)thread_id=([0-9]{1,20})(?:&|$)").expect("thread pattern"));

/// A webhook URL as it was cleaned (`BotWebhook.TryNormalize`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedWebhook {
    /// `https://discord.com/api/webhooks/<id>/<token>`, with `?thread_id=<id>` when a thread was named.
    pub url: String,
    /// The thread the messages go into, `None`: the channel itself.
    pub thread_id: Option<u64>,
}

/// Takes what was pasted (spaces, quotes, a query like `?wait=true`) and returns the clean URL when it is one. A numeric
/// `thread_id` stays (the webhook of a thread or a forum post), everything else of the query goes.
pub fn normalize_webhook(input: Option<&str>) -> Option<NormalizedWebhook> {
    let input = input?;
    if input.trim().is_empty() {
        return None;
    }
    let mut text = input.trim().trim_matches(['"', '\'']).trim();
    if let Some(hash) = text.find('#') {
        text = &text[..hash];
    }
    let mut query = "";
    if let Some(cut) = text.find('?') {
        query = &text[cut + 1..];
        text = &text[..cut];
    }
    let captures = URL_PATTERN.captures(text)?;
    let mut url = format!("https://discord.com/api/webhooks/{}/{}", &captures[1], &captures[2]);
    let mut thread_id = None;
    if let Some(thread) = THREAD_PATTERN.captures(query)
        && let Ok(id) = thread[1].parse::<u64>()
        && id != 0
    {
        thread_id = Some(id);
        url.push_str(&format!("?thread_id={id}"));
    }
    Some(NormalizedWebhook { url, thread_id })
}

/// The URL without the thread: the webhook itself (`BotWebhook.WithoutThread`).
pub fn webhook_without_thread(url: &str) -> &str {
    url.find('?').map_or(url, |cut| &url[..cut])
}

/// A webhook URL anywhere in a text, a name or a link that must never carry one (`BotWebhook.Contains`).
pub fn contains_webhook(text: Option<&str>) -> bool {
    text.is_some_and(|t| !t.is_empty() && SEARCH_PATTERN.is_match(t))
}

/// The webhook URL and its secret part are removed from every text before it reaches a log (`BotWebhook.RegisterSecret`).
pub fn register_webhook_secret(url: &str) {
    redactor::register_secret(url);
    let plain = webhook_without_thread(url);
    redactor::register_secret(plain);
    if let Some(captures) = URL_PATTERN.captures(plain) {
        redactor::register_secret(&captures[2]);
    }
}

/// An embed of a webhook message: what the community sees (port of `BotWebhookEmbed`).
#[derive(Debug, Clone, PartialEq)]
pub struct BotWebhookEmbed {
    /// The title with its symbol.
    pub title: String,
    /// The text, with Discord timestamps.
    pub description: String,
    /// The colour of the bar (RGB).
    pub color: u32,
    /// The time shown in the footer, `None`: none.
    pub timestamp: Option<UtcTime>,
    /// A link the title points to (https), `None`: none.
    pub url: Option<String>,
    /// A small picture at the side (https), `None`: none.
    pub thumbnail_url: Option<String>,
}

impl BotWebhookEmbed {
    /// An embed without link and picture.
    pub fn new(
        title: impl Into<String>,
        description: impl Into<String>,
        color: u32,
        timestamp: Option<UtcTime>,
    ) -> Self {
        Self { title: title.into(), description: description.into(), color, timestamp, url: None, thumbnail_url: None }
    }
}

/// A message through a webhook (port of `BotWebhookMessage`). `username` and `avatar_url` replace the name and picture
/// of the webhook for this message (`None`: the ones set in Discord). Mentions never ping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BotWebhookMessage {
    /// The name the message is sent under.
    pub username: Option<String>,
    /// The picture the message is sent with.
    pub avatar_url: Option<String>,
    /// Plain text.
    pub text: Option<String>,
    /// One embed.
    pub embed: Option<BotWebhookEmbed>,
}

/// Discord or the webhook refused, or the time was up: the message is dropped (port of `BotWebhookException`). The text
/// is safe for a log (no URL, no token).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BotWebhookError {
    /// Refused or not reached; the text says why.
    #[error("{0}")]
    Failed(String),
    /// The caller cancelled the send.
    #[error("cancelled")]
    Cancelled,
}

/// Sends messages through a webhook (port of `IBotWebhookClient`). A fake replaces it in the tests.
#[async_trait]
pub trait BotWebhookClient: Send + Sync {
    /// Sends one message. `expected_guild_id`: the server the webhook must belong to (a webhook of another server is never
    /// written to); [`ANY_SERVER`]: any server, the webhook is not asked.
    async fn send(
        &self,
        webhook_url: &str,
        message: &BotWebhookMessage,
        expected_guild_id: u64,
        token: &CancellationToken,
    ) -> Result<(), BotWebhookError>;
}

/// Sends with one time budget for everything (`SendWithinAsync`): asking the webhook, the message, waiting for the limit
/// of Discord. When the time is up the call is cancelled (dropped), so a message the caller gave up on is never delivered
/// later.
pub async fn send_within(
    client: &dyn BotWebhookClient,
    webhook_url: &str,
    message: &BotWebhookMessage,
    expected_guild_id: u64,
    budget: Duration,
    token: &CancellationToken,
) -> Result<(), BotWebhookError> {
    let inner = token.child_token();
    tokio::select! {
        result = client.send(webhook_url, message, expected_guild_id, &inner) => result,
        () = tokio::time::sleep(budget) => {
            inner.cancel();
            Err(BotWebhookError::Failed("Discord did not answer in time.".into()))
        }
        () = token.cancelled() => Err(BotWebhookError::Cancelled),
    }
}

const MAX_KNOWN_WEBHOOKS: usize = 4;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RETRY_AFTER: Duration = Duration::from_secs(10);
/// Most bytes read of an answer of Discord (an error, the webhook object): a longer answer is not read to its end.
const MAX_ANSWER_BYTES: usize = 16 * 1024;

/// The real webhook client (port of `HttpBotWebhookClient`): plain HTTPS to the webhook URL with one shared connection
/// pool, no redirects, API version v10 named. Before the first message the webhook is asked which server it belongs to,
/// and that is remembered.
pub struct HttpBotWebhookClient {
    http: reqwest::Client,
    guilds: Mutex<HashMap<String, u64>>,
}

impl HttpBotWebhookClient {
    /// A client with its own connection pool.
    pub fn new() -> Result<Self, BotWebhookError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("DiscordBot (https://github.com/Midnight-Vortex/Trebuchet)")
            .build()
            .map_err(|e| BotWebhookError::Failed(describe_error(&e)))?;
        Ok(Self { http, guilds: Mutex::new(HashMap::new()) })
    }

    async fn guild_of(&self, webhook: &str, token: &CancellationToken) -> Result<u64, BotWebhookError> {
        if let Some(known) = self.guilds.lock().ok().and_then(|g| g.get(webhook).copied()) {
            return Ok(known);
        }
        let (status, _, body) = self.request(reqwest::Method::GET, webhook, None, token).await?;
        if !(200..300).contains(&status) {
            return Err(refused(status, &body));
        }
        let guild = serde_json::from_str::<Value>(&body)
            .ok()
            .and_then(|json| match json.get("guild_id") {
                Some(Value::String(s)) => s.parse::<u64>().ok(),
                Some(Value::Number(n)) => n.as_u64(),
                _ => None,
            })
            .unwrap_or(0);
        if guild == 0 {
            return Err(BotWebhookError::Failed("Discord did not say which server the webhook belongs to.".into()));
        }
        if let Ok(mut guilds) = self.guilds.lock() {
            if guilds.len() >= MAX_KNOWN_WEBHOOKS {
                guilds.clear();
            }
            guilds.insert(webhook.to_string(), guild);
        }
        Ok(guild)
    }

    async fn post(&self, url: &str, payload: &str, token: &CancellationToken) -> Result<(), BotWebhookError> {
        let mut attempt = 0;
        loop {
            let (status, retry_header, body) = self.request(reqwest::Method::POST, url, Some(payload), token).await?;
            if (200..300).contains(&status) {
                return Ok(());
            }
            // The limit of Discord is reached: once more after the time it names, if that is short.
            if status == 429
                && attempt == 0
                && let Some(wait) = retry_after(retry_header.as_deref(), &body)
            {
                attempt += 1;
                tokio::select! {
                    () = tokio::time::sleep(wait) => continue,
                    () = token.cancelled() => return Err(BotWebhookError::Cancelled),
                }
            }
            if status == 404 || status == 401 {
                // The webhook is gone: ask again next time (it may have been created again under the same address).
                if let Ok(mut guilds) = self.guilds.lock() {
                    guilds.remove(webhook_without_thread(url));
                }
            }
            return Err(refused(status, &body));
        }
    }

    async fn request(
        &self,
        method: reqwest::Method,
        url: &str,
        payload: Option<&str>,
        token: &CancellationToken,
    ) -> Result<(u16, Option<String>, String), BotWebhookError> {
        let mut request = self.http.request(method, versioned(url));
        if let Some(payload) = payload {
            request = request.header(reqwest::header::CONTENT_TYPE, "application/json").body(payload.to_string());
        }
        let send = async {
            let response = request.send().await?;
            let status = response.status().as_u16();
            let retry = response.headers().get("retry-after").and_then(|v| v.to_str().ok()).map(str::to_string);
            let body = read_text_limited(response, MAX_ANSWER_BYTES).await?;
            Ok::<_, reqwest::Error>((status, retry, body))
        };
        tokio::select! {
            result = tokio::time::timeout(REQUEST_TIMEOUT, send) => match result {
                Ok(Ok(answer)) => Ok(answer),
                Ok(Err(error)) => {
                    // The text of the error may carry the URL: only what the redactor leaves.
                    let text = describe_error(&error);
                    tracing::debug!("Discord bot: the webhook could not be reached: {text}");
                    Err(BotWebhookError::Failed(format!("The webhook could not be reached: {text}")))
                }
                Err(_) => Err(BotWebhookError::Failed("Discord did not answer in time.".into())),
            },
            () = token.cancelled() => Err(BotWebhookError::Cancelled),
        }
    }
}

#[async_trait]
impl BotWebhookClient for HttpBotWebhookClient {
    async fn send(
        &self,
        webhook_url: &str,
        message: &BotWebhookMessage,
        expected_guild_id: u64,
        token: &CancellationToken,
    ) -> Result<(), BotWebhookError> {
        let Some(normalized) = normalize_webhook(Some(webhook_url)) else {
            return Err(BotWebhookError::Failed("Not a Discord webhook URL".into()));
        };
        register_webhook_secret(&normalized.url);
        let webhook = webhook_without_thread(&normalized.url).to_string();
        if expected_guild_id != ANY_SERVER {
            let guild = self.guild_of(&webhook, token).await?;
            if expected_guild_id == 0 || guild != expected_guild_id {
                return Err(BotWebhookError::Failed(
                    "The webhook belongs to another Discord server than the bot's.".into(),
                ));
            }
        }
        self.post(&normalized.url, &webhook_payload(message), token).await
    }
}

/// The body of an answer as text, read in chunks: empty when it is longer than `limit` bytes (the rest is not read).
async fn read_text_limited(mut response: reqwest::Response, limit: usize) -> Result<String, reqwest::Error> {
    if response.content_length().is_some_and(|length| length > limit as u64) {
        return Ok(String::new());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > limit {
            return Ok(String::new());
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The URL with the version of the API named: the unversioned address stands for an old default (`Versioned`).
pub fn versioned(url: &str) -> String {
    url.replace("/api/webhooks/", "/api/v10/webhooks/")
}

/// The wait Discord names for 429 (`retry_after` in the body or the `Retry-After` header) plus 0.1 s, when it is at most
/// ten seconds.
pub fn retry_after(header: Option<&str>, body: &str) -> Option<Duration> {
    let mut seconds = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|json| match json.get("retry_after") {
            Some(Value::Number(n)) => n.as_f64(),
            Some(Value::String(s)) => s.parse::<f64>().ok(),
            _ => None,
        })
        .unwrap_or(-1.0);
    if seconds < 0.0
        && let Some(delta) = header.and_then(|h| h.trim().parse::<f64>().ok())
    {
        seconds = delta;
    }
    // Infinite or huge numbers are no short wait (and would overflow a Duration).
    if seconds < 0.0 || !seconds.is_finite() {
        return None;
    }
    let wait = Duration::try_from_secs_f64(seconds + 0.1).ok()?;
    (wait <= MAX_RETRY_AFTER).then_some(wait)
}

/// Only the status and the code of Discord: the answer may name the field that was wrong, never anything secret.
pub(crate) fn refused(status: u16, body: &str) -> BotWebhookError {
    let mut code = String::new();
    let mut message = String::new();
    if let Ok(Value::Object(json)) = serde_json::from_str::<Value>(body) {
        if let Some(c) = json.get("code").and_then(json_text) {
            code = format!(" code {}", sanitize_for_log(Some(&c)));
        }
        if let Some(m) = json.get("message").and_then(json_text) {
            message = format!(": {}", cut_utf16(&sanitize_for_log(Some(&m)), 120));
        }
    }
    BotWebhookError::Failed(format!("Discord refused the webhook (HTTP {status}{code}){message}"))
}

fn json_text(value: &Value) -> Option<String> {
    match value {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

/// The JSON of a message (`Payload`): name and picture, text or embed, and no mention that pings.
pub fn webhook_payload(message: &BotWebhookMessage) -> String {
    let mut json = Map::new();
    if let Some(name) = message.username.as_deref().filter(|n| !n.trim().is_empty()) {
        json.insert("username".into(), json!(name));
    }
    if let Some(avatar) = message.avatar_url.as_deref().filter(|n| !n.trim().is_empty()) {
        json.insert("avatar_url".into(), json!(avatar));
    }
    if let Some(text) = message.text.as_deref().filter(|t| !t.is_empty()) {
        json.insert("content".into(), json!(cut_utf16(text, 2000)));
    }
    if let Some(embed) = &message.embed {
        json.insert("embeds".into(), Value::Array(vec![webhook_embed_json(embed)]));
    }
    json.insert("allowed_mentions".into(), json!({ "parse": [] }));
    Value::Object(json).to_string()
}

/// An https link of at most 2000 characters (`IsHttps`).
pub(crate) fn is_https(link: Option<&str>) -> bool {
    link.is_some_and(|l| {
        !l.is_empty() && utf16_len(l) <= 2000 && url::Url::parse(l).is_ok_and(|u| u.scheme() == "https")
    })
}

/// The JSON of an embed (`ToEmbed`).
pub fn webhook_embed_json(embed: &BotWebhookEmbed) -> Value {
    let mut json = Map::new();
    json.insert("title".into(), json!(cut_utf16(&embed.title, 256)));
    json.insert("description".into(), json!(cut_utf16(&embed.description, 4000)));
    json.insert("color".into(), json!(embed.color & 0xFF_FFFF));
    if let Some(time) = embed.timestamp {
        json.insert("timestamp".into(), json!(time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()));
    }
    if is_https(embed.url.as_deref()) {
        json.insert("url".into(), json!(embed.url));
    }
    if is_https(embed.thumbnail_url.as_deref()) {
        json.insert("thumbnail".into(), json!({ "url": embed.thumbnail_url }));
    }
    Value::Object(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    const HOOK: &str = "https://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheChecks_0123456789-QRSTUV";

    #[test]
    fn urls_are_normalized_and_threads_kept() {
        let pasted = format!(
            "  \"{}?wait=true&thread_id=123456789012345678#x\"  ",
            HOOK.replace("discord.com", "ptb.discordapp.com")
        );
        let normalized = normalize_webhook(Some(&pasted)).expect("a webhook");
        assert_eq!(normalized.url, format!("{HOOK}?thread_id=123456789012345678"));
        assert_eq!(normalized.thread_id, Some(123_456_789_012_345_678));
        assert_eq!(webhook_without_thread(&normalized.url), HOOK);
        assert_eq!(normalize_webhook(Some(&format!("{HOOK}?wait=true"))).map(|n| n.url).as_deref(), Some(HOOK));
        for bad in [
            "",
            "http://discord.com/api/webhooks/123456789012345678/WebhookPartOfTheChecks_9876543210",
            "https://evil.com/api/webhooks/1/2",
        ] {
            assert!(normalize_webhook(Some(bad)).is_none(), "{bad}");
        }
        assert!(normalize_webhook(Some(&format!("{HOOK}?thread_id=0"))).is_some_and(|n| n.thread_id.is_none()));
        assert!(contains_webhook(Some(&format!("name {}", HOOK.to_uppercase()))));
        assert!(contains_webhook(Some(
            "discord.com/api/v10/webhooks/123456789012345678/WebhookPartOfTheChecks_9876543210"
        )));
        assert!(!contains_webhook(Some("Trebuchet")));
        assert_eq!(versioned(HOOK), HOOK.replace("/api/webhooks/", "/api/v10/webhooks/"));
    }

    #[test]
    fn secrets_of_a_webhook_are_redacted() {
        let hook = "https://discord.com/api/webhooks/123456789012345679/zyxwvutsrqponmlkjihgfedcba9876543210";
        register_webhook_secret(hook);
        let text = redactor::redact(Some("token zyxwvutsrqponmlkjihgfedcba9876543210 here"));
        assert!(!text.contains("zyxwvutsrqponmlkjihgfedcba9876543210"));
    }

    #[test]
    fn payload_switches_mentions_off_and_keeps_limits() {
        let time = chrono::Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap();
        let mut embed = BotWebhookEmbed::new("t".repeat(300), "d", 0x1F_E67E22, Some(time));
        embed.url = Some("https://steamcommunity.com/x".into());
        embed.thumbnail_url = Some("http://insecure.example/x.png".into());
        let message = BotWebhookMessage {
            username: Some("Trebuchet".into()),
            avatar_url: Some("  ".into()),
            text: Some("x".repeat(2100)),
            embed: Some(embed),
        };
        let json: Value = serde_json::from_str(&webhook_payload(&message)).unwrap();
        assert_eq!(json["allowed_mentions"]["parse"], json!([]));
        assert_eq!(json["username"], "Trebuchet");
        assert!(json.get("avatar_url").is_none());
        assert_eq!(json["content"].as_str().unwrap().len(), 2000);
        assert_eq!(json["embeds"][0]["title"].as_str().unwrap().len(), 256);
        assert_eq!(json["embeds"][0]["color"], 0xE67E22);
        assert_eq!(json["embeds"][0]["timestamp"], "2026-10-23T12:00:00.000Z");
        assert_eq!(json["embeds"][0]["url"], "https://steamcommunity.com/x");
        assert!(json["embeds"][0].get("thumbnail").is_none());
    }

    #[test]
    fn retry_after_is_short_or_nothing() {
        assert_eq!(retry_after(None, r#"{"retry_after": 1.5}"#), Some(Duration::from_secs_f64(1.6)));
        assert_eq!(retry_after(Some("2"), "{}"), Some(Duration::from_secs_f64(2.1)));
        assert_eq!(retry_after(None, r#"{"retry_after": 30}"#), None);
        assert_eq!(retry_after(None, "not json"), None);
        for huge in [r#"{"retry_after": 1e308}"#, r#"{"retry_after": "inf"}"#, r#"{"retry_after": "NaN"}"#] {
            assert_eq!(retry_after(None, huge), None, "{huge}");
        }
        for header in ["inf", "infinity", "1e308", "1e20", "NaN"] {
            assert_eq!(retry_after(Some(header), "{}"), None, "{header}");
        }
        assert_eq!(
            refused(403, r#"{"code": 50013, "message": "Missing\nPermissions"}"#).to_string(),
            "Discord refused the webhook (HTTP 403 code 50013): Missing Permissions"
        );
    }

    struct Slow;

    #[async_trait]
    impl BotWebhookClient for Slow {
        async fn send(
            &self,
            _: &str,
            _: &BotWebhookMessage,
            _: u64,
            token: &CancellationToken,
        ) -> Result<(), BotWebhookError> {
            token.cancelled().await;
            Err(BotWebhookError::Cancelled)
        }
    }

    #[tokio::test]
    async fn a_send_over_budget_is_cancelled() {
        let token = CancellationToken::new();
        let result =
            send_within(&Slow, HOOK, &BotWebhookMessage::default(), ANY_SERVER, Duration::from_millis(20), &token)
                .await;
        assert_eq!(result, Err(BotWebhookError::Failed("Discord did not answer in time.".into())));
    }

    /// Answers one request on 127.0.0.1 with `head` and then `body` (`endless`: again and again until the client goes).
    async fn answer_once(head: &'static str, body: Vec<u8>, endless: bool) -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await;
            stream.write_all(head.as_bytes()).await.unwrap();
            while stream.write_all(&body).await.is_ok() && endless {}
            let _ = stream.shutdown().await;
        });
        format!("http://{address}/")
    }

    #[tokio::test]
    async fn answers_are_read_up_to_a_limit() {
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let short = answer_once("HTTP/1.1 429 X\r\nConnection: close\r\n\r\n", br#"{"retry_after":1}"#.to_vec(), false);
        let response = http.get(short.await).send().await.unwrap();
        assert_eq!(read_text_limited(response, MAX_ANSWER_BYTES).await.unwrap(), r#"{"retry_after":1}"#);
        // No Content-Length and a body that never ends: abandoned at the limit instead of read into memory.
        let endless = answer_once("HTTP/1.1 400 X\r\nConnection: close\r\n\r\n", vec![b'x'; 64 * 1024], true);
        let response = http.get(endless.await).send().await.unwrap();
        assert!(response.content_length().is_none());
        let read = tokio::time::timeout(Duration::from_secs(10), read_text_limited(response, MAX_ANSWER_BYTES)).await;
        assert_eq!(read.expect("not read to the end").unwrap(), "");
        let announced = answer_once("HTTP/1.1 400 X\r\nContent-Length: 20000\r\n\r\n", vec![b'x'; 20_000], false);
        let response = http.get(announced.await).send().await.unwrap();
        assert_eq!(read_text_limited(response, MAX_ANSWER_BYTES).await.unwrap(), "");
    }
}
