//! The tick (`Tick` and its stages) and the aftermath of a stop (`CleanStoppedProcesses`, `FinishStoppedServer`,
//! `RunShutdownAutomation`, `StartAfterRestart`, `ReleaseHeldStarts`), the scheduled restarts
//! (`PerformAutomaticRestarts`), `RequiresRestart.txt` (`PerformRequiresRestartCheck`), the external IP
//! (`PerformExternalIpCheck`) and the enforced process settings (`EnforceProcessSettings`).

use super::reads::READS;
use super::start::{INITIAL_SCAN_MAX_RETRIES, join_windows};
use super::{Launcher, ShutdownTask};
use crate::backup::perform_shutdown_backup;
use crate::game_crash::{read_game_crash, read_mod_mismatch};
use crate::process::ServerProcess;
use crate::schedule::{
    auto_restart_min_uptime, in_restart_window, restart_start_times, restart_warning_lead, since_midnight,
};
use crate::snapshot::LauncherEvent;
use crate::state::ProcessState;
use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::watch;
use tracing::{error, info, warn};
use trebuchet_core::constants::{FILE_GAME_LOG, FILE_REQUIRES_RESTART, FOLDER_GAME_SAVE, FOLDER_GAME_SAVE_LOG};
use trebuchet_data::ServerProfile;
use trebuchet_data::start_dates::count_starts_since;
use trebuchet_os::process::{ProcessPriority, clamp_affinity_to};

/// A server of an update round that does not restart releases the others after this time (`HeldStartTimeout`).
pub const HELD_START_TIMEOUT: TimeDelta = TimeDelta::minutes(5);
/// The external IP is checked this often while servers run.
pub const EXTERNAL_IP_CHECK_INTERVAL: TimeDelta = TimeDelta::minutes(10);
/// A crashed server whose process still runs is killed again after this time.
pub const CRASHED_KILL_INTERVAL: TimeDelta = TimeDelta::seconds(30);
/// The reason of a `RequiresRestart.txt` is cut to this length.
const REQUIRES_RESTART_REASON_LENGTH: usize = 200;

impl Launcher {
    /// `Tick`: one round of the automation. Each stage is isolated: a failing stage is logged and the next one runs.
    pub async fn tick(self: &Rc<Self>) {
        // A periodic request still in flight will see the new tick's files when it resumes.
        self.tick_reads.take();
        READS.scope(self.tick_reads.clone(), self.tick_stages()).await;
    }

