//! Keeps the public status message of every server in the admin channel up to date (port of `BotStatusBoard.cs`): posts
//! it once and edits that one message from then on, posts a new one when it was deleted. A change is written at once (at
//! most every 2 s), the message is edited at least every 5 minutes even when nothing changed, and a server that starts or
//! stops is read every 15 s. Without an admin channel or a valid policy it does nothing.

use crate::actions::BotActions;
use crate::command::bot_id;
use crate::input_rules::MAX_INSTANCE;
use crate::interaction::{BotChannelClient, BotEditResult, BotSettings};
use crate::policy::BotPolicy;
use crate::status_message::{BotServerState, BotServerStatus, BotStatusMessage, build_status_message};
use crate::texts::BotTexts;
use crate::util::{Clock, UtcTime};
use chrono::TimeDelta;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio_util::sync::CancellationToken;

/// Called once per state change that held for the settle time, with the state before (`Notes`).
pub type StateNotes = Arc<dyn Fn(&BotServerStatus, BotServerState) + Send + Sync>;

/// The timings of the board (the init properties of `BotStatusBoard`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BoardTimings {
    /// How long a new state has to hold before the audit channel is told (10 s).
    pub settle_time: TimeDelta,
    /// Shortest time between two edits of the same message (2 s).
    pub min_edit_interval: TimeDelta,
    /// The longest time a message stays untouched (5 min).
    pub heartbeat_interval: TimeDelta,
    /// How often the state is read while a server starts or stops (15 s).
    pub busy_interval: TimeDelta,
}

impl Default for BoardTimings {
    fn default() -> Self {
        Self {
            settle_time: TimeDelta::seconds(10),
            min_edit_interval: TimeDelta::seconds(2),
            heartbeat_interval: TimeDelta::minutes(5),
            busy_interval: TimeDelta::seconds(15),
        }
    }
}

#[derive(Default)]
struct Entry {
    signature: String,
    last_write: Option<UtcTime>,
    failures: u32,
    retry_after: Option<UtcTime>,
    last_state: Option<BotServerState>,
    candidate: Option<(BotServerState, UtcTime)>,
}

#[derive(Default)]
struct BoardState {
    entries: HashMap<i32, Entry>,
    guild_id: u64,
    channel_id: u64,
}

/// The status board (port of `BotStatusBoard`).
pub struct BotStatusBoard {
    actions: Arc<dyn BotActions>,
    channel: Arc<dyn BotChannelClient>,
    settings: Arc<dyn BotSettings>,
    clock: Clock,
    timings: BoardTimings,
    notes: Option<StateNotes>,
    gate: tokio::sync::Mutex<BoardState>,
    names: Mutex<HashMap<i32, String>>,
    reset_requested: AtomicBool,
}

impl BotStatusBoard {
    /// A board writing through `channel` into the admin channel of `settings`.
    pub fn new(
        actions: Arc<dyn BotActions>,
        channel: Arc<dyn BotChannelClient>,
        settings: Arc<dyn BotSettings>,
        clock: Clock,
        timings: BoardTimings,
        notes: Option<StateNotes>,
    ) -> Self {
        Self {
            actions,
            channel,
            settings,
            clock,
            timings,
            notes,
            gate: tokio::sync::Mutex::new(BoardState::default()),
            names: Mutex::new(HashMap::new()),
            reset_requested: AtomicBool::new(false),
        }
    }

    /// The timings of the board.
    pub fn timings(&self) -> BoardTimings {
        self.timings
    }

    /// The name the board shows for a server (the last one it read), `None` while it has not seen it (`NameOf`).
    pub fn name_of(&self, instance: i32) -> Option<String> {
        self.names.lock().ok().and_then(|n| n.get(&instance).cloned())
    }

    /// Forget the posted messages (the admin channel changed); takes effect with the next refresh (`Reset`).
    pub fn reset(&self) {
        self.reset_requested.store(true, Ordering::SeqCst);
    }

