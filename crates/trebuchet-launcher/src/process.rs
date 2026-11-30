//! The watchers of a running server and of the game client (port of `Processes/ConanServerProcess.cs`,
//! `ConanClientProcess.cs` and the stats of `ProcessStatsLight`).
//!
//! A watcher lives on the launcher thread. Its state changes when the tick refreshes it, or when a stop, restart or
//! kill is asked for; every change of the server state is sent as a [`StateEvent`] (the C# `StateChanged` event),
//! handled by the launcher in order.

use crate::clock::Clock;
use crate::platform::{ProcessOs, QueryReader, RconClient, WatchedProcess};
use crate::state::{ProcessState, instance_label};
use chrono::{DateTime, TimeDelta, Utc};
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::mpsc;
use tracing::{info, warn};
use trebuchet_ini::ServerInfos;
use trebuchet_os::process::{ProcessPriority, ProcessUsage};

/// Time a server gets after a stop request to save and exit before the next, harder way is tried (`ShutdownGrace`).
pub const SHUTDOWN_GRACE: TimeDelta = TimeDelta::minutes(3);
/// Ctrl+C is answered at once or not at all (`CtrlCGrace`).
pub const CTRL_C_GRACE: TimeDelta = TimeDelta::seconds(45);
/// The last way of the stop chain (`ShutdownStepKill`).
const SHUTDOWN_STEP_KILL: u8 = 4;

/// A change of the state of a server (`StateChanged`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateEvent {
    pub instance: i32,
    pub state: ProcessState,
    /// `Infos.Title`.
    pub title: String,
    pub pid: u32,
}

/// Memory and processor figures of a process for the dashboard (`ProcessStatsLight`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ProcessStats {
    pub pid: u32,
    /// Processor use over the last refresh, in percent of all processors.
    pub cpu_percent: f64,
    /// Working set in bytes.
    pub memory: u64,
    /// Peak working set in bytes.
    pub peak_memory: u64,
}

/// Samples the processor time between two refreshes.
#[derive(Debug, Default)]
struct StatsSampler {
    last: Option<(Instant, std::time::Duration)>,
    stats: ProcessStats,
}

impl StatsSampler {
    fn sample(&mut self, pid: u32, usage: Option<ProcessUsage>, processors: usize) {
        let Some(usage) = usage else {
            self.stats = ProcessStats { pid, ..ProcessStats::default() };
            self.last = None;
            return;
        };
        let now = Instant::now();
        let cpu_percent = match self.last {
            Some((at, cpu)) => trebuchet_os::process::cpu_percent(cpu, usage.cpu_time, now - at, processors),
            None => 0.0,
        };
        self.last = Some((now, usage.cpu_time));
        self.stats = ProcessStats {
            pid,
            cpu_percent,
            memory: usage.working_set,
            peak_memory: usage.peak_working_set.max(self.stats.peak_memory).max(usage.working_set),
        };
    }
}

struct ServerInner {
    state: ProcessState,
    max_players: i32,
    players: i32,
    online: bool,
    request_restart: bool,
    kill_zombies: bool,
    zombie_check_seconds: i32,
    last_response: DateTime<Utc>,
    shutdown_call_time: DateTime<Utc>,
    shutdown_step: u8,
    hang_reported: bool,
    disposed: bool,
    query: Option<Box<dyn QueryReader>>,
    log_reader: Option<Box<dyn Any>>,
    stats: StatsSampler,
}

/// The watcher of a running server (`ConanServerProcess`).
pub struct ServerProcess {
    pid: u32,
    start_utc: DateTime<Utc>,
    infos: ServerInfos,
    label: String,
    os: Arc<dyn ProcessOs>,
    clock: Arc<dyn Clock>,
    watched: Option<Box<dyn WatchedProcess>>,
    rcon: RefCell<Option<Rc<dyn RconClient>>>,
    step_failed: Rc<Cell<bool>>,
    last_kill_error: Rc<RefCell<Option<String>>>,
    events: mpsc::UnboundedSender<StateEvent>,
    inner: RefCell<ServerInner>,
}

/// What a new [`ServerProcess`] is made of (the result of `ConanProcessBuilder.BuildServer`).
pub struct ServerParts {
    pub pid: u32,
    pub start_utc: DateTime<Utc>,
    pub infos: ServerInfos,
    pub query: Box<dyn QueryReader>,
    pub rcon: Option<Rc<dyn RconClient>>,
    pub log_reader: Option<Box<dyn Any>>,
}