    async fn tick_stages(self: &Rc<Self>) {
        // Servers that kept running while Trebuchet was closed are attached before deciding what to start.
        let has_catapulted = self.state.borrow().has_catapulted;
        // While the window still asks whether to install an update, nothing starts on its own (see
        // LauncherOptions::hold_catapult); the running servers are attached all the same, below.
        let held = self.deps.options.hold_catapult.load(std::sync::atomic::Ordering::SeqCst);
        let initial = (!has_catapulted && !held).then(|| self.discovery_snapshot(true, true));
        if let Some(processes) = &initial {
            self.attach_servers(processes);
            // A scan that missed servers would start a second server on a running one: wait a few ticks while more
            // server processes run than were attached.
            let attached = self.state.borrow().servers.len();
            let retries = self.state.borrow().initial_scan_retries;
            let found = processes
                .iter()
                .filter(|p| p.name.eq_ignore_ascii_case(trebuchet_core::constants::FILE_SERVER_BIN))
                .count();
            if retries < INITIAL_SCAN_MAX_RETRIES && found > attached {
                self.state.borrow_mut().initial_scan_retries += 1;
                return;
            }
            self.state.borrow_mut().has_catapulted = true;
            let catapult = self.deps.options.catapult;
            for instance in 0..self.instance_count() {
                if self.process(instance).is_some() {
                    continue;
                }
                if catapult {
                    self.catapult_server_in_background(instance);
                    continue;
                }
                match self.tick_profile(instance) {
                    Ok(profile) if profile.restart_when_down => self.catapult_server_in_background(instance),
                    Ok(_) => {}
                    Err(e) => error!("Launcher tick stage CatapultServer failed: {e}"),
                }
            }
        }

        self.clean_stopped_processes();
        self.release_held_starts();

        // Process discovery is relatively expensive: every tick while something is missing, else every other tick.
        let (client_missing, servers_missing, counter) = {
            let mut state = self.state.borrow_mut();
            state.tick_counter += 1;
            let count = usize::try_from(self.config(|c| c.server_instance_count).max(0)).unwrap_or(0);
            (state.client.is_none(), state.servers.len() < count, state.tick_counter)
        };
        let client_due = client_missing || counter % 2 == 0;
        let servers_due = servers_missing || counter % 2 == 0;
        // The first round attached the servers above already.
        let attached_above = initial.is_some();
        let processes = initial.unwrap_or_else(|| self.discovery_snapshot(client_due, servers_due));
        if client_due {
            self.find_existing_client(&processes);
            self.scan_client_crash_window(&processes);
        }
        if !attached_above && servers_due {
            self.attach_servers(&processes);
        }

        if let Ok(permit) = self.periodic_gate.clone().try_acquire_owned() {
            let launcher = self.clone();
            tokio::task::spawn_local(READS.scope(self.tick_reads.clone(), async move {
                let _permit = permit;
                launcher.perform_periodic_update_check().await;
            }));
        }
        self.perform_automatic_restarts();
        self.perform_requires_restart_check();
        let launcher = self.clone();
        tokio::task::spawn_local(
            READS.scope(self.tick_reads.clone(), async move { launcher.perform_external_ip_check().await }),
        );

        let mut refreshes = Vec::new();
        let client = self.state.borrow().client.clone();
        if let Some(client) = client {
            refreshes.push(tokio::task::spawn_local(async move { client.refresh().await }));
        }
        let servers: Vec<Rc<ServerProcess>> = self.state.borrow().servers.values().cloned().collect();
        for server in servers {
            let profile = self.tick_profile(server.instance()).ok();
            if let Some(profile) = &profile {
                server.set_zombie_settings(profile.kill_zombies, profile.zombie_check_seconds);
            }
            let launcher = self.clone();
            refreshes.push(tokio::task::spawn_local(async move {
                server.refresh().await;
                if let Some(profile) = profile {
                    launcher.enforce_process_settings(&server, &profile);
                }
            }));
        }
        for refresh in refreshes {
            if let Err(e) = refresh.await {
                error!("Launcher tick stage Refresh failed: {e}");
            }
        }
        self.ticks.set(self.ticks.get() + 1);
        self.publish();
    }

