//! The launcher thread and the [`LauncherHandle`], the only way into the launcher from other threads.
//!
//! [`spawn_launcher`] starts a thread with a tokio `current_thread` runtime and a `LocalSet`. Every call of the handle
//! is a message to that thread with a `oneshot` answer; the answer comes when the action is done, like the `Task` of
//! the C# method (a countdown answers when it ended). A caller that stops waiting (a timeout) does not stop the
//! action. The state is published as a [`LauncherSnapshot`] over `watch` and the events over `broadcast`.

use crate::clock::{SystemClock, delta, to_std};
use crate::launcher::{
    FoundServer, Launcher, LauncherDeps, LauncherError, LauncherOptions, StartedProcess, UpdateCheck,
};
use crate::settings::SettingsStore;
use crate::snapshot::{LauncherEvent, LauncherSnapshot, ServerStatus};
use crate::system::{NetWatchers, RestAdapter, SharedExternalIp, SteamAdapter, SystemOs, WebhookNotifier};
use crate::tick_loop::run_tick_loop;
use chrono::{DateTime, Utc};
use std::future::Future;
use std::io;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;
use trebuchet_data::ServerProfile;
use trebuchet_net::{RconResponse, RconTestResult, RestExecutor};
use trebuchet_os::process::ProcessInfo;
use trebuchet_steam::{Steam, WorkshopChange};

/// Capacity of the event channel: a slow listener loses the oldest events, never the launcher.
pub const EVENT_CAPACITY: usize = 1024;

/// An action sent to the launcher thread.
pub type Job = Box<dyn FnOnce(Rc<Launcher>) -> Pin<Box<dyn Future<Output = ()>>> + Send>;

impl LauncherDeps {
    /// The real dependencies: the system's processes and clock, the given Steam service (shared with the GUI),
    /// `trebuchet-net` for query, RCon, game logs, webhooks, REST and the external IP.
    pub fn system(settings: SettingsStore, options: LauncherOptions, steam: Arc<Steam>) -> Self {
        let app_version = options.app_version.clone();
        Self {
            settings,
            options,
            clock: Arc::new(SystemClock),
            os: Arc::new(SystemOs),
            steam: Arc::new(SteamAdapter(steam)),
            watchers: Arc::new(NetWatchers),
            notifier: Arc::new(WebhookNotifier::default()),
            rest: Arc::new(RestAdapter { executor: RestExecutor::new(), app_version }),
            external_ip: Arc::new(SharedExternalIp),
        }
    }
}

/// The launcher thread: its handle and the thread itself.
pub struct LauncherThread {
    pub handle: LauncherHandle,
    thread: std::thread::JoinHandle<()>,
}

impl LauncherThread {
    /// Asks the launcher to stop and waits for its thread.
    pub fn shutdown(self) {
        self.handle.shutdown();
        let _ = self.thread.join();
    }
}

/// Starts the launcher on its own thread. With `tick` the launcher ticks every 2 s (the GUI and the bot host; a
/// command of Boulder does not tick).
pub fn spawn_launcher(deps: LauncherDeps, tick: bool) -> io::Result<LauncherThread> {
    let (jobs, receiver) = mpsc::unbounded_channel::<Job>();
    let (snapshot_tx, snapshot) = watch::channel(Arc::new(LauncherSnapshot::default()));
    let (events, _) = broadcast::channel(EVENT_CAPACITY);
    let stop = CancellationToken::new();
    let handle = LauncherHandle { jobs, snapshot, events: events.clone(), stop: stop.clone() };
    let thread = std::thread::Builder::new().name("launcher".to_string()).spawn(move || {
        let runtime = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
            Ok(runtime) => runtime,
            Err(e) => {
                tracing::error!("The launcher could not start its runtime: {e}");
                return;
            }
        };
        let local = tokio::task::LocalSet::new();
        local.block_on(&runtime, run_launcher(deps, receiver, events, snapshot_tx, stop, tick));
    })?;
    Ok(LauncherThread { handle, thread })
}

