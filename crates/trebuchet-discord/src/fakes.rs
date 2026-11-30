//! Stand-ins for the launcher, Discord and the settings, used by the tests (the fakes of the C# checks).

use crate::actions::{BotActionOutcome, BotActionResult, BotActions};
use crate::interaction::{
    BotChannelClient, BotEditResult, BotError, BotReasonModal, BotReply, BotResponder, BotSettings,
};
use crate::policy::BotPolicy;
use crate::status_message::{BotServerStatus, BotStatusMessage};
use crate::util::{Clock, UtcTime};
use crate::webhook::{BotWebhookClient, BotWebhookError, BotWebhookMessage};
use async_trait::async_trait;
use chrono::{TimeDelta, TimeZone, Utc};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicI32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// A clock moved by hand.
#[derive(Clone)]
pub struct TestClock(pub Arc<Mutex<UtcTime>>);

impl TestClock {
    pub fn at(time: UtcTime) -> Self {
        Self(Arc::new(Mutex::new(time)))
    }

    pub fn start() -> Self {
        Self::at(Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap())
    }

    pub fn now(&self) -> UtcTime {
        *self.0.lock().unwrap()
    }

    pub fn advance(&self, span: TimeDelta) {
        *self.0.lock().unwrap() += span;
    }

    pub fn advance_seconds(&self, seconds: f64) {
        self.advance(TimeDelta::milliseconds((seconds * 1000.0) as i64));
    }

    pub fn clock(&self) -> Clock {
        let inner = self.0.clone();
        Arc::new(move || *inner.lock().unwrap())
    }
}

type Hook = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = BotActionResult> + Send>> + Send + Sync>;

/// The launcher: records every call, answers with `result`.
pub struct FakeActions {
    pub instance_count: AtomicI32,
    pub calls: Mutex<Vec<String>>,
    pub statuses: Mutex<Vec<BotServerStatus>>,
    pub result: Mutex<BotActionResult>,
    pub hook: Mutex<Option<Hook>>,
    pub changes: broadcast::Sender<()>,
}

impl Default for FakeActions {
    fn default() -> Self {
        Self {
            instance_count: AtomicI32::new(2),
            calls: Mutex::new(Vec::new()),
            statuses: Mutex::new(Vec::new()),
            result: Mutex::new(BotActionResult::new(BotActionOutcome::Done)),
            hook: Mutex::new(None),
            changes: broadcast::channel(16).0,
        }
    }
}

impl FakeActions {
    pub fn with(statuses: Vec<BotServerStatus>) -> Arc<Self> {
        let actions = Self::default();
        *actions.statuses.lock().unwrap() = statuses;
        Arc::new(actions)
    }

    pub fn set_result(&self, result: BotActionResult) {
        *self.result.lock().unwrap() = result;
    }

    pub fn set_hook(&self, hook: Option<Hook>) {
        *self.hook.lock().unwrap() = hook;
    }

    pub fn update_status(&self, index: usize, change: impl FnOnce(&mut BotServerStatus)) {
        change(&mut self.statuses.lock().unwrap()[index]);
    }

    pub fn done(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().filter(|c| *c != "statuses").cloned().collect()
    }

    pub fn executed(&self) -> usize {
        self.done().len()
    }

    pub fn calls(&self) -> usize {
        self.calls.lock().unwrap().len()
    }

    async fn answer(&self, call: String) -> BotActionResult {
        self.calls.lock().unwrap().push(call);
        let hook = self.hook.lock().unwrap().clone();
        match hook {
            Some(hook) => hook().await,
            None => self.result.lock().unwrap().clone(),
        }
    }
}

fn minutes_of(delay: Duration) -> u64 {
    delay.as_secs() / 60
}

#[async_trait]
impl BotActions for FakeActions {
    fn instance_count(&self) -> i32 {
        self.instance_count.load(Ordering::SeqCst)
    }

    async fn statuses(&self, _: &CancellationToken) -> Vec<BotServerStatus> {
        self.calls.lock().unwrap().push("statuses".into());
        self.statuses.lock().unwrap().clone()
    }

    fn subscribe_status_changes(&self) -> broadcast::Receiver<()> {
        self.changes.subscribe()
    }

