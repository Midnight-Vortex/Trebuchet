//! Updates: the checks for mod and server updates, the update before a start, the updates of mods and servers,
//! "verify files", and the update rounds of running servers (`PerformCatapultUpdates`, `CheckModUpdates`,
//! `CheckServerUpdate`, `UpdateMods`, `UpdateServers`, `VerifyFiles`, `PerformPeriodicUpdateCheck`,
//! `StartUpdateRound`, `WaitForSteamIdle`, `CanReplaceModFiles`, `PerformUpdatesIfIdle`, `CheckForUpdatesNow`).

use super::Launcher;
use super::status::UpdateCheck;
use crate::clock::span;
use crate::platform::ModUpdateFailure;
use crate::schedule::update_countdown;
use crate::scripts::{SCRIPT_TIMEOUT, run_script};
use crate::snapshot::LauncherEvent;
use crate::system::FileVerification;
use chrono::TimeDelta;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use tracing::{error, info, warn};
use trebuchet_data::ProfileRef;
use trebuchet_data::config::auto_update_status;
use trebuchet_data::files::parse_mod_list_ref;
use trebuchet_data::modlist::resolve_mod_path;

/// What an update of mods did (`UpdateMods`), for the window: what was installed, what waits and what failed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModUpdateReport {
    /// The mods asked for (each once).
    pub requested: Vec<u64>,
    /// Installed or already current.
    pub updated: Vec<u64>,
    /// Used by a running server: updated when it restarts.
    pub skipped_running: Vec<u64>,
    /// Their files are open in the running game: updated once it closes.
    pub skipped_client: Vec<u64>,
    /// Not installed, with the reason.
    pub failed: Vec<ModUpdateFailure>,
    /// The update could not run at all (Steam busy or not reachable, cancelled).
    pub error: Option<String>,
}

impl ModUpdateReport {
    /// The update ran (some mods may still have failed or wait); false only when it could not run at all.
    pub fn ran(&self) -> bool {
        self.error.is_none()
    }
}
use trebuchet_steam::{PublishedMod, SteamStatus, UgcStatus};

/// A failed check (Steam unreachable) is retried after this delay (`UpdateCheckRetryDelay`).
pub const UPDATE_CHECK_RETRY_DELAY: TimeDelta = TimeDelta::minutes(1);
/// The longest wait for a running Steam operation (`WaitForSteamIdle`).
pub const STEAM_IDLE_WAIT: TimeDelta = TimeDelta::hours(1);

/// Keep the original entries too: local mods and their order are part of the list.
#[derive(PartialEq, Eq)]
struct CheckedList {
    reference: ProfileRef,
    contents: Rc<super::reads::ModContents>,
}

#[derive(PartialEq, Eq)]
struct ModLists {
    directories: (String, String),
    lists: Vec<CheckedList>,
    server_count: usize,
    complete: bool,
}

pub(super) struct StartCheck {
    lists: ModLists,
    checked: tokio::time::Instant,
}

impl Launcher {
    fn steam_idle(&self) -> bool {
        self.deps.steam.status() == SteamStatus::StandBy
    }

