//! Fakes of the platform traits for the tests of this crate: processes, query, RCon, Steam, webhooks, REST and the
//! external IP, all controllable from the test.

use crate::clock::{Clock, TokioClock};
use crate::platform::{
    ExternalIp, LaunchSpec, LogSink, Notifier, ProcessOs, QueryReader, RconClient, RconSink, RestClient, SteamService,
    WatchedProcess, WatcherFactory,
};
use async_trait::async_trait;
use chrono::{DateTime, FixedOffset, Utc};
use std::any::Any;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};
use trebuchet_core::constants::{FILE_SERVER_BIN, FILE_SERVER_PROXY_BIN, FOLDER_GAME_BINARIES};
use trebuchet_net::{RconError, RconResponse, RestError, RestRequest, WebhookError};
use trebuchet_os::process::{
    LaunchedProcess, ProcessInfo, ProcessPriority, ProcessSource, ProcessUsage, RealProcess, RealProcessQuery,
};
use trebuchet_steam::{PublishedMod, SteamProgress, SteamStatus, UgcFileStatus, WorkshopChange};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The clock of the tests: 2026-11-30 12:00 UTC, local time UTC+1, moving with tokio's (paused) time.
pub fn clock() -> Arc<dyn Clock> {
    Arc::new(TokioClock::new(base_time(), FixedOffset::east_opt(3600).expect("valid offset")))
}

/// Start of [`clock`].
pub fn base_time() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").expect("valid time").with_timezone(&Utc)
}

#[derive(Debug, Clone)]
struct FakeProcess {
    name: String,
    executable: Option<PathBuf>,
    start: SystemTime,
    alive: bool,
    responding: bool,
}

#[derive(Default)]
struct FakeOsState {
    snapshots: usize,
    next_pid: u32,
    processes: HashMap<u32, FakeProcess>,
    kills: Vec<u32>,
    kill_ignored: bool,
    ctrl_c_available: bool,
    ctrl_c_delivers: bool,
    ctrl_c_sent: Vec<u32>,
    spawned: Vec<LaunchSpec>,
    spawn_error: bool,
    no_shipping: bool,
    applied: Vec<(u32, i32, u64)>,
}

/// Processes that only exist in the test. Starting `ConanSandboxServer.exe` also starts its shipping process below
/// the instance folder, like the real proxy.
pub struct FakeOs {
    clock: Arc<dyn Clock>,
    state: Arc<Mutex<FakeOsState>>,
}

impl FakeOs {
    pub fn new() -> Arc<Self> {
        Self::with_clock(clock())
    }

    pub fn with_clock(clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self { clock, state: Arc::new(Mutex::new(FakeOsState { next_pid: 1000, ..Default::default() })) })
    }

    fn state(&self) -> MutexGuard<'_, FakeOsState> {
        lock(&self.state)
    }

    /// A running, responding process.
    pub fn add_process(&self, name: &str, executable: Option<PathBuf>) -> u32 {
        let start = SystemTime::from(self.clock.now_utc());
        self.add_process_started(name, executable, start)
    }

    pub fn add_process_started(&self, name: &str, executable: Option<PathBuf>, start: SystemTime) -> u32 {
        let mut state = self.state();
        state.next_pid += 1;
        let pid = state.next_pid;
        state
            .processes
            .insert(pid, FakeProcess { name: name.to_string(), executable, start, alive: true, responding: true });
        pid
    }

    pub fn snapshots(&self) -> usize {
        self.state().snapshots
    }

    pub fn exit(&self, pid: u32) {
        if let Some(process) = self.state().processes.get_mut(&pid) {
            process.alive = false;
        }
    }

    pub fn alive(&self, pid: u32) -> bool {
        self.state().processes.get(&pid).is_some_and(|p| p.alive)
    }

    pub fn set_responding(&self, pid: u32, responding: bool) {
        if let Some(process) = self.state().processes.get_mut(&pid) {
            process.responding = responding;
        }
    }

    pub fn set_ctrl_c(&self, available: bool, delivers: bool) {
        let mut state = self.state();
        state.ctrl_c_available = available;
        state.ctrl_c_delivers = delivers;
    }

    /// Kills are recorded but leave the process running.
    pub fn set_kill_ignored(&self, ignored: bool) {
        self.state().kill_ignored = ignored;
    }

    pub fn set_spawn_error(&self, fails: bool) {
        self.state().spawn_error = fails;
    }

    /// The server proxy starts no shipping process.
    pub fn set_no_shipping(&self, none: bool) {
        self.state().no_shipping = none;
    }

    pub fn kills(&self) -> Vec<u32> {
        self.state().kills.clone()
    }

    pub fn ctrl_c_sent(&self) -> Vec<u32> {
        self.state().ctrl_c_sent.clone()
    }

    pub fn spawned(&self) -> Vec<LaunchSpec> {
        self.state().spawned.clone()
    }

    pub fn applied_settings(&self) -> Vec<(u32, i32, u64)> {
        self.state().applied.clone()
    }

    /// The running processes with this name.
    pub fn running(&self, name: &str) -> Vec<u32> {
        let state = self.state();
        let mut pids: Vec<u32> = state
            .processes
            .iter()
            .filter(|(_, p)| p.alive && p.name.eq_ignore_ascii_case(name))
            .map(|(&pid, _)| pid)
            .collect();
        pids.sort_unstable();
        pids
    }
}

