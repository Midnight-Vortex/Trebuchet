//! The gate in front of the launcher: wait between commands, limit of critical actions, lockout (port of
//! `BotRateLimiter.cs`) and the guard that runs the double check and the limits in one call (port of `BotGuard.cs`).

use crate::authorizer::{BotDenyReason, BotRequest, authorize};
use crate::command::{BotCommand, is_limited, needs_confirmation};
use crate::policy::BotPolicy;
use crate::util::{Clock, UtcTime, system_clock};
use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Mutex;

const MAX_TRACKED_USERS: usize = 5000;
const MAX_TRACKED_INTERACTIONS: usize = 2000;

/// Why a request has to wait (port of `BotThrottle`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotThrottle {
    /// Not throttled.
    None,
    /// The user sent the previous command a moment ago.
    Cooldown,
    /// Too many critical actions for the server in a short time.
    CriticalLimit,
}

impl fmt::Display for BotThrottle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

#[derive(Default)]
struct LimiterState {
    last_command: HashMap<u64, UtcTime>,
    denied: HashMap<u64, Vec<UtcTime>>,
    locked_until: HashMap<u64, UtcTime>,
    critical: HashMap<i32, Vec<UtcTime>>,
    interactions: HashSet<u64>,
    interaction_order: VecDeque<u64>,
}

/// Protects against flooding and guessing (port of `BotRateLimiter`): a wait between commands, a limit for critical
/// actions and a lock for users refused again and again. The time comes in as a parameter.
#[derive(Default)]
pub struct BotRateLimiter {
    state: Mutex<LimiterState>,
}

impl BotRateLimiter {
    /// A new limiter.
    pub fn new() -> Self {
        Self::default()
    }

    /// The user is locked out right now (`IsLockedOut`).
    pub fn is_locked_out(&self, user_id: u64, now: UtcTime) -> bool {
        let Ok(mut state) = self.state.lock() else { return true };
        match state.locked_until.get(&user_id) {
            None => false,
            Some(until) if *until > now => true,
            Some(_) => {
                state.locked_until.remove(&user_id);
                false
            }
        }
    }

    /// Counts a refused request; true when this one locks the user out (`RegisterDenied`).
    pub fn register_denied(&self, user_id: u64, now: UtcTime, policy: &BotPolicy) -> bool {
        let Ok(mut state) = self.state.lock() else { return false };
        let state = &mut *state;
        trim_lists(&mut state.denied, now - policy.lockout_duration);
        let list = state.denied.entry(user_id).or_default();
        list.retain(|x| now - *x <= policy.lockout_duration);
        list.push(now);
        if (list.len() as i64) < policy.lockout_attempts as i64 {
            return false;
        }
        list.clear();
        let already = state.locked_until.get(&user_id).is_some_and(|until| *until > now);
        state.locked_until.insert(user_id, now + policy.lockout_duration);
        !already
    }

    /// The first request of a command waits for the cooldown; a follow-up (confirmation, selection) answers a question
    /// of the bot and does not. A limited command is counted when it is confirmed (`TryAcquire`).
    #[allow(clippy::too_many_arguments)]
    pub fn try_acquire(
        &self,
        user_id: u64,
        command: BotCommand,
        instance: Option<i32>,
        follow_up: bool,
        now: UtcTime,
        policy: &BotPolicy,
        final_step: bool,
    ) -> BotThrottle {
        let Ok(mut state) = self.state.lock() else { return BotThrottle::Cooldown };
        if !follow_up {
            if let Some(last) = state.last_command.get(&user_id)
                && now - *last < policy.cooldown
            {
                return BotThrottle::Cooldown;
            }
            if state.last_command.len() >= MAX_TRACKED_USERS {
                let before = now - policy.cooldown;
                state.last_command.retain(|_, v| *v >= before);
            }
            state.last_command.insert(user_id, now);
        }
        if !is_limited(command) {
            return BotThrottle::None;
        }
        let list = state.critical.entry(instance.unwrap_or(-1)).or_default();
        list.retain(|x| now - *x <= policy.critical_window);
        if list.len() as i64 >= policy.critical_limit as i64 {
            return BotThrottle::CriticalLimit;
        }
        // Only the confirmed action uses up the limit.
        if (follow_up && final_step) || !needs_confirmation(command) {
            list.push(now);
        }
        BotThrottle::None
    }

