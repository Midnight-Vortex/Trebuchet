//! Stops, kills, restarts, timed countdowns, pauses, postponements, cancellations and the notices to the players
//! (`CloseServer`, `RestartServer`, `RestartServerAsync`, `CloseServerIn`, `RestartServerIn`, `PostponeStop`,
//! `PostponeRestart`, `PauseAutomaticRestarts`, `CancelCountdown`, `ExtendAutomaticRestartsPause`,
//! `ResumeAutomaticRestarts`, `KillServer`), and the sequences of the instances (`RunSequence`,
//! `CancelServerSequence`, the main actions).
//!
//! The C# class handed the reason of a restart from the caller to the flow in the field `_lastRestartReason`; here
//! every flow takes its reason as a parameter.

use super::{CANCEL_HOLD, Launcher, PostponedRestart, SequenceEntry};
use crate::backup::{ZipOptions, backup_directory, perform_zip_backup_with};
use crate::clock::{span, total_minutes};
use crate::process::ServerProcess;
use crate::schedule::{Warning, plan_restart_postponement, restart_warning_lead, timed_countdown_warnings};
use crate::sequence::{
    MainAction, RestartCountdown, RunAction, SequenceArgs, SequenceError, SequenceHost, ServerView, execute_sequence,
};
use crate::state::{ProcessState, SequenceProgress};
use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, Utc};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};
use trebuchet_data::ServerProfile;
use trebuchet_data::sequence::{BroadcastAction, MainAction as SavedMainAction, SequenceAction};
use trebuchet_net::{RconTestResult, RestRequest, WebhookError};

/// A stop or restart without countdown that is under way (`GoingDown`): counted, two may overlap.
pub(crate) struct GoingDown {
    launcher: Rc<Launcher>,
    instance: i32,
}

impl Drop for GoingDown {
    fn drop(&mut self) {
        let left = {
            let mut state = self.launcher.state.borrow_mut();
            let left = state.going_down.get(&self.instance).copied().unwrap_or(0).saturating_sub(1);
            if left > 0 {
                state.going_down.insert(self.instance, left);
            } else {
                state.going_down.remove(&self.instance);
            }
            left
        };
        if left == 0 {
            // Whoever reads the status (the Discord bot) must see that it ended.
            self.launcher.server_status_changed();
        }
    }
}

/// `max(1, round(minutes))` as text.
fn rounded_minutes(value: TimeDelta) -> String {
    (total_minutes(value).round() as i64).max(1).to_string()
}

impl Launcher {
    #[cfg(test)]
    pub(crate) fn going_down_for_test(self: &Rc<Self>, instance: i32) -> GoingDown {
        self.going_down(instance)
    }

    fn going_down(self: &Rc<Self>, instance: i32) -> GoingDown {
        *self.state.borrow_mut().going_down.entry(instance).or_default() += 1;
        GoingDown { launcher: self.clone(), instance }
    }

    fn has_sequence(&self, instance: i32) -> bool {
        self.state.borrow().sequences.contains_key(&instance)
    }

    /// `CloseServer`: stops the server, with the stopping sequence of the save when it has one. `reason`: for the
    /// messages, `None` for the manual shutdown reason of the settings.
    pub async fn close_server(self: &Rc<Self>, instance: i32, reason: Option<String>) {
        let _going_down = self.going_down(instance);
        info!("Close server {}", self.instance_label(instance));
        let now = self.now();
        self.state.borrow_mut().manual_stops_utc.insert(instance, now);
        let Some(watcher) = self.process(instance) else { return };
        self.cancel_pending_restart(instance, &watcher);
        // Stopping during a restart countdown: the countdown is abandoned, the stop happens now.
        if self.is_countdown_running(instance) {
            self.cancel_server_sequence(instance);
        }
        let reason = reason.filter(|r| !r.trim().is_empty());
        let profile = self.instance_profile(instance);
        let in_sequence = self.has_sequence(instance);
        match profile {
            Some(profile) if !profile.stopping_sequence.actions.is_empty() && !in_sequence => {
                let reason = reason.unwrap_or_else(|| self.reason_manual_shutdown());
                let actions = saved_actions(&profile.stopping_sequence.actions);
                Box::pin(self.run_sequence_with(instance, actions, MainAction::Close, reason, false, false, false))
                    .await;
            }
            profile => {
                if let Some(profile) = profile.filter(|_| !in_sequence) {
                    let stop_reason = reason.unwrap_or_else(|| self.reason_manual_shutdown());
                    // DSL: the shutdown message only goes to Discord (players are being disconnected anyway).
                    let message = if profile.message_shutdown.trim().is_empty() {
                        self.shutdown_notification(&stop_reason)
                    } else {
                        profile.message_shutdown.clone()
                    };
                    self.notify_discord_safe(instance, &profile, &message, &stop_reason, &[]).await;
                }
                watcher.stop();
            }
        }
    }

