//! The community log (port of `BotCommunityLog.cs`): tells the players of a server what happens to it, in a channel of
//! its own through a webhook with its own name and picture (it may be on another Discord server). A planned restart or stop
//! `CommunityLeadMinutes` before (with Discord timestamps), that it goes down now, that it is back with how long it was
//! offline, that a server was started, and that an announced restart or stop is cancelled or postponed. A crash says
//! nothing. Each event is told once (times within 2 minutes are the same event); after more than 11 minutes without a look
//! old events are not told as "now"; a cancel is told when the launcher marks it or after 8 seconds. Queue of 50, 1.2 s
//! apart, 15 s per message.

use crate::actions::BotActions;
use crate::audit_feed::{PolicySource, WebhookCache};
use crate::policy::BotPolicy;
use crate::secrets::WebhookSource;
use crate::send_queue::SendQueue;
use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use crate::texts::BotCommunityTexts;
use crate::util::{Clock, UtcTime, format_template, total_minutes, unix_seconds};
use crate::webhook::{ANY_SERVER, BotWebhookClient, BotWebhookEmbed, BotWebhookMessage, send_within};
use chrono::TimeDelta;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// More than this waiting at once: the oldest are dropped (`QueueLimit`).
pub const COMMUNITY_QUEUE_LIMIT: usize = 50;
/// Pause between two messages (`DefaultSpacing`).
pub const COMMUNITY_SPACING: Duration = Duration::from_millis(1200);
/// A calm server is looked at every 5 minutes (`CalmInterval`).
pub const CALM_INTERVAL: TimeDelta = TimeDelta::minutes(5);
/// A starting or stopping server every 15 seconds (`BusyInterval`).
pub const BUSY_INTERVAL: TimeDelta = TimeDelta::seconds(15);
const SAME_EVENT_TOLERANCE: TimeDelta = TimeDelta::minutes(2);
// The server is gone for a restart when it goes down around the time the restart was planned for.
const PLANNED_WINDOW: TimeDelta = CALM_INTERVAL;
// An announcement is only taken back when it was still this far ahead.
const CANCEL_FAR_ENOUGH: TimeDelta = TimeDelta::minutes(1);
const CANCEL_CONFIRM_AFTER: TimeDelta = TimeDelta::seconds(8);
// More silence than this means the bot was away, and what happened meanwhile is old news.
const STALE_AFTER: TimeDelta = TimeDelta::minutes(11);

/// Orange: announced.
pub const ORANGE: u32 = 0xE67E22;
/// Red: going down.
pub const RED: u32 = 0xED4245;
/// Green: online, cancelled.
pub const GREEN: u32 = 0x57F287;
/// Blue: postponed.
pub const BLUE: u32 = 0x3498DB;

#[derive(Debug, Clone, Default)]
struct Memory {
    last: Option<BotServerState>,
    seen_at: Option<UtcTime>,
    last_pending: Option<BotPendingAction>,
    last_pending_at: Option<UtcTime>,
    last_restarting: bool,
    announced_at: Option<UtcTime>,
    shown_at: Option<UtcTime>,
    shown_action: Option<BotPendingAction>,
    shown_observed_at: Option<UtcTime>,
    cancel_seen_at: Option<UtcTime>,
    offline_since: Option<UtcTime>,
    told: bool,
    told_restart: bool,
    crashed: bool,
    unknown_duration: bool,
}

/// The community log (port of `BotCommunityLog`).
pub struct BotCommunityLog {
    actions: Arc<dyn BotActions>,
    client: Arc<dyn BotWebhookClient>,
    webhook: WebhookCache,
    policy: PolicySource,
    clock: Clock,
    memory: Mutex<HashMap<i32, Memory>>,
    gate: tokio::sync::Mutex<()>,
    queue: SendQueue<BotWebhookEmbed>,
    spacing: Duration,
    send_budget: Duration,
    failing: AtomicBool,
}

