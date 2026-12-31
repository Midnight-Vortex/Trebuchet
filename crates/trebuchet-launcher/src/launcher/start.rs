//! Starting servers and the game client (`CatapultServer`, `CatapultServerProcess`, `StartServerProcess`,
//! `CatapultClient`, `CatapultClientProcess`), the search for the real process, junctions, INI files, mod list files,
//! and attaching to processes that already run (`FindExistingServers`, `FindExistingClient`).

use super::{Launcher, LauncherError};
use crate::clock::to_std;
use crate::platform::{LaunchSpec, LogSink, RconSink};
use crate::process::{ClientProcess, ServerParts, ServerProcess};
use crate::scripts::{SCRIPT_TIMEOUT, run_script};
use crate::sequence::{MainAction, RunAction};
use crate::snapshot::LauncherEvent;
use chrono::{DateTime, TimeDelta, Utc};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;
use tracing::{error, info, warn};
use trebuchet_core::constants::{
    FILE_CLIENT_BE_BIN, FILE_CRASH_REPORTER_BIN, FILE_GAME_LOG, FILE_SERVER_BIN, FOLDER_GAME_BINARIES,
    FOLDER_GAME_SAVE, FOLDER_GAME_SAVE_LOG,
};
use trebuchet_data::files::{is_profile_locked, parse_client_connection_ref};
use trebuchet_data::modlist::{mods_from_list, resolve_mod_paths};
use trebuchet_data::start_dates::{add_start_date, save_start_dates};
use trebuchet_data::{ClientProfile, ProfileRef, ServerProfile};
use trebuchet_ini::{
    ClientConnection as IniConnection, ClientIniPaths, ClientIniSettings, ServerInfos, ServerIniPaths,
    ServerIniSettings, VoiceChatMode, read_server_infos, write_client_ini, write_server_ini,
};
use trebuchet_os::links::{DEFAULT_MAX_HOPS, link_target, make_directory_link, resolve_reparse_point_chain};
use trebuchet_os::process::{
    ExecutableLocation, LaunchedProcess, ProcessInfo, REAL_PROCESS_TIMEOUT, RealProcess, RealProcessQuery,
};

/// Prefix of the mod list files given to the game (`ModListFilePrefix`).
pub const MOD_LIST_FILE_PREFIX: &str = "trebuchet-mods-";
/// Mod list files of earlier runs are swept after this age.
const MOD_LIST_FILE_MAX_AGE: TimeDelta = TimeDelta::days(30);
/// At startup, auto-starts wait this many ticks while more server processes run than were attached
/// (`InitialScanMaxRetries`).
pub(crate) const INITIAL_SCAN_MAX_RETRIES: u32 = 5;

/// The real process found after a start: its id and start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartedProcess {
    pub pid: u32,
    pub start: Option<SystemTime>,
}

/// A server process found by the scan (`ConanServerProcessInfos`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundServer {
    pub process: ProcessInfo,
    pub instance: i32,
    pub game_log: PathBuf,
}

/// `Path.Combine` with a Windows relative path (`ConanSandbox\Saved`).
pub(crate) fn join_windows(base: &Path, relative: &str) -> PathBuf {
    relative.split('\\').fold(base.to_path_buf(), |path, part| path.join(part))
}

fn system_time_utc(time: Option<SystemTime>) -> Option<DateTime<Utc>> {
    time.map(DateTime::<Utc>::from)
}

impl Launcher {
    /// `CatapultServer(instance)`: starts the save and mod list selected for the instance.
    pub async fn catapult_server(self: &Rc<Self>, instance: i32) -> Result<(), LauncherError> {
        let name = self.resolve_instance_profile(instance)?;
        let list = self.resolve_instance_mod_list(instance)?;
        Box::pin(self.catapult_server_with(name, list, instance)).await
    }

    /// The main action of a starting sequence: launches the server of the instance without running the sequence again.
    pub(crate) async fn catapult_server_from_sequence(self: &Rc<Self>, instance: i32) -> Result<(), LauncherError> {
        let name = self.resolve_instance_profile(instance)?;
        let list = self.resolve_instance_mod_list(instance)?;
        Box::pin(self.catapult_server_core(name, list, instance, true)).await
    }

    /// `CatapultServer(profile, modlist, instance)`: runs the starting sequence of the save when it has one (its main
    /// action starts the server), otherwise launches the server and watches it.
    pub async fn catapult_server_with(
        self: &Rc<Self>,
        name: String,
        list: ProfileRef,
        instance: i32,
    ) -> Result<(), LauncherError> {
        Box::pin(self.catapult_server_core(name, list, instance, false)).await
    }

