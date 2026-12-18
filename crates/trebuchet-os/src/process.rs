//! Processes: lookup by name, parent or id, the search for the real game or server process, kill, priority,
//! affinity, the hang probe, closing the main window and the usage figures of the dashboard.
//!
//! Ports `TrebuchetLib/OsSpecific/*` (`ITrebuchetOsSpecific`, `ProcessData`), `Processes/ProcessSafety.cs`,
//! `Launcher.CatchClientChildProcess`/`CatchServerChildProcess`/`ConfigureProcess`/`GetPriority`,
//! `ConanServerProcess.EnsureProcessSettings`, `Tools.Clamp2CPUThreads` and `ProcessStatsLight.GetCpuUsageForProcess`.
//!
//! The C# version asked WMI (`Win32_Process`, a few fields, 20 s timeout). Here a Toolhelp snapshot gives names and
//! parents, and `QueryFullProcessImageName`/`GetProcessTimes` give path and start time of the processes that match
//! (no WMI service, no timeout needed). On Linux the same comes from `/proc`.

use crate::path::{CaseRule, is_same_or_under, paths_equal};
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// A process as `ProcessData` described it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    /// Process id (never 0: the idle process is left out, like `ProcessData.IsEmpty`).
    pub pid: u32,
    /// Id of the parent when the process was created (it may have exited since).
    pub parent_pid: u32,
    /// Image name with extension, e.g. `ConanSandboxServer-Win64-Shipping.exe` (`Win32_Process.Name`).
    pub name: String,
    /// Full path of the executable; `None` when the process cannot be queried (exiting, protected).
    ///
    /// The C# version took the first word of the command line instead, which was empty for an exiting process.
    pub executable: Option<PathBuf>,
    /// Start time; `None` when unknown (`DateTime.MinValue` in the C# version).
    pub start: Option<SystemTime>,
}

/// Processes whose image name is `name`, compared without regard to case (`GetProcessesWithName`, WMI
/// `Where Name='…'`). The C# version returned an empty list when WMI failed; here the error is returned.
pub fn processes_by_name(name: &str) -> io::Result<Vec<ProcessInfo>> {
    processes_by_names(&[name])
}

/// All requested image names from one snapshot. Query details only for matches.
pub fn processes_by_names(names: &[&str]) -> io::Result<Vec<ProcessInfo>> {
    if names.is_empty() {
        return Ok(Vec::new());
    }
    imp::list(|candidate, _, _| names.iter().any(|name| eq_ignore_case(candidate, name)))
}

/// Recheck the live image and creation time before attaching to a snapshot PID.
pub fn matches_process(candidate: &ProcessInfo) -> bool {
    let Some(path) = &candidate.executable else { return false };
    #[cfg(windows)]
    let (image, start) = crate::win::process::live_details(candidate.pid);
    #[cfg(unix)]
    let (image, start) = {
        use crate::unix::process;
        if !process::is_alive(candidate.pid) {
            return false;
        }
        (process::executable(candidate.pid), process::stat(candidate.pid).and_then(|s| process::start_time_of(&s)))
    };
    image.as_ref() == Some(path) && candidate.start.is_none_or(|expected| start == Some(expected))
}

/// The processes whose parent is `parent_pid` (`GetChildProcesses`).
pub fn child_processes(parent_pid: u32) -> io::Result<Vec<ProcessInfo>> {
    imp::list(|_, _, parent| parent == parent_pid)
}

/// The process with this id (`GetProcess`), `None` when it does not exist.
pub fn process_by_pid(pid: u32) -> io::Result<Option<ProcessInfo>> {
    if pid == 0 {
        return Ok(None);
    }
    Ok(imp::list(|_, candidate_pid, _| candidate_pid == pid)?.into_iter().next())
}

/// `TrebuchetOsSpecificEx.IsProcessRunning`: a process runs from this executable file (the file must exist; paths
/// are compared without regard to case or the kind of slash).
pub fn is_executable_running(executable: &Path) -> bool {
    if !executable.is_file() {
        return false;
    }
    let Some(name) = executable.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    let wanted = slash_insensitive(executable);
    processes_by_name(name)
        .unwrap_or_default()
        .iter()
        .any(|p| p.executable.as_deref().is_some_and(|exe| slash_insensitive(exe) == wanted))
}

fn slash_insensitive(path: &Path) -> String {
    path.to_string_lossy().replace('/', "\\").to_lowercase()
}

/// `ProcessSafety.IsPidAlive`: the process exists and has not exited. A process that exists but cannot be queried
/// counts as alive.
pub fn is_pid_alive(pid: u32) -> bool {
    imp::is_alive(pid)
}

/// `ProcessSafety.TryKill`: kills the process and its descendants. `Ok` when the process is gone or the kill was
/// issued; when the tree kill fails (access denied on a child), the process alone is killed.
pub fn kill_process_tree(pid: u32) -> io::Result<()> {
    if !is_pid_alive(pid) {
        return Ok(());
    }
    match imp::kill_tree(pid) {
        Ok(()) => Ok(()),
        Err(_) => imp::kill(pid),
    }
}

