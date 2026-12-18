//! Sends the state of the chosen server instance to the Mod API (`ModApiPublisher`): at start, a few seconds after the
//! state of a server changed, after every check of the mod versions and once a minute (so the API never shows it as
//! stale). Works without the Discord bot (it uses the launcher bridge of the bot, which runs either way). Never
//! follows a redirect, never logs the key or the query of the address, and after failures waits longer and longer (1
//! to 10 minutes).

use crate::config::ModApiConfig;
use crate::key_store::ModApiKeyStore;
use crate::payload::{self, BuildInput, ModApiServerInfo};
use crate::rules::{self, UrlProblem};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use trebuchet_discord::actions::{BotActions, BotModUpdates, BotModVersion};
use trebuchet_discord::token::redactor;
use url::Url;

/// One request at most this long.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// The most bytes of a refusal that are read: a longer reason is not read at all (`ReadReason`: 1024 characters).
const MAX_REASON_BYTES: usize = 1024;
/// Reading what an instance runs at most this long.
pub const SOURCE_TIMEOUT: Duration = Duration::from_secs(30);
pub const MIN_BACKOFF: Duration = Duration::from_secs(60);
pub const MAX_BACKOFF: Duration = Duration::from_secs(600);
/// The longest `Retry-After` of an HTTP 429 that is honoured: a wrong value must not stop the sending for long.
pub const MAX_RETRY_AFTER: Duration = Duration::from_secs(3600);

/// The wait an HTTP 429 asks for (`Retry-After` in seconds), at most [`MAX_RETRY_AFTER`]; `None` without a valid value.
pub fn retry_after(value: &str) -> Option<Duration> {
    let seconds: u64 = value.trim().parse().ok()?;
    (seconds > 0).then(|| Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// How a push ended (`ModApiPushOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModApiPushOutcome {
    Sent,
    /// Automatic sending is off.
    Disabled,
    /// No push address set.
    NotConfigured,
    InvalidUrl,
    InvalidServerId,
    InvalidInstance,
    NoKey,
    /// The launcher did not answer in time.
    LauncherUnavailable,
    /// 401 or 403: the key is wrong or belongs to another server ID.
    Unauthorized,
    /// 400: the API refused the content (the reason is in the detail).
    Rejected,
    TooLarge,
    /// A redirect: it is not followed (the key would go along).
    Redirected,
    ServerError,
    Unreachable,
    Cancelled,
}

impl ModApiPushOutcome {
    /// Settings that are off or missing are no failure: nothing is retried sooner or later than usual.
    pub fn is_failure(self) -> bool {
        !matches!(
            self,
            Self::Sent
                | Self::Disabled
                | Self::NotConfigured
                | Self::InvalidUrl
                | Self::InvalidServerId
                | Self::InvalidInstance
                | Self::NoKey
                | Self::Cancelled
        )
    }
}

/// `ModApiPushResult`. `detail`: short text for the panel and the log, never the key, never the query of the address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModApiPushResult {
    pub outcome: ModApiPushOutcome,
    pub status_code: u16,
    pub detail: String,
}

impl ModApiPushResult {
    pub fn new(outcome: ModApiPushOutcome) -> Self {
        Self { outcome, status_code: 0, detail: String::new() }
    }

    fn with(outcome: ModApiPushOutcome, status_code: u16, detail: impl Into<String>) -> Self {
        Self { outcome, status_code, detail: detail.into() }
    }

    pub fn success(&self) -> bool {
        self.outcome == ModApiPushOutcome::Sent
    }
}

/// Reads what a server instance runs (`IModApiSource`); `None` when it can not be read.
#[async_trait]
pub trait ModApiSource: Send + Sync {
    async fn server_info(&self, instance: i32) -> Option<ModApiServerInfo>;
}

/// Why a request did not get an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    Timeout,
    /// No connection; a short reason without the address.
    Failed(String),
}

