//! The launcher (port of `Services/Launcher.cs`). It lives on the launcher thread: its state is in a `RefCell` that
//! is never borrowed across an `await`, its long flows (countdowns, sequences, update rounds, starts in the
//! background) are `spawn_local` tasks. The only way in from other threads is the [`crate::LauncherHandle`].
//!
//! The parts of the C# class are split by topic:
//!
//! | Module | Contents |
//! |---|---|
//! | `start` | Starting servers and the client, the process search, junctions, INI files, mod list files, attaching |
//! | `stop` | Stops, kills, restarts, countdowns, pauses, postponements, notices, sequences |
//! | `updates` | Update checks, pre-launch updates, update rounds |
//! | `tick` | The tick and its stages, the aftermath of a stop |
//! | `status` | `GetServerStatuses` and the snapshot |

mod reads;
mod start;
mod status;
mod stop;
mod tick;
mod updates;

pub use start::{FoundServer, MOD_LIST_FILE_PREFIX, StartedProcess, is_auto_connect_valid};
pub use status::UpdateCheck;
pub use updates::ModUpdateReport;

use crate::clock::{Clock, span};
use crate::guards::{CrashRestartGuard, ServerUpdateTracker};
use crate::platform::{ExternalIp, Notifier, ProcessOs, RestClient, SteamService, WatcherFactory};
use crate::process::{ClientProcess, ServerProcess, StateEvent};
use crate::settings::SettingsStore;
use crate::snapshot::{LauncherEvent, LauncherSnapshot};
use crate::state::{ProcessState, SequenceProgress, instance_label};
use chrono::{DateTime, TimeDelta, Utc};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::SystemTime;
use tokio::sync::{Semaphore, broadcast, mpsc, watch};
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};
use trebuchet_core::GameEdition;
use trebuchet_data::files::store::Profile;
use trebuchet_data::json::JsonFileError;
use trebuchet_data::macros::{MacroContext, MacroProcess, expand};
use trebuchet_data::start_dates::{StartDate, load_start_dates};
use trebuchet_data::{AppFiles, AppPaths, Config, ProfileRef, ServerProfile};
use trebuchet_steam::PublishedMod;

/// Crash restarts allowed per [`CRASH_RESTART_WINDOW`] (`CrashRestartLimit`).
pub const CRASH_RESTART_LIMIT: usize = 3;
/// The window of the crash restart limit (`CrashRestartWindow`).
pub const CRASH_RESTART_WINDOW: TimeDelta = TimeDelta::minutes(15);
/// A failed automatic start is tried again after this delay (`StartRetryDelay`).
pub const START_RETRY_DELAY: TimeDelta = TimeDelta::minutes(1);
/// How long an automatic countdown that was cancelled holds the automatic restarts (`BotCommands.CancelHoldMinutes`).
pub const CANCEL_HOLD: TimeDelta = TimeDelta::minutes(30);
/// A notice to Discord never takes longer (`DiscordTimeout`).
pub const DISCORD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// Errors of the launcher actions (the exceptions of the C# methods).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LauncherError {
    #[error("{0} profile not found.")]
    ProfileNotFound(String),
    #[error("{0} modlist not found.")]
    ModListNotFound(String),
    #[error("Profile {0} folder is currently locked by another process.")]
    ProfileLocked(String),
    #[error("Pre-launch update failed")]
    PrelaunchUpdateFailed,
    #[error("Could not launch the server")]
    ServerNotLaunched,
    #[error("Could not launch the game")]
    GameNotLaunched,
    #[error("Client binary for {edition} was not found: {path}")]
    ClientBinaryMissing { edition: String, path: String },
    #[error("Auto connection address is invalid")]
    InvalidAutoConnect,
    #[error("Server instance {0} is not running.")]
    NotRunning(i32),
    #[error("{0}")]
    Mods(String),
    #[error("{0}")]
    Io(String),
    #[error("{0}")]
    Ini(String),
    #[error("{0}")]
    Profile(String),
    /// The launcher thread is gone.
    #[error("The launcher is not running")]
    Stopped,
}

impl From<JsonFileError> for LauncherError {
    fn from(error: JsonFileError) -> Self {
        Self::Profile(error.to_string())
    }
}