/// Kills only this process (`Process.Kill()`); a process that is gone is not an error.
pub fn kill_process(pid: u32) -> io::Result<()> {
    imp::kill(pid)
}

/// `ProcessPriorityClass`. Server profiles store an index, see [`ProcessPriority::from_profile`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcessPriority {
    Idle,
    BelowNormal,
    Normal,
    AboveNormal,
    High,
    RealTime,
}

/// Profile value that leaves priority and affinity alone (`ServerProfile.ProcessPriorityUnchanged`).
pub const PRIORITY_UNCHANGED: i32 = 4;

impl ProcessPriority {
    /// `Launcher.GetPriority` for a profile value: 1 AboveNormal, 2 High, 3 RealTime, anything else Normal, and
    /// `None` for 4 ([`PRIORITY_UNCHANGED`]), which the launcher checks before.
    pub fn from_profile(value: i32) -> Option<Self> {
        match value {
            PRIORITY_UNCHANGED => None,
            1 => Some(Self::AboveNormal),
            2 => Some(Self::High),
            3 => Some(Self::RealTime),
            _ => Some(Self::Normal),
        }
    }

    /// The Win32 priority class (`NORMAL_PRIORITY_CLASS`, …).
    pub fn win32_class(self) -> u32 {
        match self {
            Self::Idle => 0x40,
            Self::BelowNormal => 0x4000,
            Self::Normal => 0x20,
            Self::AboveNormal => 0x8000,
            Self::High => 0x80,
            Self::RealTime => 0x100,
        }
    }

    /// The priority for a Win32 priority class.
    pub fn from_win32_class(class: u32) -> Option<Self> {
        [Self::Idle, Self::BelowNormal, Self::Normal, Self::AboveNormal, Self::High, Self::RealTime]
            .into_iter()
            .find(|p| p.win32_class() == class)
    }

    /// The nice value .NET uses for this class on Unix.
    pub fn unix_nice(self) -> i32 {
        match self {
            Self::Idle => 19,
            Self::BelowNormal => 10,
            Self::Normal => 0,
            Self::AboveNormal => -6,
            Self::High => -11,
            Self::RealTime => -19,
        }
    }

    /// The class .NET reports for a nice value on Unix.
    pub fn from_unix_nice(nice: i32) -> Self {
        match nice {
            n if n < -15 => Self::RealTime,
            n if n < -10 => Self::High,
            n if n < 0 => Self::AboveNormal,
            0 => Self::Normal,
            n if n <= 10 => Self::BelowNormal,
            _ => Self::Idle,
        }
    }
}

/// `Process.PriorityClass` (get).
pub fn priority(pid: u32) -> io::Result<ProcessPriority> {
    imp::priority(pid)
}

/// `Process.PriorityClass` (set).
pub fn set_priority(pid: u32, priority: ProcessPriority) -> io::Result<()> {
    imp::set_priority(pid, priority)
}

/// `Process.ProcessorAffinity` (get), as a bit mask.
pub fn affinity(pid: u32) -> io::Result<u64> {
    imp::affinity(pid)
}

/// `Process.ProcessorAffinity` (set). A mask of 0 is refused by the system.
pub fn set_affinity(pid: u32, mask: u64) -> io::Result<()> {
    imp::set_affinity(pid, mask)
}

/// Number of logical processors this process may use (`Environment.ProcessorCount`).
pub fn processor_count() -> usize {
    std::thread::available_parallelism().map_or(1, usize::from)
}

/// `Tools.Clamp2CPUThreads`: clears every bit at or above the processor count.
pub fn clamp_affinity(mask: u64) -> u64 {
    clamp_affinity_to(mask, processor_count())
}

/// [`clamp_affinity`] for a given processor count.
pub fn clamp_affinity_to(mask: u64, processors: usize) -> u64 {
    if processors >= 64 { mask } else { mask & ((1u64 << processors) - 1) }
}

/// `Launcher.ConfigureProcess`: applies the profile's priority and the clamped affinity right after the start.
/// Nothing is done for [`PRIORITY_UNCHANGED`]. As in the C# version an affinity of 0 fails (after the priority was
/// set); the caller logs the error as a warning.
pub fn apply_process_settings(pid: u32, priority_value: i32, affinity_mask: u64) -> io::Result<()> {
    let Some(priority) = ProcessPriority::from_profile(priority_value) else {
        return Ok(());
    };
    set_priority(pid, priority)?;
    set_affinity(pid, clamp_affinity(affinity_mask))
}