struct FakeWatched {
    state: Arc<Mutex<FakeOsState>>,
    pid: u32,
}

impl FakeWatched {
    fn alive(&self) -> bool {
        lock(&self.state).processes.get(&self.pid).is_some_and(|p| p.alive)
    }
}

impl WatchedProcess for FakeWatched {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn has_exited(&self) -> bool {
        !self.alive()
    }

    fn exit_code(&self) -> Option<i64> {
        (!self.alive()).then_some(0)
    }
}

struct FakeSource<'a>(&'a FakeOs);

impl ProcessSource for FakeSource<'_> {
    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo> {
        self.0.list(name)
    }

    fn is_alive(&self, pid: u32) -> bool {
        self.0.alive(pid)
    }
}

impl FakeOs {
    fn list(&self, name: &str) -> Vec<ProcessInfo> {
        let state = self.state();
        let mut list: Vec<ProcessInfo> = state
            .processes
            .iter()
            .filter(|(_, p)| p.alive && p.name.eq_ignore_ascii_case(name))
            .map(|(&pid, p)| ProcessInfo {
                pid,
                parent_pid: 0,
                name: p.name.clone(),
                executable: p.executable.clone(),
                start: Some(p.start),
            })
            .collect();
        list.sort_by_key(|p| p.pid);
        list
    }
}

#[async_trait(?Send)]
impl ProcessOs for FakeOs {
    fn spawn(&self, spec: &LaunchSpec) -> io::Result<LaunchedProcess> {
        if self.state().spawn_error {
            return Err(io::Error::new(io::ErrorKind::NotFound, "fake spawn error"));
        }
        self.state().spawned.push(spec.clone());
        let file_name = spec.program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let start = SystemTime::from(self.clock.now_utc());
        let pid = self.add_process_started(&file_name, Some(spec.program.clone()), start);
        if file_name.eq_ignore_ascii_case(FILE_SERVER_PROXY_BIN) && !self.state().no_shipping {
            // Joined like `AppPaths::instance_internal_binary` does.
            let folder = spec.program.parent().map(Path::to_path_buf).unwrap_or_default();
            let shipping = folder.join(FOLDER_GAME_BINARIES).join(FILE_SERVER_BIN);
            self.add_process_started(FILE_SERVER_BIN, Some(shipping), start);
            // The proxy goes away once the shipping process runs.
            self.exit(pid);
        }
        Ok(LaunchedProcess { pid, file_name, start: Some(start) })
    }

    async fn find_real_process(&self, query: &RealProcessQuery) -> Option<RealProcess> {
        trebuchet_os::process::find_real_process(query, &FakeSource(self)).await
    }

    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo> {
        self.state().snapshots += 1;
        self.list(name)
    }

    fn processes_by_names(&self, names: &[&str]) -> Vec<ProcessInfo> {
        self.state().snapshots += usize::from(!names.is_empty());
        names.iter().flat_map(|name| self.list(name)).collect()
    }

