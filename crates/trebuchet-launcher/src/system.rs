//! The real implementations of the traits of [`crate::platform`]: processes through `trebuchet-os`, Steam through
//! `trebuchet-steam`, query, RCon, game log, webhooks, REST and the external IP through `trebuchet-net`.

use crate::platform::{
    ExternalIp, LaunchSpec, LogSink, Notifier, ProcessOs, QueryReader, RconClient, RconSink, RestClient, SteamService,
    WatchedProcess, WatcherFactory,
};
use async_trait::async_trait;
use std::any::Any;
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use trebuchet_net::{
    DiscordWebhookClient, ExternalIpProvider, LogReader, Rcon, RconError, RconResponse, RestError, RestExecutor,
    RestRequest, SourceQueryReader, WebhookError,
};
use trebuchet_os::process::{
    self as os_process, LaunchedProcess, ProcessHandle, ProcessInfo, ProcessPriority, ProcessUsage, RealProcess,
    RealProcessQuery, SystemProcesses,
};
use trebuchet_steam::{PublishedMod, Steam, SteamProgress, SteamStatus, WorkshopChange};

/// The processes of this system.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemOs;

struct SystemWatched {
    pid: u32,
    handle: Option<ProcessHandle>,
}

impl WatchedProcess for SystemWatched {
    fn pid(&self) -> u32 {
        self.pid
    }

    fn has_exited(&self) -> bool {
        match &self.handle {
            Some(handle) => handle.has_exited(),
            // Access denied on the handle: fall back to the process id.
            None => !os_process::is_pid_alive(self.pid),
        }
    }

    fn exit_code(&self) -> Option<i64> {
        self.handle.as_ref().and_then(ProcessHandle::exit_code).map(i64::from)
    }
}

/// Splits a command line at spaces outside double quotes; the quotes are removed (Unix only: Windows gets the line as
/// it is).
pub fn split_command_line(line: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut has_part = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has_part = true;
            }
            c if c.is_whitespace() && !quoted => {
                if has_part {
                    parts.push(std::mem::take(&mut current));
                    has_part = false;
                }
            }
            c => {
                current.push(c);
                has_part = true;
            }
        }
    }
    if has_part {
        parts.push(current);
    }
    parts
}

/// Starts a process with the working directory and arguments of `spec`, without waiting for it.
pub fn spawn_process(spec: &LaunchSpec) -> io::Result<LaunchedProcess> {
    let mut command = std::process::Command::new(&spec.program);
    command.current_dir(&spec.working_dir);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.raw_arg(&spec.arguments);
    }
    #[cfg(not(windows))]
    command.args(split_command_line(&spec.arguments));
    let mut child = command.spawn()?;
    let pid = child.id();
    let start = ProcessHandle::open(pid).ok().flatten().and_then(|handle| handle.start_time());
    // Nobody waits for the game: on Unix a thread reaps it when it exits, on Windows the handle is just closed.
    #[cfg(unix)]
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    #[cfg(not(unix))]
    let _ = child.try_wait();
    let file_name = spec.program.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(LaunchedProcess { pid, file_name, start })
}

#[async_trait(?Send)]
impl ProcessOs for SystemOs {
    fn spawn(&self, spec: &LaunchSpec) -> io::Result<LaunchedProcess> {
        spawn_process(spec)
    }

    async fn find_real_process(&self, query: &RealProcessQuery) -> Option<RealProcess> {
        os_process::find_real_process(query, &SystemProcesses).await
    }

    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo> {
        os_process::processes_by_name(name).unwrap_or_default()
    }

    fn processes_by_names(&self, names: &[&str]) -> Vec<ProcessInfo> {
        os_process::processes_by_names(names).unwrap_or_default()
    }

    fn matches_process(&self, candidate: &ProcessInfo) -> bool {
        os_process::matches_process(candidate)
    }

