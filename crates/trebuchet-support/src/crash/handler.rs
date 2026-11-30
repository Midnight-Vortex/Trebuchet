//! The crash handler: automatic restart, crash report, crash window and panic hook (port of `App.HandleCrash`,
//! `App.TryRestartAfterCrash` and `CrashHandler.Handle`).

use super::history::{RestartDecision, decide_restart, read_restart_history, write_restart_history};
use super::{CrashInfo, CrashLogEntry, CrashPayload, CrashReport};
use crate::dates::file_stamp;
use crate::logging::InMemoryLog;
use crate::restart::restart_arguments;
use crate::session::SessionMarker;
use crate::update::AppVersion;
use chrono::{DateTime, Local, Utc};
use std::io;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};
use trebuchet_core::GameEdition;

/// Exit code of Trebuchet after a crash (`desktop.Shutdown(1)` / `Environment.Exit(1)`).
pub const CRASH_EXIT_CODE: i32 = 1;

/// How long a second crash waits for the first one (`SpinWait.SpinUntil(..., 10 s)`).
const CONCURRENT_CRASH_WAIT: Duration = Duration::from_secs(10);

/// How long the crash handler waits for the in-memory log to send out its last batch.
const LOG_FLUSH_TIMEOUT: Duration = Duration::from_millis(500);

/// Crash restart state: 0 none, 1 being prepared, 2 the new instance was started.
const STATE_NONE: u8 = 0;
const STATE_PREPARING: u8 = 1;
const STATE_RESTARTED: u8 = 2;

/// Starts a program with arguments (the new Trebuchet after a crash).
pub type Spawner = dyn Fn(&Path, &[String]) -> io::Result<()> + Send + Sync;
/// Shows the crash window and returns when it is closed.
pub type CrashWindow = dyn Fn(&CrashPayload) + Send + Sync;
/// Decides from the name of the panicking thread whether the panic ends Trebuchet.
pub type FatalFilter = dyn Fn(Option<&str>) -> bool + Send + Sync;

/// The fixed facts the crash handler needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashHandlerConfig {
    /// Folder of the crash reports (the log folder).
    pub log_dir: PathBuf,
    /// The restart history (`crash-restarts.json` in the app config folder).
    pub history_path: PathBuf,
    /// Version in the crash report (`TrebuchetApp.VersionHeader`, see [`AppVersion::to_header`]).
    pub version_header: String,
    /// Version in the crash window payload (`AppVersion.ToString()`).
    pub trebuchet_version: String,
    /// The running executable (restarted after a crash); `None` disables the restart.
    pub process_path: Option<PathBuf>,
    /// The command line arguments of this process, without the program.
    pub arguments: Vec<String>,
    /// Description of the operating system for the payload.
    pub operating_system: String,
    /// Whether the process runs elevated (payload `RunAs`).
    pub run_as: bool,
}

impl CrashHandlerConfig {
    /// A config for the running process: executable and arguments from `std::env`, the OS from
    /// [`crate::logging::os_description`], not elevated (set [`CrashHandlerConfig::run_as`] from the OS crate).
    pub fn for_current_process(
        log_dir: impl Into<PathBuf>,
        history_path: impl Into<PathBuf>,
        version: AppVersion,
    ) -> Self {
        Self {
            log_dir: log_dir.into(),
            history_path: history_path.into(),
            version_header: version.to_header(),
            trebuchet_version: version.to_string(),
            process_path: std::env::current_exe().ok(),
            arguments: crate::restart::current_arguments(),
            operating_system: crate::logging::os_description(),
            run_as: false,
        }
    }
}

/// Result of [`CrashHandler::try_restart_after_crash`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartResult {
    /// A new Trebuchet was started; this one must end now. The path of the crash report.
    Restarted {
        /// Where the crash report was written (or should have been).
        report: PathBuf,
    },
    /// Another crash of this process restarted Trebuchet already; its error is logged.
    AlreadyRestarted,
    /// No restart (switched off, no edition open yet, over the limit, or the start failed).
    NotRestarted,
}

/// What [`CrashHandler::process_crash`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrashOutcome {
    /// A new Trebuchet runs; this process must end with exit code 1.
    Restarted {
        /// The crash report, `None` when another crash restarted Trebuchet.
        report: Option<PathBuf>,
    },
    /// The crash window was shown and closed; this process must end with exit code 1.
    WindowShown,
    /// No restart and no crash window registered: the default handling continues.
    Unhandled,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The crash handler of the application.
