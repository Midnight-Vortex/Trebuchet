//! The questions of the bot and the IDs of its buttons: open questions with a random code (port of
//! `BotPendingActions.cs`), the budget of postponements (port of `BotPostponeBudget.cs`) and the strictly parsed custom
//! IDs `tb1:…` (port of `BotCustomId.cs`).

use crate::command::BotCommand;
use crate::util::UtcTime;
use base64::Engine;
use chrono::TimeDelta;
use regex::Regex;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

/// Which question a code belongs to (port of `BotPendingKind`): a code only answers the kind of question it was made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotPendingKind {
    /// The Confirm / Cancel buttons.
    Confirm,
    /// The menu of times (minutes of a postponement, warning time of a restart or stop).
    Menu,
    /// The window for the reason: submitting it runs the action.
    Reason,
}

/// An action the bot asked the user about (port of `BotPending`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotPending {
    /// The user it was asked.
    pub user_id: u64,
    /// What is asked about.
    pub command: BotCommand,
    /// The server, -1: none.
    pub instance: i32,
    /// When the question runs out.
    pub expires: UtcTime,
    /// The warning time chosen for a restart or stop, or the minutes of a postponement.
    pub minutes: i32,
    /// The channel it was asked in; the answer only counts from there (0: any).
    pub channel_id: u64,
    /// The question the code belongs to.
    pub kind: BotPendingKind,
}

/// A confirmation lives 30 seconds (`BotPendingActions.DefaultLifetime`).
pub const DEFAULT_QUESTION_LIFETIME: TimeDelta = TimeDelta::seconds(30);
const MAX_PENDING: usize = 500;

/// What to create (the optional parameters of `BotPendingActions.Create`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingQuestion {
    /// The user it is asked.
    pub user_id: u64,
    /// What is asked about.
    pub command: BotCommand,
    /// The server, -1: none.
    pub instance: i32,
    /// How long it may be answered.
    pub lifetime: TimeDelta,
    /// The chosen time.
    pub minutes: i32,
    /// The channel it is asked in.
    pub channel_id: u64,
    /// The kind of question.
    pub kind: BotPendingKind,
}

impl PendingQuestion {
    /// A confirmation of 30 seconds, for any channel.
    pub fn confirm(user_id: u64, command: BotCommand, instance: i32) -> Self {
        Self {
            user_id,
            command,
            instance,
            lifetime: DEFAULT_QUESTION_LIFETIME,
            minutes: 0,
            channel_id: 0,
            kind: BotPendingKind::Confirm,
        }
    }
}

/// Open questions of the bot (port of `BotPendingActions`). The buttons carry a random code, nothing else: the action stays
/// here, so it can not be forged, and it only works for the user it was offered to, once, for a short time.
#[derive(Default)]
pub struct BotPendingActions {
    entries: Mutex<HashMap<String, BotPending>>,
}

impl BotPendingActions {
    /// No open question.
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens a question and returns its code: 16 random bytes as base64url without padding (22 characters) (`Create`).
    pub fn create(&self, question: PendingQuestion, now: UtcTime) -> String {
        let mut bytes = [0u8; 16];
        if getrandom::fill(&mut bytes).is_err() {
            // No randomness: a code nobody can answer (the question just runs out).
            bytes = [0xFF; 16];
        }
        let nonce = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        if let Ok(mut entries) = self.entries.lock() {
            entries.retain(|_, entry| entry.expires > now);
            if entries.len() >= MAX_PENDING
                && let Some(oldest) = entries.iter().min_by_key(|(_, e)| e.expires).map(|(k, _)| k.clone())
            {
                entries.remove(&oldest);
            }
            entries.insert(
                nonce.clone(),
                BotPending {
                    user_id: question.user_id,
                    command: question.command,
                    instance: question.instance,
                    expires: now + question.lifetime,
                    minutes: question.minutes,
                    channel_id: question.channel_id,
                    kind: question.kind,
                },
            );
        }
        nonce
    }