/// `ConanServerProcess.EnsureProcessSettings`: puts priority and affinity back when the server changed them. An
/// affinity of 0 is not enforced. Returns whether anything was changed; errors (access denied, process exiting) stop
/// silently.
pub fn ensure_process_settings(pid: u32, priority_wanted: ProcessPriority, affinity_mask: u64) -> bool {
    if !is_pid_alive(pid) {
        return false;
    }
    let mut changed = false;
    match priority(pid) {
        Ok(current) if current == priority_wanted => {}
        Ok(_) => match set_priority(pid, priority_wanted) {
            Ok(()) => changed = true,
            Err(_) => return changed,
        },
        Err(_) => return changed,
    }
    if affinity_mask != 0 {
        match affinity(pid) {
            Ok(current) if current == affinity_mask => {}
            Ok(_) => {
                if set_affinity(pid, affinity_mask).is_ok() {
                    changed = true;
                }
            }
            Err(_) => {}
        }
    }
    changed
}

/// `ProcessSafety.ProbeResponding` (`Process.Responding`): false for a process that is gone; true when it has no main
/// window (console servers); otherwise whether the window answers within 5 s. Blocks up to 5 s: call it off the
/// launcher thread. Outside Windows a running process always responds.
pub fn is_responding(pid: u32) -> bool {
    if !is_pid_alive(pid) {
        return false;
    }
    imp::is_responding(pid)
}

/// `ProcessSafety.TryCloseMainWindow`: asks the main window to close. False without a main window (console
/// servers: nothing was sent), when it is disabled, or outside Windows.
pub fn close_main_window(pid: u32) -> bool {
    is_pid_alive(pid) && imp::close_main_window(pid)
}

/// Memory and processor figures of one process (`WorkingSet64`, `PeakWorkingSet64`, `TotalProcessorTime`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcessUsage {
    pub cpu_time: Duration,
    pub working_set: u64,
    pub peak_working_set: u64,
}

/// The current usage of a process, `None` when it is gone or cannot be queried (`WorkingSetSafe` and
/// `TotalProcessorTimeSafe` returned 0 then).
pub fn process_usage(pid: u32) -> Option<ProcessUsage> {
    imp::usage(pid)
}

/// The CPU percentage of `ProcessStatsLight.GetCpuUsageForProcess`: processor time used in `elapsed`, divided by all
/// processors, times 100.
pub fn cpu_percent(cpu_before: Duration, cpu_after: Duration, elapsed: Duration, processors: usize) -> f64 {
    let wall = elapsed.as_secs_f64() * processors.max(1) as f64;
    if wall <= 0.0 {
        return 0.0;
    }
    cpu_after.saturating_sub(cpu_before).as_secs_f64() / wall * 100.0
}

/// Window over which the dashboard measures the CPU percentage (250 ms).
pub const CPU_SAMPLE_WINDOW: Duration = Duration::from_millis(250);

/// Brings the main window of another running instance of this program to the front (the second start in
/// `Program.Main`: same process name, not this process). False when none was found.
pub fn focus_other_instance() -> bool {
    let Some(name) = std::env::current_exe().ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
    else {
        return false;
    };
    let own = std::process::id();
    let Ok(processes) = processes_by_name(&name) else {
        return false;
    };
    processes.iter().find(|p| p.pid != own).is_some_and(|p| imp::focus_main_window(p.pid))
}

/// A process watched by its handle (Windows) or its id and start (Linux), so that a reused process id is never
/// mistaken for the watched process. For servers Trebuchet attaches to after a restart (`Process.GetProcessById`).
#[derive(Debug)]
pub struct ProcessHandle {
    pid: u32,
    inner: imp::Handle,
}

impl ProcessHandle {
    /// Opens the process; `Ok(None)` when it does not exist.
    pub fn open(pid: u32) -> io::Result<Option<Self>> {
        Ok(imp::Handle::open(pid)?.map(|inner| Self { pid, inner }))
    }

    /// The process id.
    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// The process has exited (`HasExitedSafe`).
    pub fn has_exited(&self) -> bool {
        self.inner.has_exited()
    }

    /// Exit code once the process has exited (Windows only; `None` elsewhere).
    pub fn exit_code(&self) -> Option<u32> {
        self.inner.exit_code()
    }

    /// Start time of the process.
    pub fn start_time(&self) -> Option<SystemTime> {
        self.inner.start_time()
    }

    /// Waits up to `timeout` for the process to exit; true when it has.
    pub fn wait_timeout(&self, timeout: Duration) -> bool {
        self.inner.wait_timeout(timeout)
    }

    /// Kills the process alone.
    pub fn kill(&self) -> io::Result<()> {
        self.inner.kill(self.pid)
    }
}

/// How long the launcher looks for the real process (20 s).
pub const REAL_PROCESS_TIMEOUT: Duration = Duration::from_secs(20);
/// The real process may have started this long before the launched one (2 s, clock granularity).
pub const START_TOLERANCE: Duration = Duration::from_secs(2);
/// Without a start time of the launched process, processes of the last 5 s are accepted.
pub const UNKNOWN_START_WINDOW: Duration = Duration::from_secs(5);
/// First pause between two searches (25 ms); it grows by 25 ms up to 100 ms.
pub const FIRST_POLL_DELAY: Duration = Duration::from_millis(25);
/// Longest pause between two searches.
pub const MAX_POLL_DELAY: Duration = Duration::from_millis(100);