    /// `CleanStoppedProcesses`: removes the client and the servers that stopped; the aftermath of a server stop runs
    /// outside the tick.
    pub(crate) fn clean_stopped_processes(self: &Rc<Self>) {
        let client = self.state.borrow().client.clone();
        if let Some(client) = client.filter(|c| !c.state().is_running()) {
            info!("Client stopped");
            client.dispose();
            self.state.borrow_mut().client = None;
            self.state_changed();
            self.report_game_crash(client.start_utc());
        }
        let mut servers: Vec<(i32, Rc<ServerProcess>)> =
            self.state.borrow().servers.iter().map(|(&i, s)| (i, s.clone())).collect();
        servers.sort_by_key(|(instance, _)| *instance);
        for (instance, server) in servers {
            if server.state().is_running() || self.state.borrow().sequences.contains_key(&instance) {
                continue;
            }
            // A hung server reported as crashed can still run (its kill is pending or failed): it is removed once it
            // is gone, so no second server starts on the same save meanwhile.
            if server.state() == ProcessState::Crashed && !server.has_exited() {
                // Killed when first seen, then again every 30 s (not every tick: kills that hang would pile up).
                let now = self.now();
                let (first, kill) = {
                    let mut state = self.state.borrow_mut();
                    let last = state.crashed_still_running.get(&instance).copied();
                    let kill = last.is_none_or(|last| now - last >= CRASHED_KILL_INTERVAL);
                    if kill {
                        state.crashed_still_running.insert(instance, now);
                    }
                    (last.is_none(), kill)
                };
                if first {
                    warn!(
                        "Server {} is reported as {} but still runs, waiting until it is gone",
                        self.instance_label(instance),
                        server.state()
                    );
                }
                if kill {
                    let os = self.deps.os.clone();
                    let pid = server.pid();
                    tokio::task::spawn_local(async move {
                        let _ = os.kill_tree(pid).await;
                    });
                }
                continue;
            }
            let exit_code = server.exit_code().map_or_else(|| "n/a".to_string(), |code| code.to_string());
            info!("Server {} stopped (state={}, exitCode={exit_code})", self.instance_label(instance), server.state());
            // Registered before the change is reported: the instance shows "shutting down" without a gap.
            let (done, finished) = watch::channel(false);
            let id = self.next_id();
            {
                let mut state = self.state.borrow_mut();
                state.crashed_still_running.remove(&instance);
                state.servers.remove(&instance);
                state.countdown_cancelled_utc.remove(&instance);
                state.postponed_restarts.remove(&instance);
                if server.state() == ProcessState::Crashed {
                    state.crashed_instances.insert(instance);
                } else {
                    state.crashed_instances.remove(&instance);
                }
                state.shutdown_tasks.insert(instance, ShutdownTask { id, done: finished });
            }
            let launcher = self.clone();
            tokio::task::spawn_local(async move { launcher.finish_stopped_server(instance, server, id, done).await });
            self.state_changed();
        }
    }

    /// The game that started at `started` is gone: when its log ends with a crash, the reason is logged and sent as
    /// [`LauncherEvent::GameCrashed`] (the window shows it). The log is read off the tick.
    fn report_game_crash(self: &Rc<Self>, started: DateTime<Utc>) {
        let client_folder = self.config(|c| c.client_path.clone());
        if client_folder.trim().is_empty() {
            return;
        }
        let log =
            join_windows(Path::new(&client_folder), FOLDER_GAME_SAVE).join(FOLDER_GAME_SAVE_LOG).join(FILE_GAME_LOG);
        let events = self.events.clone();
        let launched = self.state.borrow_mut().client_mod_list.take();
        tokio::task::spawn_local(async move {
            let read = tokio::task::spawn_blocking(move || {
                let crash = read_game_crash(&log, started);
                // A refused join is no crash: the game stays in its menu until the player ends it.
                let mismatch = match (&crash, launched) {
                    (None, Some((list, entries))) => read_mod_mismatch(&log, started, list, &entries),
                    _ => None,
                };
                (crash, mismatch)
            })
            .await;
            let Ok((crash, mismatch)) = read else { return };
            if let Some(crash) = crash {
                warn!("The game crashed: {} (log {})", crash.reason.join(" | "), crash.log.display());
                let _ = events.send(LauncherEvent::GameCrashed(Arc::new(crash)));
            }
            if let Some(mismatch) = mismatch {
                let d = &mismatch.difference;
                warn!(
                    "The server {} refused the game for its mods (list {}): {} missing, {} extra, {} at another place{}",
                    mismatch.report.server,
                    mismatch.list.name,
                    d.missing.len(),
                    d.extra.len(),
                    d.moved.len(),
                    d.moved
                        .iter()
                        .map(|(m, here, there)| format!(
                            "; {} ({}) at {here} instead of {there}",
                            m.name, m.workshop_id
                        ))
                        .collect::<String>()
                );
                let _ = events.send(LauncherEvent::ModMismatch(Arc::new(mismatch)));
            }
        });
    }