impl BotCommunityLog {
    /// A log that reads the servers through `actions` and writes through `client` to the webhook of `webhook`.
    pub fn new(
        actions: Arc<dyn BotActions>,
        client: Arc<dyn BotWebhookClient>,
        webhook: WebhookSource,
        policy: PolicySource,
        clock: Clock,
        spacing: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            actions,
            client,
            webhook: WebhookCache::new(Some(webhook), Duration::from_secs(5)),
            policy,
            clock,
            memory: Mutex::new(HashMap::new()),
            gate: tokio::sync::Mutex::new(()),
            queue: SendQueue::new(COMMUNITY_QUEUE_LIMIT),
            spacing,
            send_budget: Duration::from_secs(15),
            failing: AtomicBool::new(false),
        })
    }

    /// How long the webhook read from its protected file is used before it is read again (`WebhookCacheTime`, 5 s).
    pub fn set_webhook_cache_time(&self, cache_time: Duration) {
        self.webhook.set_cache_time(cache_time);
    }

    /// Starts sending (`Start`).
    pub fn start(self: &Arc<Self>) {
        let weak: Weak<Self> = Arc::downgrade(self);
        self.queue.start(self.spacing, move |embed: BotWebhookEmbed, token: CancellationToken| {
            let weak = weak.clone();
            async move {
                if let Some(log) = weak.upgrade() {
                    log.send(embed, &token).await;
                }
            }
        });
    }

    /// Looks at the servers and tells what changed (`RefreshAsync`). Never fails. Returns when to look again: a server
    /// that starts or stops every 15 seconds, a calm one every 5 minutes, and exactly when a planned restart comes within
    /// the lead time.
    pub async fn refresh(&self, token: &CancellationToken) -> TimeDelta {
        let _gate = tokio::select! {
            gate = self.gate.lock() => gate,
            () = token.cancelled() => return CALM_INTERVAL,
        };
        let policy = (self.policy)();
        let Some(policy) = policy.filter(|p| p.community_enabled && self.webhook.get().is_some()) else {
            // Off (or no webhook): nothing is remembered, so switching it on starts with a fresh look.
            self.reset();
            return CALM_INTERVAL;
        };
        let statuses = self.actions.statuses(token).await;
        if statuses.is_empty() && self.actions.instance_count() > 0 {
            return BUSY_INTERVAL;
        }
        let now = (self.clock)();
        let managed: Vec<&BotServerStatus> =
            statuses.iter().filter(|x| policy.is_managed(x.instance)).take(25).collect();
        let several = managed.len() > 1;
        let mut next = CALM_INTERVAL;
        for status in managed {
            next = next.min(self.observe(status, now, several, &policy));
        }
        next
    }

    /// Forgets what was seen: the next look is a first look and says nothing about the past (`Reset`).
    pub fn reset(&self) {
        if let Ok(mut memory) = self.memory.lock() {
            memory.clear();
        }
    }

    /// One look at one server: counts the announcement and the changes, returns when to look again (`Observe`).
    pub fn observe(&self, status: &BotServerStatus, now: UtcTime, several: bool, policy: &BotPolicy) -> TimeDelta {
        let texts = BotCommunityTexts::for_language(Some(&policy.language));
        let mut due = if matches!(status.state, BotServerState::Starting | BotServerState::Stopping) {
            BUSY_INTERVAL
        } else {
            CALM_INTERVAL
        };
        let Ok(mut all) = self.memory.lock() else { return due };
        let memory = all.entry(status.instance).or_default();
        if memory.seen_at.is_some_and(|seen| now - seen > STALE_AFTER) {
            *memory = forgotten(memory);
        }
        let previous_look = memory.seen_at;
        memory.seen_at = Some(now);
        let before = memory.last;
        memory.last = Some(status.state);
        if status.state == BotServerState::Crashed {
            memory.crashed = true;
        }

        if before == Some(BotServerState::Online) && status.state != BotServerState::Online {
            memory.offline_since = Some(now);
            memory.told = false;
            // A crash says nothing: the launcher did not plan it.
            if status.state != BotServerState::Crashed {
                // Planned for a time between the last look and now (give or take a little), or already under way: a restart.
                let previous = previous_look.unwrap_or(now);
                let planned_restart =
                    matches!(memory.last_pending, Some(BotPendingAction::Restart | BotPendingAction::Update))
                        && memory.last_pending_at.is_some_and(|planned| {
                            planned - now <= PLANNED_WINDOW && planned >= previous - PLANNED_WINDOW
                        });
                let restart = status.restarting || memory.last_restarting || planned_restart;
                self.enqueue(if restart {
                    embed(texts.restarting_title, texts.restarting_body, RED, now, status, several)
                } else {
                    embed(texts.stopping_title, texts.stopping_body, RED, now, status, several)
                });
                memory.told = true;
                memory.told_restart = restart;
            }
            memory.announced_at = None;
            memory.shown_at = None;
            memory.cancel_seen_at = None;
        } else if before.is_some_and(|b| b != BotServerState::Online) && status.state == BotServerState::Online {
            if let (true, Some(since)) = (memory.told, memory.offline_since) {
                let template =
                    if memory.told_restart { texts.online_after_restart_body } else { texts.online_after_stop_body };
                // The offline time is the second line: it is left out when the bot did not see how long it was.
                let body = if memory.unknown_duration {
                    template.split('\n').next().unwrap_or_default().to_string()
                } else {
                    format_template(template, &[&texts.duration(now - since)])
                };
                self.enqueue(embed(texts.online_title, &body, GREEN, now, status, several));
            } else if !memory.crashed {
                // Nobody was told it went down: it was started.
                self.enqueue(embed(texts.started_title, texts.started_body, GREEN, now, status, several));
            }
            memory.told = false;
            memory.crashed = false;
            memory.unknown_duration = false;
            memory.offline_since = None;
        }

        if status.state == BotServerState::Online {
            memory.last_restarting = status.restarting;
            // The same action with no time for a moment keeps the time it had.
            if status.pending == BotPendingAction::None
                || Some(status.pending) != memory.last_pending
                || status.pending_at.is_some()
            {
                memory.last_pending_at = status.pending_at;
            }
            memory.last_pending = Some(status.pending);
            due = self.replanned(memory, status, now, policy, texts, several, due);
            if status.pending != BotPendingAction::None
                && let Some(at) = status.pending_at.filter(|at| *at > now)
            {
                let remaining = at - now;
                if remaining <= policy.community_lead {
                    let same = memory
                        .announced_at
                        .is_some_and(|told| total_minutes(at - told).abs() <= total_minutes(SAME_EVENT_TOLERANCE));
                    if !same {
                        memory.announced_at = Some(at);
                        memory.shown_at = Some(at);
                        memory.shown_action = Some(status.pending);
                        memory.shown_observed_at = Some(now);
                        self.enqueue(countdown(status, at, remaining, texts, now, several));
                    }
                    // Looked at again when the server goes down, at the latest.
                    due = due.min(remaining + TimeDelta::seconds(5));
                } else {
                    // The time the announcement is due: wake exactly then, not up to five minutes later.
                    let wait = remaining - policy.community_lead;
                    if wait < due {
                        due = wait.max(TimeDelta::seconds(1));
                    }
                }
            }
        }
        due
    }

    /// What was announced does not happen any more (cancelled) or later than told (postponed): the players are told
    /// (`Replanned`). Returns when to look again.
    #[allow(clippy::too_many_arguments)]
    fn replanned(
        &self,
        memory: &mut Memory,
        status: &BotServerStatus,
        now: UtcTime,
        policy: &BotPolicy,
        texts: &BotCommunityTexts,
        several: bool,
        due: TimeDelta,
    ) -> TimeDelta {
        let Some(shown) = memory.shown_at.filter(|shown| *shown - now > CANCEL_FAR_ENOUGH) else {
            memory.cancel_seen_at = None;
            return due;
        };
        let shown_stop = memory.shown_action == Some(BotPendingAction::Stop);
        if status.pending == BotPendingAction::None {
            // The launcher says it was cancelled after the announcement was made: no need to wait to be sure.
            let observed = memory.shown_observed_at.unwrap_or(now);
            let reported = status.cancelled_at.is_some_and(|at| at >= observed - TimeDelta::seconds(5));
            // A sequence that is no countdown shows nothing planned while it runs: that is the server going down.
            if !reported && status.sequence {
                memory.cancel_seen_at = None;
                return due;
            }
            if !reported {
                let seen = *memory.cancel_seen_at.get_or_insert(now);
                if now - seen < CANCEL_CONFIRM_AFTER {
                    return due.min(BUSY_INTERVAL);
                }
            }
            let (title, body) = if shown_stop {
                (texts.cancelled_stop_title, texts.cancelled_stop_body)
            } else {
                (texts.cancelled_restart_title, texts.cancelled_restart_body)
            };
            self.enqueue(embed(title, body, GREEN, now, status, several));
            memory.announced_at = None;
            memory.shown_at = None;
            memory.cancel_seen_at = None;
            return due;
        }
        memory.cancel_seen_at = None;
        // Another kind of action than the one that was told (a stop instead of the restart): the one told does not happen.
        if (status.pending == BotPendingAction::Stop) != shown_stop {
            if status.pending_at.is_none_or(|new_at| new_at - now > policy.community_lead) {
                let (title, body) = if shown_stop {
                    (texts.cancelled_stop_title, texts.cancelled_stop_body)
                } else {
                    (texts.cancelled_restart_title, texts.cancelled_restart_body)
                };
                self.enqueue(embed(title, body, GREEN, now, status, several));
                memory.announced_at = None;
                memory.shown_at = None;
            }
            return due;
        }
        // Later than told, and still further away than the lead time: the regular announcement would come too late.
        if let Some(moved) = status
            .pending_at
            .filter(|moved| *moved - shown > SAME_EVENT_TOLERANCE && *moved - now > policy.community_lead)
        {
            self.enqueue(postponed(status, moved, texts, now, several));
            memory.shown_at = Some(moved);
            // The reminder shortly before is still to come.
            memory.announced_at = None;
        }
        due
    }

    fn enqueue(&self, embed: BotWebhookEmbed) {
        self.queue.push(embed);
    }

    /// Waits until everything queued so far was sent or dropped (`FlushAsync`).
    pub async fn flush(&self, timeout: Duration) -> bool {
        self.queue.flush(timeout, || false).await
    }

    async fn send(&self, embed: BotWebhookEmbed, token: &CancellationToken) {
        let policy = (self.policy)();
        let (Some(policy), Some(url)) = (policy.filter(|p| p.community_enabled), self.webhook.get()) else { return };
        let message = BotWebhookMessage {
            username: Some(policy.community_name.clone()).filter(|n| !n.trim().is_empty()),
            avatar_url: Some(policy.community_avatar_url.clone()).filter(|n| !n.trim().is_empty()),
            text: None,
            embed: Some(embed),
        };
        match send_within(self.client.as_ref(), &url, &message, ANY_SERVER, self.send_budget, token).await {
            Ok(()) => self.failing.store(false, Ordering::SeqCst),
            Err(crate::webhook::BotWebhookError::Cancelled) => {}
            Err(error) => {
                // Once per outage a warning, then quiet.
                if !self.failing.swap(true, Ordering::SeqCst) {
                    tracing::warn!("Discord bot: the community log webhook refused a message: {error}");
                }
            }
        }
    }

    /// Ends the log: nothing more is sent (`Dispose`).
    pub fn dispose(&self) {
        self.queue.dispose();
    }
}