    /// A stop by hand while a restart takes the server down: it stays down (the C# version ignored the stop, the
    /// server came back).
    fn cancel_pending_restart(&self, instance: i32, watcher: &ServerProcess) {
        if watcher.cancel_restart() {
            info!("Restart of server {} cancelled: it was stopped by hand", self.instance_label(instance));
        }
    }

    /// `RestartServer`: a restart requested by the tick (schedule, updates, `RequiresRestart.txt`), started in the
    /// background. Until the server is stopping the instance counts as pending, so the next ticks do not request it
    /// again. `countdown` > 0: the players are warned that long ahead (restarts for updates).
    pub(crate) fn restart_server(self: &Rc<Self>, instance: i32, countdown: TimeDelta, reason: String) {
        let Some(expected) = self.process(instance) else { return };
        if !self.state.borrow_mut().restarts_pending.insert(instance) {
            return;
        }
        let launcher = self.clone();
        tokio::task::spawn_local(async move {
            // A stop or pause can arrive between reserving the restart and polling this task.
            if !launcher.process(instance).is_some_and(|now| Rc::ptr_eq(&now, &expected))
                || expected.has_exited()
                || !expected.state().is_running()
                || expected.state().is_stopping()
                || launcher.has_sequence(instance)
                || launcher.are_automatic_restarts_paused(instance)
                || launcher.state.borrow().going_down.contains_key(&instance)
            {
                launcher.leave_update_round(instance);
            } else if countdown > TimeDelta::zero() {
                launcher.restart_server_in(instance, countdown, Some(reason), false).await;
            } else {
                launcher.restart_server_async(instance, false, reason).await;
            }
            launcher.state.borrow_mut().restarts_pending.remove(&instance);
            launcher.server_status_changed();
        });
    }

    /// `RestartServerAsync`: the stopping sequence of the save, else the built-in countdown when its warnings are
    /// on, else the stop notice on Discord and the restart. `manual`: somebody asked for it by hand.
    pub async fn restart_server_async(self: &Rc<Self>, instance: i32, manual: bool, reason: String) {
        if reason.is_empty() {
            info!("Restarting server {}", self.instance_label(instance));
        } else {
            info!("Restarting server {}, reason: {reason}", self.instance_label(instance));
        }
        let Some(watcher) = self.process(instance) else { return };
        let profile = self.instance_profile(instance);
        if let Some(profile) = profile.as_ref().filter(|_| !self.has_sequence(instance)) {
            // A custom stopping sequence wins over the built-in DSL warnings.
            if !profile.stopping_sequence.actions.is_empty() {
                let actions = saved_actions(&profile.stopping_sequence.actions);
                Box::pin(self.run_sequence_with(instance, actions, MainAction::Restart, reason, false, false, false))
                    .await;
                return;
            }
            if profile.use_restart_warnings
                && profile.restart_warnings.iter().any(|w| span(w.before) > TimeDelta::zero())
            {
                let actions = self.build_restart_countdown(profile);
                Box::pin(self.run_sequence_with(instance, actions, MainAction::Restart, reason, true, true, manual))
                    .await;
                return;
            }
        }
        // Not a countdown any more: from here on the server is on its way down.
        let _going_down = self.going_down(instance);
        if let Some(profile) = profile.filter(|_| !self.has_sequence(instance)) {
            let message = self.shutdown_notification(&reason);
            self.notify_discord_safe(instance, &profile, &message, &reason, &[]).await;
        }
        watcher.restart();
    }