    /// True the first time an interaction is seen (`TryMarkInteraction`). 0 is never a duplicate.
    pub fn try_mark_interaction(&self, interaction_id: u64) -> bool {
        if interaction_id == 0 {
            return true;
        }
        let Ok(mut state) = self.state.lock() else { return false };
        if !state.interactions.insert(interaction_id) {
            return false;
        }
        state.interaction_order.push_back(interaction_id);
        while state.interaction_order.len() > MAX_TRACKED_INTERACTIONS {
            if let Some(old) = state.interaction_order.pop_front() {
                state.interactions.remove(&old);
            }
        }
        true
    }
}

fn trim_lists(map: &mut HashMap<u64, Vec<UtcTime>>, before: UtcTime) {
    if map.len() < MAX_TRACKED_USERS {
        return;
    }
    map.retain(|_, list| list.last().is_some_and(|last| *last >= before));
}

/// What the gate decided (port of `BotGuardOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotGuardOutcome {
    /// Do it.
    Allowed,
    /// Refused: answer with the neutral message.
    Denied,
    /// Allowed in principle, but too fast or too often: tell the user to wait.
    Throttled,
    /// A locked out user or a repeated interaction: no answer at all.
    Ignored,
}

/// The decision of the gate with its details (port of `BotGuardResult`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BotGuardResult {
    /// What to do.
    pub outcome: BotGuardOutcome,
    /// Why refused.
    pub reason: BotDenyReason,
    /// Why throttled.
    pub throttle: BotThrottle,
    /// This refusal locked the user out.
    pub locked_out_now: bool,
}

impl BotGuardResult {
    fn of(outcome: BotGuardOutcome) -> Self {
        Self { outcome, reason: BotDenyReason::None, throttle: BotThrottle::None, locked_out_now: false }
    }

    /// The request may go on (`Allowed`).
    pub fn allowed(&self) -> bool {
        self.outcome == BotGuardOutcome::Allowed
    }
}

/// How a request is to be counted by the gate (the optional parameters of `BotGuard.Evaluate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GateStep {
    /// The click on a confirmation or selection the bot offered itself.
    pub follow_up: bool,
    /// False for a cancel or an expired question: a refusal there does not count toward the lockout.
    pub count_denial: bool,
    /// False for a menu in front of the action: only the action uses up the limit.
    pub final_step: bool,
}

impl Default for GateStep {
    fn default() -> Self {
        Self { follow_up: false, count_denial: true, final_step: true }
    }
}

/// The whole gate in front of the launcher (port of `BotGuard`): double check, then wait and limits.
pub struct BotGuard {
    limiter: BotRateLimiter,
    clock: Clock,
}

impl BotGuard {
    /// A gate with its own limiter. `clock`: `None` for the real time.
    pub fn new(clock: Option<Clock>) -> Self {
        Self { limiter: BotRateLimiter::new(), clock: clock.unwrap_or_else(system_clock) }
    }

    /// The limiter of the gate.
    pub fn limiter(&self) -> &BotRateLimiter {
        &self.limiter
    }