pub struct CrashHandler {
    config: CrashHandlerConfig,
    memory: Option<InMemoryLog>,
    auto_restart: AtomicBool,
    edition: Mutex<Option<GameEdition>>,
    session: Mutex<Option<SessionMarker>>,
    state: AtomicU8,
    spawner: Box<Spawner>,
    window: Mutex<Option<Arc<CrashWindow>>>,
    fatal_filter: Box<FatalFilter>,
}

impl CrashHandler {
    /// A handler with automatic restart on (`UIConfig.AutoRestartAfterCrash` defaults to true), no edition yet, the
    /// default [`spawn_process`], and only panics of the `main` thread being fatal.
    pub fn new(config: CrashHandlerConfig) -> Self {
        Self {
            config,
            memory: None,
            auto_restart: AtomicBool::new(true),
            edition: Mutex::new(None),
            session: Mutex::new(None),
            state: AtomicU8::new(STATE_NONE),
            spawner: Box::new(spawn_process),
            window: Mutex::new(None),
            fatal_filter: Box::new(|name| name == Some("main")),
        }
    }

    /// The in-memory log whose last events go into the reports.
    pub fn with_memory_log(mut self, memory: InMemoryLog) -> Self {
        self.memory = Some(memory);
        self
    }

    /// Another way to start the new Trebuchet (tests, or the OS crate).
    pub fn with_spawner(
        mut self,
        spawner: impl Fn(&Path, &[String]) -> io::Result<()> + Send + Sync + 'static,
    ) -> Self {
        self.spawner = Box::new(spawner);
        self
    }

    /// Which panicking threads end Trebuchet (by thread name); the others are only logged, like the unobserved task
    /// exceptions of the C# version. Default: the `main` thread.
    pub fn with_fatal_filter(mut self, filter: impl Fn(Option<&str>) -> bool + Send + Sync + 'static) -> Self {
        self.fatal_filter = Box::new(filter);
        self
    }

    /// The config.
    pub fn config(&self) -> &CrashHandlerConfig {
        &self.config
    }

    /// Follows `UIConfig.AutoRestartAfterCrash`.
    pub fn set_auto_restart(&self, enabled: bool) {
        self.auto_restart.store(enabled, Ordering::SeqCst);
    }

    /// The edition that was opened: from now on an automatic restart is possible (in C# once the services exist).
    pub fn set_edition(&self, edition: GameEdition) {
        *lock(&self.edition) = Some(edition);
    }

    /// The session marker, removed when a crash ends the process.
    pub fn set_session_marker(&self, marker: SessionMarker) {
        *lock(&self.session) = Some(marker);
    }

    /// The crash window (`CrashHandler.Handle`): called with the payload, returns when the user closed it.
    pub fn set_crash_window(&self, window: impl Fn(&CrashPayload) + Send + Sync + 'static) {
        *lock(&self.window) = Some(Arc::new(window));
    }

    /// The last events of the in-memory log as report entries (after sending out the pending batch).
    pub fn collect_logs(&self) -> Vec<CrashLogEntry> {
        match &self.memory {
            Some(memory) => {
                memory.flush(LOG_FLUSH_TIMEOUT);
                memory.last_logs().iter().map(|event| CrashLogEntry::from(event.as_ref())).collect()
            }
            None => Vec::new(),
        }
    }

    /// The payload of the crash window.
    pub fn payload(&self, crash: &CrashInfo, logs: Vec<CrashLogEntry>) -> CrashPayload {
        CrashPayload {
            message: crash.message.clone(),
            call_stack: crash.call_stack(),
            operating_system: self.config.operating_system.clone(),
            process_path: self.config.process_path.as_deref().map(|p| p.display().to_string()).unwrap_or_default(),
            run_as: self.config.run_as,
            trebuchet_version: self.config.trebuchet_version.clone(),
            logs,
        }
    }

    /// `App.TryRestartAfterCrash`: saves the crash report and starts a new Trebuchet instead of waiting on a crash
    /// window, at most 3 times in 30 minutes. Two crashes at the same time start one new instance: the later one
    /// waits up to 10 s for the first and counts as handled when that one restarted.
    pub fn try_restart_after_crash(&self, crash: &CrashInfo, logs: &[CrashLogEntry]) -> RestartResult {
        self.try_restart_at(crash, logs, Utc::now(), Local::now())
    }