    /// `FinishStoppedServer`: scripts and backup, then the restart (asked for, or after a crash when the save says so
    /// and the crash guard allows it).
    async fn finish_stopped_server(
        self: Rc<Self>,
        instance: i32,
        server: Rc<ServerProcess>,
        id: u64,
        done: watch::Sender<bool>,
    ) {
        self.server_status_changed();
        self.run_shutdown_automation(instance).await;
        let _ = done.send(true);
        {
            let mut state = self.state.borrow_mut();
            if state.shutdown_tasks.get(&instance).is_some_and(|task| task.id == id) {
                state.shutdown_tasks.remove(&instance);
            }
        }
        self.server_status_changed();
        if server.request_restart() {
            self.start_after_restart(instance);
        } else {
            self.leave_update_round(instance);
            if server.state() == ProcessState::Crashed {
                match self.resolve_instance_profile(instance).map(|name| self.load_server_profile(&name)) {
                    Ok(Ok(profile)) if profile.restart_when_down => {
                        if self.allow_crash_restart(instance) {
                            self.catapult_server_in_background(instance);
                        } else {
                            self.notify_crash_loop(instance, &profile).await;
                        }
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) | Err(e) => error!("Failed to restart server {}: {e}", self.instance_label(instance)),
                }
            }
        }
        server.dispose();
    }

    /// `RunShutdownAutomation`: script before the backup, the backup, script after the backup. Never fails.
    async fn run_shutdown_automation(self: &Rc<Self>, instance: i32) {
        let Some(name) = self.instance_profile_name(instance) else { return };
        let Ok(profile) = self.load_server_profile(&name) else { return };
        if profile.script_mode == ServerProfile::SCRIPT_MODE_SHUTDOWN_BEFORE_BACKUP {
            self.run_profile_script(instance, &profile, "Server shutdown").await;
        }
        if profile.backup_on_shutdown {
            let files = self.files();
            let folder = files.files.server.directory(&name);
            let backups = files.paths.backup_directory();
            let now = self.deps.clock.now_local();
            let backup_profile = (*profile).clone();
            let backup_name = name.clone();
            let result = tokio::task::spawn_blocking(move || {
                perform_shutdown_backup(&backups, &backup_name, &backup_profile, &folder, now)
            })
            .await;
            match result {
                Ok(Ok(target)) => info!("Backup of instance {instance} written to {}", target.display()),
                Ok(Err(e)) => error!("Backup of instance {instance} failed: {e}"),
                Err(e) => error!("Backup of instance {instance} failed: {e}"),
            }
        }
        if profile.script_mode == ServerProfile::SCRIPT_MODE_SHUTDOWN_AFTER_BACKUP {
            self.run_profile_script(instance, &profile, "Server shutdown").await;
        }
    }

    /// `StartAfterRestart`: in an update round the start waits until every server of the round is stopped.
    fn start_after_restart(self: &Rc<Self>, instance: i32) {
        let held = {
            let now = self.now();
            let mut state = self.state.borrow_mut();
            let others_run =
                state.update_round.iter().any(|&other| other != instance && state.servers.contains_key(&other));
            if state.update_round.contains(&instance) && others_run {
                if state.held_starts.is_empty() {
                    state.held_since_utc = now;
                }
                state.held_starts.insert(instance);
                true
            } else {
                state.update_round.remove(&instance);
                false
            }
        };
        if held {
            self.server_status_changed();
            info!("Server {} starts once the other servers of the update are stopped", self.instance_label(instance));
            return;
        }
        self.catapult_server_in_background(instance);
    }