    /// `from_sequence`: called by the main action of the starting sequence. Any other start runs the starting sequence
    /// of the save, and does nothing while a sequence of the instance runs (a starting sequence launches the server
    /// itself; the C# version could not tell the two apart and launched a second time beside the sequence).
    async fn catapult_server_core(
        self: &Rc<Self>,
        name: String,
        list: ProfileRef,
        instance: i32,
        from_sequence: bool,
    ) -> Result<(), LauncherError> {
        if self.process(instance).is_some() {
            return Ok(());
        }
        // The backup after the last stop may still copy this save: start once it is done.
        let shutdown = self.state.borrow().shutdown_tasks.get(&instance).map(|task| task.done.clone());
        if let Some(mut done) = shutdown {
            let _ = done.wait_for(|done| *done).await;
        }
        if self.process(instance).is_some() {
            return Ok(());
        }
        let profile = self.load_server_profile(&name)?;
        if !from_sequence {
            if self.state.borrow().sequences.contains_key(&instance) {
                info!("Server {} is not started: a sequence of the instance runs", self.instance_label(instance));
                return Ok(());
            }
            if !profile.starting_sequence.actions.is_empty() {
                let actions = profile.starting_sequence.actions.iter().cloned().map(RunAction::Saved).collect();
                Box::pin(self.run_sequence(instance, actions, MainAction::Start, false, false, false)).await;
                return Ok(());
            }
        }
        // Two starts of one instance (button and automatic start) must not launch two servers on the same save.
        if !self.state.borrow_mut().launching.insert(instance) {
            return Ok(());
        }
        self.server_status_changed();
        let result = self.launch_and_watch(&name, &list, instance, &profile).await;
        {
            let mut state = self.state.borrow_mut();
            state.launching.remove(&instance);
            state.starting_processes.remove(&instance);
        }
        self.server_status_changed();
        result
    }

    async fn launch_and_watch(
        self: &Rc<Self>,
        name: &str,
        list: &ProfileRef,
        instance: i32,
        profile: &ServerProfile,
    ) -> Result<(), LauncherError> {
        let started = self.catapult_server_process(name, list, instance).await?;
        let infos = ServerInfos {
            instance,
            port: profile.game_client_port,
            query_port: profile.source_query_port,
            rcon_password: profile.rcon_password.clone(),
            rcon_port: profile.rcon_port,
            title: profile.server_name.clone(),
        };
        let log = self.files().files.server.game_log(name).unwrap_or_default();
        // From the start of the process, not from the end of its search: a `RequiresRestart.txt` written meanwhile
        // is not stale.
        let start = system_time_utc(started.start).unwrap_or_else(|| self.now());
        let server = self.build_server_watcher(started.pid, start, infos, &log, true, profile.enable_rcon);
        if self.state.borrow().servers.contains_key(&instance) {
            // Attached meanwhile by the process scan: this second watcher would leak.
            server.dispose();
            return Ok(());
        }
        {
            let mut state = self.state.borrow_mut();
            state.servers.insert(instance, server);
            state.crashed_instances.remove(&instance);
        }
        self.state_changed();
        Ok(())
    }

    /// `ConanProcessBuilder.BuildServer`: query, game log reader and RCon of a server. Invalid ports are tolerated
    /// (no query or RCon then).
    pub(crate) fn build_server_watcher(
        self: &Rc<Self>,
        pid: u32,
        start_utc: DateTime<Utc>,
        infos: ServerInfos,
        log: &Path,
        log_from_beginning: bool,
        use_rcon: bool,
    ) -> Rc<ServerProcess> {
        let events = self.events.clone();
        let log_sink: LogSink = Arc::new(move |line| {
            let _ = events.send(LauncherEvent::ServerLog(Arc::new(line)));
        });
        let events = self.events.clone();
        let rcon_sink: RconSink = Arc::new(move |entry| {
            let _ = events.send(LauncherEvent::Rcon(Arc::new(entry)));
        });
        let watchers = &self.deps.watchers;
        let rcon = if use_rcon {
            watchers.rcon(infos.instance, infos.rcon_port, &infos.rcon_password, rcon_sink)
        } else {
            None
        };
        let query = watchers.query(infos.query_port);
        let log_reader = Some(watchers.log_reader(infos.instance, log, log_from_beginning, log_sink));
        let parts = ServerParts { pid, start_utc, infos, query, rcon, log_reader };
        Rc::new(ServerProcess::new(parts, self.deps.os.clone(), self.deps.clock.clone(), self.state_events.clone()))
    }

    /// `CatapultServerInBackground`: starts a server from the tick without waiting for it.
    pub(crate) fn catapult_server_in_background(self: &Rc<Self>, instance: i32) {
        if !self.state.borrow_mut().background_starts.insert(instance) {
            return;
        }
        self.server_status_changed();
        let launcher = self.clone();
        tokio::task::spawn_local(async move { launcher.run_background_start(instance).await });
    }

    async fn run_background_start(self: Rc<Self>, instance: i32) {
        let attempt = self.now();
        if let Err(e) = self.catapult_server(instance).await {
            error!("Failed to start server {}: {e}", self.instance_label(instance));
        }
        self.state.borrow_mut().background_starts.remove(&instance);
        self.server_status_changed();
        self.retry_failed_start(instance, attempt).await;
    }