    /// Call when something changed and when the time it returned is over (`RefreshAsync`). Never fails. Returns when the
    /// next call is due at the latest.
    pub async fn refresh(&self, token: &CancellationToken, force: bool) -> TimeDelta {
        let mut next = self.timings.heartbeat_interval;
        let mut state = tokio::select! {
            state = self.gate.lock() => state,
            () = token.cancelled() => return next,
        };
        if self.reset_requested.swap(false, Ordering::SeqCst) {
            state.entries.clear();
            state.channel_id = 0;
        }
        let Some(policy) = self.settings.policy() else { return next };
        let channel_id = self.settings.admin_channel_id();
        if channel_id == 0 || !bot_id::is_valid(channel_id) {
            return next;
        }
        // The messages of another channel are not ours to edit.
        if channel_id != state.channel_id || policy.guild_id != state.guild_id {
            state.entries.clear();
            state.guild_id = policy.guild_id;
            state.channel_id = channel_id;
        }
        let statuses = self.actions.statuses(token).await;
        // Nothing came back although there are servers: the launcher did not answer, ask again soon.
        if statuses.is_empty() && self.actions.instance_count() > 0 {
            next = self.timings.busy_interval;
        }
        let texts = BotTexts::for_language(Some(&policy.language));
        let now = (self.clock)();
        for status in statuses.iter().filter(|x| policy.is_managed(x.instance)).take(25) {
            if token.is_cancelled() {
                break;
            }
            if let Ok(mut names) = self.names.lock() {
                names.insert(status.instance, status.name.clone());
            }
            let settle = self.tell_state_change(&mut state, status, now);
            let due = self.refresh_message(&mut state, status, texts, channel_id, now, force).await;
            let due = match settle {
                Some(wait) if wait < due => wait,
                _ => due,
            };
            next = next.min(due);
        }
        if !token.is_cancelled() {
            next = next.min(self.retire_unmanaged(&mut state, &policy, texts, channel_id, now).await);
        }
        self.settings.flush_status_messages().await;
        next
    }

    /// A state that holds for the settle time is told once, with the name of the server; a flicker is not. Returns when
    /// the state has to be looked at again to decide, `None` when nothing is undecided.
    fn tell_state_change(&self, state: &mut BoardState, status: &BotServerStatus, now: UtcTime) -> Option<TimeDelta> {
        let entry = state.entries.entry(status.instance).or_default();
        let Some(told) = entry.last_state else {
            // The first look tells nothing, it is the starting point.
            entry.last_state = Some(status.state);
            return None;
        };
        if status.state == told {
            entry.candidate = None;
            return None;
        }
        let candidate = match entry.candidate {
            Some(c) if c.0 == status.state => c,
            _ => {
                let fresh = (status.state, now);
                entry.candidate = Some(fresh);
                fresh
            }
        };
        let held = now - candidate.1;
        if held < self.timings.settle_time {
            return Some(at_least_a_second(self.timings.settle_time - held));
        }
        entry.last_state = Some(status.state);
        entry.candidate = None;
        if let Some(notes) = &self.notes {
            notes(status, told);
        }
        None
    }

