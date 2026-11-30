//! The bridge from the Discord bot into the launcher (port of `TrebuchetLib/DiscordBot/LauncherBotActions.cs`): the
//! bot's fixed list of actions as calls on the [`LauncherHandle`]. Actions that take minutes (countdowns, starts,
//! updates) are started and go on in the background: the answer waits only a moment for them and their later failure
//! is logged. Nothing here fails: a failure is a result.

use crate::handle::LauncherHandle;
use crate::launcher::LauncherError;
use crate::settings::SettingsStore;
use crate::snapshot::{LauncherEvent, ServerStatus};
use crate::state::ProcessState;
use async_trait::async_trait;
use chrono::Utc;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use trebuchet_core::GameEdition;
use trebuchet_data::files::{AppFiles, AppPaths};
use trebuchet_discord::actions::{
    BotActionOutcome, BotActionResult, BotActions, BotModUpdates, BotModVersion, BotUpdateInfo, WorkshopChange,
};
use trebuchet_discord::launcher_bridge::{
    DISPATCH_TIMEOUT, LauncherProcessState, LauncherServerStatus, MAX_ACTION_DELAY, RESULT_WAIT, SharedStatusRead,
    display_name, start_refusal, to_bot_status, unavailable,
};
use trebuchet_discord::status_message::BotServerStatus;

/// How long an action may take to answer "nothing to do" (the launcher answers that at once).
const QUICK: Duration = Duration::from_millis(150);

/// The launcher as the bot sees it (`LauncherBotActions`).
pub struct LauncherBotActions {
    handle: LauncherHandle,
    settings: SettingsStore,
    edition: GameEdition,
    reads: Arc<SharedStatusRead>,
    status_changes: broadcast::Sender<()>,
    mod_versions: broadcast::Sender<Arc<Vec<BotModVersion>>>,
}