    fn stopped_by_user_since(&self, instance: i32, attempt: DateTime<Utc>) -> bool {
        self.state.borrow().manual_stops_utc.get(&instance).is_some_and(|&stopped| stopped >= attempt)
    }

    /// Runs, is launched, or a sequence of the instance runs (a starting sequence launches it itself).
    fn running_or_launching(&self, instance: i32) -> bool {
        let state = self.state.borrow();
        state.servers.contains_key(&instance)
            || state.launching.contains(&instance)
            || state.sequences.contains_key(&instance)
    }

    /// `RetryFailedStart`: an automatic start that failed is tried again after a minute, like a crashed server
    /// (at most 3 times per 15 minutes, then Discord is told). A stop or kill by the user ends the retries.
    async fn retry_failed_start(self: &Rc<Self>, instance: i32, attempt: DateTime<Utc>) {
        if self.running_or_launching(instance) || self.stopped_by_user_since(instance, attempt) {
            return;
        }
        let profile = self.instance_profile(instance);
        if !self.allow_crash_restart(instance) {
            if let Some(profile) = profile {
                self.notify_crash_loop(instance, &profile).await;
            }
            return;
        }
        warn!(
            "Server {} did not start, next try in {} s",
            self.instance_label(instance),
            super::START_RETRY_DELAY.num_seconds()
        );
        tokio::time::sleep(to_std(super::START_RETRY_DELAY)).await;
        if self.running_or_launching(instance) || self.stopped_by_user_since(instance, attempt) {
            return;
        }
        self.catapult_server_in_background(instance);
    }

    /// `CatapultServerProcess(instance)`: starts the server process of the instance without watching it (Boulder).
    pub async fn catapult_server_process_of(self: &Rc<Self>, instance: i32) -> Result<StartedProcess, LauncherError> {
        let name = self.resolve_instance_profile(instance)?;
        let list = self.resolve_instance_mod_list(instance)?;
        self.catapult_server_process(&name, &list, instance).await
    }

    /// `CatapultServerProcess(profile, modlist, instance)`: checks, the pre-launch update (one at a time), then the
    /// start of the process.
    pub async fn catapult_server_process(
        self: &Rc<Self>,
        name: &str,
        list: &ProfileRef,
        instance: i32,
    ) -> Result<StartedProcess, LauncherError> {
        info!("Launching server {name} (instance {instance}, mod list {})", list.uri());
        let asked = self.now();
        self.state.borrow_mut().prepare_started.insert(instance, asked);
        let files = self.files();
        if !files.files.server.exists(name) {
            return Err(LauncherError::ProfileNotFound(name.to_string()));
        }
        let profile = self.load_server_profile(name)?;
        let Some(entries) = files.files.mod_list_entries(list) else {
            return Err(LauncherError::ModListNotFound(list.name.clone()));
        };
        if self.is_server_profile_locked(name) {
            return Err(LauncherError::ProfileLocked(name.to_string()));
        }
        {
            let gate = self.prelaunch_gate.clone();
            let waiting = gate.available_permits() == 0;
            let _permit = gate.acquire().await.map_err(|_| LauncherError::Stopped)?;
            if !self.perform_catapult_updates(waiting).await {
                return Err(LauncherError::PrelaunchUpdateFailed);
            }
            self.state.borrow_mut().starting_processes.insert(instance);
        }
        let started = self.start_server_process(instance, name, &profile, &entries).await;
        if started.is_err() {
            self.state.borrow_mut().starting_processes.remove(&instance);
        }
        started
    }

    /// `StartServerProcess`: junction, INI files, start script, mod list file, the process, the shipping process
    /// behind it, priority and affinity, and the start date.
    async fn start_server_process(
        self: &Rc<Self>,
        instance: i32,
        name: &str,
        profile: &ServerProfile,
        entries: &[String],
    ) -> Result<StartedProcess, LauncherError> {
        let files = self.files();
        let profile_folder = files.files.server.directory(name);
        let instance_folder = self.instance_path(instance);
        self.setup_junction(&join_windows(&instance_folder, FOLDER_GAME_SAVE), &profile_folder)?;
        self.write_server_ini(profile, &instance_folder, &profile_folder)?;
        if profile.script_mode == ServerProfile::SCRIPT_MODE_BEFORE_START {
            self.run_profile_script(instance, profile, "Server startup").await;
        }
        let spec = self.create_server_launch(instance, profile, entries)?;
        info!(
            "Starting server process: exe={}, workDir={}, instance={instance}",
            spec.program.display(),
            spec.working_dir.display()
        );
        let launched = self.deps.os.spawn(&spec)?;
        info!("Server parent process started PID={} (server {})", launched.pid, self.instance_label(instance));
        let now = self.now();
        {
            let mut state = self.state.borrow_mut();
            if let Some(asked) = state.prepare_started.remove(&instance) {
                state.prepare_took.insert(instance, crate::start_analysis::between(asked, now));
            }
        }
        let index = usize::try_from(instance).unwrap_or(0);
        let query = RealProcessQuery {
            name: FILE_SERVER_BIN.to_string(),
            location: ExecutableLocation::Exact(files.paths.instance_internal_binary(index)),
            launched: launched.clone(),
            // Keep searching after the proxy exits: the shipping process may already run as a sibling.
            stop_when_launched_exits: false,
            timeout: REAL_PROCESS_TIMEOUT,
        };
        let started = self.real_process(&query, &launched).await.ok_or(LauncherError::ServerNotLaunched)?;
        info!("Attached server shipping process PID={} (instance {instance})", started.pid);
        self.configure_process(profile.process_priority, profile.cpu_thread_affinity, started.pid);
        self.add_start_date(instance);
        Ok(started)
    }