impl From<std::io::Error> for LauncherError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// The parts of `AppSetup` that do not live in the settings.
#[derive(Debug, Clone)]
pub struct LauncherOptions {
    /// `AppSetup.Edition`.
    pub edition: GameEdition,
    /// `--catapult`: the first tick starts every instance that does not run (`AppSetup.Catapult`).
    pub catapult: bool,
    /// `--experiment`: the experimental client settings are written (`AppSetup.Experiment`).
    pub experiment: bool,
    /// The version of Trebuchet (three parts) for `{trebuchet_version}`.
    pub app_version: String,
    /// The culture of `{date_now_human}`, e.g. `de-DE`.
    pub culture: String,
    /// Root of saves, mod lists and backups when the settings name none (Documents).
    pub default_profile_root: PathBuf,
    /// Root of server instances and workshop when the settings name none (ProgramData).
    pub default_data_root: PathBuf,
    /// Folder of the mod list files given to the game (`Path.GetTempPath`).
    pub temp_dir: PathBuf,
    /// While true, the first tick starts no server (`--catapult`, "restart when down"): the window still asks whether
    /// to install an update, and Trebuchet may close for it. Servers already running are attached as always.
    pub hold_catapult: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl LauncherOptions {
    /// The options of an edition with the folders of the system.
    pub fn new(edition: GameEdition) -> Self {
        Self {
            edition,
            catapult: false,
            experiment: false,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            culture: "en-US".to_string(),
            default_profile_root: trebuchet_data::files::default_profile_root(),
            default_data_root: trebuchet_data::files::default_data_root(),
            temp_dir: std::env::temp_dir(),
            hold_catapult: Default::default(),
        }
    }
}

/// Everything the launcher works with.
pub struct LauncherDeps {
    pub settings: SettingsStore,
    pub options: LauncherOptions,
    pub clock: Arc<dyn Clock>,
    pub os: Arc<dyn ProcessOs>,
    pub steam: Arc<dyn SteamService>,
    pub watchers: Arc<dyn WatcherFactory>,
    pub notifier: Arc<dyn Notifier>,
    pub rest: Arc<dyn RestClient>,
    pub external_ip: Arc<dyn ExternalIp>,
}

/// A restart whose countdown was cancelled by a pause (`PostponedRestart`): it runs when the pause is over, or
/// earlier when the pause is lifted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PostponedRestart {
    pub reason: String,
    /// When its countdown was to end before it was postponed.
    pub planned_end: Option<DateTime<Utc>>,
    /// The countdown was started by hand (the window, Discord).
    pub manual: bool,
}

/// A running sequence of an instance (`SequenceRunner`).
#[derive(Debug, Clone)]
pub(crate) struct SequenceEntry {
    pub id: u64,
    pub cancel: CancellationToken,
    pub reason: String,
}

/// Backup and scripts after a stop, running outside the tick.
#[derive(Debug, Clone)]
pub(crate) struct ShutdownTask {
    pub id: u64,
    pub done: watch::Receiver<bool>,
}

/// The tables of `Launcher.cs`.
pub(crate) struct State {
    pub servers: HashMap<i32, Rc<ServerProcess>>,
    pub sequences: HashMap<i32, SequenceEntry>,
    pub client: Option<Rc<ClientProcess>>,
    /// The game is being started (`catapult_client`): a second start and the process scan leave it alone.
    pub client_launching: bool,
    /// The mod list the game was started with and its entries: a refusal of the server is compared with it.
    pub client_mod_list: Option<(trebuchet_data::files::ProfileRef, Vec<String>)>,
    /// The crash window of the game is open (it outlives the crashed game; `Kill` closes it too).
    pub client_crash_window: bool,
    pub has_catapulted: bool,
    pub tick_counter: u64,
    pub mod_lists_need_update: Vec<ProfileRef>,
    pub mods_need_update: Vec<PublishedMod>,
    pub reported_mod_updates: Vec<u64>,
    pub update_wait_logged: bool,
    pub failed_mod_updates: HashSet<u64>,
    pub server_update: ServerUpdateTracker,
    pub next_update_check_utc: DateTime<Utc>,
    pub last_update_check_failed: bool,
    pub start_dates: Vec<StartDate>,
    pub last_external_ip_check: Option<DateTime<Utc>>,
    pub installed_count: usize,
    pub installed_count_at: Option<DateTime<Utc>>,
    pub countdown_instances: HashSet<i32>,
    pub restart_countdown_reasons: HashMap<i32, String>,
    pub countdown_ends_utc: HashMap<i32, DateTime<Utc>>,
    pub crashed_instances: HashSet<i32>,
    pub postponed_restarts: HashMap<i32, PostponedRestart>,
    pub manual_countdowns: HashSet<i32>,
    pub countdown_cancelled_utc: HashMap<i32, DateTime<Utc>>,
    pub going_down: HashMap<i32, u32>,
    pub paused_until: HashMap<i32, DateTime<Utc>>,
    pub crash_guard: CrashRestartGuard,
    pub background_starts: HashSet<i32>,
    pub launching: HashSet<i32>,
    pub starting_processes: HashSet<i32>,
    /// When the start of an instance was asked for; replaced by [`State::prepare_took`] once its process runs.
    pub prepare_started: HashMap<i32, DateTime<Utc>>,
    /// How long Trebuchet prepared the last start of an instance (update checks, INI files, scripts).
    pub prepare_took: HashMap<i32, std::time::Duration>,
    /// The analysis of the last start of each instance.
    pub start_reports: HashMap<i32, Arc<crate::start_analysis::StartReport>>,
    pub restarts_pending: HashSet<i32>,
    pub manual_stops_utc: HashMap<i32, DateTime<Utc>>,
    pub shutdown_tasks: HashMap<i32, ShutdownTask>,
    pub update_round: HashSet<i32>,
    pub held_starts: HashSet<i32>,
    pub held_since_utc: DateTime<Utc>,
    pub update_round_wait_logged: bool,
    /// Crashed servers whose process still runs, with the time of the last kill sent to them.
    pub crashed_still_running: HashMap<i32, DateTime<Utc>>,
    pub notice_tails: HashMap<i32, watch::Receiver<bool>>,
    pub initial_scan_retries: u32,
    pub mod_list_files: HashMap<String, PathBuf>,
    pub mod_list_files_swept: bool,
    pub attach_failure_logged: HashMap<i32, DateTime<Utc>>,
    pub sequence_progress: HashMap<i32, SequenceProgress>,
    pub next_id: u64,
}