    /// `RestartServerManualAsync`: a restart somebody asked for, with the stopping sequence or warnings of the save.
    pub async fn restart_server_manual(self: &Rc<Self>, instance: i32, reason: Option<String>) {
        if self.process(instance).is_none() {
            return;
        }
        let reason = reason.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| self.reason_manual_restart());
        self.restart_server_async(instance, true, reason).await;
    }

    /// The message after the countdown of a restart: the `MessageRestarted` of the save, or the stop notice on
    /// Discord only.
    fn restarted_message(&self, profile: &ServerProfile) -> RunAction {
        RunAction::Saved(SequenceAction::Broadcast(if profile.message_restarted.trim().is_empty() {
            BroadcastAction { message: self.shutdown_notification("{reason}"), send_rcon: false, ..Default::default() }
        } else {
            BroadcastAction { message: profile.message_restarted.clone(), ..Default::default() }
        }))
    }

    /// `BuildRestartCountdown`: the warnings of the save, the restart message, the restart.
    fn build_restart_countdown(&self, profile: &ServerProfile) -> Vec<RunAction> {
        vec![
            RunAction::Countdown(RestartCountdown {
                warnings: profile.restart_warnings.iter().map(Warning::from_profile).collect(),
                early_when_empty: profile.restart_early_when_empty,
            }),
            self.restarted_message(profile),
            RunAction::Saved(SequenceAction::MainAction(SavedMainAction {})),
        ]
    }

    /// `BuildTimedCountdown`: a first message when it starts, the warnings of the save that fit into the delay, then
    /// the stop or restart.
    fn build_timed_countdown(&self, profile: &ServerProfile, delay: TimeDelta, restart: bool) -> Vec<RunAction> {
        let template = self
            .config(|c| if restart { c.notification_timed_restart.clone() } else { c.notification_timed_stop.clone() });
        let mut actions = vec![RunAction::Countdown(RestartCountdown {
            warnings: timed_countdown_warnings(&profile.restart_warnings, delay, restart, &template),
            early_when_empty: profile.restart_early_when_empty,
        })];
        if restart {
            actions.push(self.restarted_message(profile));
        }
        actions.push(RunAction::Saved(SequenceAction::MainAction(SavedMainAction {})));
        actions
    }

    /// `CloseServerIn`: a stop with a delay, the players warned at the start and at the warning times of the save that
    /// fit into the delay. Zero stops now.
    pub async fn close_server_in(self: &Rc<Self>, instance: i32, delay: TimeDelta, reason: Option<String>) {
        let Some(watcher) = self.process(instance) else { return };
        self.cancel_pending_restart(instance, &watcher);
        let now = self.now();
        self.state.borrow_mut().manual_stops_utc.insert(instance, now);
        let reason = reason.filter(|r| !r.trim().is_empty());
        let stop_reason = reason.clone().unwrap_or_else(|| self.reason_manual_shutdown());
        info!(
            "Stopping server {} in {} min, reason: {stop_reason}",
            self.instance_label(instance),
            total_minutes(delay).max(0.0).ceil() as i64
        );
        let profile = self.instance_profile(instance);
        match profile {
            Some(profile) if delay > TimeDelta::zero() => {
                let actions = self.build_timed_countdown(&profile, delay, false);
                let main = MainAction::StopNow(stop_reason.clone());
                Box::pin(self.run_sequence_with(instance, actions, main, stop_reason, true, false, true)).await;
            }
            _ => Box::pin(self.close_server(instance, reason)).await,
        }
    }

    /// `PostponeStop`: a running stop countdown is replaced by one that stops the server in `delay`, with its reason.
    /// False at once when no stop countdown runs.
    pub async fn postpone_stop(self: &Rc<Self>, instance: i32, delay: TimeDelta) -> bool {
        let reason = {
            let state = self.state.borrow();
            if delay <= TimeDelta::zero()
                || !state.servers.contains_key(&instance)
                || !state.countdown_instances.contains(&instance)
                || state.restart_countdown_reasons.contains_key(&instance)
            {
                return false;
            }
            state.sequences.get(&instance).map(|s| s.reason.clone())
        };
        info!(
            "Stop of server {} postponed by {} minutes",
            self.instance_label(instance),
            total_minutes(delay).round() as i64
        );
        self.close_server_in(instance, delay, reason).await;
        true
    }

    /// `RestartServerIn`: a restart with a delay, warned like a timed stop. Zero restarts now without the warnings (a
    /// custom stopping sequence still runs). `reason` `None`: the manual restart reason of the settings.
    pub async fn restart_server_in(
        self: &Rc<Self>,
        instance: i32,
        delay: TimeDelta,
        reason: Option<String>,
        manual: bool,
    ) {
        let Some(watcher) = self.process(instance) else { return };
        let profile = self.instance_profile(instance);
        let reason = reason.filter(|r| !r.trim().is_empty()).unwrap_or_else(|| self.reason_manual_restart());
        info!(
            "Restarting server {} in {} min, reason: {reason}",
            self.instance_label(instance),
            total_minutes(delay).max(0.0).ceil() as i64
        );
        if let Some(profile) = profile.as_ref().filter(|_| delay > TimeDelta::zero()) {
            // Inside the countdown the restart happens directly.
            let actions = self.build_timed_countdown(profile, delay, true);
            Box::pin(self.run_sequence_with(instance, actions, MainAction::Restart, reason, true, true, manual)).await;
            return;
        }
        // Counted before the countdown is dropped: the status never shows "nothing planned" meanwhile.
        let _going_down = self.going_down(instance);
        if self.is_countdown_running(instance) {
            self.cancel_server_sequence(instance);
        }
        if let Some(profile) = profile.filter(|_| !self.has_sequence(instance)) {
            if !profile.stopping_sequence.actions.is_empty() {
                let actions = saved_actions(&profile.stopping_sequence.actions);
                Box::pin(self.run_sequence_with(instance, actions, MainAction::Restart, reason, false, false, false))
                    .await;
                return;
            }
            let message = self.shutdown_notification(&reason);
            self.notify_discord_safe(instance, &profile, &message, &reason, &[]).await;
        }
        watcher.restart();
    }

    /// `PauseAutomaticRestarts`: cancels a running countdown (a restart is postponed and runs after the pause) and
    /// pauses the automatic restarts of the instance. `wait_for_notice` false: returns without waiting for the notice
    /// to the players.
    pub async fn pause_automatic_restarts(self: &Rc<Self>, instance: i32, pause: TimeDelta, wait_for_notice: bool) {
        self.pause_automatic_restarts_core(instance, pause, pause, true, wait_for_notice).await;
    }

    /// `PostponeRestart`: the restart of a running restart countdown goes down `shift` later than planned. False at
    /// once when no restart countdown runs.
    pub async fn postpone_restart(self: &Rc<Self>, instance: i32, shift: TimeDelta, wait_for_notice: bool) -> bool {
        let (reason, planned_end, manual) = {
            let state = self.state.borrow();
            let reason = state.restart_countdown_reasons.get(&instance).cloned();
            match reason {
                Some(reason)
                    if shift > TimeDelta::zero()
                        && state.servers.contains_key(&instance)
                        && state.countdown_instances.contains(&instance) =>
                {
                    (
                        reason,
                        state.countdown_ends_utc.get(&instance).copied(),
                        state.manual_countdowns.contains(&instance),
                    )
                }
                _ => return false,
            }
        };
        let now = self.now();
        let lead = self.instance_restart_warning_lead(instance);
        let (pause, new_end) = plan_restart_postponement(planned_end, now, shift, lead);
        if let Some(pause) = pause {
            self.pause_automatic_restarts_core(instance, pause, shift, true, wait_for_notice).await;
            return true;
        }
        // Too close for a pause: a countdown that ends at the new time; it stays what it was (by hand or automatic).
        self.leave_update_round(instance);
        info!(
            "Restart of server {} postponed by {} minutes",
            self.instance_label(instance),
            total_minutes(shift).round() as i64
        );
        self.restart_server_in(instance, new_end - now, Some(reason), manual).await;
        true
    }

    /// `CancelCountdown`: the countdown ends and the players are told. A restart the schedule or an update started on
    /// its own holds the automatic restarts for 30 minutes (one started by hand just ends). `None` when no countdown
    /// runs; otherwise the hold.
    pub async fn cancel_countdown(self: &Rc<Self>, instance: i32, wait_for_notice: bool) -> Option<TimeDelta> {
        let started_itself = {
            let state = self.state.borrow();
            if !state.countdown_instances.contains(&instance) {
                return None;
            }
            state.restart_countdown_reasons.contains_key(&instance) && !state.manual_countdowns.contains(&instance)
        };
        let hold = if started_itself { CANCEL_HOLD } else { TimeDelta::zero() };
        self.pause_automatic_restarts_core(instance, hold, TimeDelta::zero(), false, wait_for_notice).await;
        Some(hold)
    }

    /// `ExtendAutomaticRestartsPause`: a running pause is put off by `shift`. False when not paused.
    pub async fn extend_automatic_restarts_pause(
        self: &Rc<Self>,
        instance: i32,
        shift: TimeDelta,
        wait_for_notice: bool,
    ) -> bool {
        let now = self.now();
        let postponed = {
            let mut state = self.state.borrow_mut();
            let Some(until) =
                state.paused_until.get(&instance).copied().filter(|&u| u > now && shift > TimeDelta::zero())
            else {
                return false;
            };
            state.paused_until.insert(instance, until + shift);
            state.postponed_restarts.contains_key(&instance)
        };
        let minutes = rounded_minutes(shift);
        info!(
            "Pause of the automatic restarts of server {} extended by {minutes} minutes",
            self.instance_label(instance)
        );
        self.server_status_changed();
        if postponed {
            let message = self.config(|c| c.notification_restart_postponed.replace("{minutes}", &minutes));
            self.notice(instance, message, wait_for_notice).await;
        }
        true
    }

    /// `Notice`: the notices of an instance go out in the order they were given, also when nobody waits for them.
    async fn notice(self: &Rc<Self>, instance: i32, message: String, wait: bool) {
        let (done, mut finished) = watch::channel(false);
        let previous = self.state.borrow_mut().notice_tails.insert(instance, finished.clone());
        let launcher = self.clone();
        tokio::task::spawn_local(async move {
            if let Some(mut previous) = previous {
                let _ = previous.wait_for(|done| *done).await;
            }
            launcher.broadcast_message(instance, &message, None, "", true, true).await;
            let _ = done.send(true);
        });
        if wait {
            let _ = finished.wait_for(|done| *done).await;
        }
    }

    async fn pause_automatic_restarts_core(
        self: &Rc<Self>,
        instance: i32,
        pause: TimeDelta,
        announced_shift: TimeDelta,
        postpone: bool,
        wait_for_notice: bool,
    ) {
        let now = self.now();
        if pause > TimeDelta::zero() {
            self.state.borrow_mut().paused_until.insert(instance, now + pause);
            info!(
                "Automatic restarts of server {} paused until {}",
                self.instance_label(instance),
                self.deps.clock.utc_to_local(now + pause)
            );
            self.server_status_changed();
        }
        // A paused instance cannot take part in a common update restart: the others start without waiting for it.
        self.leave_update_round(instance);
        let (postponed_reason, planned_end, manual) = {
            let mut state = self.state.borrow_mut();
            if !state.countdown_instances.contains(&instance) {
                return;
            }
            let planned_end = state.countdown_ends_utc.get(&instance).copied();
            let manual = state.manual_countdowns.contains(&instance);
            let reason = (postpone && pause > TimeDelta::zero())
                .then(|| state.restart_countdown_reasons.get(&instance).cloned())
                .flatten();
            // Cancelled for good: marked before the countdown is dropped, so the status shows it at once.
            if reason.is_none() {
                state.countdown_cancelled_utc.insert(instance, now);
            }
            (reason, planned_end, manual)
        };
        self.cancel_server_sequence(instance);
        if let Some(reason) = postponed_reason {
            self.state
                .borrow_mut()
                .postponed_restarts
                .insert(instance, PostponedRestart { reason, planned_end, manual });
            self.server_status_changed();
            let minutes = rounded_minutes(announced_shift);
            info!("Restart of server {} postponed by {minutes} minutes", self.instance_label(instance));
            let message = self.config(|c| c.notification_restart_postponed.replace("{minutes}", &minutes));
            self.notice(instance, message, wait_for_notice).await;
            return;
        }
        info!("Countdown of server {} cancelled", self.instance_label(instance));
        let message = self.config(|c| c.notification_countdown_cancelled.clone());
        self.notice(instance, message, wait_for_notice).await;
    }

    /// `ResumeAutomaticRestarts`: ends the pause; a postponed restart goes down when it was planned before.
    pub fn resume_automatic_restarts(self: &Rc<Self>, instance: i32) {
        if self.state.borrow_mut().paused_until.remove(&instance).is_none() {
            return;
        }
        info!("Automatic restarts of server {} resumed", self.instance_label(instance));
        self.server_status_changed();
        let ready = {
            let state = self.state.borrow();
            state.postponed_restarts.contains_key(&instance)
                && state.servers.get(&instance).is_some_and(|p| p.state().is_running() && !p.state().is_stopping())
                && !state.sequences.contains_key(&instance)
                && !state.restarts_pending.contains(&instance)
        };
        if ready {
            self.run_postponed_restart(instance, true);
        }
    }

    /// `RunPostponedRestart`: taken back before its time the restart goes down at its planned time with the warnings
    /// that fit; when the pause ran out it begins with its usual countdown.
    pub(crate) fn run_postponed_restart(self: &Rc<Self>, instance: i32, resumed_early: bool) {
        let Some(postponed) = self.state.borrow_mut().postponed_restarts.remove(&instance) else { return };
        let reason =
            if postponed.reason.is_empty() { self.reason_automated_restart() } else { postponed.reason.clone() };
        let now = self.now();
        if resumed_early
            && let Some(planned) = postponed.planned_end.filter(|&p| p - now >= crate::schedule::MINIMUM_PAUSE)
            && self.instance_profile(instance).is_some()
        {
            let launcher = self.clone();
            tokio::task::spawn_local(async move {
                launcher.restart_server_in(instance, planned - now, Some(reason), postponed.manual).await;
            });
            return;
        }
        self.restart_server(instance, TimeDelta::zero(), reason);
    }

    /// `AreAutomaticRestartsPaused`: a pause that is over is removed.
    pub(crate) fn are_automatic_restarts_paused(&self, instance: i32) -> bool {
        let now = self.now();
        let mut state = self.state.borrow_mut();
        let Some(&until) = state.paused_until.get(&instance) else { return false };
        if until > now {
            return true;
        }
        state.paused_until.remove(&instance);
        drop(state);
        info!("Pause of the automatic restarts of server {} is over", self.instance_label(instance));
        false
    }

    /// The warning lead of the save of the instance (`GetInstanceRestartWarningLead`).
    pub(crate) fn instance_restart_warning_lead(&self, instance: i32) -> TimeDelta {
        self.instance_profile(instance).map(|p| restart_warning_lead(&p)).unwrap_or_default()
    }

    /// `StopServerNow`: the stop of a timed stop countdown (the notice goes to Discord).
    async fn stop_server_now(self: &Rc<Self>, instance: i32, reason: &str) {
        let Some(watcher) = self.process(instance) else { return };
        if let Some(profile) = self.instance_profile(instance) {
            let message = if profile.message_shutdown.trim().is_empty() {
                self.shutdown_notification(reason)
            } else {
                profile.message_shutdown.clone()
            };
            self.notify_discord_safe(instance, &profile, &message, reason, &[]).await;
        }
        watcher.stop();
    }

    /// `KillServer`: cancels the sequence and kills the process tree.
    pub async fn kill_server(self: &Rc<Self>, instance: i32) {
        let now = self.now();
        self.state.borrow_mut().manual_stops_utc.insert(instance, now);
        let Some(watcher) = self.process(instance) else { return };
        info!("Kill server {}", self.instance_label(instance));
        self.cancel_server_sequence(instance);
        watcher.kill().await;
    }

    /// `KillClient`; also closes the crash window of the game, which outlives a crashed game and looks like it.
    pub async fn kill_client(self: &Rc<Self>) {
        let client = self.state.borrow().client.clone();
        if let Some(client) = client {
            info!("Kill client");
            client.kill().await;
        }
        for window in self.find_client_crash_windows() {
            info!("Close the crash window of the game PID={}", window.pid);
            if let Err(error) = self.deps.os.kill_tree(window.pid).await {
                warn!("Could not close the crash window of the game: {error}");
            }
        }
        if std::mem::take(&mut self.state.borrow_mut().client_crash_window) {
            self.state_changed();
        }
    }

    /// `LeaveUpdateRound`.
    pub(crate) fn leave_update_round(&self, instance: i32) {
        self.state.borrow_mut().update_round.remove(&instance);
    }

    /// `RunSequence` for a sequence that is no countdown, with the manual reason.
    pub(crate) async fn run_sequence(
        self: &Rc<Self>,
        instance: i32,
        actions: Vec<RunAction>,
        main: MainAction,
        is_countdown: bool,
        is_restart: bool,
        manual: bool,
    ) {
        self.run_sequence_with(instance, actions, main, String::new(), is_countdown, is_restart, manual).await;
    }

    /// `RunSequence`: one sequence per instance (a new one cancels the old). A countdown is recorded for the status
    /// (restart or stop, by hand or automatic, its end). A sequence without main action runs it at the end.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn run_sequence_with(
        self: &Rc<Self>,
        instance: i32,
        actions: Vec<RunAction>,
        main: MainAction,
        reason: String,
        is_countdown: bool,
        is_restart: bool,
        manual: bool,
    ) {
        if actions.is_empty() {
            return;
        }
        self.cancel_server_sequence(instance);
        let id = self.next_id();
        let cancel = CancellationToken::new();
        {
            let now = self.now();
            let mut state = self.state.borrow_mut();
            if is_countdown {
                state.countdown_instances.insert(instance);
                if manual {
                    state.manual_countdowns.insert(instance);
                }
                state.countdown_cancelled_utc.remove(&instance);
                if is_restart {
                    state.restart_countdown_reasons.insert(instance, reason.clone());
                }
                let length = actions
                    .iter()
                    .find_map(|a| if let RunAction::Countdown(c) = a { Some(c.length()) } else { None })
                    .unwrap_or_default();
                state.countdown_ends_utc.insert(instance, now + length);
            }
            state.sequences.insert(instance, SequenceEntry { id, cancel: cancel.clone(), reason: reason.clone() });
        }
        self.server_status_changed();
        let has_main = actions.iter().any(RunAction::is_main_action);
        let args = SequenceArgs { instance, reason: reason.clone(), cancel, main_action: main.clone() };
        let host = Host { launcher: self.clone() };
        let mut result = execute_sequence(&host, &actions, &args).await;
        if result.is_ok() && !has_main {
            warn!("Sequence of instance {instance} has no main action, running it after the sequence");
            result = self.run_main_action(instance, main, reason).await.map_err(SequenceError::Failed);
        }
        match result {
            Ok(()) => {}
            Err(SequenceError::Cancelled(message)) => {
                info!("Sequence of server {} cancelled: {message}", self.instance_label(instance));
                self.report_progress(SequenceProgress::new(instance, 0, 0));
            }
            Err(SequenceError::Failed(message)) => {
                error!("Failed to execute sequence: {message}");
                self.report_progress(SequenceProgress::new(instance, 0, 0));
            }
        }
        // A failed sequence must not stay registered, or the instance is never cleaned up or restarted again.
        let removed = {
            let mut state = self.state.borrow_mut();
            if state.sequences.get(&instance).is_some_and(|s| s.id == id) {
                remove_sequence(&mut state, instance);
                true
            } else {
                false
            }
        };
        if removed {
            self.server_status_changed();
        }
    }

    /// `CancelServerSequence`.
    pub(crate) fn cancel_server_sequence(self: &Rc<Self>, instance: i32) {
        let cancelled = {
            let mut state = self.state.borrow_mut();
            match state.sequences.get(&instance) {
                Some(entry) => {
                    entry.cancel.cancel();
                    remove_sequence(&mut state, instance);
                    true
                }
                None => false,
            }
        };
        if cancelled {
            self.server_status_changed();
        }
    }

    /// The main action of a sequence (boxed: it leads back into the flows that run sequences).
    fn run_main_action(
        self: &Rc<Self>,
        instance: i32,
        action: MainAction,
        reason: String,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>>>> {
        let launcher = self.clone();
        Box::pin(async move {
            match action {
                MainAction::Start => launcher.catapult_server_from_sequence(instance).await.map_err(|e| e.to_string()),
                MainAction::Close => {
                    launcher.close_server(instance, None).await;
                    Ok(())
                }
                MainAction::Restart => {
                    launcher.restart_server_async(instance, false, reason).await;
                    Ok(())
                }
                MainAction::StopNow(stop_reason) => {
                    launcher.stop_server_now(instance, &stop_reason).await;
                    Ok(())
                }
            }
        })
    }

    /// `SendRConTestMessage`: a message with the method of the save to every running server using it, with the
    /// answers (the test button of the save).
    pub async fn send_rcon_test_message(self: &Rc<Self>, profile_name: &str, message: &str) -> Vec<RconTestResult> {
        let mut results = Vec::new();
        let processes: Vec<_> = self.state.borrow().servers.values().cloned().collect();
        for process in processes {
            let instance = process.instance();
            if !matches!(process.state(), ProcessState::Running | ProcessState::Online) {
                continue;
            }
            if self.instance_profile_name(instance).as_deref() != Some(profile_name) {
                continue;
            }
            let method = self.instance_profile(instance).map_or("broadcast", |p| p.rcon_broadcast_command());
            let command = format!("{method} {}", self.expand_macros(instance, "", message, &[]));
            let Some(rcon) = process.rcon() else {
                results.push(RconTestResult {
                    instance,
                    command,
                    response: String::new(),
                    error: None,
                    rcon_connected: false,
                });
                continue;
            };
            let result = match rcon.send(&command).await {
                Ok(response) => RconTestResult {
                    instance,
                    command,
                    response: response.response.clone(),
                    error: response.error,
                    rcon_connected: true,
                },
                Err(error) => RconTestResult {
                    instance,
                    command,
                    response: String::new(),
                    error: Some(error),
                    rcon_connected: true,
                },
            };
            results.push(result);
        }
        results.sort_by_key(|r| r.instance);
        results
    }

    /// An RCon command to a running server (the console).
    pub async fn rcon_command(
        self: &Rc<Self>,
        instance: i32,
        command: &str,
    ) -> Result<trebuchet_net::RconResponse, super::LauncherError> {
        self.rcon_command_since(instance, command, tokio::time::Instant::now()).await
    }

    pub(crate) async fn rcon_command_since(
        &self,
        instance: i32,
        command: &str,
        queued: tokio::time::Instant,
    ) -> Result<trebuchet_net::RconResponse, super::LauncherError> {
        let rcon = self.server_rcon(instance)?.ok_or(super::LauncherError::NotRunning(instance))?;
        // The UI can drop its receiver while this job is still queued. Dropping send closes an unfinished exchange.
        let result = if command.trim().eq_ignore_ascii_case("ListPlayers") {
            let deadline = queued + trebuchet_net::PlayerSyncSchedule::REQUEST_TIMEOUT;
            if tokio::time::Instant::now() >= deadline {
                Err(trebuchet_net::RconError::Timeout)
            } else {
                tokio::time::timeout_at(deadline, rcon.send(command))
                    .await
                    .unwrap_or(Err(trebuchet_net::RconError::Timeout))
            }
        } else {
            rcon.send(command).await
        };
        result.map_err(|e| super::LauncherError::Io(e.to_string()))
    }
}