    fn open(&self, pid: u32) -> Option<Box<dyn WatchedProcess>> {
        match ProcessHandle::open(pid) {
            Ok(Some(handle)) => Some(Box::new(SystemWatched { pid, handle: Some(handle) })),
            Ok(None) => None,
            Err(_) => os_process::is_pid_alive(pid).then(|| Box::new(SystemWatched { pid, handle: None }) as _),
        }
    }

    fn is_alive(&self, pid: u32) -> bool {
        os_process::is_pid_alive(pid)
    }

    async fn is_responding(&self, pid: u32) -> bool {
        tokio::task::spawn_blocking(move || os_process::is_responding(pid)).await.unwrap_or(false)
    }

    async fn kill_tree(&self, pid: u32) -> io::Result<()> {
        tokio::task::spawn_blocking(move || os_process::kill_process_tree(pid))
            .await
            .unwrap_or_else(|error| Err(io::Error::other(error.to_string())))
    }

    fn close_main_window(&self, pid: u32) -> bool {
        os_process::close_main_window(pid)
    }

    fn ctrl_c_available(&self) -> bool {
        trebuchet_os::ctrl_c::is_available()
    }

    async fn send_ctrl_c(&self, pid: u32) -> bool {
        trebuchet_os::ctrl_c::send_ctrl_c_async(pid).await.delivered()
    }

    fn usage(&self, pid: u32) -> Option<ProcessUsage> {
        os_process::process_usage(pid)
    }

    fn apply_process_settings(&self, pid: u32, priority: i32, affinity: u64) -> io::Result<()> {
        os_process::apply_process_settings(pid, priority, affinity)
    }

    fn ensure_process_settings(&self, pid: u32, priority: ProcessPriority, affinity: u64) -> bool {
        os_process::ensure_process_settings(pid, priority, affinity)
    }

    fn processor_count(&self) -> usize {
        os_process::processor_count()
    }
}

/// Links and copies of the server instances for the Steam service, through `trebuchet-os` (junctions on Windows, the
/// copy engine): what the GUI and Boulder give `Steam::with_steamroom`.
pub struct OsInstanceFs;

#[async_trait::async_trait]
impl trebuchet_steam::InstanceFs for OsInstanceFs {
    fn is_directory_link(&self, path: &Path) -> io::Result<bool> {
        #[cfg(windows)]
        return trebuchet_os::links::junction::exists(path);
        #[cfg(not(windows))]
        trebuchet_os::links::is_link(path)
    }

    fn remove_link(&self, path: &std::path::Path) -> io::Result<()> {
        trebuchet_os::links::remove_directory_link(path)
    }

    async fn deep_copy(
        &self,
        from: &std::path::Path,
        to: &std::path::Path,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> io::Result<()> {
        trebuchet_os::copy::copy_directory(from, to, cancel.clone(), Default::default()).await.map_err(|e| match e {
            trebuchet_os::copy::CopyError::Io(e) => e,
            other => io::Error::other(other.to_string()),
        })
    }
}

/// The Steam service of `trebuchet-steam`.
#[derive(Debug, Clone)]
pub struct SteamAdapter(pub Arc<Steam>);

/// Verification stops at the first incomplete stage. Mod downloads have individual results.
#[derive(Debug)]
pub enum FileVerification<E = trebuchet_steam::SteamError> {
    Busy,
    CacheFailed(io::Error),
    /// Steam returns no detail for a failed or cancelled download of instance zero.
    ServerFailed(Option<E>),
    Finished(crate::ModUpdateReport),
}

impl<E> FileVerification<E> {
    pub fn succeeded(&self) -> bool {
        matches!(self, Self::Finished(mods) if mods.ran() && mods.failed.is_empty()
            && mods.skipped_running.is_empty() && mods.skipped_client.is_empty())
    }
}

impl crate::LauncherHandle {
    /// Keep the shared service's cache and copy errors typed for the window.
    pub async fn verify_files_report(&self, steam: Arc<Steam>) -> Result<FileVerification, crate::LauncherError> {
        self.call(move |launcher| async move {
            launcher.verify_stages(|| steam.clear_steam_cache(), |count| steam.update_server_instances(count)).await
        })
        .await
    }
}

#[async_trait(?Send)]
impl SteamService for SteamAdapter {
    fn status(&self) -> SteamStatus {
        self.0.status()
    }