/// The folders and profile stores of the current settings.
pub(crate) struct Files {
    pub key: (String, String),
    pub paths: AppPaths,
    pub files: AppFiles,
}

/// A loaded profile with the file time it was read at.
struct CachedProfile {
    modified: Option<SystemTime>,
    len: u64,
    profile: Rc<ServerProfile>,
}

/// The launcher (`Launcher`).
pub struct Launcher {
    pub(crate) deps: LauncherDeps,
    pub(crate) state: RefCell<State>,
    pub(crate) events: broadcast::Sender<LauncherEvent>,
    pub(crate) snapshot: watch::Sender<Arc<LauncherSnapshot>>,
    pub(crate) state_events: mpsc::UnboundedSender<StateEvent>,
    files: RefCell<Option<Rc<Files>>>,
    profiles: RefCell<HashMap<PathBuf, CachedProfile>>,
    tick_reads: Rc<RefCell<reads::Reads>>,
    publish_scheduled: Cell<bool>,
    /// One pre-launch update at a time (`_prelaunchUpdateGate`).
    pub(crate) prelaunch_gate: Rc<Semaphore>,
    /// Covers the periodic Steam requests and all announcements of one round.
    periodic_gate: Arc<Semaphore>,
    start_check: RefCell<Option<updates::StartCheck>>,
    /// `KeepSystemAwake` of the GUI.
    pub(crate) keep_awake: Cell<bool>,
    pub(crate) ticks: Cell<u64>,
}

