//! Tells the audit channel (if one is set) everything the bot does (port of `BotAuditChannelFeed.cs`): each request that
//! was asked, done, refused, slowed down or cancelled, and what the bot noticed itself (a server that changed its state, the
//! bot that connected or has a problem). Lines are queued (100, the oldest dropped) and sent one by one 1.2 s apart,
//! through the audit webhook (10 s budget, under its own name and picture) or, when that does not work, into the audit
//! channel. The exact reason of a refusal stays in the log file.

use crate::audit::{BotAuditEntry, BotAuditLog};
use crate::audit_texts::BotAuditTexts;
use crate::connection::DiscordBotProblem;
use crate::input_rules::sanitize_note;
use crate::interaction::BotChannelClient;
use crate::policy::BotPolicy;
use crate::secrets::WebhookSource;
use crate::send_queue::SendQueue;
use crate::status_message::{BotServerState, BotServerStatus};
use crate::texts::BotTexts;
use crate::webhook::{BotWebhookClient, BotWebhookMessage, register_webhook_secret, send_within};
use regex::Regex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

/// More than this waiting at once: the oldest are dropped (`QueueLimit`).
pub const AUDIT_QUEUE_LIMIT: usize = 100;
/// Pause between two lines (`DefaultSpacing`).
pub const AUDIT_SPACING: Duration = Duration::from_millis(1200);
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(10);

static INSTANCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\binstance=(\d{1,3})\b").expect("instance"));

/// The current policy (`Func<BotPolicy?>`).
pub type PolicySource = Arc<dyn Fn() -> Option<Arc<BotPolicy>> + Send + Sync>;
/// The name of a server by instance (`Func<int, string?>`).
pub type ServerNames = Arc<dyn Fn(i32) -> Option<String> + Send + Sync>;

/// Caches what a webhook source returns for a few seconds (it reads a protected file).
pub(crate) struct WebhookCache {
    source: Option<WebhookSource>,
    cache_time: Mutex<Duration>,
    cached: Mutex<Option<(Option<String>, Instant)>>,
}

impl WebhookCache {
    pub(crate) fn new(source: Option<WebhookSource>, cache_time: Duration) -> Self {
        Self { source, cache_time: Mutex::new(cache_time), cached: Mutex::new(None) }
    }

    /// How long a read is reused (`WebhookCacheTime`, 5 s).
    pub(crate) fn set_cache_time(&self, cache_time: Duration) {
        if let Ok(mut time) = self.cache_time.lock() {
            *time = cache_time;
        }
    }

    /// The webhook, `None` when none is set or it can not be read.
    pub(crate) fn get(&self) -> Option<String> {
        let source = self.source.as_ref()?;
        let cache_time = self.cache_time.lock().map(|t| *t).unwrap_or_default();
        if let Ok(cached) = self.cached.lock()
            && let Some((url, at)) = cached.as_ref()
            && at.elapsed() < cache_time
        {
            return url.clone();
        }
        let url = source();
        // Whatever the source is: this URL never reaches a log.
        if let Some(url) = &url {
            register_webhook_secret(url);
        }
        if let Ok(mut cached) = self.cached.lock() {
            *cached = Some((url.clone(), Instant::now()));
        }
        url
    }
}

/// The audit channel feed (port of `BotAuditChannelFeed`).
pub struct BotAuditChannelFeed {
    audit: Arc<BotAuditLog>,
    channel: Arc<dyn BotChannelClient>,
    policy: PolicySource,
    server_name: ServerNames,
    webhooks: Option<Arc<dyn BotWebhookClient>>,
    webhook: WebhookCache,
    queue: SendQueue<String>,
    spacing: Duration,
    webhook_budget: Duration,
    webhook_failing: AtomicBool,
    listener: AtomicU64,
}