    async fn postpone(&self, instance: i32, minutes: i32, reason: &str, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("postpone {instance} {minutes} {reason}")).await
    }

    async fn resume(&self, instance: i32, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("resume {instance}")).await
    }

    async fn cancel(&self, instance: i32, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("cancel {instance}")).await
    }

    async fn restart(&self, instance: i32, delay: Duration, reason: &str, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("restart {instance} {} {reason}", minutes_of(delay))).await
    }

    async fn stop(&self, instance: i32, delay: Duration, reason: &str, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("stop {instance} {} {reason}", minutes_of(delay))).await
    }

    async fn start(&self, instance: i32, _: &CancellationToken) -> BotActionResult {
        self.answer(format!("start {instance}")).await
    }

    async fn update(&self, _: &CancellationToken) -> BotActionResult {
        self.answer("update".into()).await
    }

    async fn check_updates(&self, _: &CancellationToken) -> BotActionResult {
        self.answer("checkupdates".into()).await
    }
}

/// Discord as one interaction sees it: records the answers.
#[derive(Default)]
pub struct FakeResponder {
    pub replies: Mutex<Vec<(bool, BotReply)>>,
    pub modals: Mutex<Vec<BotReasonModal>>,
    pub throws: bool,
    pub modal_impossible: bool,
}

impl FakeResponder {
    pub fn replies(&self) -> Vec<(bool, BotReply)> {
        self.replies.lock().unwrap().clone()
    }

    pub fn last(&self) -> BotReply {
        self.replies.lock().unwrap().last().map(|r| r.1.clone()).expect("an answer")
    }

    pub fn last_text(&self) -> String {
        self.last().text
    }

    pub fn modals(&self) -> Vec<BotReasonModal> {
        self.modals.lock().unwrap().clone()
    }
}

#[async_trait]
impl BotResponder for FakeResponder {
    async fn reply(&self, reply: BotReply) -> Result<(), BotError> {
        if self.throws {
            return Err(BotError::new("discord is down"));
        }
        self.replies.lock().unwrap().push((false, reply));
        Ok(())
    }

    async fn update(&self, reply: BotReply) -> Result<(), BotError> {
        if self.throws {
            return Err(BotError::new("discord is down"));
        }
        self.replies.lock().unwrap().push((true, reply));
        Ok(())
    }

    async fn show_modal(&self, modal: BotReasonModal) -> Result<bool, BotError> {
        if self.throws {
            return Err(BotError::new("discord is down"));
        }
        if self.modal_impossible {
            return Ok(false);
        }
        self.modals.lock().unwrap().push(modal);
        Ok(true)
    }
}

/// The settings of the running bot.
#[derive(Default)]
pub struct FakeSettings {
    pub policy: Mutex<Option<Arc<BotPolicy>>>,
    pub admin_channel: AtomicU64,
    pub set_channels: Mutex<Vec<u64>>,
    pub ids: Mutex<HashMap<i32, u64>>,
}

impl FakeSettings {
    pub fn new(policy: Option<BotPolicy>, admin_channel: u64) -> Arc<Self> {
        let settings = Self::default();
        *settings.policy.lock().unwrap() = policy.map(Arc::new);
        settings.admin_channel.store(admin_channel, Ordering::SeqCst);
        Arc::new(settings)
    }

    pub fn set_policy(&self, policy: Option<BotPolicy>) {
        *self.policy.lock().unwrap() = policy.map(Arc::new);
    }

    pub fn id(&self, instance: i32) -> u64 {
        self.ids.lock().unwrap().get(&instance).copied().unwrap_or(0)
    }
}

#[async_trait]
impl BotSettings for FakeSettings {
    fn policy(&self) -> Option<Arc<BotPolicy>> {
        self.policy.lock().unwrap().clone()
    }

    fn admin_channel_id(&self) -> u64 {
        self.admin_channel.load(Ordering::SeqCst)
    }

    async fn set_admin_channel(&self, channel_id: u64) -> Result<(), BotError> {
        self.set_channels.lock().unwrap().push(channel_id);
        self.admin_channel.store(channel_id, Ordering::SeqCst);
        Ok(())
    }

    fn status_message_id(&self, instance: i32) -> u64 {
        self.id(instance)
    }

    fn set_status_message_id(&self, instance: i32, message_id: u64) {
        self.ids.lock().unwrap().insert(instance, message_id);
    }
}