impl Launcher {
    /// A launcher on the current thread (which must run a `LocalSet`). Returns the receiver of the state changes of
    /// the server processes; [`Launcher::run_state_events`] handles them.
    pub fn new(
        deps: LauncherDeps,
        events: broadcast::Sender<LauncherEvent>,
        snapshot: watch::Sender<Arc<LauncherSnapshot>>,
    ) -> (Rc<Self>, mpsc::UnboundedReceiver<StateEvent>) {
        let (state_events, receiver) = mpsc::unbounded_channel();
        let launcher = Rc::new(Self {
            state: RefCell::new(State {
                servers: HashMap::new(),
                sequences: HashMap::new(),
                client: None,
                client_launching: false,
                client_mod_list: None,
                client_crash_window: false,
                has_catapulted: false,
                tick_counter: 0,
                mod_lists_need_update: Vec::new(),
                mods_need_update: Vec::new(),
                reported_mod_updates: Vec::new(),
                update_wait_logged: false,
                failed_mod_updates: HashSet::new(),
                server_update: ServerUpdateTracker::new(),
                next_update_check_utc: DateTime::<Utc>::MIN_UTC,
                last_update_check_failed: false,
                start_dates: Vec::new(),
                last_external_ip_check: None,
                installed_count: 0,
                installed_count_at: None,
                countdown_instances: HashSet::new(),
                restart_countdown_reasons: HashMap::new(),
                countdown_ends_utc: HashMap::new(),
                crashed_instances: HashSet::new(),
                postponed_restarts: HashMap::new(),
                manual_countdowns: HashSet::new(),
                countdown_cancelled_utc: HashMap::new(),
                going_down: HashMap::new(),
                paused_until: HashMap::new(),
                crash_guard: CrashRestartGuard::new(CRASH_RESTART_LIMIT, CRASH_RESTART_WINDOW),
                background_starts: HashSet::new(),
                launching: HashSet::new(),
                starting_processes: HashSet::new(),
                prepare_started: HashMap::new(),
                prepare_took: HashMap::new(),
                start_reports: HashMap::new(),
                restarts_pending: HashSet::new(),
                manual_stops_utc: HashMap::new(),
                shutdown_tasks: HashMap::new(),
                update_round: HashSet::new(),
                held_starts: HashSet::new(),
                held_since_utc: DateTime::<Utc>::MIN_UTC,
                update_round_wait_logged: false,
                crashed_still_running: HashMap::new(),
                notice_tails: HashMap::new(),
                initial_scan_retries: 0,
                mod_list_files: HashMap::new(),
                mod_list_files_swept: false,
                attach_failure_logged: HashMap::new(),
                sequence_progress: HashMap::new(),
                next_id: 1,
            }),
            deps,
            events,
            snapshot,
            state_events,
            files: RefCell::new(None),
            profiles: RefCell::new(HashMap::new()),
            tick_reads: Rc::default(),
            publish_scheduled: Cell::new(false),
            prelaunch_gate: Rc::new(Semaphore::new(1)),
            periodic_gate: Arc::new(Semaphore::new(1)),
            start_check: RefCell::new(None),
            keep_awake: Cell::new(false),
            ticks: Cell::new(0),
        });
        let start_dates = load_start_dates(&launcher.files().paths.start_dates_path());
        launcher.state.borrow_mut().start_dates = start_dates;
        (launcher, receiver)
    }

    /// Handles the state changes of the server processes in order (`OnServerStateChanged`).
    pub async fn run_state_events(self: Rc<Self>, mut receiver: mpsc::UnboundedReceiver<StateEvent>) {
        while let Some(event) = receiver.recv().await {
            let launcher = self.clone();
            tokio::task::spawn_local(async move { launcher.on_server_state_changed(event).await });
        }
    }

    // Settings, files and profiles.

    pub(crate) fn now(&self) -> DateTime<Utc> {
        self.deps.clock.now_utc()
    }

    pub(crate) fn config<R>(&self, read: impl FnOnce(&Config) -> R) -> R {
        self.deps.settings.read(read)
    }

    /// `ServerInstanceCount`, at least 0.
    pub(crate) fn instance_count(&self) -> i32 {
        self.config(|c| c.server_instance_count).max(0)
    }

    pub(crate) fn edition(&self) -> GameEdition {
        self.deps.options.edition
    }

    pub(crate) fn instance_profile_uri(&self, instance: i32) -> String {
        self.config(|c| c.instance_profile(usize::try_from(instance).unwrap_or(usize::MAX)).to_string())
    }

    pub(crate) fn instance_modlist_uri(&self, instance: i32) -> String {
        self.config(|c| c.instance_modlist(usize::try_from(instance).unwrap_or(usize::MAX)).to_string())
    }

    /// The folders and stores of the current settings (made again when the profile or data directory changed).
    pub(crate) fn files(&self) -> Rc<Files> {
        let key = self.config(|c| (c.profile_directory.clone(), c.data_directory.clone()));
        if let Some(files) = self.files.borrow().as_ref().filter(|f| f.key == key) {
            return files.clone();
        }
        let options = &self.deps.options;
        let paths = AppPaths::new(
            options.edition,
            &key.0,
            &key.1,
            options.default_profile_root.clone(),
            options.default_data_root.clone(),
        );
        let files = Rc::new(Files { files: AppFiles::new(&paths), paths, key });
        *self.files.borrow_mut() = Some(files.clone());
        self.profiles.borrow_mut().clear();
        files
    }

    pub(crate) fn instance_path(&self, instance: i32) -> PathBuf {
        self.files().paths.instance_path(usize::try_from(instance).unwrap_or(0))
    }