fn saved_actions(actions: &[SequenceAction]) -> Vec<RunAction> {
    actions.iter().cloned().map(RunAction::Saved).collect()
}

fn remove_sequence(state: &mut super::State, instance: i32) {
    state.sequences.remove(&instance);
    state.countdown_instances.remove(&instance);
    state.manual_countdowns.remove(&instance);
    state.restart_countdown_reasons.remove(&instance);
    state.countdown_ends_utc.remove(&instance);
}

/// The launcher as the host of the sequences.
struct Host {
    launcher: Rc<Launcher>,
}

#[async_trait(?Send)]
impl SequenceHost for Host {
    fn now_utc(&self) -> DateTime<Utc> {
        self.launcher.now()
    }

    fn server(&self, instance: i32) -> Option<ServerView> {
        self.launcher.process(instance).map(|p| ServerView {
            state: p.state(),
            online: p.online(),
            players: p.players(),
            has_rcon: p.rcon().is_some(),
        })
    }

    async fn rcon(&self, instance: i32, command: &str) -> Result<(), String> {
        let rcon =
            self.launcher.process(instance).and_then(|p| p.rcon()).ok_or("RCon is not available on this server")?;
        rcon.send(command).await.map(|_| ()).map_err(|e| e.to_string())
    }

    async fn broadcast(&self, instance: i32, message: &str, reason: &str, rcon: bool, discord: bool) -> bool {
        self.launcher.broadcast_message(instance, message, None, reason, rcon, discord).await
    }