    /// `PerformCatapultUpdates`: the update before a start. Only what is outdated is downloaded; mods of running
    /// servers and the server files while another server runs or starts are left alone.
    pub(crate) async fn perform_catapult_updates(self: &Rc<Self>, waiting: bool) -> bool {
        if self.config(|c| c.auto_update_status) == auto_update_status::NEVER {
            return true;
        }
        let servers_busy = {
            let state = self.state.borrow();
            !state.servers.is_empty() || !state.starting_processes.is_empty()
        };
        let lists = self.mod_lists();
        let shared =
            waiting
                && self.start_check.borrow().as_ref().is_some_and(|last| {
                    last.checked.elapsed() < std::time::Duration::from_secs(60) && last.lists == lists
                });
        if shared || self.check_lists(lists, true).await {
            let outdated = self.outdated_mod_ids();
            if !outdated.is_empty() {
                let report = self.install_mods(outdated, true).await;
                if !report.ran() || !report.failed.is_empty() {
                    self.start_check.take();
                }
                if !report.ran() {
                    return false;
                }
            }
        } else if !servers_busy && !self.update_all_mods().await {
            // No answer from Steam: the full update as before.
            return false;
        }
        if servers_busy {
            return true;
        }
        // Without an answer from Steam the last known state counts.
        if !self.check_server_update().await {
            self.start_check.take();
        }
        // This start can install a server update: servers started after it are not restarted again for it.
        let now = self.now();
        let need_update = {
            let mut state = self.state.borrow_mut();
            state.server_update.report_install_attempt(now);
            state.server_update.need_update()
        };
        if !need_update && self.are_instance_copies_current() {
            return true;
        }
        let updated = self.update_servers().await;
        if !updated {
            self.start_check.take();
        }
        updated
    }

    fn outdated_mod_ids(&self) -> Vec<u64> {
        let mut seen = HashSet::new();
        self.state.borrow().mods_need_update.iter().map(|m| m.published_file_id).filter(|id| seen.insert(*id)).collect()
    }

    fn are_instance_copies_current(&self) -> bool {
        (1..usize::try_from(self.instance_count()).unwrap_or(0)).all(|i| self.deps.steam.is_instance_copy_current(i))
    }

    /// Mods of the servers that run or are starting: their files are in use (`GetModsOfRunningServers`).
    fn mods_of_running_servers(&self) -> HashSet<u64> {
        let instances: HashSet<i32> = {
            let state = self.state.borrow();
            state.servers.keys().chain(state.starting_processes.iter()).copied().collect()
        };
        instances.into_iter().flat_map(|instance| self.instance_mods(instance)).collect()
    }

    /// Compatibility entry point for callers that only need success or failure.
    pub async fn verify_files(self: &Rc<Self>) -> bool {
        self.verify_stages(
            || {
                self.deps.steam.clear_steam_cache();
                Ok(())
            },
            |count| self.deps.steam.update_server_instances(count),
        )
        .await
        .succeeded()
    }

    pub(crate) async fn verify_stages<E: std::fmt::Display>(
        self: &Rc<Self>,
        clear_cache: impl FnOnce() -> std::io::Result<()>,
        install: impl AsyncFnOnce(usize) -> Result<bool, E>,
    ) -> FileVerification<E> {
        let Ok(_permit) = self.prelaunch_gate.try_acquire() else { return FileVerification::Busy };
        if self.is_anything_running_or_starting() || !self.steam_idle() {
            return FileVerification::Busy;
        }
        info!("Verifying files, clearing caches");
        if let Err(error) = clear_cache() {
            error!("Could not clear the Steam cache: {error}");
            return FileVerification::CacheFailed(error);
        }
        let steam = &self.deps.steam;
        steam.invalidate_instance_copies(usize::try_from(self.instance_count()).unwrap_or(0));
        steam.clear_mod_details_cache();
        match self.install_servers(install).await {
            Err(error) => FileVerification::ServerFailed(Some(error)),
            Ok(false) => FileVerification::ServerFailed(None),
            Ok(true) => FileVerification::Finished(self.update_all_mods_report().await),
        }
    }

    /// `UpdateMods()`: every mod of the mod lists chosen for the instances and the client.
    pub async fn update_all_mods(self: &Rc<Self>) -> bool {
        self.update_all_mods_report().await.ran()
    }

    /// [`Launcher::update_all_mods`] with what it did.
    pub async fn update_all_mods_report(self: &Rc<Self>) -> ModUpdateReport {
        self.state.borrow_mut().mod_lists_need_update.clear();
        let files = self.files();
        let mut lists: Vec<ProfileRef> = Vec::new();
        for instance in 0..self.instance_count() {
            if let Some(list) = parse_mod_list_ref(&self.instance_modlist_uri(instance)) {
                lists.push(list);
            }
        }
        if let Some(list) = parse_mod_list_ref(&self.config(|c| c.selected_client_modlist.clone())) {
            lists.push(list);
        }
        let mods: Vec<u64> = lists.iter().flat_map(|list| files.files.mods_from_list(list)).collect();
        self.update_mods_report(mods).await
    }

