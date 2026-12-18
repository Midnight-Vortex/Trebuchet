//! The status of the instances (`GetServerStatuses`, `IsUpdatePending`, `GetNextScheduledRestartUtc`) and the
//! snapshot the launcher publishes.

use super::Launcher;
use crate::process::ServerProcess;
use crate::schedule::{auto_restart_min_uptime, next_daily_restart, restart_start_times, restart_warning_lead};
use crate::snapshot::{ClientSnapshot, LauncherSnapshot, ServerSnapshot, ServerStatus};
use chrono::{DateTime, TimeDelta, Utc};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use trebuchet_data::config::auto_update_status;

/// Once every instance is installed, the folders are listed again only after this time (`InstalledCountMaxAge`).
const INSTALLED_COUNT_MAX_AGE: TimeDelta = TimeDelta::seconds(5);

/// What `CheckForUpdatesNow` found (`LauncherUpdateCheck`). Nothing is installed by the check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateCheck {
    /// Steam answered for the mods and for the server build.
    pub succeeded: bool,
    /// Mods of the server instances (and the client) with a newer version on the workshop.
    pub outdated_mods: usize,
    /// A newer build of the server is available.
    pub server_update: bool,
}

impl Launcher {
    /// The installed server instances, kept for 5 s once every instance is installed.
    fn installed_instances(&self, count: usize) -> usize {
        let now = self.now();
        {
            let state = self.state.borrow();
            if state.installed_count >= count
                && state.installed_count_at.is_some_and(|at| now - at < INSTALLED_COUNT_MAX_AGE)
            {
                return state.installed_count;
            }
        }
        let installed = self.deps.steam.installed_instances();
        let mut state = self.state.borrow_mut();
        state.installed_count = installed;
        state.installed_count_at = Some(now);
        installed
    }

    /// `GetServerStatuses`: one status per instance (0 to `ServerInstanceCount - 1`).
    pub fn server_statuses(&self) -> Vec<ServerStatus> {
        self.with_reads(|| self.collect_statuses())
    }

    fn collect_statuses(&self) -> Vec<ServerStatus> {
        let count = usize::try_from(self.instance_count()).unwrap_or(0);
        let installed = self.installed_instances(count);
        (0..self.instance_count()).map(|instance| self.server_status(instance, installed)).collect()
    }

    fn server_status(&self, instance: i32, installed: usize) -> ServerStatus {
        let process = self.process(instance);
        let running = process.as_ref().is_some_and(|p| p.state().is_running() && !p.state().is_stopping());
        let paused = self.automatic_restarts_pause(instance);
        let mut status = {
            let state = self.state.borrow();
            let countdown = state.countdown_instances.contains(&instance);
            let restarts = state.restart_countdown_reasons.contains_key(&instance);
            let no_process = process.is_none();
            ServerStatus {
                instance,
                save_name: String::new(),
                server_name: String::new(),
                installed: usize::try_from(instance).is_ok_and(|i| i < installed),
                state: process.as_ref().map(|p| p.state()),
                players: process.as_ref().map_or(0, |p| p.players()),
                max_players: process.as_ref().map_or(0, |p| p.max_players()),
                started_utc: process.as_ref().map(|p| p.start_utc()),
                // Starting sequence, launch, or a start held for an update round: a server process follows.
                starting: no_process
                    && (state.launching.contains(&instance)
                        || state.background_starts.contains(&instance)
                        || state.held_starts.contains(&instance)
                        || state.sequences.contains_key(&instance)),
                shutting_down: no_process && state.shutdown_tasks.contains_key(&instance),
                crashed: no_process && state.crashed_instances.contains(&instance),
                sequence_running: state.sequences.contains_key(&instance),
                countdown_running: countdown,
                countdown_restarts: countdown && restarts,
                countdown_automatic: countdown && restarts && !state.manual_countdowns.contains(&instance),
                countdown_cancelled_utc: state.countdown_cancelled_utc.get(&instance).copied(),
                going_down_now: state.going_down.contains_key(&instance),
                countdown_ends_utc: if countdown { state.countdown_ends_utc.get(&instance).copied() } else { None },
                restart_requested: state.restarts_pending.contains(&instance),
                process_restarts: process.as_ref().is_some_and(|p| p.request_restart()),
                restart_postponed: state.postponed_restarts.contains_key(&instance),
                in_update_round: state.update_round.contains(&instance),
                update_pending: false,
                next_scheduled_restart_utc: None,
                restart_warning_lead: TimeDelta::zero(),
                paused_until_utc: paused,
                last_start: state.start_reports.get(&instance).cloned(),
            }
        };
        status.save_name = self.instance_save_name(instance);
        let profile = self.instance_profile(instance);
        status.server_name = Self::profile_server_name(profile.as_deref());
        if let Some(process) = process.filter(|_| running) {
            status.update_pending = self.is_update_pending(instance, &process);
            if let Some(profile) = profile {
                status.restart_warning_lead = restart_warning_lead(&profile);
                if profile.auto_restart {
                    status.next_scheduled_restart_utc =
                        self.next_scheduled_restart_utc(instance, &process, paused, &profile);
                }
            }
        }
        status
    }