/// Where the executable of the real process must be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExecutableLocation {
    /// Anywhere below this folder, on a directory boundary and without regard to case (`IsProcessUnderClientInstall`:
    /// the client install).
    UnderRoot(PathBuf),
    /// Exactly this file, without regard to case on Windows only (`AppSetup.TryGetInstanceIndexFromPath`: the
    /// shipping binary of one server instance).
    Exact(PathBuf),
}

impl ExecutableLocation {
    /// The executable is at this location. A process without known executable never is.
    pub fn matches(&self, executable: Option<&Path>) -> bool {
        let Some(executable) = executable.filter(|e| !e.as_os_str().is_empty()) else {
            return false;
        };
        match self {
            Self::UnderRoot(root) => is_same_or_under(executable, root, CaseRule::IgnoreCase),
            Self::Exact(file) => paths_equal(executable, file, CaseRule::Platform),
        }
    }
}

/// The process Trebuchet started: the BattlEye launcher, the client binary or `ConanSandboxServer.exe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchedProcess {
    pub pid: u32,
    /// File name that was started (`Path.GetFileName(StartInfo.FileName)`).
    pub file_name: String,
    /// Its start time (`parent.StartTime`), `None` when it could not be read.
    pub start: Option<SystemTime>,
}

/// What [`find_real_process`] looks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RealProcessQuery {
    /// Image name of the real process, e.g. `ConanSandboxServer-Win64-Shipping.exe`.
    pub name: String,
    /// Where its executable must be.
    pub location: ExecutableLocation,
    /// The process Trebuchet started.
    pub launched: LaunchedProcess,
    /// Give up as soon as the launched process has exited: true for the client (`CatchClientChildProcess`), false for
    /// the server (`CatchServerChildProcess`: the shipping process outlives the proxy).
    pub stop_when_launched_exits: bool,
    /// How long to look ([`REAL_PROCESS_TIMEOUT`]).
    pub timeout: Duration,
}

/// The result of [`find_real_process`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealProcess {
    /// The launched process is the real one (started directly, without BattlEye stub or proxy).
    Launched,
    /// The real process, found by name, start and location.
    Found(ProcessInfo),
}

/// Where [`find_real_process`] looks for processes: [`SystemProcesses`], or a fake in tests.
pub trait ProcessSource {
    /// Processes with this image name (case-insensitive); an empty list on errors.
    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo>;
    /// The process runs ([`is_pid_alive`]).
    fn is_alive(&self, pid: u32) -> bool;
}

/// The processes of this system.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemProcesses;

impl ProcessSource for SystemProcesses {
    fn processes_by_name(&self, name: &str) -> Vec<ProcessInfo> {
        processes_by_name(name).unwrap_or_default()
    }

    fn is_alive(&self, pid: u32) -> bool {
        is_pid_alive(pid)
    }
}

/// Finds the real game or server process behind the launched one (`CatchClientChildProcess`,
/// `CatchServerChildProcess`). The first child of the proxy is not used: it can be `CrashReportClient` or another
/// short-lived helper.
///
/// * If the launched file already is the wanted binary and it runs, the answer is [`RealProcess::Launched`].
/// * Otherwise processes with the wanted name are polled, first after 25 ms, then 25 ms longer each time up to
///   100 ms, until the timeout (or the launched process exits, see
///   [`RealProcessQuery::stop_when_launched_exits`]). A candidate must have started no earlier than 2 s before the
///   launched process (5 s before now when its start is unknown) and sit at the location. The newest candidate wins
///   if it still runs.
pub async fn find_real_process(query: &RealProcessQuery, source: &impl ProcessSource) -> Option<RealProcess> {
    if eq_ignore_case(&query.launched.file_name, &query.name) && source.is_alive(query.launched.pid) {
        return Some(RealProcess::Launched);
    }
    let not_before = earliest_start(query.launched.start, SystemTime::now());
    let deadline = tokio::time::Instant::now() + query.timeout;
    let mut delay = FIRST_POLL_DELAY;
    loop {
        if query.stop_when_launched_exits && !source.is_alive(query.launched.pid) {
            return None;
        }
        if tokio::time::Instant::now() >= deadline {
            return None;
        }
        let candidates = source.processes_by_name(&query.name);
        if let Some(found) = newest_match(candidates, not_before, &query.location)
            && source.is_alive(found.pid)
        {
            return Some(RealProcess::Found(found));
        }
        tokio::time::sleep(delay).await;
        if delay < MAX_POLL_DELAY {
            delay = (delay + FIRST_POLL_DELAY).min(MAX_POLL_DELAY);
        }
    }
}