    fn matches_process(&self, candidate: &ProcessInfo) -> bool {
        self.list(&candidate.name).contains(candidate)
    }

    fn open(&self, pid: u32) -> Option<Box<dyn WatchedProcess>> {
        self.alive(pid).then(|| Box::new(FakeWatched { state: self.state.clone(), pid }) as _)
    }

    fn is_alive(&self, pid: u32) -> bool {
        self.alive(pid)
    }

    async fn is_responding(&self, pid: u32) -> bool {
        self.state().processes.get(&pid).is_some_and(|p| p.alive && p.responding)
    }

    async fn kill_tree(&self, pid: u32) -> io::Result<()> {
        let ignored = {
            let mut state = self.state();
            state.kills.push(pid);
            state.kill_ignored
        };
        if !ignored {
            self.exit(pid);
        }
        Ok(())
    }

    fn close_main_window(&self, _pid: u32) -> bool {
        false
    }

    fn ctrl_c_available(&self) -> bool {
        self.state().ctrl_c_available
    }

    async fn send_ctrl_c(&self, pid: u32) -> bool {
        let mut state = self.state();
        state.ctrl_c_sent.push(pid);
        state.ctrl_c_delivers
    }

    fn usage(&self, pid: u32) -> Option<ProcessUsage> {
        self.alive(pid).then_some(ProcessUsage {
            cpu_time: Duration::from_secs(1),
            working_set: 1 << 30,
            peak_working_set: 2 << 30,
        })
    }

    fn apply_process_settings(&self, pid: u32, priority: i32, affinity: u64) -> io::Result<()> {
        self.state().applied.push((pid, priority, affinity));
        Ok(())
    }

    fn ensure_process_settings(&self, _pid: u32, _priority: ProcessPriority, _affinity: u64) -> bool {
        false
    }

    fn processor_count(&self) -> usize {
        4
    }
}

/// A query whose answer the test sets.
#[derive(Debug, Clone, Default)]
pub struct FakeQuery(Arc<Mutex<(bool, i32, i32)>>);

impl FakeQuery {
    pub fn set(&self, online: bool, players: i32, max_players: i32) {
        *lock(&self.0) = (online, players, max_players);
    }
}

impl QueryReader for FakeQuery {
    fn refresh(&mut self) {}

    fn online(&self) -> bool {
        lock(&self.0).0
    }

    fn players(&self) -> i32 {
        lock(&self.0).1
    }

    fn max_players(&self) -> i32 {
        lock(&self.0).2
    }
}

/// RCon that records the commands.
#[derive(Default)]
pub struct FakeRcon {
    sent: Mutex<Vec<String>>,
    fails: Mutex<bool>,
}

impl FakeRcon {
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    pub fn fail(&self, fails: bool) {
        *lock(&self.fails) = fails;
    }

    pub fn sent(&self) -> Vec<String> {
        lock(&self.sent).clone()
    }
}

#[async_trait(?Send)]
impl RconClient for FakeRcon {
    async fn send(&self, command: &str) -> Result<RconResponse, RconError> {
        lock(&self.sent).push(command.to_string());
        if *lock(&self.fails) {
            return Err(RconError::Timeout);
        }
        Ok(RconResponse::new(1, format!("ok {command}")))
    }
}

/// Watchers whose query and RCon the test controls: one query per port, one RCon per instance.
#[derive(Default)]
pub struct FakeWatchers {
    queries: Mutex<HashMap<i32, FakeQuery>>,
    rcon: Mutex<HashMap<i32, Arc<Mutex<Vec<String>>>>>,
    rcon_fails: Arc<Mutex<bool>>,
    pub rcon_delay: Arc<Mutex<Duration>>,
    logs: Mutex<Vec<(i32, PathBuf, bool)>>,
}

impl FakeWatchers {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The query of a port (made when first asked).
    pub fn query(&self, port: i32) -> FakeQuery {
        lock(&self.queries).entry(port).or_default().clone()
    }