// After a long silence only one thing is kept: the players were told the server goes down and not yet that it is back.
fn forgotten(old: &Memory) -> Memory {
    if old.told {
        Memory {
            last: Some(BotServerState::Stopped),
            told: true,
            told_restart: old.told_restart,
            offline_since: old.offline_since,
            unknown_duration: true,
            ..Memory::default()
        }
    } else {
        Memory::default()
    }
}

fn countdown(
    status: &BotServerStatus,
    at: UtcTime,
    remaining: TimeDelta,
    texts: &BotCommunityTexts,
    now: UtcTime,
    several: bool,
) -> BotWebhookEmbed {
    let minutes = texts.minutes_text((total_minutes(remaining).ceil() as i32).max(1));
    let template = match status.pending {
        BotPendingAction::Stop => texts.countdown_stop,
        BotPendingAction::Update => texts.countdown_update,
        _ => texts.countdown_restart,
    };
    let word = if status.pending == BotPendingAction::Stop { texts.word_stop } else { texts.word_restart };
    let body = format_template(texts.countdown_body, &[word, &unix_seconds(at).to_string()]);
    embed(&format_template(template, &[&minutes]), &body, ORANGE, now, status, several)
}

fn postponed(
    status: &BotServerStatus,
    at: UtcTime,
    texts: &BotCommunityTexts,
    now: UtcTime,
    several: bool,
) -> BotWebhookEmbed {
    let title = if status.pending == BotPendingAction::Stop {
        texts.postponed_stop_title
    } else {
        texts.postponed_restart_title
    };
    embed(title, &format_template(texts.postponed_body, &[&unix_seconds(at).to_string()]), BLUE, now, status, several)
}

// With several servers the name tells which one it is about; with one server the name of the log says it.
fn embed(
    title: &str,
    body: &str,
    color: u32,
    now: UtcTime,
    status: &BotServerStatus,
    several: bool,
) -> BotWebhookEmbed {
    let description = if several { format!("**{}**\n{body}", status.name) } else { body.to_string() };
    BotWebhookEmbed::new(title, description, color, Some(now))
}