    fn try_restart_at(
        &self,
        crash: &CrashInfo,
        logs: &[CrashLogEntry],
        now: DateTime<Utc>,
        local_now: DateTime<Local>,
    ) -> RestartResult {
        if self.state.compare_exchange(STATE_NONE, STATE_PREPARING, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            let started = Instant::now();
            while self.state.load(Ordering::SeqCst) == STATE_PREPARING && started.elapsed() < CONCURRENT_CRASH_WAIT {
                thread::sleep(Duration::from_millis(10));
            }
            return if self.state.load(Ordering::SeqCst) != STATE_NONE {
                RestartResult::AlreadyRestarted
            } else {
                RestartResult::NotRestarted
            };
        }
        let result = self.restart(crash, logs, now, local_now);
        // Not restarted: a later crash may try again (and ends in the crash window once over the limit).
        let _ = self.state.compare_exchange(STATE_PREPARING, STATE_NONE, Ordering::SeqCst, Ordering::SeqCst);
        match result {
            Ok(Some(report)) => RestartResult::Restarted { report },
            Ok(None) => RestartResult::NotRestarted,
            Err(error) => {
                tracing::error!(exception = error.to_string(), "Automatic restart after the crash failed");
                RestartResult::NotRestarted
            }
        }
    }

    fn restart(
        &self,
        crash: &CrashInfo,
        logs: &[CrashLogEntry],
        now: DateTime<Utc>,
        local_now: DateTime<Local>,
    ) -> io::Result<Option<PathBuf>> {
        let Some(edition) = *lock(&self.edition) else { return Ok(None) };
        if !self.auto_restart.load(Ordering::SeqCst) {
            return Ok(None);
        }
        let Some(process_path) = self.config.process_path.as_deref().filter(|p| !p.as_os_str().is_empty()) else {
            return Ok(None);
        };

        let history = match decide_restart(read_restart_history(&self.config.history_path), now) {
            RestartDecision::Allowed(history) => history,
            RestartDecision::TooMany(count) => {
                tracing::error!(
                    fatal = true,
                    "Trebuchet crashed {count} times within 30 minutes, not restarting automatically"
                );
                return Ok(None);
            }
        };
        if let Some(parent) = self.config.history_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        // Temp file + rename: a crash during this write must not leave a damaged history behind.
        write_restart_history(&self.config.history_path, &history)?;

        let report_path = self.config.log_dir.join(format!("crash-{}.json", file_stamp(&local_now)));
        let report = CrashReport::new(crash, &self.config.version_header, logs.to_vec());
        let written =
            std::fs::create_dir_all(&self.config.log_dir).and_then(|()| std::fs::write(&report_path, report.to_json()));
        if let Err(error) = written {
            // The report is a convenience (the error is in the log): it must not prevent the restart.
            tracing::error!(exception = error.to_string(), "Could not write the crash report");
        }

        let arguments = restart_arguments(&self.config.arguments, edition);
        (self.spawner)(process_path, &arguments)?;
        self.state.store(STATE_RESTARTED, Ordering::SeqCst);
        Ok(Some(report_path))
    }

    /// `App.HandleCrash`: logs the crash, tries the automatic restart, otherwise shows the crash window. Does not end
    /// the process; see [`CrashHandler::exit_after`].
    pub fn process_crash(&self, crash: &CrashInfo) -> CrashOutcome {
        tracing::error!(exception = crash.exception_text(), "UnhandledException");
        let logs = self.collect_logs();
        match self.try_restart_after_crash(crash, &logs) {
            RestartResult::Restarted { report } => {
                tracing::error!(
                    fatal = true,
                    exception = crash.exception_text(),
                    "Trebuchet crashed and restarted itself, report: {}",
                    report.display()
                );
                return CrashOutcome::Restarted { report: Some(report) };
            }
            RestartResult::AlreadyRestarted => return CrashOutcome::Restarted { report: None },
            RestartResult::NotRestarted => {}
        }
        let window = lock(&self.window).clone();
        match window {
            Some(window) => {
                window(&self.payload(crash, logs));
                CrashOutcome::WindowShown
            }
            None => CrashOutcome::Unhandled,
        }
    }

    /// Ends the process after a handled crash: sends out the last log batch, removes the session marker (the crash is
    /// reported already) and exits with code 1. Returns for [`CrashOutcome::Unhandled`].
    pub fn exit_after(&self, outcome: &CrashOutcome) {
        if *outcome == CrashOutcome::Unhandled {
            return;
        }
        if let Some(memory) = &self.memory {
            memory.flush(LOG_FLUSH_TIMEOUT);
        }
        if let Some(marker) = lock(&self.session).as_ref() {
            marker.end();
        }
        std::process::exit(CRASH_EXIT_CODE);
    }