    fn progress(&self) -> SteamProgress {
        self.0.progress().last()
    }

    async fn request_mod_details(&self, ids: &[u64], fresh: bool) -> Vec<PublishedMod> {
        self.0.request_mod_details(ids, fresh).await
    }

    async fn update_mods(&self, ids: &[u64]) -> Result<Vec<crate::platform::ModUpdateFailure>, String> {
        let outcomes = self.0.update_mods(ids).await.map_err(|error| error.to_string())?;
        Ok(outcomes
            .into_iter()
            .filter_map(|outcome| {
                let reason = outcome.result.err()?.to_string();
                Some(crate::platform::ModUpdateFailure { id: outcome.published_file_id, reason })
            })
            .collect())
    }

    async fn steam_build_id(&self) -> Result<u32, String> {
        self.0.get_steam_build_id().await.map_err(|error| error.to_string())
    }

    fn installed_instances(&self) -> usize {
        self.0.installed_instances()
    }

    fn instance_build_id(&self, instance: usize) -> u64 {
        self.0.instance_build_id(instance)
    }

    fn is_instance_copy_current(&self, instance: usize) -> bool {
        self.0.is_instance_copy_current(instance)
    }

    fn invalidate_instance_copies(&self, count: usize) {
        self.0.invalidate_instance_copies(count);
    }

    async fn update_server_instances(&self, count: usize) -> Result<bool, String> {
        self.0.update_server_instances(count).await.map_err(|error| error.to_string())
    }

    fn clear_steam_cache(&self) {
        if let Err(error) = self.0.clear_steam_cache() {
            tracing::warn!(%error, "Could not clear the Steam cache");
        }
    }

    fn clear_mod_details_cache(&self) {
        self.0.clear_mod_details_cache();
    }

    async fn ensure_mods_compatible(&self, ids: &[u64]) -> Result<(), String> {
        self.0.ensure_mods_compatible_with_edition(ids).await.map_err(|error| error.to_string())
    }

    async fn latest_mod_change(&self, mod_id: u64) -> Option<WorkshopChange> {
        self.0.latest_mod_change(mod_id).await
    }
}

struct NetQuery(SourceQueryReader);

impl QueryReader for NetQuery {
    fn refresh(&mut self) {
        self.0.refresh();
    }

    fn online(&self) -> bool {
        self.0.online()
    }

    fn players(&self) -> i32 {
        self.0.players()
    }

    fn max_players(&self) -> i32 {
        self.0.max_players()
    }
}

#[async_trait(?Send)]
impl RconClient for Rcon {
    async fn send(&self, command: &str) -> Result<RconResponse, RconError> {
        Rcon::send(self, command).await
    }
}

/// Query, RCon and game log of `trebuchet-net` (`ConanProcessBuilder.BuildServer`).
#[derive(Debug, Clone, Copy, Default)]
pub struct NetWatchers;

impl WatcherFactory for NetWatchers {
    fn query(&self, port: i32) -> Box<dyn crate::platform::QueryReader> {
        let mut reader = SourceQueryReader::for_local_port(port);
        reader.start();
        Box::new(NetQuery(reader))
    }

    fn rcon(&self, instance: i32, port: i32, password: &str, sink: RconSink) -> Option<Rc<dyn RconClient>> {
        if !trebuchet_net::rcon::is_valid_port(port) {
            return None;
        }
        let rcon = Rcon::for_local_port(port, password)?.with_instance(instance).with_log_sink(sink);
        Some(Rc::new(rcon))
    }