    /// Takes the action out (`TryTake`): another user, an expired code or a code of another kind gets nothing and leaves
    /// the code as it is. A menu can be answered again until it runs out (`consume` false).
    pub fn try_take(
        &self,
        nonce: Option<&str>,
        user_id: u64,
        now: UtcTime,
        kind: BotPendingKind,
        consume: bool,
    ) -> Option<BotPending> {
        let nonce = nonce.filter(|n| !n.is_empty())?;
        let mut entries = self.entries.lock().ok()?;
        let entry = entries.get(nonce)?.clone();
        if entry.expires <= now {
            entries.remove(nonce);
            return None;
        }
        if entry.user_id != user_id || entry.kind != kind {
            return None;
        }
        if consume {
            entries.remove(nonce);
        }
        Some(entry)
    }

    /// Drops a question without answering it (`Discard`).
    pub fn discard(&self, nonce: Option<&str>, user_id: u64) -> bool {
        let Some(nonce) = nonce.filter(|n| !n.is_empty()) else { return false };
        let Ok(mut entries) = self.entries.lock() else { return false };
        if entries.get(nonce).is_some_and(|e| e.user_id == user_id) {
            entries.remove(nonce);
            return true;
        }
        false
    }

    /// The open questions (`Count`).
    pub fn count(&self) -> usize {
        self.entries.lock().map(|e| e.len()).unwrap_or(0)
    }
}

/// A pause that ended this long ago is a new chain (`BotPostponeBudget.IdleReset`).
pub const POSTPONE_IDLE_RESET: TimeDelta = TimeDelta::minutes(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Chain {
    anchor: UtcTime,
    server_started: Option<UtcTime>,
    last_until: UtcTime,
}

/// The state of one server's chain before a reservation, to take it back (port of `BotPostponeBudget.Snapshot`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BudgetSnapshot(Option<(UtcTime, Option<UtcTime>, UtcTime)>);

/// Bounds how long a restart, stop or update can be put off from Discord (port of `BotPostponeBudget`): every chain of
/// postponements of a server is anchored at its first one and may not reach further than that plus the maximum of the
/// settings. The chain ends when the server restarted or after 30 minutes without a postponement.
#[derive(Default)]
pub struct BotPostponeBudget {
    chains: Mutex<HashMap<i32, Chain>>,
}

impl BotPostponeBudget {
    /// No chain yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// The chain of a server as it is now (`Save`).
    pub fn save(&self, instance: i32) -> BudgetSnapshot {
        let chains = self.chains.lock();
        BudgetSnapshot(chains.ok().and_then(|c| c.get(&instance).map(|x| (x.anchor, x.server_started, x.last_until))))
    }

    /// Takes a reservation back: an action that was refused used none of the budget (`Restore`).
    pub fn restore(&self, instance: i32, snapshot: BudgetSnapshot) {
        if let Ok(mut chains) = self.chains.lock() {
            match snapshot.0 {
                None => {
                    chains.remove(&instance);
                }
                Some((anchor, server_started, last_until)) => {
                    chains.insert(instance, Chain { anchor, server_started, last_until });
                }
            }
        }
    }

    /// The minutes that may be postponed now: the requested ones, less when the chain reaches its limit, 0 when it is
    /// used up (`Reserve`).
    pub fn reserve(
        &self,
        instance: i32,
        server_started: Option<UtcTime>,
        requested_minutes: i32,
        max_pause: TimeDelta,
        now: UtcTime,
    ) -> i32 {
        if requested_minutes < 1 {
            return 0;
        }
        let Ok(mut chains) = self.chains.lock() else { return 0 };
        let fresh = Chain { anchor: now, server_started, last_until: now };
        let chain = chains.entry(instance).or_insert(fresh);
        if chain.server_started != server_started || now - chain.last_until > POSTPONE_IDLE_RESET {
            *chain = fresh;
        }
        let limit = chain.anchor + max_pause;
        let left = ((limit - now).num_milliseconds() as f64 / 60_000.0).floor();
        let granted = (requested_minutes as f64).min(left);
        if granted < 1.0 {
            return 0;
        }
        let granted = granted as i32;
        chain.last_until = now + TimeDelta::minutes(granted as i64);
        granted
    }
}

/// What a custom ID stands for (port of `BotCustomIdKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotCustomIdKind {
    /// A button of the status message: start, stop, restart, postpone, resume, cancel, check of one server.
    Action,
    /// Confirm a question.
    Confirm,
    /// Cancel a question.
    Cancel,
    /// A menu to pick from: the minutes of a postponement, the warning time of a restart or stop.
    PostponeSelect,
    /// The window for the reason that follows the menu.
    ReasonModal,
}