/// Sends one push (the HTTP part, replaced in tests).
#[async_trait]
pub trait ModApiTransport: Send + Sync {
    /// POSTs `json` with the key in `X-ModAPI-Key`; the status code and, for a 400, the start of the answer.
    async fn post(&self, url: &Url, key: &str, json: String) -> Result<(u16, String), TransportError>;
}

/// The real transport: no redirects, no cookies, 15 s per request.
pub struct HttpTransport {
    client: reqwest::Client,
}

impl HttpTransport {
    pub fn new() -> Result<Self, String> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .user_agent(concat!("Trebuchet/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| e.without_url().to_string())?;
        Ok(Self { client })
    }
}

#[async_trait]
impl ModApiTransport for HttpTransport {
    async fn post(&self, url: &Url, key: &str, json: String) -> Result<(u16, String), TransportError> {
        let response = self
            .client
            .post(url.clone())
            .header("X-ModAPI-Key", key)
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::CONTENT_TYPE, "application/json; charset=utf-8")
            .body(json)
            .send()
            .await
            .map_err(transport_error)?;
        let code = response.status().as_u16();
        // Only the reason of a refusal is read, and only a short one; a 429 hands on its `Retry-After`.
        let body = match code {
            400 => read_reason(response).await,
            429 => response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned(),
            _ => String::new(),
        };
        Ok((code, body))
    }
}

/// The text of a refusal, read in chunks: empty when it is longer than [`MAX_REASON_BYTES`] (the rest is not read, also
/// without a `Content-Length`) or could not be read.
async fn read_reason(mut response: reqwest::Response) -> String {
    if response.content_length().is_some_and(|length| length > MAX_REASON_BYTES as u64) {
        return String::new();
    }
    let mut bytes = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if bytes.len() + chunk.len() <= MAX_REASON_BYTES => bytes.extend_from_slice(&chunk),
            Ok(Some(_)) | Err(_) => return String::new(),
            Ok(None) => return String::from_utf8_lossy(&bytes).into_owned(),
        }
    }
}

fn transport_error(error: reqwest::Error) -> TransportError {
    if error.is_timeout() {
        TransportError::Timeout
    } else if error.is_connect() {
        TransportError::Failed("connection failed".into())
    } else {
        // Without the address: it could carry a secret in its query.
        TransportError::Failed(error.without_url().to_string())
    }
}

/// The public IP of this computer, asked when no public address is set.
pub type ExternalIpFn = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = String> + Send>> + Send + Sync>;

/// The waits of the loop (tests make them short).
#[derive(Debug, Clone, Copy)]
pub struct ModApiTiming {
    /// Time between two automatic pushes when nothing changes.
    pub heartbeat: Duration,
    /// Changes are collected this long before they are sent (a start raises several in a row).
    pub debounce: Duration,
    /// The first push after the start.
    pub start_delay: Duration,
}

impl Default for ModApiTiming {
    fn default() -> Self {
        Self {
            heartbeat: Duration::from_secs(60),
            debounce: Duration::from_secs(3),
            start_delay: Duration::from_secs(5),
        }
    }
}

/// What the publisher is made of.
pub struct PublisherParts {
    pub config: ModApiConfig,
    pub keys: ModApiKeyStore,
    pub actions: Arc<dyn BotActions>,
    pub mod_updates: Option<Arc<dyn BotModUpdates>>,
    pub source: Arc<dyn ModApiSource>,
    pub transport: Arc<dyn ModApiTransport>,
    /// `None`: the shared [`trebuchet_net::ExternalIpProvider`].
    pub external_ip: Option<ExternalIpFn>,
    pub timing: ModApiTiming,
}