    /// `ReleaseHeldStarts`: starts the held servers once every server of the round is stopped; a server of the round
    /// that does not restart releases them after 5 minutes.
    pub(crate) fn release_held_starts(self: &Rc<Self>) {
        let now = self.now();
        let held = {
            let mut state = self.state.borrow_mut();
            if state.held_starts.is_empty() {
                return;
            }
            let still_running: Vec<i32> = state
                .update_round
                .iter()
                .copied()
                .filter(|i| !state.held_starts.contains(i) && state.servers.contains_key(i))
                .collect();
            // Servers counting down or stopping are on their way: wait for them, however long their warnings are.
            let not_restarting: Vec<i32> = still_running
                .iter()
                .copied()
                .filter(|i| {
                    !state.restarts_pending.contains(i)
                        && !state.sequences.contains_key(i)
                        && !state.servers.get(i).is_some_and(|p| p.state().is_stopping())
                })
                .collect();
            if !still_running.is_empty() && not_restarting.is_empty() {
                state.held_since_utc = now;
                return;
            }
            if !not_restarting.is_empty() {
                // Safety net: a server of the round that does not restart must not keep the others down.
                if now - state.held_since_utc < HELD_START_TIMEOUT {
                    return;
                }
                warn!(
                    "Servers {} did not restart for the update, starting the others anyway",
                    not_restarting.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
                );
            }
            let mut held: Vec<i32> = state.held_starts.drain().collect();
            held.sort_unstable();
            state.update_round.clear();
            held
        };
        for instance in held {
            self.catapult_server_in_background(instance);
        }
    }

    /// Starts of the instance since local midnight (`StartDateCountToday`). Midnight is converted by the clock: on the
    /// days the clocks change, "now minus the time of day" is an hour off.
    pub(crate) fn start_count_today(&self, instance: i32) -> usize {
        let clock = &self.deps.clock;
        let since = clock.local_to_utc(clock.now_local().date().and_time(NaiveTime::MIN));
        count_starts_since(&self.state.borrow().start_dates, instance, since)
    }

    /// `PerformAutomaticRestarts`: the scheduled daily restarts, and the restart a pause postponed once it is over.
    pub(crate) fn perform_automatic_restarts(self: &Rc<Self>) {
        let servers: Vec<Rc<ServerProcess>> = self.state.borrow().servers.values().cloned().collect();
        for process in servers {
            let instance = process.instance();
            let state = process.state();
            if !state.is_running() || state.is_stopping() {
                continue;
            }
            {
                let launcher_state = self.state.borrow();
                if launcher_state.sequences.contains_key(&instance)
                    || launcher_state.restarts_pending.contains(&instance)
                {
                    continue;
                }
            }
            if self.are_automatic_restarts_paused(instance) {
                continue;
            }
            // Pause over: the restart postponed by it runs now (with its countdown and warnings again).
            if self.state.borrow().postponed_restarts.contains_key(&instance) {
                self.run_postponed_restart(instance, false);
                continue;
            }
            let profile = match self.tick_profile(instance) {
                Ok(profile) => profile,
                Err(e) => {
                    error!("Launcher tick stage PerformAutomaticRestarts failed: {e}");
                    continue;
                }
            };
            if !profile.auto_restart {
                continue;
            }
            if self.now() - process.start_utc() < auto_restart_min_uptime(&profile) {
                continue;
            }
            let max = profile.auto_restart_max_per_day;
            if max > 0 && self.start_count_today(instance) >= usize::try_from(max).unwrap_or(usize::MAX) {
                continue;
            }
            let time = since_midnight(self.deps.clock.now_local().time());
            let starts = restart_start_times(&profile.auto_restart_daily_time, restart_warning_lead(&profile));
            if !in_restart_window(&starts, time) {
                continue;
            }
            self.restart_server(instance, TimeDelta::zero(), self.reason_automated_restart());
        }
    }