/// A parsed custom ID (the out parameters of `BotCustomId.TryParse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCustomId {
    /// What it is.
    pub kind: BotCustomIdKind,
    /// The command of an action button (Status otherwise).
    pub command: BotCommand,
    /// The instance of an action button (-1 otherwise).
    pub instance: i32,
    /// The code of a question (empty otherwise).
    pub nonce: String,
}

/// The longest custom ID (`BotCustomId.MaxLength`).
pub const CUSTOM_ID_MAX_LENGTH: usize = 100;

const ACTION_NAMES: [(BotCommand, &str); 7] = [
    (BotCommand::Start, "start"),
    (BotCommand::Stop, "stop"),
    (BotCommand::RestartNow, "restart"),
    (BotCommand::Postpone, "postpone"),
    (BotCommand::Resume, "resume"),
    (BotCommand::Cancel, "cancel"),
    (BotCommand::CheckUpdates, "check"),
];

static ACTION_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^tb1:a:([a-z]{4,10}):([0-9]{1,3})$").expect("action id"));
static QUESTION_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^tb1:(ok|no|pp|rs):([A-Za-z0-9_-]{22})$").expect("question id"));

/// The IDs of buttons, menus and windows (port of `BotCustomId`). They are only a name: whoever sends one still goes
/// through the full check.
pub mod custom_id {
    use super::*;

    /// `tb1:a:<name>:<instance>`; `None` for a command without a button (`ForAction`).
    pub fn for_action(command: BotCommand, instance: i32) -> Option<String> {
        let (_, name) = ACTION_NAMES.iter().find(|(c, _)| *c == command)?;
        Some(format!("tb1:a:{name}:{instance}"))
    }

    /// `tb1:ok:<nonce>` (`ForConfirm`).
    pub fn for_confirm(nonce: &str) -> String {
        format!("tb1:ok:{nonce}")
    }

    /// `tb1:no:<nonce>` (`ForCancel`).
    pub fn for_cancel(nonce: &str) -> String {
        format!("tb1:no:{nonce}")
    }

    /// `tb1:pp:<nonce>` (`ForPostponeSelect`).
    pub fn for_postpone_select(nonce: &str) -> String {
        format!("tb1:pp:{nonce}")
    }

    /// `tb1:rs:<nonce>` (`ForReasonModal`).
    pub fn for_reason_modal(nonce: &str) -> String {
        format!("tb1:rs:{nonce}")
    }

