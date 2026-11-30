//! Rules that keep a 24/7 server from restarting in a loop: the crash restart limit (port of `CrashRestartGuard.cs`)
//! and the decision when running servers restart for a server update (port of `ServerUpdateTracker.cs`).

use chrono::{DateTime, TimeDelta, Utc};
use std::collections::{HashMap, HashSet};

/// Crash loop protection: a server crashing again and again (broken mod, bad config, port in use) is restarted at
/// most `limit` times per `window` (`CrashRestartGuard`).
#[derive(Debug, Clone)]
pub struct CrashRestartGuard {
    limit: usize,
    window: TimeDelta,
    history: HashMap<i32, Vec<DateTime<Utc>>>,
}

impl CrashRestartGuard {
    pub fn new(limit: usize, window: TimeDelta) -> Self {
        Self { limit, window, history: HashMap::new() }
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn window(&self) -> TimeDelta {
        self.window
    }

    /// One more automatic restart of `instance` at `now` is allowed (and counted).
    pub fn allow(&mut self, instance: i32, now: DateTime<Utc>) -> bool {
        let history = self.history.entry(instance).or_default();
        history.retain(|&at| now - at <= self.window);
        if history.len() >= self.limit {
            return false;
        }
        history.push(now);
        true
    }
}

/// Server update rounds started at most per build (`ServerUpdateTracker.MaxRounds`).
pub const MAX_UPDATE_ROUNDS: u32 = 3;

/// Decides when running servers restart for a server update (`ServerUpdateTracker`). A Steam lookup without an answer
/// (build 0) is no update. A server started after a start that could install the update (no other server running)
/// is not restarted again for it; starts that could not install it lead to a new round, at most
/// [`MAX_UPDATE_ROUNDS`] per build.
#[derive(Debug, Clone)]
pub struct ServerUpdateTracker {
    not_installed_reported: HashSet<i32>,
    need_update: bool,
    last_install_attempt_utc: DateTime<Utc>,
    rounds_started: u32,
    steam_build_id: u32,
    since_utc: DateTime<Utc>,
}

impl Default for ServerUpdateTracker {
    fn default() -> Self {
        Self {
            not_installed_reported: HashSet::new(),
            need_update: false,
            last_install_attempt_utc: DateTime::<Utc>::MIN_UTC,
            rounds_started: 0,
            steam_build_id: 0,
            since_utc: DateTime::<Utc>::MIN_UTC,
        }
    }
}

impl ServerUpdateTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// A server update is pending.
    pub fn need_update(&self) -> bool {
        self.need_update
    }

    /// Last pre-launch update that could install a server update (no other server ran or started).
    pub fn last_install_attempt_utc(&self) -> DateTime<Utc> {
        self.last_install_attempt_utc
    }

    /// Restart rounds started for the pending update.
    pub fn rounds_started(&self) -> u32 {
        self.rounds_started
    }

    /// The build Steam reported last (0: never answered).
    pub fn steam_build_id(&self) -> u32 {
        self.steam_build_id
    }

    /// When the pending update became known.
    pub fn since_utc(&self) -> DateTime<Utc> {
        self.since_utc
    }

    /// Takes the result of an update check (`Report`). Missing instances always need an update; otherwise a Steam
    /// build of 0 (no answer) keeps the previous state. Returns false when the check gave no answer.
    pub fn report(
        &mut self,
        steam_build_id: u32,
        installed_build_id: u64,
        instances_missing: bool,
        now: DateTime<Utc>,
    ) -> bool {
        if steam_build_id == 0 && !instances_missing {
            return false;
        }
        let build = if steam_build_id == 0 { self.steam_build_id } else { steam_build_id };
        let need_update = instances_missing || u64::from(build) != installed_build_id;
        if need_update && (!self.need_update || build != self.steam_build_id) {
            self.since_utc = now;
            self.rounds_started = 0;
            self.not_installed_reported.clear();
        }
        self.need_update = need_update;
        self.steam_build_id = build;
        true
    }

    /// A server started at `server_start_utc` has to restart for the update (`ShouldRestart`).
    pub fn should_restart(&self, server_start_utc: DateTime<Utc>) -> bool {
        if !self.need_update || self.rounds_started >= MAX_UPDATE_ROUNDS {
            return false;
        }
        // No start could install it since it became known: every server restarts for it.
        if self.last_install_attempt_utc < self.since_utc {
            return true;
        }
        server_start_utc < self.last_install_attempt_utc
    }