    async fn backup_server(&self, instance: i32, max_age: TimeDelta, cancel: CancellationToken) -> Result<(), String> {
        let launcher = &self.launcher;
        let name = launcher
            .instance_profile_name(instance)
            .ok_or_else(|| format!("Invalid profile for server instance {instance}"))?;
        let files = launcher.files();
        let backups = backup_directory(&files.paths).map_err(|e| e.to_string())?;
        let folder = files.files.server.directory(&name);
        let now = launcher.now();
        let prefix = format!("Server.{name}");
        let zstd = launcher.config(|c| c.backup_zstd);
        tokio::task::spawn_blocking(move || {
            let mut last_report = 0;
            let options = ZipOptions {
                zstd,
                cancel: &cancel,
                progress: &mut |bytes| {
                    if bytes - last_report >= 64 * 1024 * 1024 {
                        tracing::debug!(instance, backup_bytes = bytes);
                        last_report = bytes;
                    }
                },
            };
            perform_zip_backup_with(&backups, &folder, &prefix, max_age, now, options)
        })
        .await
        .map_err(|e| e.to_string())?
        .map(|_| ())
        .map_err(|e| e.to_string())
    }

    async fn main_action(&self, instance: i32, action: &MainAction) -> Result<(), String> {
        let reason =
            self.launcher.state.borrow().sequences.get(&instance).map(|s| s.reason.clone()).unwrap_or_default();
        self.launcher.run_main_action(instance, action.clone(), reason).await
    }

    async fn webhook(&self, url: &str, message: &str) -> Result<(), WebhookError> {
        self.launcher.deps.notifier.send_sequence_message(url, message).await
    }

    async fn rest(&self, request: &RestRequest) -> Result<u16, String> {
        self.launcher.deps.rest.send(request).await.map_err(|e| e.to_string())
    }

    fn expand(&self, instance: i32, reason: &str, text: &str) -> String {
        trebuchet_data::sequence::expand_sequence_text(
            text,
            reason,
            Some(&|text: &str| self.launcher.expand_macros(instance, reason, text, &[])),
        )
    }

    fn report(&self, progress: SequenceProgress) {
        self.launcher.report_progress(progress);
    }
}