    /// `IsUpdatePending`: one of the next checks restarts the server for an update.
    fn is_update_pending(&self, instance: i32, process: &ServerProcess) -> bool {
        if self.config(|c| c.auto_update_status) != auto_update_status::CHECK_FOR_UPDATES {
            return false;
        }
        {
            let state = self.state.borrow();
            if state.last_update_check_failed {
                return false;
            }
            if state.server_update.should_restart(process.start_utc()) {
                return true;
            }
            if state.mods_need_update.is_empty() {
                return false;
            }
        }
        let mods: HashSet<u64> = self.instance_mods(instance).into_iter().collect();
        let state = self.state.borrow();
        state
            .mods_need_update
            .iter()
            .any(|m| mods.contains(&m.published_file_id) && !state.failed_mod_updates.contains(&m.published_file_id))
    }

    /// `GetNextScheduledRestartUtc`: when the schedule of the save restarts the running server next (warnings
    /// included), `None` when not within a day.
    fn next_scheduled_restart_utc(
        &self,
        instance: i32,
        process: &ServerProcess,
        paused_until: Option<DateTime<Utc>>,
        profile: &trebuchet_data::ServerProfile,
    ) -> Option<DateTime<Utc>> {
        let mut not_before = process.start_utc() + auto_restart_min_uptime(profile);
        if let Some(paused) = paused_until.filter(|&p| p > not_before) {
            not_before = paused;
        }
        let max = profile.auto_restart_max_per_day;
        let today_full = max > 0 && self.start_count_today(instance) >= usize::try_from(max).unwrap_or(usize::MAX);
        let lead = restart_warning_lead(profile);
        let clock = &self.deps.clock;
        // The countdown begins one warning lead before the time of the schedule.
        let starts = restart_start_times(&profile.auto_restart_daily_time, lead);
        let next = next_daily_restart(&starts, clock.now_local(), clock.utc_to_local(not_before), today_full)?;
        Some(clock.local_to_utc(next) + lead)
    }

    /// The snapshot of this moment.
    pub fn build_snapshot(&self) -> LauncherSnapshot {
        self.with_reads(|| self.collect_snapshot())
    }

    fn collect_snapshot(&self) -> LauncherSnapshot {
        let statuses = self.collect_statuses();
        let servers = statuses
            .into_iter()
            .map(|status| {
                let instance = status.instance;
                let process = self.process(instance);
                let mod_list_update = !self.state.borrow().mod_lists_need_update.is_empty()
                    && self.read_mod_list_ref(instance).is_some_and(|list| self.has_mod_list_updates(&list));
                ServerSnapshot {
                    online: process.as_ref().is_some_and(|p| p.online()),
                    stats: process.as_ref().map(|p| p.stats()),
                    sequence: self.state.borrow().sequence_progress.get(&instance).copied(),
                    mod_list_update,
                    status,
                }
            })
            .collect();
        let state = self.state.borrow();
        let client = state.client.as_ref().map(|c| ClientSnapshot {
            state: c.state(),
            started_utc: c.start_utc(),
            stats: c.stats(),
        });
        let mut outdated: Vec<u64> = state.mods_need_update.iter().map(|m| m.published_file_id).collect();
        outdated.sort_unstable();
        outdated.dedup();
        let snapshot = LauncherSnapshot {
            servers,
            client,
            client_crash_window: state.client_crash_window,
            steam_status: self.deps.steam.status(),
            steam_progress: self.deps.steam.progress(),
            server_update: state.server_update.need_update(),
            mod_lists_with_updates: state.mod_lists_need_update.iter().map(|r| r.uri()).collect(),
            outdated_mods: outdated,
            any_server_running: !state.servers.is_empty(),
            anything_running_or_starting: false,
            ticks: self.ticks.get(),
            updated_utc: Some(self.now()),
        };
        drop(state);
        LauncherSnapshot { anything_running_or_starting: self.is_anything_running_or_starting(), ..snapshot }
    }

    /// Publishes the snapshot of this moment.
    pub(crate) fn publish(self: &Rc<Self>) {
        let snapshot = self.build_snapshot();
        self.snapshot.send_replace(Arc::new(snapshot));
    }
}