    fn log_reader(&self, instance: i32, path: &Path, from_beginning: bool, sink: LogSink) -> Box<dyn Any> {
        let mut reader = LogReader::new(path, sink).with_instance(instance);
        if from_beginning {
            reader.start_at_beginning();
        } else {
            reader.start();
        }
        Box::new(reader)
    }
}

/// Discord webhooks of `trebuchet-net`.
#[derive(Debug, Clone, Default)]
pub struct WebhookNotifier(pub DiscordWebhookClient);

#[async_trait(?Send)]
impl Notifier for WebhookNotifier {
    async fn notify(
        &self,
        webhooks: &str,
        message: &str,
        username: Option<&str>,
        timestamp: bool,
    ) -> Result<(), String> {
        self.0.notify(webhooks, message, username, timestamp).await.map_err(|error| error.to_string())
    }

    async fn send_sequence_message(&self, url: &str, message: &str) -> Result<(), WebhookError> {
        self.0.send_sequence_message(url, message).await
    }
}

/// REST requests of `trebuchet-net` with the version of Trebuchet in the User-Agent.
#[derive(Debug, Clone)]
pub struct RestAdapter {
    pub executor: RestExecutor,
    pub app_version: String,
}

#[async_trait(?Send)]
impl RestClient for RestAdapter {
    async fn send(&self, request: &RestRequest) -> Result<u16, RestError> {
        self.executor.send(request, &self.app_version).await
    }
}

/// The external IP of `trebuchet-net` (the process-wide provider by default).
#[derive(Debug, Clone, Copy, Default)]
pub struct SharedExternalIp;

#[async_trait(?Send)]
impl ExternalIp for SharedExternalIp {
    fn cached(&self) -> String {
        ExternalIpProvider::shared().cached()
    }

    async fn get(&self, force: bool) -> String {
        ExternalIpProvider::shared().get(force).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn verification_keeps_a_real_save_of_the_destination_and_the_source_junction() {
        use trebuchet_steam::{InstanceError, InstancePaths, ServerInstances};
        let dir = tempfile::tempdir().unwrap();
        let paths = InstancePaths::new(dir.path(), trebuchet_core::GameEdition::Enhanced);
        let (source, target) = (paths.saved(0), paths.saved(1));
        let profile = dir.path().join("profile");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::write(profile.join("game.db"), b"keep").unwrap();
        std::fs::create_dir_all(source.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&target).unwrap();
        trebuchet_os::links::make_directory_link(&source, &profile).unwrap();
        let instances = ServerInstances::new(paths.clone(), Arc::new(OsInstanceFs));
        std::fs::write(target.join("world.db"), b"own").unwrap();
        let result = instances.update_from_instance0(1, &tokio_util::sync::CancellationToken::new()).await;
        assert!(!matches!(result, Err(InstanceError::Cancelled)), "{result:?}");
        // The link of instance 0 is only taken off its save, never followed: the save behind it stays.
        assert_eq!(std::fs::read(profile.join("game.db")).unwrap(), b"keep");
        let root = paths.instance(1).parent().unwrap().to_path_buf();
        let kept = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().contains(".Saved-"))
            .expect("the real save of instance 1 is kept beside it");
        assert_eq!(std::fs::read(kept.path().join("world.db")).unwrap(), b"own");
    }

    #[test]
    fn command_lines() {
        assert_eq!(
            split_command_line(r#"/Game/Maps/X -log -modlist="C:\a b\m.txt"  -MaxPlayers=30"#),
            ["/Game/Maps/X", "-log", r"-modlist=C:\a b\m.txt", "-MaxPlayers=30"]
        );
        assert_eq!(split_command_line(r#""" x"#), ["", "x"]);
        assert!(split_command_line("   ").is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn spawns_and_watches_a_process() {
        let spec = LaunchSpec { program: "sleep".into(), arguments: "30".into(), working_dir: std::env::temp_dir() };
        let launched = spawn_process(&spec).unwrap();
        assert_eq!(launched.file_name, "sleep");
        let os = SystemOs;
        let watched = os.open(launched.pid).unwrap();
        assert!(!watched.has_exited());
        assert!(os.is_alive(launched.pid));
        os.kill_tree(launched.pid).await.unwrap();
        for _ in 0..50 {
            if watched.has_exited() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(watched.has_exited());
    }
}