    async fn real_process(&self, query: &RealProcessQuery, launched: &LaunchedProcess) -> Option<StartedProcess> {
        match self.deps.os.find_real_process(query).await? {
            RealProcess::Launched => Some(StartedProcess { pid: launched.pid, start: launched.start }),
            RealProcess::Found(info) => Some(StartedProcess { pid: info.pid, start: info.start }),
        }
    }

    /// `CreateServerProcess`: the mod list file and the command line of `ConanSandboxServer.exe`.
    fn create_server_launch(
        &self,
        instance: i32,
        profile: &ServerProfile,
        entries: &[String],
    ) -> Result<LaunchSpec, LauncherError> {
        let files = self.files();
        let program = files.paths.instance_binary(usize::try_from(instance).unwrap_or(0));
        if self.edition().is_enhanced() {
            warn!(
                "Enhanced edition uses shared server AppID {}; verify the dedicated server build matches the Enhanced client",
                self.edition().server_app_id()
            );
        }
        let owner = format!("server{instance}");
        let mod_file = self.write_mod_list_file(&owner, entries)?;
        let arguments = profile.server_args(&mod_file.to_string_lossy());
        let working_dir = program.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(LaunchSpec { program, arguments, working_dir })
    }

    /// `RunProfileScript`: the script of the save; one that could not run is told on Discord (DSL 1.7.9).
    pub(crate) async fn run_profile_script(&self, instance: i32, profile: &ServerProfile, purpose: &str) {
        if profile.script_path.trim().is_empty() {
            return;
        }
        let arguments = self.expand_macros(instance, "", &profile.script_arguments, &[]);
        if run_script(&profile.script_path, &arguments, purpose, SCRIPT_TIMEOUT).await {
            return;
        }
        let message = format!("{purpose} script could not run: {}", profile.script_path);
        self.notify_discord_safe(instance, profile, &message, "", &[]).await;
    }

    /// `SetupJunction`: the `Saved` folder of the game or an instance points at a save.
    fn setup_junction(&self, junction: &Path, target: &Path) -> Result<(), LauncherError> {
        info!("Setup new junction {} > {}", junction.display(), target.display());
        if let Some(parent) = junction.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::create_dir_all(target)?;
        make_directory_link(junction, target)?;
        Ok(())
    }

    /// `YuuIniServerFiles.WriteIni`: the INI files of the instance, `Saved` files written in the save folder.
    fn write_server_ini(
        &self,
        profile: &ServerProfile,
        instance_folder: &Path,
        profile_folder: &Path,
    ) -> Result<(), LauncherError> {
        let settings = ServerIniSettings {
            edition: self.edition(),
            admin_password: profile.admin_password.clone(),
            disable_high_precision_move_tool: profile.disable_high_precision_move_tool,
            enable_battle_eye: profile.enable_battle_eye,
            enable_rcon: profile.enable_rcon,
            enable_vac: profile.enable_vac,
            game_client_port: profile.game_client_port,
            log_filters: profile.log_filters.clone(),
            maximum_tick_rate: profile.maximum_tick_rate,
            max_players: profile.max_players,
            mount_mods_in_place: profile.mount_mods_in_place,
            no_ai_spawn: profile.no_ai_spawn,
            rcon_max_karma: profile.rcon_max_karma,
            rcon_password: profile.rcon_password.clone(),
            rcon_port: profile.rcon_port,
            server_name: profile.server_name.clone(),
            server_password: profile.server_password.clone(),
            server_region: profile.server_region,
            source_query_port: profile.source_query_port,
            sudo_super_admins: profile.sudo_super_admins.clone(),
            thrall_max_relevant_distance: profile.thrall_max_relevant_distance,
            voice_chat_mode: VoiceChatMode::from(profile.voice_chat_mode),
        };
        let mut paths = ServerIniPaths::new(instance_folder, profile_folder);
        // Paths in the instance are written at their physical place (RedirectionGuard).
        if let Ok(resolved) =
            trebuchet_os::links::resolve_reparse_points_in_path(&paths.default_engine, DEFAULT_MAX_HOPS)
        {
            paths.default_engine = resolved;
        }
        write_server_ini(&settings, &paths).map_err(|e| LauncherError::Ini(e.to_string()))
    }