    /// The commands sent over the RCon of an instance.
    pub fn rcon_sent(&self, instance: i32) -> Vec<String> {
        lock(&self.rcon).get(&instance).map(|sent| lock(sent).clone()).unwrap_or_default()
    }

    pub fn set_rcon_fails(&self, fails: bool) {
        *lock(&self.rcon_fails) = fails;
    }

    pub fn logs(&self) -> Vec<(i32, PathBuf, bool)> {
        lock(&self.logs).clone()
    }
}

struct SharedRcon {
    sent: Arc<Mutex<Vec<String>>>,
    fails: Arc<Mutex<bool>>,
    delay: Arc<Mutex<Duration>>,
}

#[async_trait(?Send)]
impl RconClient for SharedRcon {
    async fn send(&self, command: &str) -> Result<RconResponse, RconError> {
        lock(&self.sent).push(command.to_string());
        let delay = *lock(&self.delay);
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if *lock(&self.fails) {
            return Err(RconError::Timeout);
        }
        Ok(RconResponse::new(1, format!("ok {command}")))
    }
}

impl WatcherFactory for FakeWatchers {
    fn query(&self, port: i32) -> Box<dyn QueryReader> {
        Box::new(FakeWatchers::query(self, port))
    }

    fn rcon(&self, instance: i32, port: i32, _password: &str, _sink: RconSink) -> Option<Rc<dyn RconClient>> {
        if !trebuchet_net::rcon::is_valid_port(port) {
            return None;
        }
        let sent = lock(&self.rcon).entry(instance).or_default().clone();
        Some(Rc::new(SharedRcon { sent, fails: self.rcon_fails.clone(), delay: self.rcon_delay.clone() }))
    }

    fn log_reader(&self, instance: i32, path: &Path, from_beginning: bool, _sink: LogSink) -> Box<dyn Any> {
        lock(&self.logs).push((instance, path.to_path_buf(), from_beginning));
        Box::new(())
    }
}

#[derive(Default)]
struct FakeSteamState {
    status: SteamStatus,
    details: Vec<PublishedMod>,
    no_answer: bool,
    build: u32,
    installed: usize,
    instance_builds: HashMap<usize, u64>,
    copies_current: bool,
    mod_updates: Vec<Vec<u64>>,
    server_updates: usize,
    update_fixes_mods: bool,
    /// Mods whose download fails.
    mod_update_failures: Vec<u64>,
    detail_requests: usize,
    detail_delay: Duration,
}

/// Steam with mods and builds the test sets.
pub struct FakeSteam(Mutex<FakeSteamState>);

impl FakeSteam {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(FakeSteamState {
            copies_current: true,
            update_fixes_mods: true,
            ..Default::default()
        })))
    }

    fn state(&self) -> MutexGuard<'_, FakeSteamState> {
        lock(&self.0)
    }

    pub fn set_status(&self, status: SteamStatus) {
        self.state().status = status;
    }

    /// Mods that Steam knows: `(id, title, up to date)`.
    pub fn set_mods(&self, mods: &[(u64, &str, bool)]) {
        self.state().details = mods
            .iter()
            .map(|&(id, title, up_to_date)| PublishedMod {
                status: UgcFileStatus::new(
                    id,
                    if up_to_date {
                        trebuchet_steam::UgcStatus::UpToDate
                    } else {
                        trebuchet_steam::UgcStatus::Updatable
                    },
                ),
                title: title.to_string(),
                preview_url: String::new(),
                time_updated: 1,
                has_workshop_file: true,
                content_id: 7,
                published_file_id: id,
                file_size: 1,
                creator_app_id: 440_900,
                consumer_app_id: 440_900,
                tags: Vec::new(),
            })
            .collect();
    }

    pub fn set_no_answer(&self, no_answer: bool) {
        self.state().no_answer = no_answer;
    }

    /// The Steam build, the installed instances and the build of every installed instance.
    pub fn set_builds(&self, steam: u32, installed: usize, instance_build: u64) {
        let mut state = self.state();
        state.build = steam;
        state.installed = installed;
        state.instance_builds = (0..installed).map(|i| (i, instance_build)).collect();
    }

    pub fn set_update_fixes_mods(&self, fixes: bool) {
        self.state().update_fixes_mods = fixes;
    }

    /// Mods whose download fails (they stay outdated).
    pub fn set_mod_update_failures(&self, ids: &[u64]) {
        self.state().mod_update_failures = ids.to_vec();
    }

    pub fn mod_updates(&self) -> Vec<Vec<u64>> {
        self.state().mod_updates.clone()
    }

    pub fn server_updates(&self) -> usize {
        self.state().server_updates
    }

    pub fn detail_requests(&self) -> usize {
        self.state().detail_requests
    }

    pub fn delay_details(&self, delay: Duration) {
        self.state().detail_delay = delay;
    }
}