    /// Strict: anything that is not exactly one of the forms above is rejected, and an action needs an instance below
    /// `instance_count` (`TryParse`).
    pub fn parse(custom_id: Option<&str>, instance_count: i32) -> Option<ParsedCustomId> {
        let custom_id = custom_id.filter(|c| !c.is_empty() && c.len() <= CUSTOM_ID_MAX_LENGTH)?;
        if let Some(action) = ACTION_PATTERN.captures(custom_id) {
            let (command, _) = ACTION_NAMES.iter().find(|(_, n)| *n == &action[1])?;
            let instance: i32 = action[2].parse().ok()?;
            if instance < 0 || instance >= instance_count {
                return None;
            }
            return Some(ParsedCustomId {
                kind: BotCustomIdKind::Action,
                command: *command,
                instance,
                nonce: String::new(),
            });
        }
        let question = QUESTION_PATTERN.captures(custom_id)?;
        let kind = match &question[1] {
            "ok" => BotCustomIdKind::Confirm,
            "no" => BotCustomIdKind::Cancel,
            "rs" => BotCustomIdKind::ReasonModal,
            _ => BotCustomIdKind::PostponeSelect,
        };
        Some(ParsedCustomId { kind, command: BotCommand::Status, instance: -1, nonce: question[2].to_string() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::tests::{OPERATOR, STRANGER};
    use chrono::{TimeZone, Utc};

    fn t0() -> UtcTime {
        Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap()
    }

    fn kind(kind: BotPendingKind, instance: i32) -> PendingQuestion {
        PendingQuestion { kind, ..PendingQuestion::confirm(OPERATOR, BotCommand::Stop, instance) }
    }

    #[test]
    fn questions_are_answered_once_by_their_user() {
        let pending = BotPendingActions::new();
        let t0 = t0();
        let s = TimeDelta::seconds;
        let nonce = pending.create(PendingQuestion::confirm(OPERATOR, BotCommand::Stop, 2), t0);
        assert!(nonce.len() == 22 && nonce.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
        assert!(pending.try_take(Some(&nonce), STRANGER, t0, BotPendingKind::Confirm, true).is_none());
        let taken = pending.try_take(Some(&nonce), OPERATOR, t0 + s(5), BotPendingKind::Confirm, true).unwrap();
        assert!(taken.command == BotCommand::Stop && taken.instance == 2);
        assert!(pending.try_take(Some(&nonce), OPERATOR, t0 + s(6), BotPendingKind::Confirm, true).is_none());
        let late = pending.create(PendingQuestion::confirm(OPERATOR, BotCommand::Stop, 0), t0);
        assert!(pending.try_take(Some(&late), OPERATOR, t0 + s(31), BotPendingKind::Confirm, true).is_none());
        let discarded = pending.create(PendingQuestion::confirm(OPERATOR, BotCommand::Stop, 0), t0);
        assert!(!pending.discard(Some(&discarded), STRANGER) && pending.discard(Some(&discarded), OPERATOR));
        assert!(pending.try_take(Some(&discarded), OPERATOR, t0, BotPendingKind::Confirm, true).is_none());
        assert!(pending.try_take(None, OPERATOR, t0, BotPendingKind::Confirm, true).is_none());
        assert!(pending.try_take(Some("nonsense"), OPERATOR, t0, BotPendingKind::Confirm, true).is_none());
        let q = PendingQuestion::confirm(OPERATOR, BotCommand::Stop, 0);
        assert_ne!(pending.create(q, t0), pending.create(q, t0));

        let menu = pending.create(kind(BotPendingKind::Menu, 1), t0);
        assert!(pending.try_take(Some(&menu), OPERATOR, t0, BotPendingKind::Reason, true).is_none());
        assert!(pending.try_take(Some(&menu), OPERATOR, t0, BotPendingKind::Confirm, true).is_none());
        assert_eq!(
            pending.try_take(Some(&menu), OPERATOR, t0, BotPendingKind::Menu, false).map(|p| p.instance),
            Some(1)
        );
        assert!(pending.try_take(Some(&menu), OPERATOR, t0 + s(1), BotPendingKind::Menu, true).is_some());
        assert!(pending.try_take(Some(&menu), OPERATOR, t0 + s(2), BotPendingKind::Menu, true).is_none());
        let reason = pending.create(kind(BotPendingKind::Reason, 1), t0);
        assert!(pending.try_take(Some(&reason), OPERATOR, t0, BotPendingKind::Confirm, true).is_none());
        assert!(pending.try_take(Some(&reason), OPERATOR, t0, BotPendingKind::Menu, true).is_none());
        assert!(pending.try_take(Some(&reason), OPERATOR, t0, BotPendingKind::Reason, true).is_some());
        for _ in 0..700 {
            pending.create(q, t0);
        }
        assert!(pending.count() <= 500);
    }

    #[test]
    fn the_budget_grants_less_and_less() {
        let budget = BotPostponeBudget::new();
        let t = t0();
        let started = Some(t - TimeDelta::hours(1));
        let max = TimeDelta::minutes(100);
        assert_eq!(budget.reserve(0, started, 90, max, t), 90);
        assert_eq!(budget.reserve(0, started, 90, max, t + TimeDelta::minutes(1)), 90);
        assert_eq!(budget.reserve(0, started, 90, max, t + TimeDelta::minutes(50)), 50);
        assert_eq!(budget.reserve(0, started, 30, max, t + TimeDelta::seconds(5970)), 0);
        assert_eq!(budget.reserve(0, started, 0, max, t), 0);
        assert_eq!(budget.reserve(0, started, -3, max, t), 0);
        let before = budget.save(1);
        assert_eq!(budget.reserve(1, started, 60, max, t), 60);
        budget.restore(1, before);
        assert_eq!(budget.reserve(1, started, 100, max, t), 100, "A restored chain used nothing");
    }

    #[test]
    fn custom_ids_are_parsed_strictly() {
        for command in [
            BotCommand::Start,
            BotCommand::Stop,
            BotCommand::RestartNow,
            BotCommand::Postpone,
            BotCommand::Resume,
            BotCommand::Cancel,
            BotCommand::CheckUpdates,
        ] {
            for instance in [0, 3, 9] {
                let id = custom_id::for_action(command, instance).unwrap();
                let parsed = custom_id::parse(Some(&id), 10).unwrap();
                assert!(id.len() <= CUSTOM_ID_MAX_LENGTH && parsed.kind == BotCustomIdKind::Action);
                assert!(parsed.command == command && parsed.instance == instance);
            }
        }
        assert!(custom_id::parse(custom_id::for_action(BotCommand::Stop, 5).as_deref(), 5).is_none());
        let a22 = "a".repeat(22);
        let bad = [
            "".to_string(),
            "tb1".into(),
            "tb2:a:stop:0".into(),
            "TB1:a:stop:0".into(),
            "tb1:a:Stop:0".into(),
            "tb1:a:format:0".into(),
            "tb1:a:stop:-1".into(),
            "tb1:a:stop:0;x".into(),
            "tb1:a:stop:0 ".into(),
            "tb1:a:stop:0\n".into(),
            format!("tb1:ok:{a22}\n"),
            "tb1:a:stop:".into(),
            "tb1:a:stop:1000".into(),
            "tb1:ok:short".into(),
            format!("tb1:ok:{}", "a".repeat(23)),
            format!("tb1:xx:{a22}"),
            "tb1:a:status:0".into(),
            "tb1:a:update:0".into(),
            "tb1:a:Cancel:0".into(),
            "tb1:a:cancel:".into(),
            "tb1:a:cancel:0 ".into(),
            "a".repeat(101),
        ];
        for id in bad {
            assert!(custom_id::parse(Some(&id), 10).is_none(), "{id:?} is no button ID");
        }
        assert!(custom_id::parse(None, 10).is_none());
        let pending = BotPendingActions::new();
        let code = pending.create(PendingQuestion::confirm(OPERATOR, BotCommand::Stop, 0), t0());
        let confirm = custom_id::parse(Some(&custom_id::for_confirm(&code)), 1).unwrap();
        assert!(confirm.kind == BotCustomIdKind::Confirm && confirm.nonce == code);
        assert_eq!(custom_id::parse(Some(&custom_id::for_cancel(&code)), 1).unwrap().kind, BotCustomIdKind::Cancel);
        assert_eq!(
            custom_id::parse(Some(&custom_id::for_postpone_select(&code)), 1).unwrap().kind,
            BotCustomIdKind::PostponeSelect
        );
        assert_eq!(
            custom_id::parse(Some(&custom_id::for_reason_modal(&code)), 1).unwrap().kind,
            BotCustomIdKind::ReasonModal
        );
        assert!(custom_id::for_action(BotCommand::Status, 0).is_none());
    }
}