impl ServerProcess {
    /// A watcher in the state `RUNNING`, its last response now.
    pub fn new(
        parts: ServerParts,
        os: Arc<dyn ProcessOs>,
        clock: Arc<dyn Clock>,
        events: mpsc::UnboundedSender<StateEvent>,
    ) -> Self {
        let now = clock.now_utc();
        let watched = os.open(parts.pid);
        Self {
            pid: parts.pid,
            start_utc: parts.start_utc,
            label: instance_label(parts.infos.instance, &parts.infos.title),
            infos: parts.infos,
            os,
            clock,
            watched,
            rcon: RefCell::new(parts.rcon),
            step_failed: Rc::new(Cell::new(false)),
            last_kill_error: Rc::new(RefCell::new(None)),
            events,
            inner: RefCell::new(ServerInner {
                state: ProcessState::Running,
                max_players: 0,
                players: 0,
                online: false,
                request_restart: false,
                kill_zombies: false,
                zombie_check_seconds: 0,
                last_response: now,
                shutdown_call_time: DateTime::<Utc>::MIN_UTC,
                shutdown_step: 0,
                hang_reported: false,
                disposed: false,
                query: Some(parts.query),
                log_reader: parts.log_reader,
                stats: StatsSampler::default(),
            }),
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn instance(&self) -> i32 {
        self.infos.instance
    }

    pub fn infos(&self) -> &ServerInfos {
        &self.infos
    }

    pub fn start_utc(&self) -> DateTime<Utc> {
        self.start_utc
    }

    pub fn state(&self) -> ProcessState {
        self.inner.borrow().state
    }

    pub fn players(&self) -> i32 {
        self.inner.borrow().players
    }

    pub fn max_players(&self) -> i32 {
        self.inner.borrow().max_players
    }

    pub fn online(&self) -> bool {
        self.inner.borrow().online
    }

    /// The stop under way is a restart (`RequestRestart`).
    pub fn request_restart(&self) -> bool {
        self.inner.borrow().request_restart
    }

    pub fn rcon(&self) -> Option<Rc<dyn RconClient>> {
        self.rcon.borrow().clone()
    }

    /// The error of the last kill that failed (`LastKillError`).
    pub fn last_kill_error(&self) -> Option<String> {
        self.last_kill_error.borrow().clone()
    }

    /// The figures of the last refresh.
    pub fn stats(&self) -> ProcessStats {
        self.inner.borrow().stats.stats
    }

    /// `KillZombies` and `ZombieCheckSeconds` of the save, set by every tick.
    pub fn set_zombie_settings(&self, kill_zombies: bool, zombie_check_seconds: i32) {
        let mut inner = self.inner.borrow_mut();
        inner.kill_zombies = kill_zombies;
        inner.zombie_check_seconds = zombie_check_seconds;
    }

    /// The process has exited (`HasExitedSafe`).
    pub fn has_exited(&self) -> bool {
        match &self.watched {
            Some(watched) => watched.has_exited(),
            None => !self.os.is_alive(self.pid),
        }
    }

    /// The exit code, when known.
    pub fn exit_code(&self) -> Option<i64> {
        self.watched.as_ref().and_then(|w| w.exit_code())
    }

    fn set_state(&self, state: ProcessState) {
        let changed = {
            let mut inner = self.inner.borrow_mut();
            if inner.state == state {
                false
            } else {
                inner.state = state;
                true
            }
        };
        if changed {
            let _ = self.events.send(StateEvent {
                instance: self.infos.instance,
                state,
                title: self.infos.title.clone(),
                pid: self.pid,
            });
        }
    }

    /// Releases the query, the log reader and RCon (`Dispose`). Nothing is refreshed or sent afterwards.
    pub fn dispose(&self) {
        let (query, log_reader) = {
            let mut inner = self.inner.borrow_mut();
            if inner.disposed {
                return;
            }
            inner.disposed = true;
            (inner.query.take(), inner.log_reader.take())
        };
        drop(query);
        drop(log_reader);
        // One RCon client per server run: without this every restart leaked an open socket.
        self.rcon.borrow_mut().take();
    }

    pub fn is_disposed(&self) -> bool {
        self.inner.borrow().disposed
    }

    /// Updates the state from the process and the query (`RefreshAsync`).
    pub async fn refresh(&self) {
        if self.is_disposed() {
            return;
        }
        let exited = self.has_exited();
        // Responding can block up to 5 s: probed off the thread by the real implementation.
        let responding = !exited && self.os.is_responding(self.pid).await;
        if self.is_disposed() {
            return;
        }
        let now = self.clock.now_utc();
        let processors = self.os.processor_count();
        let usage = if exited { None } else { self.os.usage(self.pid) };
        let state = {
            let mut inner = self.inner.borrow_mut();
            if responding {
                inner.last_response = now;
                if inner.hang_reported {
                    info!("Server {} responds again", self.label);
                }
                inner.hang_reported = false;
            }
            if let Some(query) = inner.query.as_mut() {
                query.refresh();
                let (online, max_players, players) = (query.online(), query.max_players(), query.players());
                inner.online = online;
                inner.max_players = max_players;
                inner.players = players;
            }
            inner.stats.sample(self.pid, usage, processors);
            inner.state
        };
        match state {
            ProcessState::New => {
                if !exited {
                    self.set_state(ProcessState::Running);
                }
            }
            ProcessState::Running => {
                if exited {
                    self.set_state(ProcessState::Crashed);
                } else {
                    if self.online() {
                        self.set_state(ProcessState::Online);
                    }
                    if !responding {
                        self.zombie_check();
                    }
                }
            }
            ProcessState::Online => {
                if exited {
                    self.set_state(ProcessState::Crashed);
                } else if !responding {
                    self.zombie_check();
                }
            }
            ProcessState::Stopping => {
                if exited {
                    self.set_state(ProcessState::Stopped);
                } else {
                    self.send_shutdown();
                }
            }
            ProcessState::Failed => self.set_state(ProcessState::Crashed),
            ProcessState::Crashed | ProcessState::Stopped => {}
        }
    }

    /// A server that does not respond for `ZombieCheckSeconds` is killed when `KillZombies` is on, else only reported
    /// (`ZombieCheck`).
    fn zombie_check(&self) {
        let now = self.clock.now_utc();
        {
            let mut inner = self.inner.borrow_mut();
            if inner.last_response + TimeDelta::seconds(i64::from(inner.zombie_check_seconds)) >= now {
                return;
            }
            if !inner.kill_zombies {
                // Without the kill a hung server keeps running: reporting it as crashed made Trebuchet start a second
                // server on the same save. It is only reported.
                if !inner.hang_reported {
                    warn!(
                        "Server {} does not respond for {} s, it is not killed (kill zombies is off)",
                        self.label, inner.zombie_check_seconds
                    );
                }
                inner.hang_reported = true;
                return;
            }
        }
        self.set_state(ProcessState::Crashed);
        self.spawn_kill();
    }

    fn spawn_kill(&self) {
        if self.is_disposed() {
            return;
        }
        let os = self.os.clone();
        let pid = self.pid;
        let error = self.last_kill_error.clone();
        tokio::task::spawn_local(async move {
            if let Err(e) = os.kill_tree(pid).await {
                *error.borrow_mut() = Some(e.to_string());
            }
        });
    }

    /// Kills the server (`KillAsync`): it is stopping, only the kill is repeated from now on.
    pub async fn kill(&self) {
        {
            let inner = self.inner.borrow();
            if inner.disposed || matches!(inner.state, ProcessState::Stopped | ProcessState::Crashed) {
                return;
            }
        }
        self.set_state(ProcessState::Stopping);
        {
            let mut inner = self.inner.borrow_mut();
            // Make sure the regular shutdown path cannot fire again after a kill (only the kill is repeated).
            inner.shutdown_step = SHUTDOWN_STEP_KILL - 1;
            inner.shutdown_call_time = self.clock.now_utc();
        }
        if self.is_disposed() {
            return;
        }
        if let Err(e) = self.os.kill_tree(self.pid).await {
            *self.last_kill_error.borrow_mut() = Some(e.to_string());
        }
    }

    /// Asks the server to stop (`StopAsync`).
    pub fn stop(&self) {
        let state = self.state();
        if state.is_stopping() || !state.is_running() {
            return;
        }
        self.set_state(ProcessState::Stopping);
        self.send_shutdown();
    }

    /// Asks the server to stop to be started again (`RestartAsync`).
    pub fn restart(&self) {
        let state = self.state();
        if state.is_stopping() || !state.is_running() {
            return;
        }
        self.set_state(ProcessState::Stopping);
        self.inner.borrow_mut().request_restart = true;
        self.send_shutdown();
    }

    /// The stop under way is no restart any more: the server stays down once it exited. True when a restart was
    /// asked for.
    pub fn cancel_restart(&self) -> bool {
        std::mem::take(&mut self.inner.borrow_mut().request_restart)
    }

    /// Puts priority and affinity back when the server changed them (`EnsureProcessSettings`).
    pub fn ensure_process_settings(&self, priority: ProcessPriority, affinity: u64) -> bool {
        if self.is_disposed() || self.has_exited() {
            return false;
        }
        self.os.ensure_process_settings(self.pid, priority, affinity)
    }

    /// Stops the server, from the gentlest way to the hardest (`SendShutdown`): Ctrl+C on its console, the RCon
    /// `shutdown` command, closing its window, then kill. Each way that was delivered gets [`SHUTDOWN_GRACE`] (Ctrl+C
    /// [`CTRL_C_GRACE`]); a way that could not be delivered hands over at once.
    fn send_shutdown(&self) {
        let now = self.clock.now_utc();
        {
            let mut inner = self.inner.borrow_mut();
            let grace = if inner.shutdown_step == 1 { CTRL_C_GRACE } else { SHUTDOWN_GRACE };
            if inner.shutdown_step > 0 && !self.step_failed.get() && now - inner.shutdown_call_time < grace {
                return;
            }
            inner.shutdown_call_time = now;
        }
        self.step_failed.set(false);
        loop {
            let step = {
                let mut inner = self.inner.borrow_mut();
                inner.shutdown_step = inner.shutdown_step.saturating_add(1);
                inner.shutdown_step
            };
            match step {
                1 => {
                    if !self.os.ctrl_c_available() {
                        continue;
                    }
                    info!("Stopping server {}: sending Ctrl+C to its console", self.label);
                    let os = self.os.clone();
                    let (pid, label, failed) = (self.pid, self.label.clone(), self.step_failed.clone());
                    tokio::task::spawn_local(async move {
                        if os.send_ctrl_c(pid).await {
                            info!("Stopping server {label}: Ctrl+C delivered");
                            return;
                        }
                        // Not delivered: the next refresh goes on with the next way instead of waiting.
                        info!("Stopping server {label}: Ctrl+C could not be delivered, trying the next way");
                        failed.set(true);
                    });
                    return;
                }
                2 => {
                    let Some(rcon) = self.rcon() else { continue };
                    info!("Stopping server {}: RCon shutdown sent", self.label);
                    let (label, failed) = (self.label.clone(), self.step_failed.clone());
                    tokio::task::spawn_local(async move {
                        match rcon.send("shutdown").await {
                            Ok(response) if response.error.is_none() => return,
                            Ok(response) => {
                                warn!("RCon shutdown of server {label} failed: {}", response.response);
                            }
                            Err(error) => warn!("RCon shutdown of server {label} failed: {error}"),
                        }
                        failed.set(true);
                    });
                    return;
                }
                3 => {
                    let closed = !self.is_disposed() && self.os.close_main_window(self.pid);
                    // Console servers have no main window: nothing was sent.
                    if !closed {
                        continue;
                    }
                    info!("Stopping server {}: window close sent", self.label);
                    return;
                }
                _ => {
                    self.inner.borrow_mut().shutdown_step = SHUTDOWN_STEP_KILL;
                    warn!("Stopping server {}: it did not exit, killing it", self.label);
                    self.spawn_kill();
                    return;
                }
            }
        }
    }
}

/// The watcher of the game client (`ConanClientProcess`).
pub struct ClientProcess {
    pid: u32,
    start_utc: DateTime<Utc>,
    os: Arc<dyn ProcessOs>,
    watched: Option<Box<dyn WatchedProcess>>,
    state: Cell<ProcessState>,
    disposed: Cell<bool>,
    stats: RefCell<StatsSampler>,
}

impl ClientProcess {
    /// A watcher in the state `RUNNING`.
    pub fn new(pid: u32, start_utc: DateTime<Utc>, os: Arc<dyn ProcessOs>) -> Self {
        let watched = os.open(pid);
        Self {
            pid,
            start_utc,
            os,
            watched,
            state: Cell::new(ProcessState::Running),
            disposed: Cell::new(false),
            stats: RefCell::new(StatsSampler::default()),
        }
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn start_utc(&self) -> DateTime<Utc> {
        self.start_utc
    }

    pub fn state(&self) -> ProcessState {
        self.state.get()
    }

    pub fn stats(&self) -> ProcessStats {
        self.stats.borrow().stats
    }

    fn has_exited(&self) -> bool {
        match &self.watched {
            Some(watched) => watched.has_exited(),
            None => !self.os.is_alive(self.pid),
        }
    }

    pub fn dispose(&self) {
        self.disposed.set(true);
    }

    /// `RefreshAsync`: running → crashed and stopping → stopped once the process exited.
    pub async fn refresh(&self) {
        if self.disposed.get() {
            return;
        }
        let exited = self.has_exited();
        let usage = if exited { None } else { self.os.usage(self.pid) };
        self.stats.borrow_mut().sample(self.pid, usage, self.os.processor_count());
        match self.state.get() {
            ProcessState::Running if exited => self.state.set(ProcessState::Crashed),
            ProcessState::Stopping if exited => self.state.set(ProcessState::Stopped),
            _ => {}
        }
    }

    /// `KillAsync`.
    pub async fn kill(&self) {
        if self.disposed.get() || matches!(self.state.get(), ProcessState::Stopped | ProcessState::Crashed) {
            return;
        }
        self.state.set(ProcessState::Stopping);
        if let Err(error) = self.os.kill_tree(self.pid).await {
            warn!("Could not kill the game client: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeOs, FakeQuery, FakeRcon, clock};
    use std::time::Duration;

    fn server(
        os: &Arc<FakeOs>,
        rcon: Option<Rc<dyn RconClient>>,
        query: FakeQuery,
    ) -> (Rc<ServerProcess>, mpsc::UnboundedReceiver<StateEvent>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let pid = os.add_process("ConanSandboxServer-Win64-Shipping.exe", None);
        let parts = ServerParts {
            pid,
            start_utc: Utc::now(),
            infos: ServerInfos { instance: 0, title: "Exiles".into(), ..Default::default() },
            query: Box::new(query),
            rcon,
            log_reader: None,
        };
        (Rc::new(ServerProcess::new(parts, os.clone(), clock(), tx)), rx)
    }

    fn states(rx: &mut mpsc::UnboundedReceiver<StateEvent>) -> Vec<ProcessState> {
        let mut states = Vec::new();
        while let Ok(event) = rx.try_recv() {
            states.push(event.state);
        }
        states
    }

    async fn settle() {
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn online_then_crashed() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                let query = FakeQuery::default();
                let (server, mut rx) = server(&os, None, query.clone());
                server.refresh().await;
                assert_eq!(server.state(), ProcessState::Running);
                query.set(true, 3, 40);
                server.refresh().await;
                assert_eq!((server.state(), server.players(), server.max_players()), (ProcessState::Online, 3, 40));
                os.exit(server.pid());
                server.refresh().await;
                assert_eq!(server.state(), ProcessState::Crashed);
                assert_eq!(states(&mut rx), [ProcessState::Online, ProcessState::Crashed]);
            })
            .await;
    }

    /// ServerStopChecks: ways that cannot be delivered hand over at once.
    #[tokio::test(start_paused = true)]
    async fn undeliverable_stop_ways_hand_over_at_once() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                let (server, mut rx) = server(&os, None, FakeQuery::default());
                server.stop();
                settle().await;
                assert_eq!(os.kills(), [server.pid()], "no Ctrl+C, no RCon, no window: killed at once");
                os.exit(server.pid());
                server.refresh().await;
                assert_eq!(server.state(), ProcessState::Stopped);
                assert_eq!(states(&mut rx), [ProcessState::Stopping, ProcessState::Stopped]);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn stop_chain_with_grace_times() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                os.set_ctrl_c(true, true);
                let rcon = FakeRcon::new();
                let (server, _rx) = server(&os, Some(rcon.clone()), FakeQuery::default());
                server.restart();
                settle().await;
                assert!(server.request_restart());
                assert_eq!(os.ctrl_c_sent(), [server.pid()]);
                tokio::time::advance(Duration::from_secs(44)).await;
                server.refresh().await;
                settle().await;
                assert!(rcon.sent().is_empty(), "Ctrl+C gets 45 s");
                tokio::time::advance(Duration::from_secs(2)).await;
                server.refresh().await;
                settle().await;
                assert_eq!(rcon.sent(), ["shutdown"]);
                tokio::time::advance(Duration::from_secs(179)).await;
                server.refresh().await;
                settle().await;
                assert!(os.kills().is_empty(), "RCon gets 3 minutes");
                tokio::time::advance(Duration::from_secs(2)).await;
                server.refresh().await;
                settle().await;
                assert_eq!(os.kills(), [server.pid()], "no window: killed");
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn failed_ctrl_c_and_rcon_hand_over() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                os.set_ctrl_c(true, false);
                let rcon = FakeRcon::new();
                rcon.fail(true);
                let (server, _rx) = server(&os, Some(rcon.clone()), FakeQuery::default());
                server.stop();
                settle().await;
                server.refresh().await;
                settle().await;
                assert_eq!(rcon.sent(), ["shutdown"], "a Ctrl+C that was not delivered goes on at once");
                server.refresh().await;
                settle().await;
                assert_eq!(os.kills(), [server.pid()], "a failed RCon shutdown goes on at once");
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn zombies_are_reported_or_killed() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                let (server, mut rx) = server(&os, None, FakeQuery::default());
                server.set_zombie_settings(false, 30);
                os.set_responding(server.pid(), false);
                tokio::time::advance(Duration::from_secs(31)).await;
                server.refresh().await;
                assert_eq!(server.state(), ProcessState::Running, "only reported without kill zombies");
                server.set_zombie_settings(true, 30);
                server.refresh().await;
                settle().await;
                assert_eq!(server.state(), ProcessState::Crashed);
                assert_eq!(os.kills(), [server.pid()]);
                assert_eq!(states(&mut rx), [ProcessState::Crashed]);
                server.kill().await;
                assert_eq!(os.kills().len(), 1, "a crashed server is not killed again by kill");
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn kill_repeats_only_the_kill() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let os = FakeOs::new();
                os.set_ctrl_c(true, true);
                os.set_kill_ignored(true);
                let (server, _rx) = server(&os, None, FakeQuery::default());
                server.kill().await;
                assert_eq!(server.state(), ProcessState::Stopping);
                assert_eq!(os.kills().len(), 1);
                server.refresh().await;
                settle().await;
                assert!(os.ctrl_c_sent().is_empty() && os.kills().len() == 1, "nothing within the grace");
                tokio::time::advance(Duration::from_secs(181)).await;
                server.refresh().await;
                settle().await;
                assert!(os.ctrl_c_sent().is_empty());
                assert_eq!(os.kills().len(), 2);
                server.dispose();
                server.refresh().await;
                assert!(server.rcon().is_none());
            })
            .await;
    }

    /// ServerStopChecks: a real server no stop request can reach is killed at once instead of after 3 minutes.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_real_process_without_stop_ways_is_killed_at_once() {
        tokio::task::LocalSet::new()
            .run_until(async {
                let spec = crate::platform::LaunchSpec {
                    program: "sleep".into(),
                    arguments: "60".into(),
                    working_dir: std::env::temp_dir(),
                };
                let launched = crate::system::spawn_process(&spec).unwrap();
                let (tx, _rx) = mpsc::unbounded_channel();
                let parts = ServerParts {
                    pid: launched.pid,
                    start_utc: Utc::now(),
                    infos: ServerInfos { instance: 0, query_port: 1, ..Default::default() },
                    query: Box::new(FakeQuery::default()),
                    rcon: None,
                    log_reader: None,
                };
                let os: Arc<dyn ProcessOs> = Arc::new(crate::system::SystemOs);
                let clock: Arc<dyn Clock> = Arc::new(crate::clock::SystemClock);
                let server = ServerProcess::new(parts, os, clock, tx);
                let started = Instant::now();
                server.stop();
                for _ in 0..40 {
                    if !trebuchet_os::process::is_pid_alive(launched.pid) {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    server.refresh().await;
                }
                assert!(!trebuchet_os::process::is_pid_alive(launched.pid));
                assert!(started.elapsed() < Duration::from_secs(10));
                server.refresh().await;
                assert_eq!(server.state(), ProcessState::Stopped);
            })
            .await;
    }

    #[tokio::test(start_paused = true)]
    async fn client_states() {
        let os = FakeOs::new();
        let pid = os.add_process("ConanSandbox.exe", None);
        let client = ClientProcess::new(pid, Utc::now(), os.clone());
        client.refresh().await;
        assert_eq!(client.state(), ProcessState::Running);
        client.kill().await;
        assert_eq!(client.state(), ProcessState::Stopping);
        os.exit(pid);
        client.refresh().await;
        assert_eq!(client.state(), ProcessState::Stopped);
    }
}