    /// Runs every check for a request (`Evaluate`). `instance` is the server the request is about, for the critical limit.
    pub fn evaluate(
        &self,
        policy: Option<&BotPolicy>,
        request: &BotRequest,
        instance: Option<i32>,
        step: GateStep,
    ) -> BotGuardResult {
        if !self.limiter.try_mark_interaction(request.interaction_id) {
            return BotGuardResult::of(BotGuardOutcome::Ignored);
        }
        let Some(policy) = policy else {
            return BotGuardResult { reason: BotDenyReason::NoPolicy, ..BotGuardResult::of(BotGuardOutcome::Denied) };
        };
        let now = (self.clock)();
        if self.limiter.is_locked_out(request.user_id, now) {
            return BotGuardResult::of(BotGuardOutcome::Ignored);
        }
        let decision = authorize(Some(policy), Some(request));
        if !decision.allowed {
            let locked = step.count_denial && self.limiter.register_denied(request.user_id, now, policy);
            return BotGuardResult {
                reason: decision.reason,
                locked_out_now: locked,
                ..BotGuardResult::of(BotGuardOutcome::Denied)
            };
        }
        let throttle = self.limiter.try_acquire(
            request.user_id,
            request.command,
            instance,
            step.follow_up,
            now,
            policy,
            step.final_step,
        );
        if throttle == BotThrottle::None {
            BotGuardResult::of(BotGuardOutcome::Allowed)
        } else {
            BotGuardResult { throttle, ..BotGuardResult::of(BotGuardOutcome::Throttled) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::policy::tests::*;
    use chrono::{TimeDelta, TimeZone, Utc};
    use std::sync::Arc;

    fn t0() -> UtcTime {
        Utc.with_ymd_and_hms(2026, 10, 23, 12, 0, 0).unwrap()
    }

    fn request(user: u64, command: BotCommand, interaction: u64) -> BotRequest {
        BotRequest {
            user_id: user,
            guild_id: Some(GUILD),
            channel_id: Some(CHANNEL),
            role_ids: Some(vec![ROLE]),
            is_human: true,
            command,
            interaction_id: interaction,
        }
    }

    fn follow() -> GateStep {
        GateStep { follow_up: true, ..GateStep::default() }
    }

    #[test]
    fn wait_limits_and_lockout() {
        let now = Arc::new(Mutex::new(t0()));
        let clock_now = now.clone();
        let guard = BotGuard::new(Some(Arc::new(move || *clock_now.lock().unwrap())));
        let advance = |span: TimeDelta| *now.lock().unwrap() += span;
        let policy = policy_of(&valid_config());
        let step = GateStep::default();
        assert!(guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Status, 1), Some(0), step).allowed());
        assert_eq!(
            guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Status, 1), Some(0), step).outcome,
            BotGuardOutcome::Ignored
        );
        let second = guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Status, 2), Some(0), step);
        assert!(second.outcome == BotGuardOutcome::Throttled && second.throttle == BotThrottle::Cooldown);
        advance(TimeDelta::seconds(4));
        assert!(guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Status, 3), Some(0), step).allowed());
        assert!(guard.evaluate(Some(&policy), &request(SUPER_ADMIN, BotCommand::Status, 4), Some(0), step).allowed());
        assert!(guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Status, 5), Some(0), follow()).allowed());

        for _ in 0..4 {
            let r = guard.evaluate(Some(&policy), &request(STRANGER, BotCommand::Status, 0), None, step);
            assert!(r.outcome == BotGuardOutcome::Denied && !r.locked_out_now);
        }
        let fifth = guard.evaluate(Some(&policy), &request(STRANGER, BotCommand::Status, 0), None, step);
        assert!(fifth.outcome == BotGuardOutcome::Denied && fifth.locked_out_now);
        assert_eq!(
            guard.evaluate(Some(&policy), &request(STRANGER, BotCommand::Status, 0), None, step).outcome,
            BotGuardOutcome::Ignored
        );
        advance(TimeDelta::minutes(9));
        assert_eq!(
            guard.evaluate(Some(&policy), &request(STRANGER, BotCommand::Status, 0), None, step).outcome,
            BotGuardOutcome::Ignored
        );
        advance(TimeDelta::minutes(2));
        assert_eq!(
            guard.evaluate(Some(&policy), &request(STRANGER, BotCommand::Status, 0), None, step).outcome,
            BotGuardOutcome::Denied
        );
        assert_eq!(
            guard.evaluate(None, &request(OPERATOR, BotCommand::Status, 0), Some(0), step).reason,
            BotDenyReason::NoPolicy
        );
    }

    #[test]
    fn critical_actions_are_counted_when_confirmed() {
        let now = Arc::new(Mutex::new(t0() + TimeDelta::hours(1)));
        let clock_now = now.clone();
        let guard = BotGuard::new(Some(Arc::new(move || *clock_now.lock().unwrap())));
        let advance = |span: TimeDelta| *now.lock().unwrap() += span;
        let mut all_on = valid_config();
        for command in BotCommand::ALL {
            all_on.set_enabled(command, true);
        }
        let policy = policy_of(&all_on);
        let step = GateStep::default();
        for _ in 0..policy.critical_limit {
            advance(TimeDelta::seconds(5));
            assert!(guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Stop, 0), Some(0), step).allowed());
            assert!(
                guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Stop, 0), Some(0), follow()).allowed()
            );
        }
        advance(TimeDelta::seconds(5));
        let refused = guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Stop, 0), Some(0), step);
        assert!(refused.outcome == BotGuardOutcome::Throttled && refused.throttle == BotThrottle::CriticalLimit);
        advance(TimeDelta::seconds(4));
        assert!(
            guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Stop, 0), Some(1), step).allowed(),
            "per server"
        );
        advance(TimeDelta::minutes(11));
        assert!(
            guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Stop, 0), Some(0), step).allowed(),
            "runs out"
        );
        advance(TimeDelta::seconds(5));
        for _ in 0..5 {
            advance(TimeDelta::seconds(5));
            assert!(
                guard.evaluate(Some(&policy), &request(OPERATOR, BotCommand::Postpone, 0), Some(0), step).allowed()
            );
        }
        let limiter = guard.limiter();
        assert!(limiter.try_mark_interaction(0) && limiter.try_mark_interaction(0));
        for id in 1..=2500 {
            limiter.try_mark_interaction(id);
        }
        assert!(limiter.try_mark_interaction(1), "Old interactions are forgotten");
    }
}