    /// A server save, read again when its file changed (`AppFiles.Server.Get`).
    pub(crate) fn load_server_profile(&self, name: &str) -> Result<Rc<ServerProfile>, JsonFileError> {
        let files = self.files();
        files.files.server.repair_missing_profile_file(name)?;
        let path = files.files.server.path(name);
        let metadata = std::fs::metadata(&path).ok();
        let modified = metadata.as_ref().and_then(|m| m.modified().ok());
        let len = metadata.as_ref().map_or(0, std::fs::Metadata::len);
        if metadata.is_some()
            && let Some(cached) = self.profiles.borrow().get(&path)
            && cached.modified == modified
            && cached.len == len
        {
            return Ok(cached.profile.clone());
        }
        let profile = Rc::new(files.files.server.load(name)?);
        if metadata.is_some() {
            self.profiles.borrow_mut().insert(path, CachedProfile { modified, len, profile: profile.clone() });
        }
        Ok(profile)
    }

    /// The save of the instance when its reference names an existing save (`GetInstanceProfile`, `TryResolve`).
    pub(crate) fn instance_profile_name(&self, instance: i32) -> Option<String> {
        let name = self.instance_save_name(instance);
        (!name.is_empty() && self.save_exists(&name)).then_some(name)
    }

    /// The save of the instance (`GetInstanceProfile`).
    pub(crate) fn instance_profile(&self, instance: i32) -> Option<Rc<ServerProfile>> {
        let name = self.instance_profile_name(instance)?;
        match self.read_save(&name) {
            Ok(profile) => Some(profile),
            Err(error) => {
                debug!("Could not read the save of instance {instance}: {error}");
                None
            }
        }
    }

    /// The save the instance starts with, a missing one replaced by the default save (`Server.Resolve`).
    pub(crate) fn resolve_instance_profile(&self, instance: i32) -> Result<String, JsonFileError> {
        self.files().files.server.resolve_reference(&self.instance_profile_uri(instance))
    }

    /// The mod list the instance runs with (`ResolveModList`).
    pub(crate) fn resolve_instance_mod_list(&self, instance: i32) -> Result<ProfileRef, JsonFileError> {
        self.files().files.resolve_mod_list(&self.instance_modlist_uri(instance))
    }

    /// The workshop ids of the mod list of the instance (`GetModsFromList`).
    pub(crate) fn instance_mods(&self, instance: i32) -> Vec<u64> {
        self.read_mod_list_ref(instance).map(|reference| self.read_mod_list(&reference).ids.clone()).unwrap_or_default()
    }

    /// The "Server name" of the save the instance runs, empty while it keeps the default name.
    pub(crate) fn instance_server_name(&self, instance: i32) -> String {
        Self::profile_server_name(self.instance_profile(instance).as_deref())
    }

    fn profile_server_name(profile: Option<&ServerProfile>) -> String {
        let name = profile.map(|p| p.server_name.trim().to_string()).unwrap_or_default();
        if name == ServerProfile::SERVER_NAME_DEFAULT { String::new() } else { name }
    }

    /// How the log names a server (`GetInstanceLabel`).
    pub fn instance_label(&self, instance: i32) -> String {
        instance_label(instance, &self.instance_server_name(instance))
    }

    /// The name of the save selected for the instance, also when its folder is gone (`GetInstanceSaveName`).
    pub(crate) fn instance_save_name(&self, instance: i32) -> String {
        let selected = self.instance_profile_uri(instance);
        if selected.trim().is_empty() {
            return String::new();
        }
        ProfileRef::parse_uri(&selected)
            .filter(|r| r.kind == <ServerProfile as Profile>::KIND)
            .map(|r| r.name)
            .unwrap_or_default()
    }

    pub(crate) fn process(&self, instance: i32) -> Option<Rc<ServerProcess>> {
        self.state.borrow().servers.get(&instance).cloned()
    }

    pub(crate) fn next_id(&self) -> u64 {
        let mut state = self.state.borrow_mut();
        state.next_id += 1;
        state.next_id
    }

    // Texts of the settings (`UserDefinedNotifications`).

    pub(crate) fn reason_manual_shutdown(&self) -> String {
        self.config(|c| c.notification_server_manual_stop.clone())
    }

    pub(crate) fn reason_manual_restart(&self) -> String {
        self.config(|c| c.notification_server_manual_restart.clone())
    }

    pub(crate) fn reason_automated_restart(&self) -> String {
        self.config(|c| c.notification_server_automated_restart.clone())
    }

    pub(crate) fn reason_server_update(&self) -> String {
        self.config(|c| c.notification_server_server_update.clone())
    }

    pub(crate) fn reason_mod_update(&self, mods: &[PublishedMod]) -> String {
        let titles: Vec<&str> = mods.iter().map(|m| m.title.as_str()).collect();
        self.config(|c| trebuchet_net::webhook::mod_update_reason(&c.notification_server_mod_update, &titles))
    }