#[async_trait(?Send)]
impl SteamService for FakeSteam {
    fn status(&self) -> SteamStatus {
        self.state().status
    }

    fn progress(&self) -> SteamProgress {
        SteamProgress::EMPTY
    }

    async fn request_mod_details(&self, ids: &[u64], _fresh: bool) -> Vec<PublishedMod> {
        let delay = {
            let mut state = self.state();
            state.detail_requests += 1;
            state.detail_delay
        };
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        let state = self.state();
        if state.no_answer {
            return Vec::new();
        }
        state.details.iter().filter(|m| ids.contains(&m.published_file_id)).cloned().collect()
    }

    async fn update_mods(&self, ids: &[u64]) -> Result<Vec<crate::platform::ModUpdateFailure>, String> {
        let mut state = self.state();
        state.mod_updates.push(ids.to_vec());
        if state.update_fixes_mods {
            let failures = state.mod_update_failures.clone();
            for detail in state
                .details
                .iter_mut()
                .filter(|m| ids.contains(&m.published_file_id) && !failures.contains(&m.published_file_id))
            {
                detail.status.status = trebuchet_steam::UgcStatus::UpToDate;
            }
        }
        Ok(ids
            .iter()
            .filter(|id| state.mod_update_failures.contains(id))
            .map(|&id| crate::platform::ModUpdateFailure { id, reason: "CDN refused".into() })
            .collect())
    }

    async fn steam_build_id(&self) -> Result<u32, String> {
        let state = self.state();
        if state.no_answer { Ok(0) } else { Ok(state.build) }
    }

    fn installed_instances(&self) -> usize {
        self.state().installed
    }

    fn instance_build_id(&self, instance: usize) -> u64 {
        self.state().instance_builds.get(&instance).copied().unwrap_or(0)
    }

    fn is_instance_copy_current(&self, _instance: usize) -> bool {
        self.state().copies_current
    }

    fn invalidate_instance_copies(&self, _count: usize) {
        self.state().copies_current = false;
    }

    async fn update_server_instances(&self, count: usize) -> Result<bool, String> {
        let mut state = self.state();
        state.server_updates += 1;
        let build = u64::from(state.build);
        state.installed = state.installed.max(count);
        state.instance_builds = (0..state.installed).map(|i| (i, build)).collect();
        state.copies_current = true;
        Ok(true)
    }

    fn clear_steam_cache(&self) {}

    fn clear_mod_details_cache(&self) {}

    async fn ensure_mods_compatible(&self, _ids: &[u64]) -> Result<(), String> {
        Ok(())
    }

    async fn latest_mod_change(&self, _mod_id: u64) -> Option<WorkshopChange> {
        None
    }
}

/// Webhooks that record what they would send: `(webhooks, message, username)`.
#[derive(Default)]
pub struct FakeNotifier {
    sent: Mutex<Vec<(String, String, Option<String>)>>,
    sequence: Mutex<Vec<(String, String)>>,
}

impl FakeNotifier {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn messages(&self) -> Vec<String> {
        lock(&self.sent).iter().map(|(_, message, _)| message.clone()).collect()
    }

    pub fn sent(&self) -> Vec<(String, String, Option<String>)> {
        lock(&self.sent).clone()
    }

    pub fn sequence_messages(&self) -> Vec<(String, String)> {
        lock(&self.sequence).clone()
    }
}