/// The earliest accepted start: 2 s before the launched process, or 5 s before `now` when its start is unknown.
pub fn earliest_start(launched_start: Option<SystemTime>, now: SystemTime) -> SystemTime {
    match launched_start {
        Some(start) => start.checked_sub(START_TOLERANCE).unwrap_or(start),
        None => now.checked_sub(UNKNOWN_START_WINDOW).unwrap_or(now),
    }
}

/// The newest candidate that started at or after `not_before` and sits at `location` (`OrderByDescending(start)
/// .FirstOrDefault()`: the first of equal starts wins).
pub fn newest_match(
    candidates: Vec<ProcessInfo>,
    not_before: SystemTime,
    location: &ExecutableLocation,
) -> Option<ProcessInfo> {
    let mut best: Option<ProcessInfo> = None;
    for candidate in candidates {
        let Some(start) = candidate.start else { continue };
        if candidate.pid == 0 || start < not_before || !location.matches(candidate.executable.as_deref()) {
            continue;
        }
        if best.as_ref().is_none_or(|b| b.start.is_some_and(|best_start| start > best_start)) {
            best = Some(candidate);
        }
    }
    best
}

fn eq_ignore_case(a: &str, b: &str) -> bool {
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(windows)]
mod imp {
    use super::{ProcessInfo, ProcessPriority, ProcessUsage};
    use crate::win::{process, window};
    use std::io;
    use std::os::windows::io::OwnedHandle;
    use std::time::{Duration, SystemTime};

    pub(super) fn list(filter: impl Fn(&str, u32, u32) -> bool) -> io::Result<Vec<ProcessInfo>> {
        Ok(process::snapshot()?
            .into_iter()
            .filter(|e| e.pid != 0 && filter(&e.name, e.pid, e.parent_pid))
            .map(|e| {
                let (executable, start) = process::details(e.pid);
                ProcessInfo { pid: e.pid, parent_pid: e.parent_pid, name: e.name, executable, start }
            })
            .collect())
    }

    pub(super) fn is_alive(pid: u32) -> bool {
        process::is_alive(pid)
    }

    pub(super) fn kill(pid: u32) -> io::Result<()> {
        process::kill(pid)
    }

    pub(super) fn kill_tree(pid: u32) -> io::Result<()> {
        process::kill_tree(pid)
    }

    pub(super) fn priority(pid: u32) -> io::Result<ProcessPriority> {
        let class = process::priority_class(pid)?;
        ProcessPriority::from_win32_class(class)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, format!("Unknown priority class {class:#x}")))
    }

    pub(super) fn set_priority(pid: u32, priority: ProcessPriority) -> io::Result<()> {
        process::set_priority_class(pid, priority.win32_class())
    }

    pub(super) fn affinity(pid: u32) -> io::Result<u64> {
        process::affinity(pid)
    }

    pub(super) fn set_affinity(pid: u32, mask: u64) -> io::Result<()> {
        process::set_affinity(pid, mask)
    }

    pub(super) fn is_responding(pid: u32) -> bool {
        window::is_responding(pid)
    }

    pub(super) fn close_main_window(pid: u32) -> bool {
        window::close_main_window(pid)
    }

    pub(super) fn focus_main_window(pid: u32) -> bool {
        window::focus_main_window(pid)
    }

    pub(super) fn usage(pid: u32) -> Option<ProcessUsage> {
        let cpu_time = process::cpu_time(pid)?;
        let (working_set, peak_working_set) = process::memory(pid)?;
        Some(ProcessUsage { cpu_time, working_set, peak_working_set })
    }

    #[derive(Debug)]
    pub(super) struct Handle(OwnedHandle);

    impl Handle {
        pub(super) fn open(pid: u32) -> io::Result<Option<Self>> {
            Ok(process::open_watch(pid)?.map(Self))
        }

        pub(super) fn has_exited(&self) -> bool {
            process::has_exited(&self.0)
        }

        pub(super) fn exit_code(&self) -> Option<u32> {
            process::exit_code(&self.0)
        }

        pub(super) fn start_time(&self) -> Option<SystemTime> {
            process::handle_start_time(&self.0)
        }

        pub(super) fn wait_timeout(&self, timeout: Duration) -> bool {
            process::wait(&self.0, timeout)
        }

        pub(super) fn kill(&self, _pid: u32) -> io::Result<()> {
            process::terminate(&self.0)
        }
    }
}

#[cfg(unix)]
mod imp {
    use super::{ProcessInfo, ProcessPriority, ProcessUsage};
    use crate::unix::process;
    use std::io;
    use std::time::{Duration, Instant, SystemTime};

    pub(super) fn list(filter: impl Fn(&str, u32, u32) -> bool) -> io::Result<Vec<ProcessInfo>> {
        let mut result = Vec::new();
        for stat in process::all()? {
            if stat.pid == 0 || stat.state == 'Z' || stat.state == 'X' {
                continue;
            }
            let executable = process::executable(stat.pid);
            let name = process::name_of(&stat, executable.as_deref());
            if filter(&name, stat.pid, stat.parent_pid) {
                result.push(ProcessInfo {
                    pid: stat.pid,
                    parent_pid: stat.parent_pid,
                    start: process::start_time_of(&stat),
                    name,
                    executable,
                });
            }
        }
        Ok(result)
    }