    async fn refresh_message(
        &self,
        state: &mut BoardState,
        status: &BotServerStatus,
        texts: &BotTexts,
        channel_id: u64,
        now: UtcTime,
        force: bool,
    ) -> TimeDelta {
        let message = build_status_message(status, texts, now);
        let signature = signature(&message);
        let timings = self.timings;
        // A server that is starting or stopping is read more often, a calm one every few minutes.
        let calm = if matches!(status.state, BotServerState::Starting | BotServerState::Stopping) {
            timings.busy_interval
        } else {
            timings.heartbeat_interval
        };
        let entry = state.entries.entry(status.instance).or_default();
        // A message that keeps failing is not tried again every refresh.
        if !force && let Some(retry) = entry.retry_after.filter(|r| now < *r) {
            return at_least_a_second(retry - now);
        }
        let mut message_id = self.settings.status_message_id(status.instance);
        let changed = entry.signature != signature || message_id == 0;
        let since_write = entry.last_write.map_or(TimeDelta::MAX, |w| now - w);
        let until_stale = entry.last_write.map_or(TimeDelta::MIN, |w| w + timings.heartbeat_interval - now);
        // Nothing new and not yet time for the regular edit.
        if !force && !changed && until_stale > TimeDelta::zero() {
            return at_least_a_second(until_stale.min(calm));
        }
        if !force && message_id != 0 && since_write < timings.min_edit_interval {
            // Edited a moment ago: it is written as soon as the interval is over.
            return at_least_a_second(timings.min_edit_interval - since_write);
        }
        if message_id != 0 {
            match self.channel.edit_status(channel_id, message_id, &message).await {
                // A failure that is not "gone" (rate limit, network) must not post a duplicate: try again.
                BotEditResult::Failed => return back_off(entry, now),
                BotEditResult::Gone => message_id = 0,
                BotEditResult::Edited => {}
            }
        }
        if message_id == 0 {
            match self.channel.post_status(channel_id, &message).await {
                Some(new_id) => self.settings.set_board_message(state.guild_id, channel_id, status.instance, new_id),
                None => return back_off(entry, now),
            }
        }
        entry.signature = signature;
        entry.last_write = Some(now);
        entry.failures = 0;
        entry.retry_after = None;
        calm
    }

    // A server that was taken out of the settings keeps its old message: it is replaced by a note without buttons, once.
    async fn retire_unmanaged(
        &self,
        state: &mut BoardState,
        policy: &BotPolicy,
        texts: &BotTexts,
        channel_id: u64,
        now: UtcTime,
    ) -> TimeDelta {
        let mut next = self.timings.heartbeat_interval;
        if policy.managed_instances.is_none() {
            return next;
        }
        let count = self.actions.instance_count();
        let mut instance = 0;
        while instance < count && instance <= MAX_INSTANCE {
            let current = instance;
            instance += 1;
            if policy.is_managed(current) {
                continue;
            }
            let message_id = self.settings.status_message_id(current);
            if message_id == 0 {
                continue;
            }
            let entry = state.entries.entry(current).or_default();
            if let Some(retry) = entry.retry_after.filter(|r| now < *r) {
                next = next.min(at_least_a_second(retry - now));
                continue;
            }
            let note = BotStatusMessage::note(texts.not_managed_title, texts.updated_footer, Some(now));
            if self.channel.edit_status(channel_id, message_id, &note).await == BotEditResult::Failed {
                next = next.min(back_off(entry, now));
                continue;
            }
            self.settings.set_board_message(policy.guild_id, channel_id, current, 0);
            state.entries.remove(&current);
        }
        next
    }
}

fn at_least_a_second(span: TimeDelta) -> TimeDelta {
    span.max(TimeDelta::seconds(1))
}

/// 30 seconds, doubling up to 10 minutes: a lasting problem costs a request now and then, not every refresh.
fn back_off(entry: &mut Entry, now: UtcTime) -> TimeDelta {
    entry.failures += 1;
    let seconds = (30.0 * 2f64.powi(entry.failures.saturating_sub(1).min(5) as i32)).min(600.0);
    let retry = now + TimeDelta::milliseconds((seconds * 1000.0) as i64);
    entry.retry_after = Some(retry);
    at_least_a_second(retry - now)
}

fn signature(message: &BotStatusMessage) -> String {
    let fields: Vec<String> =
        message.fields.iter().map(|f| format!("{}\u{1d}{}\u{1d}{}", f.name, f.value, f.inline)).collect();
    let buttons: Vec<String> = message
        .buttons
        .iter()
        .map(|b| format!("{}\u{1d}{}\u{1d}{:?}\u{1d}{}", b.custom_id, b.label, b.style, b.disabled))
        .collect();
    [message.title.clone(), message.color.to_string(), fields.join("\u{1e}"), buttons.join("\u{1e}")].join("\u{1f}")
}