    /// `GetInfosFromIni`: name, ports and RCon of a running server from the INI files of its instance.
    fn server_infos_from_ini(&self, instance: i32) -> Result<ServerInfos, LauncherError> {
        let saved = join_windows(&self.instance_path(instance), FOLDER_GAME_SAVE);
        let physical = resolve_reparse_point_chain(&saved, DEFAULT_MAX_HOPS).unwrap_or(saved);
        read_server_infos(instance, &physical).map_err(|e| LauncherError::Ini(e.to_string()))
    }

    /// `CreateModListFile` and `ReplaceModListFile`: one file per instance (and the client), the previous one
    /// removed; files of earlier runs older than 30 days are swept at the first use.
    fn write_mod_list_file(&self, owner: &str, entries: &[String]) -> Result<PathBuf, LauncherError> {
        let temp = self.deps.options.temp_dir.clone();
        let sweep = !std::mem::replace(&mut self.state.borrow_mut().mod_list_files_swept, true);
        if sweep {
            sweep_old_mod_list_files(&temp, self.now());
        }
        let file = temp.join(format!("{MOD_LIST_FILE_PREFIX}{owner}-{}.txt", uuid::Uuid::new_v4().simple()));
        let paths =
            resolve_mod_paths(&self.files().paths.workshop_folder(), entries, true).map_err(LauncherError::Mods)?;
        let new_line = if cfg!(windows) { "\r\n" } else { "\n" };
        let mut text = String::new();
        for path in &paths {
            text.push_str(path);
            text.push_str(new_line);
        }
        std::fs::create_dir_all(&temp)?;
        std::fs::write(&file, text)?;
        let previous = self.state.borrow_mut().mod_list_files.insert(owner.to_string(), file.clone());
        if let Some(previous) = previous.filter(|p| *p != file) {
            // Still read by a process: the sweep removes it later.
            let _ = std::fs::remove_file(previous);
        }
        Ok(file)
    }

    /// `ConfigureProcess`: priority and affinity right after the start (nothing for "unchanged").
    fn configure_process(&self, priority: i32, affinity: i64, pid: u32) {
        if priority == ServerProfile::PROCESS_PRIORITY_UNCHANGED {
            return;
        }
        if let Err(e) = self.deps.os.apply_process_settings(pid, priority, affinity as u64) {
            warn!("Could not apply priority/affinity to process {pid}: {e}");
        }
    }

    /// `AddStartDate`: the start is recorded for the maximum restarts per day (last 50 kept).
    fn add_start_date(&self, instance: i32) {
        let now = self.now();
        let dates = {
            let mut state = self.state.borrow_mut();
            add_start_date(&mut state.start_dates, instance, now);
            state.start_dates.clone()
        };
        let path = self.files().paths.start_dates_path();
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = save_start_dates(&path, &dates) {
            warn!("Failed to save start dates: {e}");
        }
    }

    /// The `Saved` junction of an instance points at this save of a running server (`IsServerProfileLocked`).
    pub(crate) fn is_server_profile_locked(&self, name: &str) -> bool {
        let folder = self.files().files.server.directory(name);
        let instances: Vec<i32> = self.state.borrow().servers.keys().copied().collect();
        let targets: Vec<PathBuf> = instances
            .into_iter()
            .filter_map(|i| link_target(&join_windows(&self.instance_path(i), FOLDER_GAME_SAVE)).ok().flatten())
            .collect();
        is_profile_locked(&folder, targets)
    }

    /// The `Saved` junction of the running game points at this save (`IsClientProfileLocked`).
    fn is_client_profile_locked(&self, name: &str) -> bool {
        if !self.is_client_running() {
            return false;
        }
        let client_folder = self.config(|c| c.client_path.clone());
        let Ok(Some(target)) = link_target(&join_windows(Path::new(&client_folder), FOLDER_GAME_SAVE)) else {
            return false;
        };
        is_profile_locked(&self.files().files.client.directory(name), [target])
    }

    /// `CatapultClient(isBattleEye, autoConnect)` with the save and mod list selected for the client. `auto_connect`
    /// is a connection reference (`trebuchet://clients/<save>/<connection>` or a sync list's).
    pub async fn catapult_client(
        self: &Rc<Self>,
        battle_eye: bool,
        auto_connect: Option<String>,
    ) -> Result<(), LauncherError> {
        self.catapult_client_with(battle_eye, auto_connect, None).await
    }