    pub(super) fn is_alive(pid: u32) -> bool {
        process::is_alive(pid)
    }

    pub(super) fn kill(pid: u32) -> io::Result<()> {
        process::kill(pid)
    }

    pub(super) fn kill_tree(pid: u32) -> io::Result<()> {
        process::kill_tree(pid)
    }

    pub(super) fn priority(pid: u32) -> io::Result<ProcessPriority> {
        Ok(ProcessPriority::from_unix_nice(process::nice(pid)?))
    }

    pub(super) fn set_priority(pid: u32, priority: ProcessPriority) -> io::Result<()> {
        process::set_nice(pid, priority.unix_nice())
    }

    pub(super) fn affinity(pid: u32) -> io::Result<u64> {
        process::affinity(pid)
    }

    pub(super) fn set_affinity(pid: u32, mask: u64) -> io::Result<()> {
        process::set_affinity(pid, mask)
    }

    /// No windows here: a running process responds.
    pub(super) fn is_responding(_pid: u32) -> bool {
        true
    }

    pub(super) fn close_main_window(_pid: u32) -> bool {
        false
    }

    pub(super) fn focus_main_window(_pid: u32) -> bool {
        false
    }

    pub(super) fn usage(pid: u32) -> Option<ProcessUsage> {
        let stat = process::stat(pid)?;
        let (working_set, peak_working_set) = process::memory(pid)?;
        Some(ProcessUsage { cpu_time: process::ticks_to_duration(stat.cpu_ticks), working_set, peak_working_set })
    }

    #[derive(Debug)]
    pub(super) struct Handle {
        pid: u32,
        start_ticks: u64,
    }

    impl Handle {
        pub(super) fn open(pid: u32) -> io::Result<Option<Self>> {
            Ok(process::stat(pid)
                .filter(|s| s.state != 'Z' && s.state != 'X')
                .map(|s| Self { pid, start_ticks: s.start_ticks }))
        }

        pub(super) fn has_exited(&self) -> bool {
            process::stat(self.pid)
                .is_none_or(|s| s.start_ticks != self.start_ticks || s.state == 'Z' || s.state == 'X')
        }

        pub(super) fn exit_code(&self) -> Option<u32> {
            None
        }

        pub(super) fn start_time(&self) -> Option<SystemTime> {
            process::stat(self.pid)
                .filter(|s| s.start_ticks == self.start_ticks)
                .and_then(|s| process::start_time_of(&s))
        }