pub struct ModApiPublisher {
    config: Mutex<ModApiConfig>,
    keys: ModApiKeyStore,
    actions: Arc<dyn BotActions>,
    mod_updates: Option<Arc<dyn BotModUpdates>>,
    source: Arc<dyn ModApiSource>,
    transport: Arc<dyn ModApiTransport>,
    external_ip: ExternalIpFn,
    timing: ModApiTiming,
    send_gate: tokio::sync::Mutex<()>,
    signal: mpsc::Sender<()>,
    signals: Mutex<Option<mpsc::Receiver<()>>>,
    reset_backoff: AtomicBool,
    /// The API asked to wait (HTTP 429 with `Retry-After`): no push before then, automatic or by hand.
    blocked_until: Mutex<Option<Instant>>,
    versions: Mutex<Option<Arc<Vec<BotModVersion>>>>,
    last: Mutex<Option<(ModApiPushResult, DateTime<Utc>)>>,
    last_reported: Mutex<String>,
    cancel: CancellationToken,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ModApiPublisher {
    pub fn new(parts: PublisherParts) -> Arc<Self> {
        let (signal, signals) = mpsc::channel(1);
        let external_ip = parts.external_ip.unwrap_or_else(|| {
            Arc::new(|| Box::pin(async { trebuchet_net::ExternalIpProvider::shared().get(false).await }))
        });
        Arc::new(Self {
            config: Mutex::new(parts.config.normalized()),
            keys: parts.keys,
            actions: parts.actions,
            mod_updates: parts.mod_updates,
            source: parts.source,
            transport: parts.transport,
            external_ip,
            timing: parts.timing,
            send_gate: tokio::sync::Mutex::new(()),
            signal,
            signals: Mutex::new(Some(signals)),
            reset_backoff: AtomicBool::new(false),
            blocked_until: Mutex::new(None),
            versions: Mutex::new(None),
            last: Mutex::new(None),
            last_reported: Mutex::new(String::new()),
            cancel: CancellationToken::new(),
        })
    }

    /// Starts the loop and the listeners on `rt` (once).
    pub fn start(self: &Arc<Self>, rt: &tokio::runtime::Handle) {
        let Some(signals) = lock(&self.signals).take() else { return };
        let me = self.clone();
        rt.spawn(async move { me.run(signals).await });
        let me = self.clone();
        let mut changes = self.actions.subscribe_status_changes();
        rt.spawn(async move {
            loop {
                tokio::select! {
                    () = me.cancel.cancelled() => break,
                    change = changes.recv() => match change {
                        Ok(()) | Err(broadcast::error::RecvError::Lagged(_)) => me.signal(),
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                }
            }
        });
        if let Some(updates) = &self.mod_updates {
            let me = self.clone();
            let mut versions = updates.subscribe_mod_versions();
            rt.spawn(async move {
                loop {
                    tokio::select! {
                        () = me.cancel.cancelled() => break,
                        checked = versions.recv() => match checked {
                            Ok(list) => {
                                *lock(&me.versions) = Some(list);
                                me.signal();
                            }
                            Err(broadcast::error::RecvError::Lagged(_)) => {}
                            Err(broadcast::error::RecvError::Closed) => break,
                        },
                    }
                }
            });
        }
    }

    /// The settings as the publisher uses them.
    pub fn config(&self) -> ModApiConfig {
        lock(&self.config).clone()
    }

    /// New settings or a new key: send soon, and a failure before does not hold it back (`SettingsChanged`).
    pub fn settings_changed(&self, config: ModApiConfig) {
        *lock(&self.config) = config.normalized();
        self.reset_backoff.store(true, Ordering::SeqCst);
        self.signal();
    }

    /// The key store (the settings save and remove the key through it).
    pub fn keys(&self) -> &ModApiKeyStore {
        &self.keys
    }

    /// Sends right now, also when automatic sending is off (the button of the settings).
    pub async fn send_now(&self) -> ModApiPushResult {
        self.push(false).await
    }

    /// The result of the last push (automatic or by hand) and when it ended.
    pub fn last_result(&self) -> Option<(ModApiPushResult, DateTime<Utc>)> {
        lock(&self.last).clone()
    }

    /// Stops the loop; a request under way is cancelled.
    pub fn shutdown(&self) {
        self.cancel.cancel();
    }

    /// How long the API still asked to wait (zero when it did not).
    fn blocked_for(&self) -> Duration {
        lock(&self.blocked_until).map_or(Duration::ZERO, |until| until.saturating_duration_since(Instant::now()))
    }

    fn signal(&self) {
        // Full: a signal is already waiting, which is all that is needed.
        let _ = self.signal.try_send(());
    }

    async fn run(&self, mut signals: mpsc::Receiver<()>) {
        let mut wait = self.timing.start_delay;
        let mut failures = 0u32;
        let mut retry_at: Option<Instant> = None;
        loop {
            let signalled = tokio::select! {
                () = self.cancel.cancelled() => break,
                received = tokio::time::timeout(wait, signals.recv()) => matches!(received, Ok(Some(()))),
            };
            if signalled {
                tokio::select! {
                    () = self.cancel.cancelled() => break,
                    () = tokio::time::sleep(self.timing.debounce) => {}
                }
                // What came in during the wait is part of this push.
                while signals.try_recv().is_ok() {}
            }
            if self.reset_backoff.swap(false, Ordering::SeqCst) {
                failures = 0;
            } else if signalled
                && failures > 0
                && let Some(at) = retry_at
                && Instant::now() < at
            {
                // A change while the API fails does not shorten the wait.
                wait = at - Instant::now();
                continue;
            }
            let result = self.push(true).await;
            if result.outcome == ModApiPushOutcome::Cancelled {
                break;
            }
            if result.outcome.is_failure() {
                failures += 1;
                wait = backoff(failures).max(self.blocked_for());
                retry_at = Some(Instant::now() + wait);
            } else {
                failures = 0;
                wait = self.timing.heartbeat;
            }
        }
    }

    async fn push(&self, automatic: bool) -> ModApiPushResult {
        let _gate = tokio::select! {
            () = self.cancel.cancelled() => return ModApiPushResult::new(ModApiPushOutcome::Cancelled),
            gate = self.send_gate.lock() => gate,
        };
        let blocked = self.blocked_for();
        if !blocked.is_zero() {
            let reason = format!("rate limited, retry in {} s", blocked.as_secs().max(1));
            return ModApiPushResult::with(ModApiPushOutcome::ServerError, 429, reason);
        }
        let result = self.push_core(automatic).await;
        if result.outcome != ModApiPushOutcome::Cancelled {
            *lock(&self.last) = Some((result.clone(), Utc::now()));
            self.report(&result);
        }
        result
    }

    async fn push_core(&self, automatic: bool) -> ModApiPushResult {
        use ModApiPushOutcome as O;
        // One read of the settings: the panel may change them meanwhile.
        let config = self.config();
        if automatic && !config.enabled {
            return ModApiPushResult::new(O::Disabled);
        }
        let url = match rules::validate_push_url(&config.push_url) {
            Ok(url) => url,
            Err(UrlProblem::Empty) => return ModApiPushResult::with(O::NotConfigured, 0, "Empty"),
            Err(problem) => return ModApiPushResult::with(O::InvalidUrl, 0, format!("{problem:?}")),
        };
        if !rules::is_valid_server_id(&config.server_id) {
            return ModApiPushResult::new(O::InvalidServerId);
        }
        if config.instance < 0 || config.instance >= self.actions.instance_count() {
            return ModApiPushResult::new(O::InvalidInstance);
        }
        let Some(key) = self.keys.load() else { return ModApiPushResult::new(O::NoKey) };
        let token = self.cancel.child_token();
        let info = tokio::select! {
            () = token.cancelled() => return ModApiPushResult::new(O::Cancelled),
            info = tokio::time::timeout(SOURCE_TIMEOUT, self.source.server_info(config.instance)) => info.ok().flatten(),
        };
        let Some(info) = info else { return ModApiPushResult::new(O::LauncherUnavailable) };
        let statuses = self.actions.statuses(&token).await;
        if token.is_cancelled() {
            return ModApiPushResult::new(O::Cancelled);
        }
        let status = statuses.into_iter().find(|s| s.instance == config.instance);
        let address = if config.public_address.is_empty() {
            tokio::select! {
                () = token.cancelled() => return ModApiPushResult::new(O::Cancelled),
                ip = (self.external_ip)() => ip,
            }
        } else {
            config.public_address.clone()
        };
        let versions = lock(&self.versions).clone();
        let input = BuildInput {
            server_id: &config.server_id,
            info: &info,
            status_name: status.as_ref().map(|s| s.name.as_str()),
            address: &address,
            send_password: config.send_password,
            versions: versions.as_deref().map(Vec::as_slice),
            status: status.as_ref(),
            now: Utc::now(),
        };
        let Some(payload) = payload::build(&input) else { return ModApiPushResult::new(O::InvalidServerId) };
        let sent = tokio::select! {
            () = token.cancelled() => return ModApiPushResult::new(O::Cancelled),
            sent = self.transport.post(&url, &key, payload.to_json()) => sent,
        };
        match sent {
            Err(TransportError::Timeout) => ModApiPushResult::with(O::Unreachable, 0, "timeout"),
            Err(TransportError::Failed(reason)) => ModApiPushResult::with(O::Unreachable, 0, reason),
            Ok((code, _)) if (200..300).contains(&code) => ModApiPushResult::with(O::Sent, code, ""),
            Ok((code @ (401 | 403), _)) => ModApiPushResult::with(O::Unauthorized, code, ""),
            Ok((400, body)) => ModApiPushResult::with(O::Rejected, 400, error_of(&body)),
            Ok((413, _)) => ModApiPushResult::with(O::TooLarge, 413, ""),
            Ok((429, retry)) => {
                let wait = retry_after(&retry).unwrap_or(MIN_BACKOFF);
                *lock(&self.blocked_until) = Some(Instant::now() + wait);
                ModApiPushResult::with(O::ServerError, 429, format!("rate limited, retry in {} s", wait.as_secs()))
            }
            Ok((code @ 300..=399, _)) => ModApiPushResult::with(O::Redirected, code, ""),
            Ok((code, _)) => ModApiPushResult::with(O::ServerError, code, ""),
        }
    }

    /// Logs once per change of the outcome: a failing API every minute must not fill the log.
    fn report(&self, result: &ModApiPushResult) {
        let state = format!("{:?}/{}", result.outcome, result.status_code);
        {
            let mut last = lock(&self.last_reported);
            if *last == state {
                return;
            }
            *last = state;
        }
        let target =
            rules::validate_push_url(&self.config().push_url).map_or_else(|_| "-".into(), |u| rules::for_log(&u));
        if result.success() {
            info!("Mod API: sending to {target} works");
        } else if result.outcome.is_failure() {
            let detail = redactor::redact_str(&result.detail);
            warn!("Mod API: sending to {target} failed: {:?} {} {detail}", result.outcome, result.status_code);
        } else {
            info!("Mod API: not sending ({:?})", result.outcome);
        }
    }
}

/// `Backoff`: 1, 2, 4, 8 and then 10 minutes.
pub fn backoff(failures: u32) -> Duration {
    let factor = 2u32.pow(failures.saturating_sub(1).min(10));
    (MIN_BACKOFF * factor).min(MAX_BACKOFF)
}

/// The short reason of a 400 (`{"error":"invalid modlist entry"}`), cleaned; never more than a line.
fn error_of(body: &str) -> String {
    if body.len() > MAX_REASON_BYTES {
        return String::new();
    }
    serde_json::from_str::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(serde_json::Value::as_str).map(|e| rules::clean(e, 80)))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