    /// [`Launcher::catapult_client`] with the mod list `mod_list` (its reference) instead of the selected one.
    pub async fn catapult_client_with(
        self: &Rc<Self>,
        battle_eye: bool,
        auto_connect: Option<String>,
        mod_list: Option<String>,
    ) -> Result<(), LauncherError> {
        if self.is_client_running() {
            return Ok(());
        }
        // Two starts at once (a double click, the window and the bot) must not launch the game twice.
        if std::mem::replace(&mut self.state.borrow_mut().client_launching, true) {
            return Ok(());
        }
        self.server_status_changed();
        let started = self.start_client_process(battle_eye, auto_connect, mod_list).await;
        self.state.borrow_mut().client_launching = false;
        self.server_status_changed();
        let started = started?;
        if self.is_client_running() {
            // Attached meanwhile: a second watcher of the game is not needed.
            return Ok(());
        }
        let start = self.now();
        let client = Rc::new(ClientProcess::new(started.pid, start, self.deps.os.clone()));
        self.state.borrow_mut().client = Some(client);
        self.state_changed();
        Ok(())
    }

    /// `CatapultClientProcess`: junction, INI files, auto-connect, mod check, mod list file, the process and the
    /// real game process behind it.
    pub async fn catapult_client_process(
        self: &Rc<Self>,
        battle_eye: bool,
        auto_connect: Option<String>,
    ) -> Result<StartedProcess, LauncherError> {
        self.start_client_process(battle_eye, auto_connect, None).await
    }

    async fn start_client_process(
        self: &Rc<Self>,
        battle_eye: bool,
        auto_connect: Option<String>,
        mod_list: Option<String>,
    ) -> Result<StartedProcess, LauncherError> {
        let files = self.files();
        let (profile_uri, modlist_uri) =
            self.config(|c| (c.selected_client_profile.clone(), c.selected_client_modlist.clone()));
        let modlist_uri = mod_list.unwrap_or(modlist_uri);
        let name = files.files.client.resolve_reference(&profile_uri)?;
        let list = files.files.resolve_mod_list(&modlist_uri)?;
        info!("Launching the game with {name}, mod list {}, BattlEye {battle_eye}", list.uri());
        let Some(profile) = files.files.client.try_load(&name) else {
            return Err(LauncherError::ProfileNotFound(name));
        };
        let Some(entries) = files.files.mod_list_entries(&list) else {
            return Err(LauncherError::ModListNotFound(list.name));
        };
        let launch_list = (list.clone(), entries.clone());
        if self.is_client_profile_locked(&name) {
            return Err(LauncherError::ProfileLocked(name));
        }
        let profile_folder = files.files.client.directory(&name);
        self.setup_junction(&files.paths.primary_junction(), &profile_folder)?;
        let connection = match auto_connect.as_deref().and_then(parse_client_connection_ref) {
            Some((source, connection)) => files.files.connection(&source, &connection),
            None => None,
        };
        // A pasted address often ends with a space: it is the same address.
        let connection = connection.map(|mut connection| {
            connection.ip_address = connection.ip_address.trim().to_string();
            connection
        });
        if let Some(connection) = &connection
            && !is_auto_connect_valid(&connection.ip_address, connection.port)
        {
            return Err(LauncherError::InvalidAutoConnect);
        }
        self.write_client_ini(&profile, connection.as_ref())?;
        let ids = mods_from_list(&entries);
        if !ids.is_empty() {
            self.deps.steam.ensure_mods_compatible(&ids).await.map_err(LauncherError::Mods)?;
        }
        let client_folder = PathBuf::from(self.config(|c| c.client_path.clone()));
        let program = join_windows(&client_folder, FOLDER_GAME_BINARIES).join(if battle_eye {
            FILE_CLIENT_BE_BIN
        } else {
            self.edition().client_bin()
        });
        if !program.is_file() {
            return Err(LauncherError::ClientBinaryMissing {
                edition: self.edition().display_name().to_string(),
                path: program.to_string_lossy().into_owned(),
            });
        }
        let mod_file = self.write_mod_list_file("client", &entries)?;
        let arguments = profile.client_args(&mod_file.to_string_lossy(), auto_connect.is_some(), self.edition());
        let working_dir = program.parent().map(Path::to_path_buf).unwrap_or_default();
        let spec = LaunchSpec { program, arguments, working_dir };
        info!(
            "Starting client process: exe={}, workDir={}, battleEye={battle_eye}, argsLength={}, args={}",
            spec.program.display(),
            spec.working_dir.display(),
            spec.arguments.len(),
            spec.arguments
        );
        let launched = self.deps.os.spawn(&spec)?;
        info!("Client parent process started PID={}", launched.pid);
        let root = trebuchet_os::path::full_path(&client_folder).unwrap_or(client_folder);
        let query = RealProcessQuery {
            name: self.edition().client_bin().to_string(),
            location: ExecutableLocation::UnderRoot(root),
            launched: launched.clone(),
            stop_when_launched_exits: true,
            timeout: REAL_PROCESS_TIMEOUT,
        };
        let started = self.real_process(&query, &launched).await.ok_or(LauncherError::GameNotLaunched)?;
        self.configure_process(profile.process_priority, profile.cpu_thread_affinity, started.pid);
        self.state.borrow_mut().client_mod_list = Some(launch_list);
        Ok(started)
    }