    /// `UpdateMods(mods)`: mods of running servers are left for their restart; mods the game client keeps open
    /// wait; the update scripts run around the download; mods that stay outdated are not tried again until the
    /// outdated set changes. False when the update could not run.
    pub async fn update_mods(self: &Rc<Self>, mods: Vec<u64>) -> bool {
        self.update_mods_report(mods).await.ran()
    }

    /// [`Launcher::update_mods`] with what it did: the window shows what was left for later or failed (the original
    /// only logged it, so a click could look as if nothing happened).
    pub async fn update_mods_report(self: &Rc<Self>, mods: Vec<u64>) -> ModUpdateReport {
        self.install_mods(mods, false).await
    }

    async fn install_mods(self: &Rc<Self>, mods: Vec<u64>, prelaunch: bool) -> ModUpdateReport {
        let mut seen = HashSet::new();
        let mods: Vec<u64> = mods.into_iter().filter(|id| seen.insert(*id)).collect();
        let mut report = ModUpdateReport { requested: mods.clone(), ..ModUpdateReport::default() };
        let in_use = self.mods_of_running_servers();
        let (skipped, mods): (Vec<u64>, Vec<u64>) = mods.into_iter().partition(|id| in_use.contains(id));
        if !skipped.is_empty() {
            info!("Mods {} are used by a running server, they are updated when it restarts", join_ids(&skipped));
            report.skipped_running = skipped;
        }
        if mods.is_empty() {
            return report;
        }
        if self.is_client_running() && !self.can_replace_mod_files(&mods) {
            info!("Mods are not updated now, their files are in use by the game client");
            report.skipped_client = mods;
            return report;
        }
        self.wait_for_steam_idle().await;
        info!("Updating mods {}", join_ids(&mods));
        let (before, after) = self.config(|c| (c.script_before_update.clone(), c.script_after_update.clone()));
        run_script(&before, "", "Before update", SCRIPT_TIMEOUT).await;
        let updated = self.deps.steam.update_mods(&mods).await;
        run_script(&after, "", "After update", SCRIPT_TIMEOUT).await;
        let failures = match updated {
            Ok(failures) => failures,
            Err(e) => {
                error!("Failed to update mods: {e}");
                report.error = Some(e);
                return report;
            }
        };
        self.check_lists(self.mod_lists(), prelaunch).await;
        let still_outdated: Vec<PublishedMod> = self
            .state
            .borrow()
            .mods_need_update
            .iter()
            .filter(|m| mods.contains(&m.published_file_id))
            .cloned()
            .collect();
        if !still_outdated.is_empty() {
            warn!(
                "Mods could not be updated: {}",
                still_outdated
                    .iter()
                    .map(|m| format!("{} ({})", m.title, m.published_file_id))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            self.state.borrow_mut().failed_mod_updates.extend(still_outdated.iter().map(|m| m.published_file_id));
        }
        // Failed downloads with their reason; a mod Steam installed that still counts as outdated as well.
        report.failed = failures;
        for m in still_outdated {
            if !report.failed.iter().any(|f| f.id == m.published_file_id) {
                report.failed.push(ModUpdateFailure {
                    id: m.published_file_id,
                    reason: "still outdated after the download".into(),
                });
            }
        }
        for failure in &report.failed {
            warn!("Mod {} was not updated: {}", failure.id, failure.reason);
        }
        report.updated = mods.into_iter().filter(|id| !report.failed.iter().any(|f| f.id == *id)).collect();
        report
    }

    /// `UpdateServers`: instance 0 from Steam and the copies, only while no server runs or starts.
    pub async fn update_servers(self: &Rc<Self>) -> bool {
        {
            let state = self.state.borrow();
            if !state.servers.is_empty() || !state.starting_processes.is_empty() {
                return true;
            }
        }
        // A start may use the installed version even if Steam did not update it.
        self.install_servers(|count| self.deps.steam.update_server_instances(count)).await.is_ok()
    }

    async fn install_servers<E: std::fmt::Display>(
        self: &Rc<Self>,
        install: impl AsyncFnOnce(usize) -> Result<bool, E>,
    ) -> Result<bool, E> {
        self.wait_for_steam_idle().await;
        info!("Updating servers");
        let (before, after) = self.config(|c| (c.script_before_update.clone(), c.script_after_update.clone()));
        run_script(&before, "", "Before update", SCRIPT_TIMEOUT).await;
        let count = usize::try_from(self.instance_count()).unwrap_or(0);
        let updated = install(count).await;
        run_script(&after, "", "After update", SCRIPT_TIMEOUT).await;
        let updated = match updated {
            Ok(updated) => updated,
            Err(e) => {
                error!("Failed to update servers: {e}");
                return Err(e);
            }
        };
        if !self.check_server_update().await || !updated {
            self.start_check.take();
        }
        if !updated {
            warn!("Server files could not be updated, the servers start with the installed version");
        }
        Ok(updated)
    }

    /// Resolve each list once, including defaults and a possible client-only list.
    fn mod_lists(&self) -> ModLists {
        self.with_reads(|| {
            let count = self.instance_count();
            let mut refs: Vec<_> = (0..count).filter_map(|i| self.read_mod_list_ref(i)).collect();
            let server_count = refs.len();
            refs.extend(parse_mod_list_ref(&self.config(|c| c.selected_client_modlist.clone())));
            let lists: Vec<_> = refs
                .into_iter()
                .map(|reference| CheckedList { contents: self.read_mod_list(&reference), reference })
                .collect();
            let complete = server_count == count as usize && lists.iter().all(|l| l.contents.entries.is_some());
            ModLists { directories: self.files().key.clone(), lists, server_count, complete }
        })
    }

    /// `CheckModUpdates`: fresh details of the mods of the server and client lists. False without an answer from
    /// Steam (no restart is decided on stale data).
    pub async fn check_mod_updates(self: &Rc<Self>) -> bool {
        self.check_lists(self.mod_lists(), false).await
    }

    async fn check_lists(self: &Rc<Self>, input: ModLists, share: bool) -> bool {
        self.start_check.take();
        info!("Checking mod updates");
        self.state.borrow_mut().mod_lists_need_update.clear();
        let server_mods: HashSet<u64> =
            input.lists[..input.server_count].iter().flat_map(|l| l.contents.ids.iter().copied()).collect();
        let mut seen = HashSet::new();
        let ids: Vec<_> =
            input.lists.iter().flat_map(|l| l.contents.ids.iter().copied()).filter(|id| seen.insert(*id)).collect();
        if ids.is_empty() {
            self.state.borrow_mut().mods_need_update.clear();
            self.schedule_publish();
            return true;
        }
        // Fresh details: with the 15 minute cache a new version was only seen up to 15 minutes later.
        let details = self.deps.steam.request_mod_details(&ids, true).await;
        if details.is_empty() {
            return false;
        }
        let complete =
            share && input.complete && details.iter().map(|m| m.published_file_id).collect::<HashSet<_>>() == seen;
        let versions: Vec<PublishedMod> =
            details.iter().filter(|m| server_mods.contains(&m.published_file_id)).cloned().collect();
        let _ = self.events.send(LauncherEvent::ModVersionsChecked(Arc::new(versions)));
        // Without the file from Steam a mod cannot be downloaded: a restart for it would only repeat itself.
        let outdated: Vec<PublishedMod> =
            details.into_iter().filter(|m| m.status.status != UgcStatus::UpToDate && m.has_workshop_file).collect();
        let outdated_ids: HashSet<u64> = outdated.iter().map(|m| m.published_file_id).collect();
        let lists_with_updates: Vec<ProfileRef> = input
            .lists
            .iter()
            .filter(|list| list.contents.ids.iter().any(|id| outdated_ids.contains(id)))
            .map(|list| list.reference.clone())
            .collect();
        if complete {
            self.start_check.replace(Some(StartCheck { lists: input, checked: tokio::time::Instant::now() }));
        }
        {
            let mut state = self.state.borrow_mut();
            state.mods_need_update = outdated;
            state.mod_lists_need_update = lists_with_updates;
        }
        self.report_mod_updates();
        self.schedule_publish();
        true
    }

    /// `ReportModUpdates`: logs the outdated mods once each time the list changes.
    fn report_mod_updates(&self) {
        let mut state = self.state.borrow_mut();
        let mut outdated: Vec<u64> = state.mods_need_update.iter().map(|m| m.published_file_id).collect();
        outdated.sort_unstable();
        if outdated == state.reported_mod_updates {
            return;
        }
        state.reported_mod_updates = outdated.clone();
        state.update_wait_logged = false;
        // Other versions now: a failed update may work this time.
        state.failed_mod_updates.clear();
        if outdated.is_empty() {
            return;
        }
        info!(
            "Mod updates available: {}",
            state
                .mods_need_update
                .iter()
                .map(|m| format!("{} ({}, {:?})", m.title, m.published_file_id, m.status.status))
                .collect::<Vec<_>>()
                .join(", ")
        );
    }

    /// `CheckServerUpdate`: missing instances need the update; a Steam build of 0 is no answer.
    pub(crate) async fn check_server_update(self: &Rc<Self>) -> bool {
        info!("Checking server updates");
        let steam = &self.deps.steam;
        let missing = steam.installed_instances() < usize::try_from(self.instance_count()).unwrap_or(0);
        let build = if missing {
            0
        } else {
            match steam.steam_build_id().await {
                Ok(build) => build,
                Err(e) => {
                    error!("Failed to check server updates: {e}");
                    return false;
                }
            }
        };
        let installed = steam.instance_build_id(0);
        let now = self.now();
        if !self.state.borrow_mut().server_update.report(build, installed, missing, now) {
            warn!("Could not read the server build from Steam, the server update check is skipped");
        }
        self.schedule_publish();
        true
    }

    /// `PerformPeriodicUpdateCheck`: the check every `UpdateCheckFrequency` (1 minute to 365 days, a failed one again
    /// after a minute) and, with automatic updates on, the update rounds for what it found.
    pub(crate) async fn perform_periodic_update_check(self: &Rc<Self>) {
        // While Steam downloads, half written mods look corrupted: no check and no restart until it is done.
        if !self.steam_idle() || self.prelaunch_gate.available_permits() == 0 {
            return;
        }
        let frequency =
            self.config(|c| span(c.update_check_frequency)).clamp(TimeDelta::minutes(1), TimeDelta::days(365));
        let now = self.now();
        if now >= self.state.borrow().next_update_check_utc {
            let Ok(_permit) = self.prelaunch_gate.try_acquire() else { return };
            let checked = self.check_mod_updates().await && self.check_server_update().await;
            let now = self.now();
            let mut state = self.state.borrow_mut();
            state.last_update_check_failed = !checked;
            state.next_update_check_utc = now + if checked { frequency } else { UPDATE_CHECK_RETRY_DELAY };
        }
        // Without an answer from Steam nothing restarts for updates.
        if self.state.borrow().last_update_check_failed || !self.steam_idle() {
            return;
        }
        if self.config(|c| c.auto_update_status) != auto_update_status::CHECK_FOR_UPDATES {
            return;
        }
        let (active, inactive): (Vec<_>, Vec<_>) = {
            let state = self.state.borrow();
            state.servers.values().cloned().partition(|p| p.state().is_running() && !p.state().is_stopping())
        };
        if active.is_empty() {
            return;
        }
        // A server update installs only while no server runs: all servers restart for it together.
        let server_restart = {
            let state = self.state.borrow();
            active.iter().any(|p| state.server_update.should_restart(p.start_utc()))
        };
        if server_restart {
            let instances: Vec<i32> = active.iter().map(|p| p.instance()).collect();
            let reason = self.reason_server_update();
            if self.start_update_round(instances, |_| reason.clone(), None).await {
                self.state.borrow_mut().server_update.report_round_started();
            }
            return;
        }
        for process in &active {
            let mut state = self.state.borrow_mut();
            if state.server_update.need_update() && state.server_update.report_not_installed(process.instance()) {
                warn!(
                    "Server update (build {}) was not installed when instance {} started, it is installed with its next restart",
                    state.server_update.steam_build_id(),
                    process.instance()
                );
            }
        }
        if self.state.borrow().mods_need_update.is_empty() {
            self.state.borrow_mut().update_wait_logged = false;
            return;
        }
        // Mod updates: every server using an outdated mod restarts, together. Mods of listed servers that do not run
        // normally (stopping, hung, still starting) cannot be replaced now.
        let blocked: HashSet<u64> = inactive.iter().flat_map(|p| self.instance_mods(p.instance())).collect();
        let mut outdated_by_instance: HashMap<i32, Vec<PublishedMod>> = HashMap::new();
        for process in &active {
            let mods: HashSet<u64> = self.instance_mods(process.instance()).into_iter().collect();
            let state = self.state.borrow();
            // An update that failed is not retried for the same mods.
            let outdated: Vec<PublishedMod> = state
                .mods_need_update
                .iter()
                .filter(|m| {
                    mods.contains(&m.published_file_id)
                        && !state.failed_mod_updates.contains(&m.published_file_id)
                        && !blocked.contains(&m.published_file_id)
                })
                .cloned()
                .collect();
            if !outdated.is_empty() {
                outdated_by_instance.insert(process.instance(), outdated);
            }
        }
        if outdated_by_instance.is_empty() {
            self.state.borrow_mut().update_wait_logged = false;
            return;
        }
        // Mod updates wait only while an outdated file is really in use by the game client.
        let mut ids: Vec<u64> = outdated_by_instance.values().flatten().map(|m| m.published_file_id).collect();
        ids.sort_unstable();
        ids.dedup();
        if self.is_client_running() && !self.can_replace_mod_files(&ids) {
            let mut state = self.state.borrow_mut();
            if !state.update_wait_logged {
                info!("Mod updates wait until the game client is closed (it uses the outdated mod files)");
            }
            state.update_wait_logged = true;
            return;
        }
        self.state.borrow_mut().update_wait_logged = false;
        let mut instances: Vec<i32> = outdated_by_instance.keys().copied().collect();
        instances.sort_unstable();
        let reasons: HashMap<i32, String> =
            outdated_by_instance.iter().map(|(&i, mods)| (i, self.reason_mod_update(mods))).collect();
        self.start_update_round(
            instances,
            |i| reasons.get(&i).cloned().unwrap_or_default(),
            Some(&outdated_by_instance),
        )
        .await;
    }

    fn round_ready(&self, instances: &[i32]) -> bool {
        {
            let state = self.state.borrow();
            if !state.starting_processes.is_empty() {
                return false;
            }
            if instances.iter().any(|i| {
                state.sequences.contains_key(i)
                    || state.restarts_pending.contains(i)
                    || state.update_round.contains(i)
                    || state.going_down.contains_key(i)
                    || !state.servers.get(i).is_some_and(|p| {
                        p.state().is_running() && !p.state().is_stopping() && !p.has_exited() && !p.request_restart()
                    })
            }) {
                return false;
            }
        }
        let paused: Vec<i32> = instances.iter().copied().filter(|&i| self.are_automatic_restarts_paused(i)).collect();
        if !paused.is_empty() {
            let mut state = self.state.borrow_mut();
            if !state.update_round_wait_logged {
                info!(
                    "Updates wait until the automatic restarts of instance {} are no longer paused",
                    paused.iter().map(i32::to_string).collect::<Vec<_>>().join(", ")
                );
            }
            state.update_round_wait_logged = true;
            return false;
        }
        true
    }

    /// Announce the mods before reserving any restarts. A pause or stop during RCon cancels the whole round.
    async fn start_update_round(
        self: &Rc<Self>,
        instances: Vec<i32>,
        reason_of: impl Fn(i32) -> String,
        outdated: Option<&HashMap<i32, Vec<PublishedMod>>>,
    ) -> bool {
        if !self.round_ready(&instances) {
            return false;
        }
        if let Some(outdated) = outdated {
            let servers = self.state.borrow().servers.clone();
            let client = self.state.borrow().client.as_ref().map(|p| p.pid());
            let settings = self.deps.settings.subscribe();
            let mods = self.outdated_mod_ids();
            for &instance in &instances {
                if !self.process(instance).is_some_and(|now| Rc::ptr_eq(&now, &servers[&instance]))
                    || !self.round_ready(&[instance])
                {
                    return false;
                }
                let titles = outdated[&instance].iter().map(|m| m.title.as_str()).collect::<Vec<_>>().join(", ");
                let announcement = self.config(|c| c.notification_mod_update_detected.replace("{modList}", &titles));
                self.broadcast_message(instance, &announcement, None, "", true, false).await;
            }
            if !self.steam_idle()
                || self.prelaunch_gate.available_permits() == 0
                || settings.has_changed().unwrap_or(true)
                || mods != self.outdated_mod_ids()
                || !self.round_ready(&instances)
            {
                return false;
            }
            let state = self.state.borrow();
            if state.servers.len() != servers.len()
                || !servers.iter().all(|(i, p)| state.servers.get(i).is_some_and(|now| Rc::ptr_eq(now, p)))
                || client != state.client.as_ref().map(|p| p.pid())
                || outdated.values().flatten().any(|m| state.failed_mod_updates.contains(&m.published_file_id))
            {
                return false;
            }
        }
        {
            let mut state = self.state.borrow_mut();
            state.update_round_wait_logged = false;
            state.update_round.extend(instances.iter().copied());
        }
        let configured = self.update_restart_countdown();
        for &instance in &instances {
            let reason = reason_of(instance);
            // A restart that a pause postponed begins with the countdown of the save.
            let postponed_before = self.state.borrow_mut().postponed_restarts.remove(&instance).is_some();
            let countdown = if postponed_before {
                TimeDelta::zero()
            } else {
                update_countdown(self.instance_profile(instance).as_deref(), configured)
            };
            self.restart_server(instance, countdown, reason);
        }
        true
    }

    /// `WaitForSteamIdle`: waits for the running Steam download (at most an hour).
    async fn wait_for_steam_idle(&self) {
        let deadline = self.now() + STEAM_IDLE_WAIT;
        let mut logged = false;
        while !self.steam_idle() && self.now() < deadline {
            if !logged {
                info!("Waiting for the running Steam download to finish");
                logged = true;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }

    /// `CanReplaceModFiles`: no process holds a file of these mods.
    fn can_replace_mod_files(&self, mods: &[u64]) -> bool {
        let workshop = self.files().paths.workshop_folder();
        mods.iter().all(|id| {
            let Some(path) = resolve_mod_path(&workshop, &id.to_string()) else { return true };
            match std::path::Path::new(&path).parent() {
                Some(folder) if folder.is_dir() => trebuchet_os::files::can_replace_files_in(folder),
                _ => true,
            }
        })
    }

    /// `PerformUpdatesIfIdle`: the pre-launch update for remote control, only while nothing else works on the files.
    /// `None` when busy.
    pub async fn perform_updates_if_idle(self: &Rc<Self>) -> Option<bool> {
        {
            let state = self.state.borrow();
            if !state.launching.is_empty()
                || !state.background_starts.is_empty()
                || !state.held_starts.is_empty()
                || state.sequences.keys().any(|i| !state.servers.contains_key(i))
            {
                return None;
            }
        }
        if !self.steam_idle() {
            return None;
        }
        let gate = self.prelaunch_gate.clone();
        let _permit = gate.try_acquire().ok()?;
        Some(self.perform_catapult_updates(false).await)
    }

    /// `CheckForUpdatesNow`: asks Steam now, installs nothing. `None` while a start, an update or a download runs.
    pub async fn check_for_updates_now(self: &Rc<Self>) -> Option<UpdateCheck> {
        if !self.steam_idle() {
            return None;
        }
        let gate = self.prelaunch_gate.clone();
        let _permit = gate.try_acquire().ok()?;
        let mods = self.check_mod_updates().await;
        let server = self.check_server_update().await;
        Some(UpdateCheck {
            succeeded: mods && server,
            outdated_mods: self.outdated_mod_ids().len(),
            server_update: self.has_server_update(),
        })
    }
}

fn join_ids(ids: &[u64]) -> String {
    ids.iter().map(u64::to_string).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launcher::tests::{Harness, local};

    #[tokio::test]
    async fn verification_stops_before_updates_when_busy_or_cache_reset_fails() {
        local(async {
            let h = Harness::new(1, auto_update_status::NEVER);
            h.steam.set_status(SteamStatus::UpdatingMods);
            let install = |count| h.launcher.deps.steam.update_server_instances(count);
            let busy = h.launcher.verify_stages(|| panic!("must not clear a busy cache"), install).await;
            assert!(matches!(busy, FileVerification::Busy));
            h.steam.set_status(SteamStatus::StandBy);
            let failed = h.launcher.verify_stages(|| Err(std::io::Error::other("locked")), install).await;
            assert!(matches!(failed, FileVerification::CacheFailed(e) if e.to_string() == "locked"));
            assert_eq!(h.steam.server_updates(), 0);
            assert!(h.steam.mod_updates().is_empty());
            assert!(h.launcher.verify_stages(|| Ok(()), install).await.succeeded());
            assert_eq!(h.steam.server_updates(), 1);
        })
        .await;
    }

    #[tokio::test]
    async fn verification_fails_when_a_mod_fails() {
        local(async {
            let h = Harness::new(1, auto_update_status::NEVER);
            h.save(0, "Main", |_| {});
            h.mod_list("Mods", &[42]);
            h.steam.set_mod_update_failures(&[42]);
            assert!(!h.launcher.verify_files().await);
            assert_eq!(h.steam.mod_updates(), [vec![42]]);
            let result =
                h.launcher.verify_stages(|| Ok(()), |count| h.launcher.deps.steam.update_server_instances(count)).await;
            let FileVerification::Finished(mods) = result else { panic!("expected mod results") };
            assert_eq!(mods.failed, [ModUpdateFailure { id: 42, reason: "CDN refused".into() }]);
        })
        .await;
    }

    #[tokio::test]
    async fn verification_stops_after_an_incomplete_server_download() {
        local(async {
            let h = Harness::new(1, auto_update_status::NEVER);
            h.save(0, "Main", |_| {});
            h.mod_list("Mods", &[42]);
            let result = h.launcher.verify_stages(|| Ok(()), async |_| Ok::<_, String>(false)).await;
            assert!(matches!(result, FileVerification::ServerFailed(None)));
            let result = h.launcher.verify_stages(|| Ok(()), async |_| Err("copy failed")).await;
            assert!(matches!(result, FileVerification::ServerFailed(Some("copy failed"))));
            assert!(h.steam.mod_updates().is_empty());
        })
        .await;
    }
}