    pub(crate) fn shutdown_notification(&self, reason: &str) -> String {
        self.config(|c| trebuchet_net::webhook::shutdown_notification(&c.notification_server_stop, reason))
    }

    // Events and the snapshot.

    /// `OnServerStatusChanged`: listeners take note, the snapshot is made again soon.
    pub(crate) fn server_status_changed(self: &Rc<Self>) {
        let _ = self.events.send(LauncherEvent::ServerStatusChanged);
        self.schedule_publish();
    }

    /// `OnStateChanged`.
    pub(crate) fn state_changed(self: &Rc<Self>) {
        let _ = self.events.send(LauncherEvent::StateChanged);
        self.server_status_changed();
    }

    /// Makes the snapshot again once the current burst of changes is over.
    pub(crate) fn schedule_publish(self: &Rc<Self>) {
        if self.publish_scheduled.replace(true) {
            return;
        }
        let launcher = self.clone();
        let reads = reads::READS.try_with(Rc::clone).unwrap_or_default();
        tokio::task::spawn_local(reads::READS.scope(reads, async move {
            tokio::task::yield_now().await;
            launcher.publish_scheduled.set(false);
            launcher.publish();
        }));
    }

    /// `IProgress<SequenceProgress>.Report`.
    pub(crate) fn report_progress(self: &Rc<Self>, progress: SequenceProgress) {
        {
            let mut state = self.state.borrow_mut();
            if progress.is_done() {
                state.sequence_progress.remove(&progress.instance);
            } else {
                state.sequence_progress.insert(progress.instance, progress);
            }
        }
        let _ = self.events.send(LauncherEvent::SequenceProgress(progress));
        self.schedule_publish();
    }

    // Macros, Discord and broadcasts.

    /// Macro values for messages of an instance (`CreateMacroContext`), expanded into `template`.
    pub fn expand_macros(&self, instance: i32, reason: &str, template: &str, extra: &[(String, String)]) -> String {
        let profile = self.instance_profile(instance);
        let process = self.macro_process(instance);
        let context = self.macro_context(instance, profile.as_deref(), process.as_ref(), reason, extra);
        expand(template, &context)
    }

    /// `Utils.BuildConnectionInfo(CreateMacroContext(instance))`: name, address, query address, password and version
    /// of a server. `save` replaces the save of the instance (the settings of a save no instance uses: no process).
    /// The external IP is asked first when it was never found.
    pub async fn connection_info(&self, instance: i32, save: Option<&ServerProfile>) -> String {
        if self.deps.external_ip.cached().is_empty() {
            self.deps.external_ip.get(false).await;
        }
        let own = if save.is_none() { self.instance_profile(instance) } else { None };
        let process = if save.is_none() { self.macro_process(instance) } else { None };
        let profile = save.or(own.as_deref());
        let context = self.macro_context(instance, profile, process.as_ref(), "", &[]);
        trebuchet_data::macros::connection_info(&context)
    }

    fn macro_process(&self, instance: i32) -> Option<MacroProcess> {
        self.process(instance).map(|p| MacroProcess {
            title: p.infos().title.clone(),
            port: p.infos().port,
            query_port: p.infos().query_port,
            rcon_port: p.infos().rcon_port,
            rcon_password: p.infos().rcon_password.clone(),
            pid: i32::try_from(p.pid()).unwrap_or(0),
            players: p.players(),
            max_players: p.max_players(),
        })
    }