    /// Whether a panic of the current thread ends Trebuchet.
    pub fn is_fatal_thread(&self, name: Option<&str>) -> bool {
        (self.fatal_filter)(name)
    }
}

/// Starts the new Trebuchet without a shell (`UseShellExecute = false`, arguments passed one by one).
pub fn spawn_process(program: &Path, arguments: &[String]) -> io::Result<()> {
    std::process::Command::new(program).args(arguments).spawn().map(drop)
}

/// Installs a panic hook that hands fatal panics to the crash handler (restart or crash window, then exit code 1).
/// Panics of other threads are logged as errors only. The previous hook (normally the message on stderr) runs first.
pub fn install_panic_hook(handler: Arc<CrashHandler>) {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info: &PanicHookInfo<'_>| {
        previous(info);
        let current = thread::current();
        let name = current.name();
        let crash = CrashInfo::from_panic(info);
        if !handler.is_fatal_thread(name) {
            tracing::error!(
                exception = crash.exception_text(),
                "Unhandled panic in thread {}",
                name.unwrap_or("<unnamed>")
            );
            return;
        }
        let outcome = handler.process_crash(&crash);
        handler.exit_after(&outcome);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::history::write_restart_history;
    use chrono::TimeZone;
    use serde_json::Value;

    /// Program and arguments of every start.
    type Starts = Arc<Mutex<Vec<(PathBuf, Vec<String>)>>>;

    struct Rig {
        _dir: tempfile::TempDir,
        handler: CrashHandler,
        spawned: Starts,
        history: PathBuf,
        logs: PathBuf,
    }

    fn rig(arguments: &[&str]) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("config").join("crash-restarts.json");
        let logs = dir.path().join("config").join("logs");
        let config = CrashHandlerConfig {
            log_dir: logs.clone(),
            history_path: history.clone(),
            version_header: "0.9.39.0".into(),
            trebuchet_version: "0.9.39.0".into(),
            process_path: Some(PathBuf::from("/opt/trebuchet/trebuchet")),
            arguments: arguments.iter().map(|a| a.to_string()).collect(),
            operating_system: "test os".into(),
            run_as: true,
        };
        let spawned = Arc::new(Mutex::new(Vec::new()));
        let record = spawned.clone();
        let handler = CrashHandler::new(config).with_spawner(move |program, args| {
            record.lock().unwrap().push((program.to_path_buf(), args.to_vec()));
            Ok(())
        });
        Rig { _dir: dir, handler, spawned, history, logs }
    }

    fn local(hour: u32, minute: u32, second: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 11, 30, hour, minute, second).unwrap()
    }

    #[test]
    fn a_crash_restarts_with_the_edition_and_writes_a_report() {
        let rig = rig(&["--ptc", "--catapult"]);
        rig.handler.set_edition(GameEdition::EnhancedPtc);
        let crash = CrashInfo::new("Panic", "boom");
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        let result = rig.handler.try_restart_at(&crash, &[], now, local(13, 0, 5));
        let report = rig.logs.join("crash-20261130-130005.json");
        assert_eq!(result, RestartResult::Restarted { report: report.clone() });
        let spawned = rig.spawned.lock().unwrap();
        assert_eq!(spawned[0].0, PathBuf::from("/opt/trebuchet/trebuchet"));
        assert_eq!(spawned[0].1, ["--ptc", "--catapult", "--enhanced", "--restart"]);
        let json: Value = serde_json::from_str(&std::fs::read_to_string(&report).unwrap()).unwrap();
        assert_eq!(json["Message"], "boom");
        assert_eq!(json["Exception"], "Panic: boom");
        assert_eq!(json["Version"], "0.9.39.0");
        assert_eq!(json["Logs"], Value::Array(vec![]));
        assert_eq!(read_restart_history(&rig.history), vec![now]);
        // A second crash of the same process does not start another instance.
        drop(spawned);
        assert_eq!(rig.handler.try_restart_after_crash(&crash, &[]), RestartResult::AlreadyRestarted);
        assert_eq!(rig.spawned.lock().unwrap().len(), 1);
    }

    #[test]
    fn no_restart_before_an_edition_when_switched_off_or_over_the_limit() {
        let crash = CrashInfo::new("Panic", "boom");
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();

        let rig1 = rig(&[]);
        assert_eq!(rig1.handler.try_restart_at(&crash, &[], now, local(13, 0, 0)), RestartResult::NotRestarted);

        let rig2 = rig(&[]);
        rig2.handler.set_edition(GameEdition::Legacy);
        rig2.handler.set_auto_restart(false);
        assert_eq!(rig2.handler.try_restart_at(&crash, &[], now, local(13, 0, 0)), RestartResult::NotRestarted);
        assert!(!rig2.history.exists());

        let rig3 = rig(&[]);
        rig3.handler.set_edition(GameEdition::Legacy);
        std::fs::create_dir_all(rig3.history.parent().unwrap()).unwrap();
        let recent = [now - chrono::Duration::minutes(25), now - chrono::Duration::minutes(10), now];
        write_restart_history(&rig3.history, &recent).unwrap();
        assert_eq!(rig3.handler.try_restart_at(&crash, &[], now, local(13, 0, 0)), RestartResult::NotRestarted);
        assert!(rig3.spawned.lock().unwrap().is_empty());
        // Not restarted: the state is back, a later crash may try again (e.g. after the window).
        rig3.handler.set_auto_restart(true);
        let later = now + chrono::Duration::minutes(31);
        assert!(matches!(
            rig3.handler.try_restart_at(&crash, &[], later, local(13, 31, 0)),
            RestartResult::Restarted { .. }
        ));
        assert_eq!(read_restart_history(&rig3.history), vec![later]);
    }

    #[test]
    fn a_damaged_history_allows_the_restart_and_is_repaired() {
        let rig = rig(&["--live"]);
        rig.handler.set_edition(GameEdition::Legacy);
        std::fs::create_dir_all(rig.history.parent().unwrap()).unwrap();
        std::fs::write(&rig.history, "[\"2026-11-30T1").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        let result = rig.handler.try_restart_at(&CrashInfo::new("Panic", "x"), &[], now, local(13, 0, 0));
        assert!(matches!(result, RestartResult::Restarted { .. }));
        assert_eq!(rig.spawned.lock().unwrap()[0].1, ["--live", "--restart"]);
        assert_eq!(read_restart_history(&rig.history), vec![now]);
    }

    #[test]
    fn a_failing_start_falls_back_to_the_window() {
        let rig = rig(&[]);
        let handler =
            CrashHandler::new(rig.handler.config().clone()).with_spawner(|_, _| Err(io::Error::other("cannot start")));
        handler.set_edition(GameEdition::Enhanced);
        let shown = Arc::new(Mutex::new(None));
        let seen = shown.clone();
        handler.set_crash_window(move |payload| *seen.lock().unwrap() = Some(payload.clone()));
        let outcome = handler.process_crash(&CrashInfo::new("Panic", "boom"));
        assert_eq!(outcome, CrashOutcome::WindowShown);
        let payload = shown.lock().unwrap().clone().unwrap();
        assert_eq!(payload.message, "boom");
        assert_eq!(payload.call_stack[0], "EXCEPTION #1:");
        assert!(payload.run_as);
        assert_eq!(payload.process_path, PathBuf::from("/opt/trebuchet/trebuchet").display().to_string());
        assert_eq!(payload.operating_system, "test os");
        // A later crash may try the restart again.
        assert_eq!(handler.state.load(Ordering::SeqCst), STATE_NONE);
    }

    #[test]
    fn without_window_and_restart_the_crash_is_unhandled() {
        let rig = rig(&[]);
        assert_eq!(rig.handler.process_crash(&CrashInfo::new("Panic", "boom")), CrashOutcome::Unhandled);
        rig.handler.exit_after(&CrashOutcome::Unhandled);
        assert!(rig.handler.is_fatal_thread(Some("main")));
        assert!(!rig.handler.is_fatal_thread(Some("worker")) && !rig.handler.is_fatal_thread(None));
    }

    #[test]
    fn reports_hold_the_last_log_events() {
        let memory = InMemoryLog::new();
        let rig = rig(&[]);
        let handler = CrashHandler::new(rig.handler.config().clone()).with_memory_log(memory.clone());
        memory.push(Arc::new(crate::logging::LogEvent::new(
            crate::logging::LogLevel::Information,
            Some("Trebuchet.App"),
            "Starting Trebuchet",
        )));
        let logs = handler.collect_logs();
        assert_eq!(logs.len(), 1);
        assert_eq!(logs[0].message, "Starting Trebuchet");
        assert_eq!(logs[0].log_level, "Information");
    }
}