        pub(super) fn wait_timeout(&self, timeout: Duration) -> bool {
            let deadline = Instant::now() + timeout;
            loop {
                if self.has_exited() {
                    return true;
                }
                if Instant::now() >= deadline {
                    return false;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        pub(super) fn kill(&self, pid: u32) -> io::Result<()> {
            if self.has_exited() { Ok(()) } else { process::kill(pid) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn exe(path: &str) -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(format!(r"C:\{}", path.replace('/', "\\")))
        } else {
            PathBuf::from(format!("/{path}"))
        }
    }

    fn info(pid: u32, executable: &str, start: SystemTime) -> ProcessInfo {
        ProcessInfo {
            pid,
            parent_pid: 1,
            name: "ConanSandbox-Win64-Shipping.exe".into(),
            executable: Some(exe(executable)),
            start: Some(start),
        }
    }

    #[test]
    fn priority_values_of_the_profile() {
        assert_eq!(ProcessPriority::from_profile(0), Some(ProcessPriority::Normal));
        assert_eq!(ProcessPriority::from_profile(1), Some(ProcessPriority::AboveNormal));
        assert_eq!(ProcessPriority::from_profile(2), Some(ProcessPriority::High));
        assert_eq!(ProcessPriority::from_profile(3), Some(ProcessPriority::RealTime));
        assert_eq!(ProcessPriority::from_profile(4), None);
        assert_eq!(ProcessPriority::from_profile(17), Some(ProcessPriority::Normal));
        for p in
            [ProcessPriority::Normal, ProcessPriority::AboveNormal, ProcessPriority::High, ProcessPriority::RealTime]
        {
            assert_eq!(ProcessPriority::from_win32_class(p.win32_class()), Some(p));
            assert_eq!(ProcessPriority::from_unix_nice(p.unix_nice()), p);
        }
        assert_eq!(ProcessPriority::from_win32_class(0x20), Some(ProcessPriority::Normal));
    }

    #[test]
    fn affinity_is_clamped_to_the_processor_count() {
        assert_eq!(clamp_affinity_to(u64::MAX, 4), 0b1111);
        assert_eq!(clamp_affinity_to(0b1010_1010, 4), 0b1010);
        assert_eq!(clamp_affinity_to(u64::MAX, 64), u64::MAX);
        assert_eq!(clamp_affinity_to(0, 8), 0);
        assert_eq!(clamp_affinity(u64::MAX).count_ones() as usize, processor_count().min(64));
    }

    #[test]
    fn cpu_percent_divides_by_all_processors() {
        let percent =
            cpu_percent(Duration::from_millis(100), Duration::from_millis(300), Duration::from_millis(250), 4);
        assert!((percent - 20.0).abs() < 1e-9);
        assert_eq!(cpu_percent(Duration::ZERO, Duration::ZERO, Duration::ZERO, 4), 0.0);
        assert_eq!(cpu_percent(Duration::from_secs(2), Duration::from_secs(1), Duration::from_secs(1), 1), 0.0);
    }

    #[test]
    fn locations_respect_boundaries_and_case() {
        let client = ExecutableLocation::UnderRoot(exe("Games/Conan Exiles"));
        assert!(client.matches(Some(&exe("Games/Conan Exiles/ConanSandbox/Binaries/Win64/x.exe"))));
        assert!(client.matches(Some(&exe("GAMES/conan exiles/x.exe"))));
        assert!(!client.matches(Some(&exe("Games/Conan Exiles UE4/x.exe"))));
        assert!(!client.matches(None));
        assert!(!client.matches(Some(Path::new(""))));
        let server = ExecutableLocation::Exact(exe("Data/Instance_0/ConanSandboxServer-Win64-Shipping.exe"));
        assert!(server.matches(Some(&exe("Data/Instance_0/ConanSandboxServer-Win64-Shipping.exe"))));
        assert!(!server.matches(Some(&exe("Data/Instance_1/ConanSandboxServer-Win64-Shipping.exe"))));
        assert_eq!(
            server.matches(Some(&exe("data/instance_0/conansandboxserver-win64-shipping.exe"))),
            cfg!(windows),
            "server paths ignore case on Windows only"
        );
    }

    #[test]
    fn newest_match_filters_by_start_and_location() {
        let now = SystemTime::now();
        let root = ExecutableLocation::UnderRoot(exe("Games/Conan"));
        let not_before = earliest_start(Some(now), now);
        assert_eq!(not_before, now - START_TOLERANCE);
        assert_eq!(earliest_start(None, now), now - UNKNOWN_START_WINDOW);
        let candidates = vec![
            info(10, "Games/Conan/a.exe", now - Duration::from_secs(1)),
            info(11, "Games/Conan/a.exe", now + Duration::from_secs(3)),
            info(12, "Games/Conan/a.exe", now - Duration::from_secs(3)),
            info(13, "Games/Other/a.exe", now + Duration::from_secs(9)),
            ProcessInfo { start: None, ..info(14, "Games/Conan/a.exe", now) },
        ];
        assert_eq!(newest_match(candidates.clone(), not_before, &root).map(|p| p.pid), Some(11));
        let only_old = vec![candidates[2].clone()];
        assert_eq!(newest_match(only_old, not_before, &root), None);
        let ties = vec![info(20, "Games/Conan/a.exe", now), info(21, "Games/Conan/a.exe", now)];
        assert_eq!(newest_match(ties, not_before, &root).map(|p| p.pid), Some(20));
    }

    /// Fake process table: the real process appears after a number of searches.
    struct Fake {
        appears_after: usize,
        searches: AtomicUsize,
        launched_alive: bool,
        real: ProcessInfo,
        dead: Mutex<Vec<u32>>,
    }

    impl ProcessSource for Fake {
        fn processes_by_name(&self, _name: &str) -> Vec<ProcessInfo> {
            let n = self.searches.fetch_add(1, Ordering::SeqCst) + 1;
            if n > self.appears_after { vec![self.real.clone()] } else { Vec::new() }
        }

        fn is_alive(&self, pid: u32) -> bool {
            if pid == 1 { self.launched_alive } else { !self.dead.lock().unwrap().contains(&pid) }
        }
    }

    fn query(stop_when_launched_exits: bool, launched_name: &str) -> RealProcessQuery {
        RealProcessQuery {
            name: "ConanSandbox-Win64-Shipping.exe".into(),
            location: ExecutableLocation::UnderRoot(exe("Games/Conan")),
            launched: LaunchedProcess { pid: 1, file_name: launched_name.into(), start: Some(SystemTime::now()) },
            stop_when_launched_exits,
            timeout: REAL_PROCESS_TIMEOUT,
        }
    }

    fn fake(appears_after: usize, launched_alive: bool) -> Fake {
        Fake {
            appears_after,
            searches: AtomicUsize::new(0),
            launched_alive,
            real: info(42, "Games/Conan/ConanSandbox/Binaries/Win64/x.exe", SystemTime::now()),
            dead: Mutex::new(Vec::new()),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_launched_binary_is_the_real_process() {
        let source = fake(0, true);
        let result = find_real_process(&query(true, "conansandbox-win64-shipping.EXE"), &source).await;
        assert_eq!(result, Some(RealProcess::Launched));
        assert_eq!(source.searches.load(Ordering::SeqCst), 0);
    }

    #[tokio::test(start_paused = true)]
    async fn polls_with_growing_pauses_until_found() {
        let source = fake(5, true);
        let started = tokio::time::Instant::now();
        let result = find_real_process(&query(true, "ConanSandbox_BE.exe"), &source).await;
        assert!(matches!(result, Some(RealProcess::Found(ref p)) if p.pid == 42));
        assert_eq!(source.searches.load(Ordering::SeqCst), 6);
        // Pauses before the 6th search: 25 + 50 + 75 + 100 + 100 ms.
        assert_eq!(started.elapsed(), Duration::from_millis(350));
    }

    #[tokio::test(start_paused = true)]
    async fn gives_up_after_the_timeout() {
        let source = fake(usize::MAX, true);
        let started = tokio::time::Instant::now();
        assert_eq!(find_real_process(&query(false, "ConanSandboxServer.exe"), &source).await, None);
        let elapsed = started.elapsed();
        assert!(elapsed >= REAL_PROCESS_TIMEOUT && elapsed < REAL_PROCESS_TIMEOUT + MAX_POLL_DELAY * 2);
    }

    #[tokio::test(start_paused = true)]
    async fn client_search_stops_when_the_launcher_exits_but_server_search_goes_on() {
        let source = fake(3, false);
        assert_eq!(find_real_process(&query(true, "ConanSandbox_BE.exe"), &source).await, None);
        assert_eq!(source.searches.load(Ordering::SeqCst), 0);
        let source = fake(3, false);
        let result = find_real_process(&query(false, "ConanSandboxServer.exe"), &source).await;
        assert!(matches!(result, Some(RealProcess::Found(_))), "the shipping server outlives its proxy");
    }

    #[tokio::test(start_paused = true)]
    async fn a_candidate_that_died_is_not_returned() {
        let source = fake(0, true);
        source.dead.lock().unwrap().push(42);
        let mut q = query(false, "ConanSandboxServer.exe");
        q.timeout = Duration::from_millis(300);
        assert_eq!(find_real_process(&q, &source).await, None);
    }

    #[test]
    fn finds_and_kills_a_real_child_process() {
        let (program, args): (&str, &[&str]) =
            if cfg!(windows) { ("ping", &["-n", "30", "127.0.0.1"]) } else { ("sleep", &["30"]) };
        let mut child =
            std::process::Command::new(program).args(args).stdout(std::process::Stdio::null()).spawn().unwrap();
        let pid = child.id();
        assert!(is_pid_alive(pid));
        let found = process_by_pid(pid).unwrap().expect("the child is listed");
        assert_eq!(found.parent_pid, std::process::id());
        assert!(found.start.is_some());
        let executable = found.executable.clone().expect("own child can be queried");
        assert!(child_processes(std::process::id()).unwrap().iter().any(|p| p.pid == pid));
        assert!(processes_by_name(&found.name).unwrap().iter().any(|p| p.pid == pid));
        let matches = processes_by_names(&["missing-image", &found.name.to_uppercase(), &found.name]).unwrap();
        assert_eq!(matches.iter().filter(|p| p.pid == pid).count(), 1);
        assert!(matches_process(&found));
        assert!(!matches_process(&ProcessInfo { executable: Some("different".into()), ..found.clone() }));
        assert!(!matches_process(&ProcessInfo { start: Some(SystemTime::UNIX_EPOCH), ..found.clone() }));
        assert!(is_executable_running(&executable));
        assert!(process_usage(pid).is_some());
        assert!(is_responding(pid), "a process without window responds");
        assert!(!close_main_window(pid), "nothing to close without a window");
        let handle = ProcessHandle::open(pid).unwrap().unwrap();
        assert!(!handle.has_exited());
        assert!(handle.start_time().is_some());
        kill_process_tree(pid).unwrap();
        child.wait().unwrap();
        assert!(handle.has_exited());
        assert!(handle.wait_timeout(Duration::from_millis(10)));
        assert!(!is_pid_alive(pid));
        assert!(!matches_process(&found));
        assert!(kill_process_tree(pid).is_ok(), "a process that is gone is not an error");
        assert!(!is_responding(pid));
        assert!(process_by_pid(0).unwrap().is_none());
    }

    #[test]
    fn own_priority_and_affinity_can_be_read_and_kept() {
        let pid = std::process::id();
        let current = priority(pid).unwrap();
        let mask = affinity(pid).unwrap();
        assert_ne!(mask, 0);
        assert!(!ensure_process_settings(pid, current, mask), "nothing to change");
        assert!(apply_process_settings(pid, PRIORITY_UNCHANGED, 0).is_ok(), "unchanged touches nothing");
    }
}