    fn macro_context<'a>(
        &self,
        instance: i32,
        profile: Option<&'a ServerProfile>,
        process: Option<&'a MacroProcess>,
        reason: &str,
        extra: &[(String, String)],
    ) -> MacroContext<'a> {
        let revision = self.deps.steam.instance_build_id(usize::try_from(instance).unwrap_or(0)).to_string();
        MacroContext {
            profile,
            process,
            instance,
            reason: reason.to_string(),
            external_ip: self.deps.external_ip.cached(),
            engine_version: if self.edition() == GameEdition::Legacy { "UE4" } else { "UE5" }.to_string(),
            branch_name: self.edition().display_name().to_string(),
            server_revision: revision,
            map_name: String::new(),
            extra: extra.to_vec(),
            app_version: self.deps.options.app_version.clone(),
            now_utc: self.now(),
            now_local: self.deps.clock.now_local(),
            culture: self.deps.options.culture.clone(),
        }
    }

    /// `NotifyDiscordSafe`: the message to every webhook of the save, never longer than 15 s, failures only logged.
    pub(crate) async fn notify_discord_safe(
        &self,
        instance: i32,
        profile: &ServerProfile,
        message: &str,
        reason: &str,
        extra: &[(String, String)],
    ) {
        if message.trim().is_empty() {
            return;
        }
        let hooks = &profile.discord_web_hook_notifications;
        if trebuchet_net::webhook::valid_webhooks(hooks).is_empty() {
            return;
        }
        let text = self.expand_macros(instance, reason, message, extra);
        let username = (!profile.discord_bot_name.trim().is_empty())
            .then(|| self.expand_macros(instance, reason, &profile.discord_bot_name, extra));
        let sent = tokio::time::timeout(
            DISCORD_TIMEOUT,
            self.deps.notifier.notify(hooks, &text, username.as_deref(), profile.discord_timestamp),
        )
        .await;
        match sent {
            Ok(Ok(())) => {}
            Ok(Err(error)) => warn!("Discord notification failed for instance {instance}: {error}"),
            Err(_) => warn!("Discord notification failed for instance {instance}: timed out"),
        }
    }

    /// `BroadcastMessage`: a message to the players through RCon and Discord (the DSL "Send" box). True when it went
    /// out on one of them.
    pub async fn broadcast_message(
        &self,
        instance: i32,
        message: &str,
        rcon_method: Option<&str>,
        reason: &str,
        rcon: bool,
        discord: bool,
    ) -> bool {
        if message.trim().is_empty() {
            return false;
        }
        let profile = self.instance_profile(instance);
        let text = self.expand_macros(instance, reason, message, &[]);
        let method = rcon_method
            .map(str::to_string)
            .unwrap_or_else(|| profile.as_ref().map_or("broadcast", |p| p.rcon_broadcast_command()).to_string());
        let mut sent = false;
        if rcon
            && let Some(process) = self.process(instance)
            && let Some(client) = process.rcon()
            && matches!(process.state(), ProcessState::Running | ProcessState::Online)
        {
            match client.send(&format!("{method} {text}")).await {
                Ok(response) if response.error.is_none() => sent = true,
                Ok(response) => warn!("RCon broadcast failed on instance {instance}: {}", response.response),
                Err(error) => warn!("RCon broadcast failed on instance {instance}: {error}"),
            }
        }
        if discord && let Some(profile) = profile.filter(|p| !p.discord_web_hooks().is_empty()) {
            self.notify_discord_safe(instance, &profile, message, reason, &[]).await;
            sent = true;
        }
        sent
    }

    /// `NotifyCrashLoop`: the server crashed too often, its automatic restart is paused.
    pub(crate) async fn notify_crash_loop(&self, instance: i32, profile: &ServerProfile) {
        tracing::error!(
            "Server {} crashed {CRASH_RESTART_LIMIT} times within {} minutes, automatic restart paused",
            self.instance_label(instance),
            CRASH_RESTART_WINDOW.num_minutes()
        );
        let message = self.config(|c| c.notification_crash_loop.clone());
        let extra = [
            ("count".to_string(), CRASH_RESTART_LIMIT.to_string()),
            ("minutes".to_string(), CRASH_RESTART_WINDOW.num_minutes().to_string()),
        ];
        self.notify_discord_safe(instance, profile, &message, "", &extra).await;
    }

    /// `OnServerStateChanged`: the status changed; a crash and the server going online are told on Discord.
    async fn on_server_state_changed(self: Rc<Self>, event: StateEvent) {
        self.server_status_changed();
        let Some(name) = self.instance_profile_name(event.instance) else { return };
        let Ok(profile) = self.load_server_profile(&name) else { return };
        match event.state {
            ProcessState::Crashed => {
                let message = self
                    .config(|c| trebuchet_net::webhook::crash_notification(&c.notification_server_crash, &event.title));
                self.notify_discord_safe(event.instance, &profile, &message, "", &[]).await;
            }
            ProcessState::Online => {
                self.analyze_start(event.instance);
                let build = self.deps.steam.instance_build_id(usize::try_from(event.instance).unwrap_or(0));
                tracing::info!(
                    "Server {} online (PID {}, build {build})",
                    self.instance_label(event.instance),
                    event.pid
                );
                let message = if profile.message_ready.trim().is_empty() {
                    self.config(|c| {
                        trebuchet_net::webhook::online_notification(&c.notification_server_online, &event.title)
                    })
                } else {
                    profile.message_ready.clone()
                };
                self.notify_discord_safe(event.instance, &profile, &message, "", &[]).await;
            }
            _ => {}
        }
    }

    /// Measures the start of a server that just answered for the first time: Trebuchet's preparation, the time to
    /// the answer and what the log of the instance shows (read off the tick); logged and kept for the status.
    fn analyze_start(self: &Rc<Self>, instance: i32) {
        let Some(process) = self.process(instance) else { return };
        let started = process.start_utc();
        let to_online = crate::start_analysis::between(started, self.now());
        let prepare = self.state.borrow_mut().prepare_took.remove(&instance);
        use trebuchet_core::constants::{FILE_GAME_LOG, FOLDER_GAME_SAVE, FOLDER_GAME_SAVE_LOG};
        let log_path = start::join_windows(&self.instance_path(instance), FOLDER_GAME_SAVE)
            .join(FOLDER_GAME_SAVE_LOG)
            .join(FILE_GAME_LOG);
        let launcher = self.clone();
        tokio::task::spawn_local(async move {
            let path = log_path.clone();
            let log = tokio::task::spawn_blocking(move || crate::start_analysis::read_start_log(&path, started))
                .await
                .unwrap_or_default();
            let report = crate::start_analysis::StartReport { prepare, to_online, log, log_path };
            tracing::info!("Start of server {}: {}", launcher.instance_label(instance), report.summary());
            launcher.state.borrow_mut().start_reports.insert(instance, Arc::new(report));
            launcher.server_status_changed();
        });
    }

    /// The latest change note of a mod (`GetModChange`).
    pub async fn mod_change(&self, mod_id: u64) -> Option<trebuchet_steam::WorkshopChange> {
        self.deps.steam.latest_mod_change(mod_id).await
    }

    /// The RCon of a running server (`GetServerRcon`).
    pub fn server_rcon(&self, instance: i32) -> Result<Option<Rc<dyn crate::platform::RconClient>>, LauncherError> {
        match self.process(instance) {
            Some(process) => Ok(process.rcon()),
            None => Err(LauncherError::NotRunning(instance)),
        }
    }

    /// The instances with a server process (`GetActiveServers`).
    pub fn active_servers(&self) -> Vec<i32> {
        let mut instances: Vec<i32> = self.state.borrow().servers.keys().copied().collect();
        instances.sort_unstable();
        instances
    }

    /// `IsAnyServerRunning`.
    pub fn is_any_server_running(&self) -> bool {
        !self.state.borrow().servers.is_empty()
    }

    /// `IsClientRunning`.
    pub fn is_client_running(&self) -> bool {
        self.state.borrow().client.is_some()
    }

    /// `IsAnythingRunningOrStarting`: their saves are in use, or about to be.
    pub fn is_anything_running_or_starting(&self) -> bool {
        let state = self.state.borrow();
        !state.servers.is_empty()
            || state.client.is_some()
            || state.client_launching
            || !state.launching.is_empty()
            || !state.background_starts.is_empty()
            || !state.held_starts.is_empty()
            || !state.starting_processes.is_empty()
            || !state.sequences.is_empty()
            || !state.restarts_pending.is_empty()
    }

    /// `IsCountdownRunning`.
    pub fn is_countdown_running(&self, instance: i32) -> bool {
        self.state.borrow().countdown_instances.contains(&instance)
    }

    /// `GetAutomaticRestartsPause`: when the automatic restarts of the instance resume, `None` when not paused.
    pub fn automatic_restarts_pause(&self, instance: i32) -> Option<DateTime<Utc>> {
        let now = self.now();
        self.state.borrow().paused_until.get(&instance).copied().filter(|&until| until > now)
    }

    /// `HasServerUpdate`.
    pub fn has_server_update(&self) -> bool {
        self.state.borrow().server_update.need_update()
    }

    /// `HasModListUpdates`.
    pub fn has_mod_list_updates(&self, mod_list: &ProfileRef) -> bool {
        self.state.borrow().mod_lists_need_update.contains(mod_list)
    }

    /// The crash guard allows one more automatic restart (`AllowCrashRestart`).
    pub(crate) fn allow_crash_restart(&self, instance: i32) -> bool {
        let now = self.now();
        self.state.borrow_mut().crash_guard.allow(instance, now)
    }

    /// Stops and disposes every watcher (`Dispose`).
    pub fn dispose(&self) {
        let (client, servers) = {
            let mut state = self.state.borrow_mut();
            (state.client.take(), state.servers.drain().map(|(_, s)| s).collect::<Vec<_>>())
        };
        if let Some(client) = client {
            client.dispose();
        }
        for server in servers {
            server.dispose();
        }
    }

    /// `UpdateRestartCountdown` of the settings.
    pub(crate) fn update_restart_countdown(&self) -> TimeDelta {
        self.config(|c| span(c.update_restart_countdown))
    }
}

#[cfg(test)]
mod tests;