/// The launcher on the current `LocalSet` until `stop` is cancelled or every handle is dropped.
pub async fn run_launcher(
    deps: LauncherDeps,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    events: broadcast::Sender<LauncherEvent>,
    snapshot: watch::Sender<Arc<LauncherSnapshot>>,
    stop: CancellationToken,
    tick: bool,
) {
    let (launcher, state_events) = Launcher::new(deps, events, snapshot);
    tokio::task::spawn_local(launcher.clone().run_state_events(state_events));
    if tick {
        tokio::task::spawn_local(run_tick_loop(launcher.clone(), stop.clone()));
    }
    launcher.publish();
    loop {
        tokio::select! {
            () = stop.cancelled() => break,
            job = jobs.recv() => match job {
                Some(job) => {
                    tokio::task::spawn_local(job(launcher.clone()));
                }
                None => break,
            },
        }
    }
    launcher.dispose();
    trebuchet_os::power::keep_awake(false);
}

/// A handle on a launcher made for tests or hosts that run it on their own `LocalSet` ([`run_launcher`]).
pub fn handle_channels() -> (LauncherHandle, LauncherChannels) {
    let (jobs, receiver) = mpsc::unbounded_channel::<Job>();
    let (snapshot_tx, snapshot) = watch::channel(Arc::new(LauncherSnapshot::default()));
    let (events, _) = broadcast::channel(EVENT_CAPACITY);
    let stop = CancellationToken::new();
    let handle = LauncherHandle { jobs, snapshot, events: events.clone(), stop: stop.clone() };
    (handle, LauncherChannels { jobs: receiver, events, snapshot: snapshot_tx, stop })
}

/// The other ends of a [`LauncherHandle`], for [`run_launcher`].
pub struct LauncherChannels {
    pub jobs: mpsc::UnboundedReceiver<Job>,
    pub events: broadcast::Sender<LauncherEvent>,
    pub snapshot: watch::Sender<Arc<LauncherSnapshot>>,
    pub stop: CancellationToken,
}

/// The way into the launcher: `Clone + Send + Sync`. Every method sends its action to the launcher thread and
/// answers when it is done; `Err(Stopped)` when the launcher is gone.
#[derive(Clone)]
pub struct LauncherHandle {
    jobs: mpsc::UnboundedSender<Job>,
    snapshot: watch::Receiver<Arc<LauncherSnapshot>>,
    events: broadcast::Sender<LauncherEvent>,
    stop: CancellationToken,
}

impl std::fmt::Debug for LauncherHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LauncherHandle").finish_non_exhaustive()
    }
}

impl LauncherHandle {
    /// Runs `action` on the launcher thread and returns its result.
    pub async fn call<T, F, Fut>(&self, action: F) -> Result<T, LauncherError>
    where
        T: Send + 'static,
        F: FnOnce(Rc<Launcher>) -> Fut + Send + 'static,
        Fut: Future<Output = T> + 'static,
    {
        let (answer, result) = oneshot::channel();
        let job: Job = Box::new(move |launcher| {
            Box::pin(async move {
                let _ = answer.send(action(launcher).await);
            })
        });
        self.jobs.send(job).map_err(|_| LauncherError::Stopped)?;
        result.await.map_err(|_| LauncherError::Stopped)
    }

    /// The last published state (the GUI reads it every frame).
    pub fn snapshot(&self) -> Arc<LauncherSnapshot> {
        self.snapshot.borrow().clone()
    }

    /// The published states, to wait for changes.
    pub fn subscribe_snapshot(&self) -> watch::Receiver<Arc<LauncherSnapshot>> {
        self.snapshot.clone()
    }

    /// The events of the launcher from now on.
    pub fn subscribe_events(&self) -> broadcast::Receiver<LauncherEvent> {
        self.events.subscribe()
    }

    /// Stops the launcher thread (the watchers are disposed; servers keep running).
    pub fn shutdown(&self) {
        self.stop.cancel();
    }

    // Starting.