    /// `YuuIniClientFiles.WriteIni` and `WriteLastConnection`.
    fn write_client_ini(
        &self,
        profile: &ClientProfile,
        connection: Option<&trebuchet_data::ClientConnection>,
    ) -> Result<(), LauncherError> {
        let settings = ClientIniSettings {
            edition: self.edition(),
            experiment: self.deps.options.experiment,
            added_texture_pool: profile.added_texture_pool,
            background_sound: profile.background_sound,
            enable_console_on_hotkey: profile.enable_console_on_hotkey,
            console_hotkey: profile.console_hotkey.clone(),
            configured_internet_speed: profile.configured_internet_speed,
            enable_async_scene: profile.enable_async_scene,
            log_filters: profile.log_filters.clone(),
            mount_mods_in_place: profile.mount_mods_in_place,
            remove_intro_video: profile.remove_intro_video,
            tot_admin_do_not_load_server_list: profile.tot_admin_do_not_load_server_list,
            ultra_anisotropy: profile.ultra_anisotropy,
            auto_connect: connection.map(|c| IniConnection {
                ip_address: c.ip_address.clone(),
                port: c.port,
                password: c.password.clone(),
            }),
        };
        let client_folder = PathBuf::from(self.config(|c| c.client_path.clone()));
        let saved = join_windows(&client_folder, FOLDER_GAME_SAVE);
        let physical = resolve_reparse_point_chain(&saved, DEFAULT_MAX_HOPS).unwrap_or(saved);
        let paths = ClientIniPaths::new(&client_folder, &physical, self.edition());
        write_client_ini(&settings, &paths).map_err(|e| LauncherError::Ini(e.to_string()))
    }

    /// `FindClientProcess`: the newest game process below the client install.
    pub fn find_client_process(&self) -> Option<ProcessInfo> {
        if self.config(|c| c.client_path.trim().is_empty()) {
            return None;
        }
        self.client_from(&self.deps.os.processes_by_name(self.edition().client_bin()))
    }

    fn client_from(&self, processes: &[ProcessInfo]) -> Option<ProcessInfo> {
        let client_folder = self.config(|c| c.client_path.clone());
        if client_folder.trim().is_empty() {
            return None;
        }
        let root = trebuchet_os::path::full_path(Path::new(&client_folder)).ok()?;
        let location = ExecutableLocation::UnderRoot(root);
        processes
            .iter()
            .filter(|p| {
                p.name.eq_ignore_ascii_case(self.edition().client_bin())
                    && p.pid != 0
                    && location.matches(p.executable.as_deref())
            })
            .min_by_key(|p| std::cmp::Reverse(p.start))
            .cloned()
    }

    /// The crash windows of the game (`CrashReportClient.exe` below the client install). The game opens one when it
    /// crashes and ends; the window stays and looks like the game.
    pub(crate) fn find_client_crash_windows(&self) -> Vec<ProcessInfo> {
        if self.config(|c| c.client_path.trim().is_empty()) {
            return Vec::new();
        }
        self.crash_windows_from(&self.deps.os.processes_by_name(FILE_CRASH_REPORTER_BIN))
    }

    fn crash_windows_from(&self, processes: &[ProcessInfo]) -> Vec<ProcessInfo> {
        let client_folder = self.config(|c| c.client_path.clone());
        if client_folder.trim().is_empty() {
            return Vec::new();
        }
        let Ok(root) = trebuchet_os::path::full_path(Path::new(&client_folder)) else { return Vec::new() };
        let location = ExecutableLocation::UnderRoot(root);
        processes
            .iter()
            .filter(|p| {
                p.name.eq_ignore_ascii_case(FILE_CRASH_REPORTER_BIN)
                    && p.pid != 0
                    && location.matches(p.executable.as_deref())
            })
            .cloned()
            .collect()
    }

    /// Notes whether a crash window of the game is open (looked for while no game is attached).
    pub(crate) fn scan_client_crash_window(self: &Rc<Self>, processes: &[ProcessInfo]) {
        let open = self.state.borrow().client.is_none() && !self.crash_windows_from(processes).is_empty();
        let changed = std::mem::replace(&mut self.state.borrow_mut().client_crash_window, open) != open;
        if changed {
            self.state_changed();
        }
    }

    /// `FindServerProcesses`: the shipping processes of the instances.
    pub fn find_server_processes(&self) -> Vec<FoundServer> {
        self.servers_from(&self.deps.os.processes_by_name(FILE_SERVER_BIN))
    }

    fn servers_from(&self, processes: &[ProcessInfo]) -> Vec<FoundServer> {
        let files = self.files();
        let count = usize::try_from(self.instance_count()).unwrap_or(0);
        processes
            .iter()
            .filter(|p| p.name.eq_ignore_ascii_case(FILE_SERVER_BIN))
            .filter_map(|process| {
                let executable = process.executable.as_ref()?.to_string_lossy().into_owned();
                let instance = files.paths.instance_index_from_path(&executable, count)?;
                let game_log = join_windows(&files.paths.instance_path(instance), FOLDER_GAME_SAVE)
                    .join(FOLDER_GAME_SAVE_LOG)
                    .join(FILE_GAME_LOG);
                Some(FoundServer { process: process.clone(), instance: i32::try_from(instance).ok()?, game_log })
            })
            .collect()
    }

