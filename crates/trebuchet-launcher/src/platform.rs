//! What the launcher needs from the world, behind small traits: processes, Steam, the server watchers (query, RCon,
//! game log), Discord webhooks, REST requests and the external IP. [`crate::system`] has the real implementations;
//! tests use fakes.
//!
//! The traits are `Send + Sync` so the dependencies can be built anywhere and moved to the launcher thread; their
//! async methods run on that thread only (`?Send` futures).

use async_trait::async_trait;
use std::any::Any;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use trebuchet_net::{GameLogLine, RconError, RconLogEntry, RconResponse, RestError, RestRequest, WebhookError};
use trebuchet_os::process::{
    LaunchedProcess, ProcessInfo, ProcessPriority, ProcessUsage, RealProcess, RealProcessQuery,
};
use trebuchet_steam::{PublishedMod, SteamProgress, SteamStatus, WorkshopChange};

/// A mod Steam could not install, and why (the error of the last backend tried).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModUpdateFailure {
    pub id: u64,
    pub reason: String,
}

/// A process to start (`ProcessStartInfo` with `UseShellExecute = false`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchSpec {
    /// The program.
    pub program: PathBuf,
    /// The command line after the program, as one text (Windows passes it as it is).
    pub arguments: String,
    /// The working directory.
    pub working_dir: PathBuf,
}

/// A process watched by its handle, so that a reused process id is never mistaken for it (`Process`).
pub trait WatchedProcess: Send + Sync {
    /// The process id.
    fn pid(&self) -> u32;
    /// The process has exited (`HasExitedSafe`).
    fn has_exited(&self) -> bool;
    /// Its exit code once it has exited, when known (`ExitCode`; not known for attached processes on some systems).
    fn exit_code(&self) -> Option<i64>;
}

/// Processes of the system (`Process`, `ProcessSafety`, `ITrebuchetOsSpecific`, `ConsoleControl`).
#[async_trait(?Send)]
pub trait ProcessOs: Send + Sync {
    /// Starts a process (`Process.Start`).
    fn spawn(&self, spec: &LaunchSpec) -> io::Result<LaunchedProcess>;
    /// Finds the real game or server process behind a launched one (`CatchClientChildProcess`,
    /// `CatchServerChildProcess`).
    async fn find_real_process(&self, query: &RealProcessQuery) -> Option<RealProcess>;
    /// Processes with this image name (`GetProcessesWithName`); empty on errors.
    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo>;
    /// One discovery pass for all requested images.
    fn processes_by_names(&self, names: &[&str]) -> Vec<ProcessInfo> {
        names.iter().flat_map(|name| self.processes_by_name(name)).collect()
    }
    /// Confirm the process still belongs to the same executable before attaching.
    fn matches_process(&self, candidate: &ProcessInfo) -> bool {
        candidate.executable.is_some() && self.processes_by_name(&candidate.name).iter().any(|p| p == candidate)
    }
    /// Opens a process to watch it (`Process.GetProcessById`); `None` when it is gone.
    fn open(&self, pid: u32) -> Option<Box<dyn WatchedProcess>>;
    /// The process runs (`IsPidAlive`).
    fn is_alive(&self, pid: u32) -> bool;
    /// `ProcessSafety.ProbeResponding` (may block up to 5 s: the real implementation runs it off the thread).
    async fn is_responding(&self, pid: u32) -> bool;
    /// `ProcessSafety.TryKill`: kills the process tree.
    async fn kill_tree(&self, pid: u32) -> io::Result<()>;
    /// `TryCloseMainWindow`: false when there is no window (nothing was sent).
    fn close_main_window(&self, pid: u32) -> bool;
    /// `ConsoleControl.IsAvailable`.
    fn ctrl_c_available(&self) -> bool;
    /// `ConsoleControl.TrySendCtrlCAsync`: true when the Ctrl+C was delivered.
    async fn send_ctrl_c(&self, pid: u32) -> bool;
    /// Memory and processor figures, `None` when the process is gone.
    fn usage(&self, pid: u32) -> Option<ProcessUsage>;
    /// `Launcher.ConfigureProcess`: priority and clamped affinity right after the start (nothing for priority 4).
    fn apply_process_settings(&self, pid: u32, priority: i32, affinity: u64) -> io::Result<()>;
    /// `ConanServerProcess.EnsureProcessSettings`: puts priority and affinity back; true when something changed.
    fn ensure_process_settings(&self, pid: u32, priority: ProcessPriority, affinity: u64) -> bool;
    /// `Environment.ProcessorCount`.
    fn processor_count(&self) -> usize;
}