#[async_trait(?Send)]
impl Notifier for FakeNotifier {
    async fn notify(
        &self,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        _timestamp: bool,
    ) -> Result<(), String> {
        if message.trim().is_empty() || trebuchet_net::webhook::valid_webhooks(webhooks).is_empty() {
            return Ok(());
        }
        lock(&self.sent).push((webhooks.to_string(), message.to_string(), username.map(str::to_string)));
        Ok(())
    }

    async fn send_sequence_message(&self, url: &str, message: &str) -> Result<(), WebhookError> {
        if message.trim().is_empty() {
            return Ok(());
        }
        if url.is_empty() {
            return Err(WebhookError::EmptyUrl);
        }
        if !trebuchet_net::webhook::is_webhook_url(url) {
            return Err(WebhookError::InvalidUrl);
        }
        lock(&self.sequence).push((url.to_string(), message.to_string()));
        Ok(())
    }
}

/// REST that records the requests and answers with a status the test sets.
#[derive(Default)]
pub struct FakeRest {
    requests: Mutex<Vec<RestRequest>>,
    status: Mutex<Option<u16>>,
}

impl FakeRest {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn requests(&self) -> Vec<RestRequest> {
        lock(&self.requests).clone()
    }

    pub fn set_status(&self, status: u16) {
        *lock(&self.status) = Some(status);
    }
}

#[async_trait(?Send)]
impl RestClient for FakeRest {
    async fn send(&self, request: &RestRequest) -> Result<u16, RestError> {
        lock(&self.requests).push(request.clone());
        match *lock(&self.status) {
            Some(status) if !(200..300).contains(&status) => Err(RestError::Status { status, reason: "Bad".into() }),
            Some(status) => Ok(status),
            None => Ok(200),
        }
    }
}

/// An external IP the test sets.
#[derive(Default)]
pub struct FakeIp(Mutex<(String, String)>);

impl FakeIp {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The address the next `get` finds.
    pub fn set_next(&self, address: &str) {
        lock(&self.0).1 = address.to_string();
    }
}

#[async_trait(?Send)]
impl ExternalIp for FakeIp {
    fn cached(&self) -> String {
        lock(&self.0).0.clone()
    }

    async fn get(&self, _force: bool) -> String {
        let mut state = lock(&self.0);
        if !state.1.is_empty() {
            state.0 = state.1.clone();
        }
        state.0.clone()
    }
}

/// The fakes behind a launcher made by [`fake_deps`].
pub struct Fakes {
    pub os: Arc<FakeOs>,
    pub steam: Arc<FakeSteam>,
    pub watchers: Arc<FakeWatchers>,
    pub notifier: Arc<FakeNotifier>,
    pub rest: Arc<FakeRest>,
    pub ip: Arc<FakeIp>,
}

/// Launcher dependencies on fakes: `count` instances (all installed, build 100), the Enhanced edition, every folder
/// below `root`.
pub fn fake_deps(root: &Path, count: i32, auto_update: i32) -> (crate::LauncherDeps, crate::SettingsStore, Fakes) {
    let mut config =
        trebuchet_data::Config { server_instance_count: count, auto_update_status: auto_update, ..Default::default() };
    config.client_path = root.join("client").to_string_lossy().into_owned();
    let settings = crate::SettingsStore::new(config);
    let clock = clock();
    let fakes = Fakes {
        os: FakeOs::with_clock(clock.clone()),
        steam: FakeSteam::new(),
        watchers: FakeWatchers::new(),
        notifier: FakeNotifier::new(),
        rest: FakeRest::new(),
        ip: FakeIp::new(),
    };
    fakes.steam.set_builds(100, usize::try_from(count).unwrap_or(0), 100);
    let mut options = crate::LauncherOptions::new(trebuchet_core::GameEdition::Enhanced);
    options.default_profile_root = root.join("docs");
    options.default_data_root = root.join("data");
    options.temp_dir = root.join("temp");
    let deps = crate::LauncherDeps {
        settings: settings.clone(),
        options,
        clock,
        os: fakes.os.clone(),
        steam: fakes.steam.clone(),
        watchers: fakes.watchers.clone(),
        notifier: fakes.notifier.clone(),
        rest: fakes.rest.clone(),
        external_ip: fakes.ip.clone(),
    };
    (deps, settings, fakes)
}