    pub(super) fn discovery_snapshot(&self, client: bool, servers: bool) -> Vec<ProcessInfo> {
        let mut names = Vec::new();
        if client && !self.is_client_running() && self.config(|c| !c.client_path.trim().is_empty()) {
            names.extend([self.edition().client_bin(), FILE_CRASH_REPORTER_BIN]);
        }
        if servers {
            names.push(FILE_SERVER_BIN);
        }
        self.deps.os.processes_by_names(&names)
    }

    /// `FindExistingClient`: attaches the game when it runs (not while it is being started: the start attaches it).
    pub(crate) fn find_existing_client(self: &Rc<Self>, processes: &[ProcessInfo]) {
        if self.is_client_running() || self.state.borrow().client_launching {
            return;
        }
        let Some(process) = self.client_from(processes) else { return };
        if !self.deps.os.matches_process(&process) {
            return;
        }
        let start = system_time_utc(process.start).unwrap_or_else(|| self.now());
        let client = Rc::new(ClientProcess::new(process.pid, start, self.deps.os.clone()));
        let mut state = self.state.borrow_mut();
        state.client = Some(client);
        // Not started by Trebuchet: its mod list is unknown.
        state.client_mod_list = None;
        drop(state);
        self.state_changed();
    }

    /// `FindExistingServers` (`AttachRunningServers`): attaches the servers that already run. A server whose INI
    /// files cannot be read is tried again with the next scan.
    pub async fn find_existing_servers(self: &Rc<Self>) {
        self.attach_servers(&self.deps.os.processes_by_name(FILE_SERVER_BIN));
    }

    pub(super) fn attach_servers(self: &Rc<Self>, processes: &[ProcessInfo]) {
        for found in self.servers_from(processes) {
            let instance = found.instance;
            let busy = {
                let state = self.state.borrow();
                state.servers.contains_key(&instance) || state.launching.contains(&instance)
            };
            if busy {
                continue;
            }
            let infos = match self.server_infos_from_ini(instance) {
                Ok(infos) => infos,
                Err(e) => {
                    self.log_attach_failure(instance, &e.to_string());
                    continue;
                }
            };
            if !self.deps.os.matches_process(&found.process) {
                continue;
            }
            let start = system_time_utc(found.process.start).unwrap_or_else(|| self.now());
            let use_rcon = infos.rcon_port > 0;
            let server = self.build_server_watcher(found.process.pid, start, infos, &found.game_log, false, use_rcon);
            let busy = {
                let state = self.state.borrow();
                state.servers.contains_key(&instance) || state.launching.contains(&instance)
            };
            if busy {
                server.dispose();
                continue;
            }
            {
                let mut state = self.state.borrow_mut();
                state.servers.insert(instance, server);
                state.crashed_instances.remove(&instance);
            }
            self.state_changed();
        }
    }

    /// `LogAttachFailure`: once a minute per instance.
    fn log_attach_failure(&self, instance: i32, error: &str) {
        let now = self.now();
        let mut state = self.state.borrow_mut();
        if state.attach_failure_logged.get(&instance).is_some_and(|&last| now - last < TimeDelta::minutes(1)) {
            return;
        }
        state.attach_failure_logged.insert(instance, now);
        warn!("Could not attach the running server of instance {instance}, trying again: {error}");
    }
}

/// `IsAutoConnectInfoValid`: an IP address and a port from 0 to 65535.
pub fn is_auto_connect_valid(ip: &str, port: i32) -> bool {
    ip.parse::<std::net::IpAddr>().is_ok() && (0..=65535).contains(&port)
}

/// `SweepOldModListFiles`: mod list files of earlier runs older than 30 days.
fn sweep_old_mod_list_files(folder: &Path, now: DateTime<Utc>) {
    let Ok(entries) = std::fs::read_dir(folder) else { return };
    let limit = now - MOD_LIST_FILE_MAX_AGE;
    for entry in entries.filter_map(Result::ok) {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.starts_with(MOD_LIST_FILE_PREFIX) || !name.ends_with(".txt") {
            continue;
        }
        let written = entry.metadata().and_then(|m| m.modified()).map(DateTime::<Utc>::from);
        if written.is_ok_and(|written| written < limit) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_connect_addresses() {
        assert!(is_auto_connect_valid("1.2.3.4", 7777));
        assert!(is_auto_connect_valid("::1", 0));
        assert!(!is_auto_connect_valid("example.org", 7777));
        assert!(!is_auto_connect_valid("1.2.3.4", 65536));
        assert!(!is_auto_connect_valid("1.2.3.4", -1));
        assert_eq!(
            join_windows(Path::new("a"), r"ConanSandbox\Saved"),
            Path::new("a").join("ConanSandbox").join("Saved")
        );
    }
}