impl LauncherBotActions {
    /// The bridge on a running launcher; it follows the launcher's events on `runtime` until the launcher ends.
    pub fn new(
        handle: LauncherHandle,
        settings: SettingsStore,
        edition: GameEdition,
        runtime: &tokio::runtime::Handle,
    ) -> Arc<Self> {
        let bridge = Arc::new(Self {
            handle: handle.clone(),
            settings,
            edition,
            reads: Arc::new(SharedStatusRead::default()),
            status_changes: broadcast::channel(64).0,
            mod_versions: broadcast::channel(16).0,
        });
        let (reads, changes, versions) =
            (bridge.reads.clone(), bridge.status_changes.clone(), bridge.mod_versions.clone());
        let mut events = handle.subscribe_events();
        runtime.spawn(async move {
            loop {
                match events.recv().await {
                    Ok(LauncherEvent::ServerStatusChanged | LauncherEvent::StateChanged) => {
                        // Whatever was read before is old now.
                        reads.invalidate();
                        let _ = changes.send(());
                    }
                    Ok(LauncherEvent::ModVersionsChecked(mods)) => {
                        let list = mods
                            .iter()
                            .map(|m| BotModVersion {
                                id: m.published_file_id,
                                title: m.title.clone(),
                                time_updated: m.time_updated,
                                content_id: m.content_id,
                                preview_url: m.preview_url.clone(),
                                needs_update: m.status.status == trebuchet_steam::UgcStatus::Updatable
                                    && m.has_workshop_file,
                            })
                            .collect();
                        let _ = versions.send(Arc::new(list));
                    }
                    Ok(_) => {}
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        reads.invalidate();
                        let _ = changes.send(());
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        bridge
    }

    fn files(&self) -> AppFiles {
        AppFiles::new(&AppPaths::from_config(&self.settings.get(), self.edition))
    }

    /// The save chosen for the instance is there (`HasSave`).
    fn has_save(&self, instance: i32) -> bool {
        let config = self.settings.get();
        self.files().server.try_resolve(config.instance_profile(instance as usize)).is_some()
    }

    /// A mod list that was never chosen counts (the first one starts, as on the dashboard); a chosen one has to be
    /// there still (`HasModList`).
    fn has_mod_list(&self, instance: i32) -> bool {
        let config = self.settings.get();
        let files = self.files();
        files
            .resolve_mod_list(config.instance_modlist(instance as usize))
            .ok()
            .is_some_and(|reference| files.mod_list_entries(&reference).is_some())
    }

    async fn all_statuses(&self) -> Option<Vec<LauncherServerStatus>> {
        match tokio::time::timeout(DISPATCH_TIMEOUT, self.handle.server_statuses()).await {
            Ok(Ok(statuses)) => Some(statuses.iter().map(bridge_status).collect()),
            Ok(Err(e)) => {
                tracing::error!("Discord bot: could not read the server states: {e}");
                None
            }
            Err(_) => None,
        }
    }

    /// `ActAsync`: checks the instance, reads the states of all instances and runs `act` with them; the states read
    /// afterwards see the action.
    async fn act<F, Fut>(
        &self,
        action: &'static str,
        instance: Option<i32>,
        parameters: String,
        token: &CancellationToken,
        act: F,
    ) -> BotActionResult
    where
        F: FnOnce(LauncherServerStatus, Vec<LauncherServerStatus>) -> Fut,
        Fut: Future<Output = BotActionResult>,
    {
        let shown = instance.unwrap_or(-1);
        if let Some(i) = instance
            && (i < 0 || i >= self.instance_count())
        {
            return report(action, shown, &parameters, fail("invalid instance"), "");
        }
        self.reads.invalidate();
        let mut server_name = String::new();
        let work = async {
            let Some(all) = self.all_statuses().await else { return fail("the launcher did not answer") };
            let status = match instance {
                Some(i) => match all.iter().find(|x| x.instance == i) {
                    Some(status) => status.clone(),
                    None => return fail("invalid instance"),
                },
                None => LauncherServerStatus { instance: -1, ..Default::default() },
            };
            if instance.is_some() {
                server_name = display_name(&status);
            }
            act(status, all).await
        };
        let result = tokio::select! {
            result = work => result,
            () = token.cancelled() => fail("cancelled"),
        };
        self.reads.invalidate();
        report(action, shown, &parameters, result, &server_name)
    }
}

#[async_trait]
impl BotActions for LauncherBotActions {
    fn instance_count(&self) -> i32 {
        self.settings.read(|c| c.server_instance_count.max(0))
    }

    async fn statuses(&self, token: &CancellationToken) -> Vec<BotServerStatus> {
        if token.is_cancelled() {
            return Vec::new();
        }
        let read = self.reads.get(self.instance_count(), || async {
            let now = Utc::now();
            self.all_statuses()
                .await
                .unwrap_or_default()
                .iter()
                .filter(|x| !x.save_name.trim().is_empty())
                .map(|x| to_bot_status(x, now))
                .collect()
        });
        tokio::select! {
            statuses = read => statuses,
            () = token.cancelled() => Vec::new(),
        }
    }

    fn subscribe_status_changes(&self) -> broadcast::Receiver<()> {
        self.status_changes.subscribe()
    }

    async fn postpone(&self, instance: i32, minutes: i32, reason: &str, token: &CancellationToken) -> BotActionResult {
        let text = trebuchet_discord::input_rules::sanitize_launcher_reason(Some(reason));
        let parameters = format!("{minutes} min, reason: {text}");
        let pause = Duration::from_secs(u64::try_from(minutes.max(0)).unwrap_or(0) * 60);
        if minutes < 1 || pause > MAX_ACTION_DELAY {
            return report("postpone", instance, &parameters, fail("invalid minutes"), "");
        }
        let handle = self.handle.clone();
        self.act("postpone", Some(instance), parameters, token, |status, _| async move {
            if let Some(refused) = unavailable(&status) {
                return refused;
            }
            // A pending stop is planned anew: it ends at the old end plus the minutes, never sooner.
            if status.countdown_running && !status.countdown_restarts {
                let remaining =
                    status.countdown_ends.and_then(|end| (end - Utc::now()).to_std().ok()).unwrap_or_default();
                let h = handle.clone();
                let step = start(async move { h.postpone_stop(instance, remaining + pause).await }, QUICK).await;
                if matches!(step, Step::Finished(Ok(false))) {
                    return BotActionResult::new(BotActionOutcome::NothingPending);
                }
                return finish(step, "postpone stop", instance, Duration::ZERO).await;
            }
            // A restart or update countdown is postponed (the players are told).
            if status.countdown_running && status.countdown_restarts {
                let h = handle.clone();
                let step = start(async move { h.postpone_restart(instance, pause, false).await }, QUICK).await;
                if !matches!(step, Step::Finished(Ok(false))) {
                    return finish(step, "postpone", instance, RESULT_WAIT).await;
                }
            }
            // Already postponed: the pause is put off by the minutes.
            if status.paused_until.is_some_and(|until| until > Utc::now()) {
                let h = handle.clone();
                let step =
                    start(async move { h.extend_automatic_restarts_pause(instance, pause, false).await }, QUICK).await;
                if !matches!(step, Step::Finished(Ok(false))) {
                    return finish(step, "postpone", instance, RESULT_WAIT).await;
                }
            }
            // Anything else automatic waits for the end of the pause.
            let h = handle.clone();
            let step =
                start(async move { h.pause_automatic_restarts(instance, pause, false).await }, RESULT_WAIT).await;
            finish(step, "postpone", instance, Duration::ZERO).await
        })
        .await
    }

    async fn resume(&self, instance: i32, token: &CancellationToken) -> BotActionResult {
        let handle = self.handle.clone();
        self.act("resume", Some(instance), String::new(), token, |_, _| async move {
            match handle.automatic_restarts_pause(instance).await {
                Ok(None) => BotActionResult::new(BotActionOutcome::NothingPending),
                Ok(Some(_)) => match handle.resume_automatic_restarts(instance).await {
                    Ok(()) => BotActionResult::new(BotActionOutcome::Done),
                    Err(e) => failure("resume", instance, &e),
                },
                Err(e) => failure("resume", instance, &e),
            }
        })
        .await
    }

    async fn cancel(&self, instance: i32, token: &CancellationToken) -> BotActionResult {
        let handle = self.handle.clone();
        self.act("cancel", Some(instance), String::new(), token, |status, _| async move {
            if let Some(refused) = unavailable(&status) {
                return refused;
            }
            if !status.countdown_running {
                return BotActionResult::new(BotActionOutcome::NothingPending);
            }
            let step = start(async move { handle.cancel_countdown(instance, false).await }, RESULT_WAIT).await;
            match step {
                Step::Finished(Ok(None)) => BotActionResult::new(BotActionOutcome::NothingPending),
                // A restart of the schedule or of an update holds the automatic restarts for a while: say so.
                Step::Finished(Ok(Some(hold))) if hold > Duration::ZERO => BotActionResult::with_detail(
                    BotActionOutcome::Done,
                    format!("hold={}", (hold.as_secs_f64() / 60.0).round() as i64),
                ),
                other => finish(other, "cancel", instance, Duration::ZERO).await,
            }
        })
        .await
    }

    async fn restart(
        &self,
        instance: i32,
        delay: Duration,
        reason: &str,
        token: &CancellationToken,
    ) -> BotActionResult {
        let text = trebuchet_discord::input_rules::sanitize_launcher_reason(Some(reason));
        let parameters = format!("in {} min, reason: {text}", delay.as_secs().div_ceil(60));
        if delay > MAX_ACTION_DELAY {
            return report("restart", instance, &parameters, fail("invalid delay"), "");
        }
        let handle = self.handle.clone();
        self.act("restart", Some(instance), parameters, token, |status, _| async move {
            if let Some(refused) = unavailable(&status) {
                return refused;
            }
            let reason = (!text.is_empty()).then_some(text);
            let wait = if delay.is_zero() { RESULT_WAIT } else { Duration::ZERO };
            let step = start(async move { handle.restart_server_in(instance, delay, reason).await }, wait).await;
            finish(step, "restart", instance, Duration::ZERO).await
        })
        .await
    }

    async fn stop(&self, instance: i32, delay: Duration, reason: &str, token: &CancellationToken) -> BotActionResult {
        let text = trebuchet_discord::input_rules::sanitize_launcher_reason(Some(reason));
        let parameters = format!("in {} min, reason: {text}", delay.as_secs().div_ceil(60));
        if delay > MAX_ACTION_DELAY {
            return report("stop", instance, &parameters, fail("invalid delay"), "");
        }
        let handle = self.handle.clone();
        self.act("stop", Some(instance), parameters, token, |status, _| async move {
            if let Some(refused) = unavailable(&status) {
                return refused;
            }
            let reason = (!text.is_empty()).then_some(text);
            let wait = if delay.is_zero() { RESULT_WAIT } else { Duration::ZERO };
            let step = start(async move { handle.close_server_in(instance, delay, reason).await }, wait).await;
            finish(step, "stop", instance, Duration::ZERO).await
        })
        .await
    }

    async fn start(&self, instance: i32, token: &CancellationToken) -> BotActionResult {
        let handle = self.handle.clone();
        self.act("start", Some(instance), String::new(), token, |status, all| async move {
            if let Some(refused) = start_refusal(&status, &all) {
                return refused;
            }
            // The launcher would fall back to another save if the chosen one is gone: the bot only starts what was
            // chosen.
            if !self.has_save(instance) {
                return fail("no save selected");
            }
            if !self.has_mod_list(instance) {
                return fail("no mod list selected");
            }
            let step = start(async move { handle.catapult_server(instance).await }, RESULT_WAIT).await;
            finish(step, "start", instance, Duration::ZERO).await
        })
        .await
    }

    async fn update(&self, token: &CancellationToken) -> BotActionResult {
        let handle = self.handle.clone();
        let never = self.settings.read(|c| c.auto_update_status == trebuchet_data::config::auto_update_status::NEVER);
        self.act("update", None, String::new(), token, |_, _| async move {
            if never {
                return fail("updates are switched off in the settings");
            }
            match start(async move { handle.perform_updates_if_idle().await }, RESULT_WAIT).await {
                Step::Running(task) => {
                    observe(task, "update", -1);
                    BotActionResult::with_detail(BotActionOutcome::Done, "under way")
                }
                Step::Finished(Ok(None)) => {
                    BotActionResult::with_detail(BotActionOutcome::Busy, "a start, update or download runs")
                }
                Step::Finished(Ok(Some(true))) => BotActionResult::new(BotActionOutcome::Done),
                Step::Finished(Ok(Some(false))) => fail("update failed"),
                Step::Finished(Err(e)) => failure("update", -1, &e),
                Step::Lost => fail("the launcher could not do it"),
            }
        })
        .await
    }

    async fn check_updates(&self, token: &CancellationToken) -> BotActionResult {
        let handle = self.handle.clone();
        self.act("checkupdates", None, String::new(), token, |_, _| async move {
            // Unlike an update, the answer is the result: it waits for Steam (within the dispatch limit).
            match tokio::time::timeout(DISPATCH_TIMEOUT, handle.check_for_updates_now()).await {
                Err(_) => fail("the launcher did not answer"),
                Ok(Err(e)) => {
                    tracing::error!("Discord bot: the update check failed: {e}");
                    fail("the update check failed")
                }
                Ok(Ok(None)) => {
                    BotActionResult::with_detail(BotActionOutcome::Busy, "a start, update or download runs")
                }
                Ok(Ok(Some(check))) if !check.succeeded => fail("Steam did not answer"),
                Ok(Ok(Some(check))) => {
                    let server = if check.server_update { "True" } else { "False" };
                    BotActionResult {
                        outcome: BotActionOutcome::Done,
                        detail: format!("mods={} server={server}", check.outdated_mods),
                        updates: Some(BotUpdateInfo {
                            outdated_mods: i32::try_from(check.outdated_mods).unwrap_or(i32::MAX),
                            server_update: check.server_update,
                        }),
                        server_name: None,
                    }
                }
            }
        })
        .await
    }
}

#[async_trait]
impl BotModUpdates for LauncherBotActions {
    fn subscribe_mod_versions(&self) -> broadcast::Receiver<Arc<Vec<BotModVersion>>> {
        self.mod_versions.subscribe()
    }

    async fn change_of(&self, mod_id: u64, token: &CancellationToken) -> Option<WorkshopChange> {
        let change = tokio::select! {
            change = self.handle.mod_change(mod_id) => change.ok().flatten()?,
            () = token.cancelled() => return None,
        };
        Some(WorkshopChange { at: chrono::DateTime::<Utc>::from(change.at_utc), notes: change.notes })
    }
}

/// The launcher's status as the bot's rules read it.
fn bridge_status(status: &ServerStatus) -> LauncherServerStatus {
    LauncherServerStatus {
        instance: status.instance,
        save_name: status.save_name.clone(),
        server_name: status.server_name.clone(),
        installed: status.installed,
        state: status.state.map(|state| match state {
            ProcessState::New => LauncherProcessState::New,
            ProcessState::Failed => LauncherProcessState::Failed,
            ProcessState::Running => LauncherProcessState::Running,
            ProcessState::Online => LauncherProcessState::Online,
            ProcessState::Crashed => LauncherProcessState::Crashed,
            ProcessState::Stopping => LauncherProcessState::Stopping,
            ProcessState::Stopped => LauncherProcessState::Stopped,
        }),
        players: status.players,
        max_players: status.max_players,
        started: status.started_utc,
        starting: status.starting,
        shutting_down: status.shutting_down,
        crashed: status.crashed,
        sequence_running: status.sequence_running,
        countdown_running: status.countdown_running,
        countdown_restarts: status.countdown_restarts,
        countdown_automatic: status.countdown_automatic,
        countdown_cancelled: status.countdown_cancelled_utc,
        going_down_now: status.going_down_now,
        countdown_ends: status.countdown_ends_utc,
        restart_requested: status.restart_requested,
        process_restarts: status.process_restarts,
        restart_postponed: status.restart_postponed,
        in_update_round: status.in_update_round,
        update_pending: status.update_pending,
        next_scheduled_restart: status.next_scheduled_restart_utc,
        restart_warning_lead: status.restart_warning_lead,
        paused_until: status.paused_until_utc,
    }
}

/// A launcher call that is started and waited for a moment.
enum Step<T> {
    Finished(Result<T, LauncherError>),
    Running(tokio::task::JoinHandle<Result<T, LauncherError>>),
    /// The task ended without a result (it panicked).
    Lost,
}

/// Starts `call` and waits up to `wait` for it.
async fn start<T, F>(call: F, wait: Duration) -> Step<T>
where
    F: Future<Output = Result<T, LauncherError>> + Send + 'static,
    T: Send + 'static,
{
    let mut task = tokio::spawn(call);
    match tokio::time::timeout(wait, &mut task).await {
        Ok(Ok(result)) => Step::Finished(result),
        Ok(Err(_)) => Step::Lost,
        Err(_) => Step::Running(task),
    }
}

/// `FinishAsync`: Done when the call finished or still runs (it goes on, a failure is logged), Failed when it failed.
async fn finish<T: Send + 'static>(
    step: Step<T>,
    action: &'static str,
    instance: i32,
    wait: Duration,
) -> BotActionResult {
    let step = match step {
        Step::Running(mut task) if !wait.is_zero() => match tokio::time::timeout(wait, &mut task).await {
            Ok(Ok(result)) => Step::Finished(result),
            Ok(Err(_)) => Step::Lost,
            Err(_) => Step::Running(task),
        },
        other => other,
    };
    match step {
        Step::Finished(Ok(_)) => BotActionResult::new(BotActionOutcome::Done),
        Step::Finished(Err(e)) => failure(action, instance, &e),
        Step::Running(task) => {
            observe(task, action, instance);
            BotActionResult::with_detail(BotActionOutcome::Done, "under way")
        }
        Step::Lost => fail("the launcher could not do it"),
    }
}

/// Logs the failure of a call that went on in the background.
fn observe<T: Send + 'static>(
    task: tokio::task::JoinHandle<Result<T, LauncherError>>,
    action: &'static str,
    instance: i32,
) {
    tokio::spawn(async move {
        match task.await {
            Ok(Err(e)) => tracing::error!("Discord bot: {action} of instance {instance} failed: {e}"),
            Err(e) => tracing::error!("Discord bot: {action} of instance {instance} failed: {e}"),
            Ok(Ok(_)) => {}
        }
    });
}

fn failure(action: &str, instance: i32, error: &LauncherError) -> BotActionResult {
    tracing::error!("Discord bot: {action} of instance {instance} failed: {error}");
    fail("the launcher could not do it")
}

fn fail(detail: &str) -> BotActionResult {
    BotActionResult::failed(detail)
}

/// `Report`: logs what the bot did ("0 (Name of the server)") and names the server in the result.
fn report(
    action: &str,
    instance: i32,
    parameters: &str,
    result: BotActionResult,
    server_name: &str,
) -> BotActionResult {
    let server = match (instance, server_name) {
        (i, _) if i < 0 => "-".to_string(),
        (i, "") => i.to_string(),
        (i, name) => format!("{i} ({name})"),
    };
    if result.outcome == BotActionOutcome::Failed {
        tracing::warn!("Discord bot: {action} server {server} {parameters}: {} {}", result.outcome, result.detail);
    } else {
        tracing::info!("Discord bot: {action} server {server} {parameters}: {} {}", result.outcome, result.detail);
    }
    if server_name.is_empty() {
        result
    } else {
        BotActionResult { server_name: Some(server_name.to_string()), ..result }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_keep_every_field_the_rules_read() {
        let status = ServerStatus {
            instance: 1,
            save_name: "PvE".into(),
            server_name: "Exiled".into(),
            installed: true,
            state: Some(ProcessState::Online),
            players: 3,
            max_players: 40,
            countdown_running: true,
            countdown_restarts: true,
            ..Default::default()
        };
        let bridged = bridge_status(&status);
        assert_eq!(bridged.state, Some(LauncherProcessState::Online));
        assert_eq!((bridged.players, bridged.max_players), (3, 40));
        assert!(bridged.countdown_running && bridged.countdown_restarts);
        assert!(unavailable(&bridged).is_none(), "an online server can be postponed");
        let stopped = bridge_status(&ServerStatus { state: None, ..status });
        assert_eq!(unavailable(&stopped).map(|r| r.outcome), Some(BotActionOutcome::NotRunning));
    }

    #[test]
    fn reports_name_the_server() {
        let result = report("start", 0, "", BotActionResult::new(BotActionOutcome::Done), "Exiled");
        assert_eq!(result.server_name.as_deref(), Some("Exiled"));
        let result = report("update", -1, "", BotActionResult::new(BotActionOutcome::Done), "");
        assert_eq!(result.server_name, None);
    }

    #[tokio::test]
    async fn quick_answers_and_long_calls_are_told_apart() {
        let quick = start(async { Ok::<_, LauncherError>(false) }, QUICK).await;
        assert!(matches!(quick, Step::Finished(Ok(false))));
        let slow = start(
            async {
                tokio::time::sleep(Duration::from_secs(5)).await;
                Ok::<_, LauncherError>(())
            },
            Duration::from_millis(10),
        )
        .await;
        let result = finish(slow, "restart", 0, Duration::ZERO).await;
        assert_eq!((result.outcome, result.detail.as_str()), (BotActionOutcome::Done, "under way"));
    }
}