impl BotAuditChannelFeed {
    /// A feed of `audit` into the audit channel of the policy. With a webhook client and source the lines go through the
    /// webhook first. `spacing`: the pause between lines ([`AUDIT_SPACING`]).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        audit: Arc<BotAuditLog>,
        channel: Arc<dyn BotChannelClient>,
        policy: PolicySource,
        server_name: ServerNames,
        webhooks: Option<Arc<dyn BotWebhookClient>>,
        webhook: Option<WebhookSource>,
        spacing: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            audit,
            channel,
            policy,
            server_name,
            webhooks,
            webhook: WebhookCache::new(webhook, Duration::from_secs(5)),
            queue: SendQueue::new(AUDIT_QUEUE_LIMIT),
            spacing,
            webhook_budget: Duration::from_secs(10),
            webhook_failing: AtomicBool::new(false),
            listener: AtomicU64::new(0),
        })
    }

    /// Listens to the audit log and starts sending (`Start`).
    pub fn start(self: &Arc<Self>) {
        if self.listener.load(Ordering::SeqCst) != 0 {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        let id = self.audit.add_listener(Arc::new(move |entry: &BotAuditEntry| {
            if let Some(feed) = weak.upgrade() {
                feed.post(&feed.format(entry));
            }
        }));
        self.listener.store(id, Ordering::SeqCst);
        let weak = Arc::downgrade(self);
        self.queue.start(self.spacing, move |text: String, token: CancellationToken| {
            let weak = weak.clone();
            async move {
                if let Some(feed) = weak.upgrade() {
                    feed.send(&text, &token).await;
                }
            }
        });
    }

    // A line goes out when there is a channel to write in or a webhook that knows its own.
    fn is_active(&self, policy: Option<&BotPolicy>) -> bool {
        policy.is_some_and(|p| p.audit_channel_id != 0 || (self.webhooks.is_some() && self.webhook.get().is_some()))
    }

    /// A line of the bot itself (server state, connection), dropped at once when there is no audit channel (`Post`).
    pub fn post(&self, text: &str) {
        if self.queue.is_disposed() {
            return;
        }
        let policy = (self.policy)();
        if !self.is_active(policy.as_deref()) {
            return;
        }
        let clean = sanitize_note(Some(text));
        if !clean.is_empty() {
            self.queue.push(clean);
        }
    }

    /// A server changed its state: told in words, with the name of the server (`PostStateChange`).
    pub fn post_state_change(&self, status: &BotServerStatus, before: BotServerState) {
        let policy = (self.policy)();
        let language = policy.as_deref().map(|p| p.language.as_str());
        let line = BotAuditTexts::for_language(language).state_changed(
            Some(&status.name),
            status.instance,
            before,
            status.state,
            BotTexts::for_language(language),
        );
        self.post(&line);
    }

    /// The bot is connected (`PostConnected`).
    pub fn post_connected(&self) {
        let policy = (self.policy)();
        self.post(BotAuditTexts::for_language(policy.as_deref().map(|p| p.language.as_str())).connected);
    }

    /// The bot has a problem (`PostProblem`).
    pub fn post_problem(&self, problem: DiscordBotProblem) {
        let policy = (self.policy)();
        self.post(&BotAuditTexts::for_language(policy.as_deref().map(|p| p.language.as_str())).problem_text(problem));
    }

    /// A newer Trebuchet is offered on the computer of the servers, in the language of the bot (new in Rust).
    pub fn post_trebuchet_update(&self, version: &str, running: &str) {
        let policy = (self.policy)();
        let texts = BotAuditTexts::for_language(policy.as_deref().map(|p| p.language.as_str()));
        self.post(&texts.trebuchet_update_text(version, running));
    }

    /// One line for the channel in the language of the bot, empty when the entry adds nothing (`Format`).
    pub fn format(&self, entry: &BotAuditEntry) -> String {
        let policy = (self.policy)();
        let language = policy.as_deref().map(|p| p.language.as_str());
        let name = INSTANCE
            .captures(&entry.parameters)
            .and_then(|c| c[1].parse::<i32>().ok())
            .and_then(|instance| (self.server_name)(instance));
        BotAuditTexts::for_language(language).format(entry, name.as_deref(), language)
    }

    /// Waits until everything queued so far was sent or dropped (`FlushAsync`).
    pub async fn flush(&self, timeout: Duration) -> bool {
        self.queue.flush(timeout, || false).await
    }

    async fn send(&self, text: &str, token: &CancellationToken) {
        let Some(policy) = (self.policy)() else { return };
        // The webhook first; when it does not work the bot writes into the audit channel (when one is set).
        if let (Some(client), Some(url)) = (&self.webhooks, self.webhook.get()) {
            let message = BotWebhookMessage {
                username: Some(policy.audit_name.clone()).filter(|n| !n.trim().is_empty()),
                avatar_url: Some(policy.audit_avatar_url.clone()).filter(|n| !n.trim().is_empty()),
                text: Some(text.to_string()),
                embed: None,
            };
            // The call is cancelled when the time is up: a line is never delivered twice (webhook and channel).
            match send_within(client.as_ref(), &url, &message, policy.guild_id, self.webhook_budget, token).await {
                Ok(()) => {
                    self.webhook_failing.store(false, Ordering::SeqCst);
                    return;
                }
                Err(crate::webhook::BotWebhookError::Cancelled) => return,
                Err(error) => {
                    // A webhook that stops working is worth one warning, not one per line.
                    if !self.webhook_failing.swap(true, Ordering::SeqCst) {
                        tracing::warn!("Discord bot: the audit webhook refused a line: {error}");
                    }
                }
            }
        }
        if policy.audit_channel_id == 0 {
            return;
        }
        match tokio::time::timeout(CHANNEL_TIMEOUT, self.channel.post_note(policy.audit_channel_id, text)).await {
            Ok(Ok(())) => {}
            // No connection, no permission: dropped, the audit log has it.
            Ok(Err(error)) => tracing::debug!("Posting to the audit channel failed: {error}"),
            Err(_) => tracing::debug!("Posting to the audit channel failed: no answer in time"),
        }
    }

    /// Ends the feed: nothing more is sent (`Dispose`). Safe to call twice.
    pub fn dispose(&self) {
        let id = self.listener.swap(0, Ordering::SeqCst);
        if id != 0 {
            self.audit.remove_listener(id);
        }
        self.queue.dispose();
    }
}