/// The Steam service as the launcher uses it (`Steam.cs`).
#[async_trait(?Send)]
pub trait SteamService: Send + Sync {
    /// What Steam is busy with.
    fn status(&self) -> SteamStatus;
    /// The last progress of the running operation.
    fn progress(&self) -> SteamProgress;
    /// Details of the mods; empty when the Web API did not answer.
    async fn request_mod_details(&self, ids: &[u64], fresh: bool) -> Vec<PublishedMod>;
    /// Installs or updates mods (`Steam.UpdateMods`); the mods that failed, with the reason. `Err` when the update
    /// as a whole could not run (Steam busy, cancelled).
    async fn update_mods(&self, ids: &[u64]) -> Result<Vec<ModUpdateFailure>, String>;
    /// The build of the server on Steam, 0 without an answer (`GetSteamBuildId`).
    async fn steam_build_id(&self) -> Result<u32, String>;
    /// Installed server instances (`GetInstalledInstances`).
    fn installed_instances(&self) -> usize;
    /// The build installed in an instance (`GetInstanceBuildId`).
    fn instance_build_id(&self, instance: usize) -> u64;
    /// The copy of an instance matches instance 0 (`IsInstanceCopyCurrent`).
    fn is_instance_copy_current(&self, instance: usize) -> bool;
    /// `InvalidateInstanceCopies`.
    fn invalidate_instance_copies(&self, count: usize);
    /// Updates instance 0 and copies it to the others (`UpdateServerInstances`); `Ok(false)` when instance 0 could
    /// not be updated.
    async fn update_server_instances(&self, count: usize) -> Result<bool, String>;
    /// `ClearSteamCache`.
    fn clear_steam_cache(&self);
    /// `ClearModDetailsCache`.
    fn clear_mod_details_cache(&self);
    /// `EnsureModsCompatibleWithEdition`: an error names the mods that are wrong for the edition.
    async fn ensure_mods_compatible(&self, ids: &[u64]) -> Result<(), String>;
    /// The latest change note of a mod (`GetLatestModChange`).
    async fn latest_mod_change(&self, mod_id: u64) -> Option<WorkshopChange>;
}

/// The source query of a server (`SourceQueryReader`).
pub trait QueryReader {
    /// Takes the last answer (`Refresh`).
    fn refresh(&mut self);
    fn online(&self) -> bool;
    fn players(&self) -> i32;
    fn max_players(&self) -> i32;
}

/// RCon of a server (`IRcon`).
#[async_trait(?Send)]
pub trait RconClient {
    /// Sends a command and reads its answer (`Send`).
    async fn send(&self, command: &str) -> Result<RconResponse, RconError>;
}

/// Receives the lines of a game log.
pub type LogSink = std::sync::Arc<dyn Fn(GameLogLine) + Send + Sync>;
/// Receives the RCon answers for the console.
pub type RconSink = std::sync::Arc<dyn Fn(RconLogEntry) + Send + Sync>;

/// Builds what watches a server (the network part of `ConanProcessBuilder.BuildServer`).
pub trait WatcherFactory: Send + Sync {
    /// The started query of 127.0.0.1:`port` (1500 ms timeout, every 2000 ms); an invalid port is never queried.
    fn query(&self, port: i32) -> Box<dyn QueryReader>;
    /// RCon to 127.0.0.1:`port`, `None` for an invalid port.
    fn rcon(&self, instance: i32, port: i32, password: &str, sink: RconSink) -> Option<Rc<dyn RconClient>>;
    /// Starts following the game log (from its beginning or its last 64 KiB); dropping the value stops it.
    fn log_reader(&self, instance: i32, path: &Path, from_beginning: bool, sink: LogSink) -> Box<dyn Any>;
}

/// Discord webhooks (`DiscordWebHooks`, `SequenceActionDiscordWebHook`).
#[async_trait(?Send)]
pub trait Notifier: Send + Sync {
    /// Sends `message` (already expanded) to every valid webhook of the text `webhooks`; errors are collected.
    async fn notify(
        &self,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        timestamp: bool,
    ) -> Result<(), String>;
    /// One message to one webhook of a sequence action (at most 30 s; empty and invalid URLs are errors).
    async fn send_sequence_message(&self, url: &str, message: &str) -> Result<(), WebhookError>;
}

/// REST requests of the sequences (`SequenceActionSendRESTQuery`).
#[async_trait(?Send)]
pub trait RestClient: Send + Sync {
    /// Sends the request; the status of a 2xx answer.
    async fn send(&self, request: &RestRequest) -> Result<u16, RestError>;
}

/// The public IP of this machine (`ExternalIpProvider`).
#[async_trait(?Send)]
pub trait ExternalIp: Send + Sync {
    /// The last known address, empty when never found.
    fn cached(&self) -> String;
    /// Asks again (with `force`) or returns the cached address.
    async fn get(&self, force: bool) -> String;
}