    /// `CatapultServer(instance)`: the starting sequence or the start, with the pre-launch update.
    pub async fn catapult_server(&self, instance: i32) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.catapult_server(instance).await }).await?
    }

    /// `CatapultServerProcess(instance)`: only starts the process, nothing watches it (Boulder).
    pub async fn catapult_server_process(&self, instance: i32) -> Result<StartedProcess, LauncherError> {
        self.call(move |l| async move { l.catapult_server_process_of(instance).await }).await?
    }

    /// `CatapultClient`: the game with the selected save and mod list; `auto_connect` is a connection reference.
    pub async fn catapult_client(&self, battle_eye: bool, auto_connect: Option<String>) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.catapult_client(battle_eye, auto_connect).await }).await?
    }

    /// Like [`Self::catapult_client`], with the mod list `mod_list` (its reference) whatever is selected by now.
    pub async fn catapult_client_with_list(&self, battle_eye: bool, mod_list: String) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.catapult_client_with(battle_eye, None, Some(mod_list)).await }).await?
    }

    /// The server of the instance runs now. A start that did nothing or whose sequence was aborted is no error.
    pub async fn is_server_running(&self, instance: i32) -> Result<bool, LauncherError> {
        self.call(move |l| async move { l.process(instance).is_some() }).await
    }

    /// `CatapultClientProcess`: only starts the game, nothing watches it (Boulder).
    pub async fn catapult_client_process(
        &self,
        battle_eye: bool,
        auto_connect: Option<String>,
    ) -> Result<StartedProcess, LauncherError> {
        self.call(move |l| async move { l.catapult_client_process(battle_eye, auto_connect).await }).await?
    }

    /// `AttachRunningServers`.
    pub async fn attach_running_servers(&self) -> Result<(), LauncherError> {
        self.call(|l| async move { l.find_existing_servers().await }).await
    }

    /// One tick now (hosts without the tick loop).
    pub async fn tick(&self) -> Result<(), LauncherError> {
        self.call(|l| async move { l.tick().await }).await
    }

    // Stopping and restarting.

    /// `CloseServer`: stops now (with the stopping sequence of the save). `reason` `None`: the manual reason.
    pub async fn close_server(&self, instance: i32, reason: Option<String>) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.close_server(instance, reason).await }).await
    }

    /// `CloseServerIn`: stops after a countdown of `delay` with warnings; answers when the server is stopping.
    pub async fn close_server_in(
        &self,
        instance: i32,
        delay: Duration,
        reason: Option<String>,
    ) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.close_server_in(instance, delta(delay), reason).await }).await
    }

    /// `RestartServerManualAsync`: a restart with the stopping sequence or the warnings of the save.
    pub async fn restart_server(&self, instance: i32, reason: Option<String>) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.restart_server_manual(instance, reason).await }).await
    }

    /// `RestartServerIn`: restarts after a countdown of `delay` (zero: now).
    pub async fn restart_server_in(
        &self,
        instance: i32,
        delay: Duration,
        reason: Option<String>,
    ) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.restart_server_in(instance, delta(delay), reason, true).await }).await
    }

    /// `KillServer`.
    pub async fn kill_server(&self, instance: i32) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.kill_server(instance).await }).await
    }

    /// `KillClient`.
    pub async fn kill_client(&self) -> Result<(), LauncherError> {
        self.call(|l| async move { l.kill_client().await }).await
    }

    // Pauses and countdowns.

    /// `PauseAutomaticRestarts`.
    pub async fn pause_automatic_restarts(
        &self,
        instance: i32,
        pause: Duration,
        wait_for_notice: bool,
    ) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.pause_automatic_restarts(instance, delta(pause), wait_for_notice).await })
            .await
    }

    /// `PostponeRestart`: false at once when no restart countdown runs.
    pub async fn postpone_restart(
        &self,
        instance: i32,
        shift: Duration,
        wait_for_notice: bool,
    ) -> Result<bool, LauncherError> {
        self.call(move |l| async move { l.postpone_restart(instance, delta(shift), wait_for_notice).await }).await
    }

    /// `PostponeStop`: false at once when no stop countdown runs, otherwise answers when the new countdown ended.
    pub async fn postpone_stop(&self, instance: i32, delay: Duration) -> Result<bool, LauncherError> {
        self.call(move |l| async move { l.postpone_stop(instance, delta(delay)).await }).await
    }

    /// `ExtendAutomaticRestartsPause`: false when not paused.
    pub async fn extend_automatic_restarts_pause(
        &self,
        instance: i32,
        shift: Duration,
        wait_for_notice: bool,
    ) -> Result<bool, LauncherError> {
        self.call(
            move |l| async move { l.extend_automatic_restarts_pause(instance, delta(shift), wait_for_notice).await },
        )
        .await
    }

    /// `CancelCountdown`: `None` when no countdown runs, else the hold of the automatic restarts (zero or 30 min).
    pub async fn cancel_countdown(
        &self,
        instance: i32,
        wait_for_notice: bool,
    ) -> Result<Option<Duration>, LauncherError> {
        self.call(move |l| async move { l.cancel_countdown(instance, wait_for_notice).await.map(to_std) }).await
    }

    /// `ResumeAutomaticRestarts`.
    pub async fn resume_automatic_restarts(&self, instance: i32) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.resume_automatic_restarts(instance) }).await
    }

    // Updates.

    /// `UpdateMods(ids)`, or `UpdateMods()` (every mod of the selected lists) for `None`.
    pub async fn update_mods(&self, ids: Option<Vec<u64>>) -> Result<bool, LauncherError> {
        self.update_mods_report(ids).await.map(|report| report.ran())
    }

    /// [`LauncherHandle::update_mods`] with what it did (installed, left for later, failed with the reason).
    pub async fn update_mods_report(&self, ids: Option<Vec<u64>>) -> Result<crate::ModUpdateReport, LauncherError> {
        self.call(move |l| async move {
            match ids {
                Some(ids) => l.update_mods_report(ids).await,
                None => l.update_all_mods_report().await,
            }
        })
        .await
    }

    /// `UpdateServers`.
    pub async fn update_servers(&self) -> Result<bool, LauncherError> {
        self.call(|l| async move { l.update_servers().await }).await
    }

    /// `VerifyFiles`.
    pub async fn verify_files(&self) -> Result<bool, LauncherError> {
        self.call(|l| async move { l.verify_files().await }).await
    }

    /// `CheckModUpdates`.
    pub async fn check_mod_updates(&self) -> Result<bool, LauncherError> {
        self.call(|l| async move { l.check_mod_updates().await }).await
    }

    /// `CheckForUpdatesNow`: `None` while busy.
    pub async fn check_for_updates_now(&self) -> Result<Option<UpdateCheck>, LauncherError> {
        self.call(|l| async move { l.check_for_updates_now().await }).await
    }

    /// `PerformUpdatesIfIdle`: `None` while busy.
    pub async fn perform_updates_if_idle(&self) -> Result<Option<bool>, LauncherError> {
        self.call(|l| async move { l.perform_updates_if_idle().await }).await
    }

    /// `GetModChange`.
    pub async fn mod_change(&self, mod_id: u64) -> Result<Option<WorkshopChange>, LauncherError> {
        self.call(move |l| async move { l.mod_change(mod_id).await }).await
    }

    // Messages and RCon.

    /// `BroadcastMessage` (the "Send" box): RCon with `rcon_method` (default: the method of the save) and Discord.
    pub async fn broadcast(
        &self,
        instance: i32,
        message: String,
        rcon_method: Option<String>,
    ) -> Result<bool, LauncherError> {
        self.call(move |l| async move {
            l.broadcast_message(instance, &message, rcon_method.as_deref(), "", true, true).await
        })
        .await
    }

    /// A raw RCon command to a running server (the console).
    pub async fn rcon(&self, instance: i32, command: String) -> Result<RconResponse, LauncherError> {
        let queued = tokio::time::Instant::now();
        self.call(move |l| async move { l.rcon_command_since(instance, &command, queued).await }).await?
    }

    /// `SendRConTestMessage`: the test button of a save.
    pub async fn send_rcon_test_message(
        &self,
        profile: String,
        message: String,
    ) -> Result<Vec<RconTestResult>, LauncherError> {
        self.call(move |l| async move { l.send_rcon_test_message(&profile, &message).await }).await
    }

    /// `Utils.BuildConnectionInfo`: the text to share with players for an instance, or for `save` when no instance
    /// uses it (the settings of a save).
    pub async fn connection_info(&self, instance: i32, save: Option<ServerProfile>) -> Result<String, LauncherError> {
        self.call(move |l| async move { l.connection_info(instance, save.as_ref()).await }).await
    }

    /// `CreateMacroContext` and `ServerMacros.Expand` for a text of an instance (e.g. the connection info).
    pub async fn expand_macros(&self, instance: i32, text: String, reason: String) -> Result<String, LauncherError> {
        self.call(move |l| async move { l.expand_macros(instance, &reason, &text, &[]) }).await
    }

    // State.

    /// `GetServerStatuses`, read now.
    pub async fn server_statuses(&self) -> Result<Vec<ServerStatus>, LauncherError> {
        self.call(|l| async move { l.server_statuses() }).await
    }

    /// `GetAutomaticRestartsPause`: when the automatic restarts of the instance resume, `None` when not paused.
    pub async fn automatic_restarts_pause(&self, instance: i32) -> Result<Option<DateTime<Utc>>, LauncherError> {
        self.call(move |l| async move { l.automatic_restarts_pause(instance) }).await
    }

    /// `IsCountdownRunning`.
    pub async fn is_countdown_running(&self, instance: i32) -> Result<bool, LauncherError> {
        self.call(move |l| async move { l.is_countdown_running(instance) }).await
    }

    /// `GetActiveServers`.
    pub async fn active_servers(&self) -> Result<Vec<i32>, LauncherError> {
        self.call(|l| async move { l.active_servers() }).await
    }

    /// `FindServerProcesses` (Boulder `kill`).
    pub async fn find_server_processes(&self) -> Result<Vec<FoundServer>, LauncherError> {
        self.call(|l| async move { l.find_server_processes() }).await
    }

    /// `FindClientProcess` (Boulder `kill`).
    pub async fn find_client_process(&self) -> Result<Option<ProcessInfo>, LauncherError> {
        self.call(|l| async move { l.find_client_process() }).await
    }

    /// `KeepSystemAwake` of the GUI: the system does not sleep while a server runs.
    pub async fn set_keep_system_awake(&self, keep_awake: bool) -> Result<(), LauncherError> {
        self.call(move |l| async move { l.keep_awake.set(keep_awake) }).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::fake_deps;
    use trebuchet_data::ServerProfile;
    use trebuchet_data::config::auto_update_status;

    #[test]
    fn the_handle_reaches_the_launcher_thread() {
        let dir = tempfile::tempdir().unwrap();
        let (deps, settings, fakes) = fake_deps(dir.path(), 1, auto_update_status::NEVER);
        let thread = spawn_launcher(deps, false).unwrap();
        let handle = thread.handle.clone();
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        runtime.block_on(async {
            let statuses = handle.server_statuses().await.unwrap();
            assert_eq!(statuses.len(), 1);
            assert!(statuses[0].state.is_none());
            // A save for instance 0, written like the GUI does, then started through the handle.
            let paths = trebuchet_data::AppPaths::new(
                trebuchet_core::GameEdition::Enhanced,
                "",
                "",
                dir.path().join("docs"),
                dir.path().join("data"),
            );
            let files = trebuchet_data::AppFiles::new(&paths);
            files.server.save("A", &ServerProfile::default()).unwrap();
            files.mods.save("M", &trebuchet_data::ModListProfile::default()).unwrap();
            let (save, mods) = (files.server.reference("A").uri(), files.mods.reference("M").uri());
            settings.update(|c| c.set_instance_parameters(0, &mods, &save));
            let mut snapshots = handle.subscribe_snapshot();
            let mut events = handle.subscribe_events();
            handle.catapult_server(0).await.unwrap();
            assert_eq!(handle.active_servers().await.unwrap(), [0]);
            let _ = tokio::time::timeout(Duration::from_secs(5), snapshots.changed()).await;
            let snapshot = handle.snapshot();
            assert!(snapshot.any_server_running && snapshot.servers[0].status.state.is_some());
            assert!(matches!(
                events.recv().await.unwrap(),
                LauncherEvent::ServerStatusChanged | LauncherEvent::StateChanged
            ));
            handle.kill_server(0).await.unwrap();
            assert_eq!(fakes.os.kills().len(), 1);
            assert_eq!(handle.cancel_countdown(0, true).await.unwrap(), None);
            assert!(!handle.postpone_restart(0, Duration::from_secs(60), true).await.unwrap());
            assert_eq!(handle.expand_macros(0, "{instance}:{reason}".into(), "r".into()).await.unwrap(), "0:r");
        });
        thread.shutdown();
        runtime.block_on(async {
            assert_eq!(handle.server_statuses().await, Err(LauncherError::Stopped));
        });
    }
}