    /// `PerformRequiresRestartCheck`: a `RequiresRestart.txt` in the instance or save folder restarts the server, its
    /// content (first 200 characters) is the reason. Files older than the process are stale and removed.
    pub(crate) fn perform_requires_restart_check(self: &Rc<Self>) {
        let servers: Vec<Rc<ServerProcess>> = self.state.borrow().servers.values().cloned().collect();
        for process in servers {
            let instance = process.instance();
            let state = process.state();
            if !state.is_running() || state.is_stopping() {
                continue;
            }
            {
                let launcher_state = self.state.borrow();
                if launcher_state.sequences.contains_key(&instance)
                    || launcher_state.restarts_pending.contains(&instance)
                {
                    continue;
                }
            }
            // The file stays until the pause is over and restarts the server then.
            if self.are_automatic_restarts_paused(instance) {
                continue;
            }
            let Some(name) = self.instance_profile_name(instance) else { continue };
            let Ok(profile) = self.read_save(&name) else { continue };
            if !profile.requires_restart_file_check {
                continue;
            }
            let folder = self.files().files.server.directory(&name);
            for file in [self.instance_path(instance).join(FILE_REQUIRES_RESTART), folder.join(FILE_REQUIRES_RESTART)] {
                if !file.is_file() {
                    continue;
                }
                let read = (|| -> std::io::Result<(DateTime<Utc>, String)> {
                    let written = DateTime::<Utc>::from(std::fs::metadata(&file)?.modified()?);
                    let reason = trebuchet_data::json::read_text(&file)?.trim().to_string();
                    std::fs::remove_file(&file)?;
                    Ok((written, reason))
                })();
                let (written, reason) = match read {
                    Ok(read) => read,
                    Err(e) => {
                        warn!("Could not process {}: {e}", file.display());
                        continue;
                    }
                };
                if written < process.start_utc() {
                    info!("Ignored stale {} (older than the server process)", file.display());
                    continue;
                }
                let reason: String = reason.chars().take(REQUIRES_RESTART_REASON_LENGTH).collect();
                info!("{} found, restarting instance {instance}: {reason}", file.display());
                let reason = if reason.trim().is_empty() { FILE_REQUIRES_RESTART.to_string() } else { reason };
                self.restart_server(instance, TimeDelta::zero(), reason);
                break;
            }
        }
    }

    /// `PerformExternalIpCheck` (DSL 1.3.6): every 10 minutes while servers run; a change is told to the saves that
    /// want it.
    pub(crate) async fn perform_external_ip_check(self: &Rc<Self>) {
        if !self.is_any_server_running() {
            return;
        }
        let now = self.now();
        {
            let mut state = self.state.borrow_mut();
            if state.last_external_ip_check.is_some_and(|last| now - last < EXTERNAL_IP_CHECK_INTERVAL) {
                return;
            }
            state.last_external_ip_check = Some(now);
        }
        let previous = self.deps.external_ip.cached();
        let current = self.deps.external_ip.get(true).await;
        if current.is_empty() {
            info!("Could not fetch the external IP");
            return;
        }
        if previous.is_empty() || previous == current {
            return;
        }
        warn!("External IP changed from {previous} to {current}");
        let instances = self.active_servers();
        let message = self.config(|c| c.notification_external_ip_changed.clone());
        for instance in instances {
            let Some(profile) = self.instance_profile(instance) else { continue };
            if !profile.notify_external_ip_change {
                continue;
            }
            self.notify_discord_safe(instance, &profile, &message, "", &[("old_ip".to_string(), previous.clone())])
                .await;
        }
    }

    /// `EnforceProcessSettings` (DSL 1.9.4): priority and affinity are put back when the server changed them.
    fn enforce_process_settings(&self, process: &ServerProcess, profile: &ServerProfile) {
        if !profile.enforce_process_settings || profile.process_priority == ServerProfile::PROCESS_PRIORITY_UNCHANGED {
            return;
        }
        let state = process.state();
        if !state.is_running() || state.is_stopping() {
            return;
        }
        let priority = ProcessPriority::from_profile(profile.process_priority).unwrap_or(ProcessPriority::Normal);
        let affinity = clamp_affinity_to(profile.cpu_thread_affinity as u64, self.deps.os.processor_count());
        if process.ensure_process_settings(priority, affinity) {
            info!("Re-applied priority/affinity on server instance {}", process.instance());
        }
    }
}