    /// A start ran the pre-launch server update with no other server running.
    pub fn report_install_attempt(&mut self, now: DateTime<Utc>) {
        self.last_install_attempt_utc = now;
    }

    pub fn report_round_started(&mut self) {
        self.rounds_started += 1;
    }

    /// True once per pending update and instance, to log that its start did not install the update.
    pub fn report_not_installed(&mut self, instance: i32) -> bool {
        self.not_installed_reported.insert(instance)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 10, 18, 12, 0, 0).unwrap()
    }

    /// ServerStabilityChecks: crash loop protection.
    #[test]
    fn crash_loop_protection() {
        let mut guard = CrashRestartGuard::new(3, TimeDelta::minutes(15));
        let t0 = t0();
        assert!(
            guard.allow(0, t0)
                && guard.allow(0, t0 + TimeDelta::minutes(1))
                && guard.allow(0, t0 + TimeDelta::minutes(2))
        );
        assert!(!guard.allow(0, t0 + TimeDelta::minutes(3)), "a crash loop pauses the automatic restart");
        assert!(guard.allow(1, t0 + TimeDelta::minutes(3)), "other instances are not affected");
        assert!(guard.allow(0, t0 + TimeDelta::minutes(17)), "allowed again once the window passed");
    }

    /// ServerUpdateChecks.
    #[test]
    fn server_update_restarts() {
        let t0 = t0();
        let server_start = t0 - TimeDelta::days(2);
        let mut tracker = ServerUpdateTracker::new();
        assert!(!tracker.report(0, 100, false, t0) && !tracker.need_update() && !tracker.should_restart(server_start));
        assert!(tracker.report(100, 100, false, t0) && !tracker.need_update(), "same build needs no update");

        let detected = t0 + TimeDelta::minutes(5);
        assert!(
            tracker.report(200, 100, false, detected) && tracker.need_update() && tracker.should_restart(server_start)
        );
        let restarted = detected + TimeDelta::minutes(20);
        assert!(tracker.should_restart(restarted), "no start could install it yet");
        tracker.report_round_started();
        tracker.report_install_attempt(restarted - TimeDelta::seconds(30));
        assert!(
            tracker.report(200, 100, false, restarted + TimeDelta::minutes(5))
                && tracker.since_utc() == detected
                && !tracker.should_restart(restarted)
                && tracker.should_restart(server_start),
            "a server started after a start that could install the update is not restarted again"
        );
        assert!(
            !tracker.report(0, 100, false, restarted + TimeDelta::minutes(10))
                && tracker.need_update()
                && tracker.steam_build_id() == 200,
            "no answer from Steam keeps the pending update"
        );
        assert!(tracker.report_not_installed(0) && !tracker.report_not_installed(0) && tracker.report_not_installed(1));

        let newer = restarted + TimeDelta::hours(1);
        assert!(
            tracker.report(300, 100, false, newer)
                && tracker.since_utc() == newer
                && tracker.should_restart(restarted)
                && tracker.report_not_installed(0),
            "a newer build restarts the servers once more"
        );
        assert!(
            tracker.report(300, 300, false, newer + TimeDelta::minutes(30))
                && !tracker.need_update()
                && !tracker.should_restart(server_start)
        );

        let mut missing = ServerUpdateTracker::new();
        assert!(missing.report(0, 0, true, t0) && missing.need_update() && missing.should_restart(server_start));
        missing.report_install_attempt(t0 + TimeDelta::seconds(30));
        assert!(!missing.should_restart(t0 + TimeDelta::minutes(1)), "one restart that could install them");

        let mut busy = ServerUpdateTracker::new();
        busy.report(400, 100, false, t0);
        for round in 0..MAX_UPDATE_ROUNDS {
            assert!(busy.should_restart(t0 + TimeDelta::minutes(i64::from(round) + 1)));
            busy.report_round_started();
        }
        assert!(!busy.should_restart(t0 + TimeDelta::hours(1)), "at most three rounds per build");
        assert!(
            busy.report(500, 100, false, t0 + TimeDelta::hours(2)) && busy.should_restart(t0 + TimeDelta::hours(1))
        );
    }
}