/// The admin and audit channels.
pub struct FakeChannel {
    next: AtomicU64,
    pub posts: Mutex<Vec<(u64, u64, BotStatusMessage)>>,
    pub edits: Mutex<Vec<(u64, u64, BotStatusMessage)>>,
    pub notes: Mutex<Vec<(u64, String)>>,
    pub existing: Mutex<HashSet<(u64, u64)>>,
    pub throw_on_post: Mutex<bool>,
    pub refuse_posts: Mutex<bool>,
    pub fail_edits: Mutex<bool>,
    pub throw_on_note: Mutex<bool>,
    pub note_gate: Mutex<Option<Arc<tokio::sync::Semaphore>>>,
    pub post_attempts: AtomicUsize,
}

impl Default for FakeChannel {
    fn default() -> Self {
        Self {
            next: AtomicU64::new(900_000_000_000_000_000),
            posts: Mutex::default(),
            edits: Mutex::default(),
            notes: Mutex::default(),
            existing: Mutex::default(),
            throw_on_post: Mutex::new(false),
            refuse_posts: Mutex::new(false),
            fail_edits: Mutex::new(false),
            throw_on_note: Mutex::new(false),
            note_gate: Mutex::new(None),
            post_attempts: AtomicUsize::new(0),
        }
    }
}

impl FakeChannel {
    pub fn posts(&self) -> Vec<(u64, u64, BotStatusMessage)> {
        self.posts.lock().unwrap().clone()
    }

    pub fn edits(&self) -> Vec<(u64, u64, BotStatusMessage)> {
        self.edits.lock().unwrap().clone()
    }

    pub fn notes(&self) -> Vec<(u64, String)> {
        self.notes.lock().unwrap().clone()
    }

    pub fn note_texts(&self) -> Vec<String> {
        self.notes().into_iter().map(|n| n.1).collect()
    }
}

#[async_trait]
impl BotChannelClient for FakeChannel {
    async fn post_status(&self, channel_id: u64, message: &BotStatusMessage) -> Option<u64> {
        self.post_attempts.fetch_add(1, Ordering::SeqCst);
        if *self.refuse_posts.lock().unwrap() || *self.throw_on_post.lock().unwrap() {
            return None;
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        self.posts.lock().unwrap().push((channel_id, id, message.clone()));
        self.existing.lock().unwrap().insert((channel_id, id));
        Some(id)
    }

    async fn edit_status(&self, channel_id: u64, message_id: u64, message: &BotStatusMessage) -> BotEditResult {
        if *self.fail_edits.lock().unwrap() {
            return BotEditResult::Failed;
        }
        if !self.existing.lock().unwrap().contains(&(channel_id, message_id)) {
            return BotEditResult::Gone;
        }
        self.edits.lock().unwrap().push((channel_id, message_id, message.clone()));
        BotEditResult::Edited
    }

    async fn post_note(&self, channel_id: u64, text: &str) -> Result<(), BotError> {
        let gate = self.note_gate.lock().unwrap().clone();
        if let Some(gate) = gate {
            let _permit = gate.acquire().await;
        }
        if *self.throw_on_note.lock().unwrap() {
            return Err(BotError::new("no permission"));
        }
        self.notes.lock().unwrap().push((channel_id, text.to_string()));
        Ok(())
    }
}

/// A webhook: records what it sent, or refuses.
#[derive(Default)]
pub struct FakeWebhooks {
    pub sent: Mutex<Vec<(String, BotWebhookMessage, u64)>>,
    pub refuse: Mutex<bool>,
}

impl FakeWebhooks {
    pub fn sent(&self) -> Vec<(String, BotWebhookMessage, u64)> {
        self.sent.lock().unwrap().clone()
    }

    pub fn titles(&self) -> Vec<String> {
        self.sent().into_iter().filter_map(|s| s.1.embed.map(|e| e.title)).collect()
    }
}

#[async_trait]
impl BotWebhookClient for FakeWebhooks {
    async fn send(
        &self,
        url: &str,
        message: &BotWebhookMessage,
        expected: u64,
        _: &CancellationToken,
    ) -> Result<(), BotWebhookError> {
        if *self.refuse.lock().unwrap() {
            return Err(BotWebhookError::Failed("Discord refused the webhook (HTTP 404)".into()));
        }
        self.sent.lock().unwrap().push((url.to_string(), message.clone(), expected));
        Ok(())
    }
}
