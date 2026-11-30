//! Logging of Trebuchet and Boulder with `tracing` (port of the Serilog setup of `Trebuchet/App.axaml.cs`
//! `ConfigureServices`, `Boulder/Program.cs` `GetLogger`, `Trebuchet/InternalLogSink.cs`).
//!
//! * App log `<app config>\logs\app<date>.log`: daily and at 50 MB, 7 days, at most 60 files.
//! * Debug mode: level Debug and also `debug-<date>.log` in `<install dir>\logs` (falls back to the app log folder),
//!   100 MB, 14 days, at most 100 files.
//! * Boulder: `logs\boulder<date>.log` (7 days) plus a coloured console.
//! * Lines of the server consoles (field `TrebSource`) stay out of the Trebuchet files and the crash report ring.
//! * The [`InMemoryLog`] keeps the last 100 events for the crash reports and feeds the console panel.

pub mod event;
pub mod format;
pub mod layer;
pub mod memory;
pub mod repair;
pub mod rolling;

pub use event::{
    ConsoleLogSource, EXCEPTION_FIELD, FATAL_FIELD, FieldValue, INSTANCE_FIELD, LogEvent, LogLevel, TREB_SOURCE_FIELD,
};
pub use format::{format_console_line, format_file_line};
pub use layer::{ConsoleSink, FileSink, LogSink, MemorySink, TrebuchetLayer, describe_error};
pub use memory::{
    BATCH_SIZE_LIMIT, BATCH_TIME_LIMIT, BatchOptions, InMemoryLog, LogBatch, LogSubscription, MEMORY_LOG_CAPACITY,
};
pub use repair::{logger_ready, report_repair};
pub use rolling::{RollingFile, RollingFileSpec};

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tracing::Level;
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, Targets};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use trebuchet_core::GameEdition;
use trebuchet_core::constants::LOG_FOLDER;

/// Context of the lifecycle lines (`ILogger<App>`, rendered `App`).
pub const APP_LOG_TARGET: &str = "Trebuchet.App";

/// Crates whose own debug output would flood the debug log: they log from Information on.
const NOISY_CRATES: [&str; 14] = [
    "hyper",
    "hyper_util",
    "h2",
    "rustls",
    "reqwest",
    "tower",
    "mio",
    "quinn",
    "winit",
    "eframe",
    "egui_glow",
    "glutin",
    "naga",
    "zbus",
];

/// Failure to install the logger.
#[derive(Debug, thiserror::Error)]
pub enum LoggingError {
    /// A global `tracing` subscriber is installed already.
    #[error("a logger is already installed: {0}")]
    AlreadyInstalled(String),
}

/// The log folder `<app config>\logs` (`Constants.GetLoggingDirectory`); `None` when the user folders are unknown.
pub fn default_log_dir() -> Option<PathBuf> {
    trebuchet_core::paths::app_config_dir().map(|dir| dir.join(LOG_FOLDER))
}

/// Folder of the running executable (`App.GetInstallDirectory`); the current folder when unknown.
pub fn install_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

/// Folder of the debug log (`App.ResolveDebugLogDirectory`): `<install dir>\logs` when a test file can be written
/// there, otherwise the app log folder.
pub fn resolve_debug_log_dir(install_dir: &Path, fallback: &Path) -> PathBuf {
    let preferred = install_dir.join(LOG_FOLDER);
    let probe = preferred.join(".write-test");
    let writable =
        fs::create_dir_all(&preferred).is_ok() && fs::write(&probe, "ok").is_ok() && fs::remove_file(&probe).is_ok();
    if writable {
        return preferred;
    }
    let _ = fs::create_dir_all(fallback);
    fallback.to_path_buf()
}

/// What the Trebuchet logger writes (from `UIConfig.DebugMode` and the folders).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLogOptions {
    /// Folder of `app<date>.log` (normally [`default_log_dir`]).
    pub log_dir: PathBuf,
    /// Debug mode: level Debug and the debug log.
    pub debug_mode: bool,
    /// Folder of the debug log; `None` resolves it with [`resolve_debug_log_dir`] from [`install_dir`].
    pub debug_log_dir: Option<PathBuf>,
}

impl AppLogOptions {
    /// Options for the given log folder, debug mode off.
    pub fn new(log_dir: impl Into<PathBuf>) -> Self {
        Self { log_dir: log_dir.into(), debug_mode: false, debug_log_dir: None }
    }
}

/// The parts of the Trebuchet logger the application keeps.
#[derive(Clone)]
pub struct AppLogging {
    /// The in-memory log (console panel, crash reports).
    pub memory: InMemoryLog,
    /// Folder of the debug log when debug mode is on.
    pub debug_log_dir: Option<PathBuf>,
    /// Lowest level that is logged.
    pub level: Level,
}

impl AppLogging {
    /// Ends logging at shutdown (`OnShutdownRequested`): disposes the in-memory log, then writes "Trebuchet off".
    pub fn shutdown(&self) {
        self.memory.dispose();
        log_off();
    }
}

fn level_filter(level: Level) -> Targets {
    let mut targets = Targets::new().with_default(level);
    if level > Level::INFO {
        for name in NOISY_CRATES {
            targets = targets.with_target(name, Level::INFO);
        }
    }
    targets
}

/// Builds the layer of the Trebuchet logger without installing it (for tests or an own subscriber):
/// app log, debug log in debug mode, in-memory log. Level Information, Debug in debug mode.
pub fn app_logging_layer(options: &AppLogOptions) -> (TrebuchetLayer, AppLogging) {
    let memory = InMemoryLog::new();
    let level = if options.debug_mode { Level::DEBUG } else { Level::INFO };
    let mut sinks: Vec<Arc<dyn LogSink>> =
        vec![Arc::new(FileSink::new(RollingFileSpec::app_log(&options.log_dir), true))];
    let debug_log_dir = if options.debug_mode {
        let dir =
            options.debug_log_dir.clone().unwrap_or_else(|| resolve_debug_log_dir(&install_dir(), &options.log_dir));
        sinks.push(Arc::new(FileSink::new(RollingFileSpec::debug_log(&dir), true)));
        Some(dir)
    } else {
        None
    };
    sinks.push(Arc::new(MemorySink(memory.clone())));
    (TrebuchetLayer::new(sinks), AppLogging { memory, debug_log_dir, level })
}

/// Installs the Trebuchet logger as the global `tracing` subscriber (records of the `log` crate included) and writes
/// the JSON repair reports that waited for it.
pub fn init_app_logging(options: &AppLogOptions) -> Result<AppLogging, LoggingError> {
    let (layer, logging) = app_logging_layer(options);
    tracing_subscriber::registry()
        .with(layer.with_filter(level_filter(logging.level)))
        .try_init()
        .map_err(|error| LoggingError::AlreadyInstalled(error.to_string()))?;
    logger_ready();
    Ok(logging)
}

/// Builds the layer of the Boulder logger: `boulder<date>.log` (console lines included, as in C#) and the coloured
/// console, level Information.
pub fn boulder_logging_layer(log_dir: &Path) -> TrebuchetLayer {
    TrebuchetLayer::new(vec![
        Arc::new(FileSink::new(RollingFileSpec::boulder_log(log_dir), false)),
        Arc::new(ConsoleSink::new()),
    ])
}

/// Installs the Boulder logger as the global `tracing` subscriber.
pub fn init_boulder_logging(log_dir: &Path) -> Result<(), LoggingError> {
    tracing_subscriber::registry()
        .with(boulder_logging_layer(log_dir).with_filter(LevelFilter::INFO))
        .try_init()
        .map_err(|error| LoggingError::AlreadyInstalled(error.to_string()))?;
    logger_ready();
    Ok(())
}

/// "Starting Trebuchet", written when an edition is opened.
pub fn log_starting() {
    tracing::info!(target: APP_LOG_TARGET, "Starting Trebuchet");
}

/// "Selecting `<edition>`" and, when elevated, "Process is elevated" (after "Starting Trebuchet").
pub fn log_selected_edition(edition: GameEdition, elevated: bool) {
    tracing::info!(target: APP_LOG_TARGET, "Selecting {edition:?}");
    if elevated {
        tracing::info!(target: APP_LOG_TARGET, "Process is elevated");
    }
}

/// The warning about a previous session without clean exit (see [`crate::session::SessionMarker`]).
pub fn log_unclean_previous_session(report: &Path) {
    tracing::warn!(
        target: APP_LOG_TARGET,
        "The last Trebuchet session ended without a clean exit (killed from outside, a console event, power loss or a native crash), report: {}",
        report.display()
    );
}

/// "Trebuchet off" and the separator line, written when the shutdown is requested.
pub fn log_off() {
    tracing::info!(target: APP_LOG_TARGET, "Trebuchet off");
    tracing::info!(target: APP_LOG_TARGET, "----------------------------------------");
}

/// "Trebuchet closes", written on every way out (`desktop.Exit`).
pub fn log_closes() {
    tracing::info!(target: APP_LOG_TARGET, "Trebuchet closes");
}

/// The environment logged at the start in debug mode (`App.OpenAppAsync`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvironmentInfo {
    /// Folder of the debug log.
    pub debug_log_dir: PathBuf,
    /// `Config.ClientPath`.
    pub client_path: String,
    /// The opened edition.
    pub edition: GameEdition,
    /// `Config.ManageClient`.
    pub manage_client: bool,
    /// Whether the process runs elevated.
    pub is_elevated: bool,
    /// Description of the operating system (`RuntimeInformation.OSDescription`).
    pub os: String,
    /// Folder of the executable.
    pub install_dir: PathBuf,
    /// Base folder of the application (in Rust the same as the install folder).
    pub base_dir: PathBuf,
}

/// A short description of the operating system for the environment lines and crash reports.
pub fn os_description() -> String {
    format!("{} {} ({})", std::env::consts::OS, std::env::consts::ARCH, std::env::consts::FAMILY)
}

/// Writes the environment lines of debug mode, in the order of the C# version.
pub fn log_environment_info(info: &EnvironmentInfo) {
    tracing::info!(
        target: APP_LOG_TARGET,
        "Debug mode ON — debug log: {}",
        info.debug_log_dir.join("debug-*.log").display()
    );
    tracing::info!(target: APP_LOG_TARGET, "ClientPath: {}", info.client_path);
    tracing::info!(target: APP_LOG_TARGET, "Edition: {:?}", info.edition);
    tracing::info!(target: APP_LOG_TARGET, "ManageClient: {}", if info.manage_client { "True" } else { "False" });
    tracing::info!(target: APP_LOG_TARGET, "IsElevated: {}", if info.is_elevated { "True" } else { "False" });
    tracing::info!(target: APP_LOG_TARGET, "OS: {}", info.os);
    tracing::info!(target: APP_LOG_TARGET, "InstallDirectory: {}", info.install_dir.display());
    tracing::info!(target: APP_LOG_TARGET, "BaseDirectory: {}", info.base_dir.display());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn read_logs(dir: &Path, prefix: &str) -> String {
        let mut text = String::new();
        for entry in fs::read_dir(dir).unwrap() {
            let entry = entry.unwrap();
            if entry.file_name().to_string_lossy().starts_with(prefix) {
                text.push_str(&fs::read_to_string(entry.path()).unwrap());
            }
        }
        text
    }

    #[test]
    fn the_debug_log_folder_falls_back_to_the_app_log_folder() {
        let dir = tempfile::tempdir().unwrap();
        let install = dir.path().join("install");
        fs::create_dir_all(&install).unwrap();
        assert_eq!(resolve_debug_log_dir(&install, &dir.path().join("app")), install.join("logs"));
        assert!(!install.join("logs").join(".write-test").exists());
        // `logs` is a file: not writable as a folder.
        let blocked = dir.path().join("blocked");
        fs::create_dir_all(&blocked).unwrap();
        fs::write(blocked.join("logs"), "x").unwrap();
        let fallback = dir.path().join("fallback");
        assert_eq!(resolve_debug_log_dir(&blocked, &fallback), fallback);
        assert!(fallback.is_dir());
    }

    #[test]
    fn app_logging_writes_files_and_memory() {
        let dir = tempfile::tempdir().unwrap();
        let debug_dir = dir.path().join("install-logs");
        let options = AppLogOptions {
            log_dir: dir.path().join("logs"),
            debug_mode: true,
            debug_log_dir: Some(debug_dir.clone()),
        };
        let (layer, logging) = app_logging_layer(&options);
        assert_eq!(logging.level, Level::DEBUG);
        assert_eq!(logging.debug_log_dir.as_deref(), Some(debug_dir.as_path()));
        let subscriber = tracing_subscriber::registry().with(layer.with_filter(level_filter(logging.level)));
        tracing::subscriber::with_default(subscriber, || {
            log_environment_info(&EnvironmentInfo {
                debug_log_dir: debug_dir.clone(),
                client_path: "C:\\Games\\Conan".into(),
                edition: GameEdition::EnhancedPtc,
                manage_client: true,
                is_elevated: false,
                os: os_description(),
                install_dir: PathBuf::from("C:\\Program Files\\Trebuchet"),
                base_dir: PathBuf::from("C:\\Program Files\\Trebuchet"),
            });
            log_starting();
            tracing::debug!(target: "hyper::proto", "noise");
            tracing::debug!(target: "Trebuchet.Launcher", "tick");
            tracing::info!(TrebSource = "ServerLog", instance = 0, "LogServer: line");
            log_off();
            log_closes();
        });
        let app = read_logs(&options.log_dir, "app");
        assert!(app.contains("[INF] App            : Debug mode ON — debug log: "), "{app}");
        assert!(app.contains("[INF] App            : Edition: EnhancedPtc \n"));
        assert!(app.contains("[INF] App            : ManageClient: True \n"));
        assert!(
            app.contains("Starting Trebuchet") && app.contains("Trebuchet off") && app.contains("Trebuchet closes")
        );
        assert!(app.contains("[DBG] Launcher       : tick \n"));
        assert!(!app.contains("noise"), "dependencies log from Information on");
        assert!(!app.contains("LogServer"), "server lines stay out of the file");
        assert!(read_logs(&debug_dir, "debug-").contains("Starting Trebuchet"));
        assert!(logging.memory.flush(Duration::from_secs(5)));
        let memory = logging.memory.last_logs();
        assert!(memory.iter().any(|event| event.message == "Starting Trebuchet"));
        assert!(memory.iter().all(|event| event.console_source().is_none()));
    }

    #[test]
    fn without_debug_mode_debug_lines_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let options = AppLogOptions::new(dir.path());
        let (layer, logging) = app_logging_layer(&options);
        assert!(logging.debug_log_dir.is_none());
        let subscriber = tracing_subscriber::registry().with(layer.with_filter(level_filter(logging.level)));
        tracing::subscriber::with_default(subscriber, || {
            tracing::debug!("hidden");
            log_unclean_previous_session(Path::new("crash-unclean-20261130-120000.json"));
        });
        let app = read_logs(dir.path(), "app");
        assert!(!app.contains("hidden"));
        assert!(app.contains("[WRN] App            : The last Trebuchet session ended without a clean exit"));
        assert!(
            fs::read_dir(dir.path()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with("debug"))
        );
    }

    #[test]
    fn boulder_writes_console_lines_to_its_file() {
        let dir = tempfile::tempdir().unwrap();
        let subscriber =
            tracing_subscriber::registry().with(boulder_logging_layer(dir.path()).with_filter(LevelFilter::INFO));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(TrebSource = "ServerLog", "LogServer: line");
            tracing::debug!("hidden");
        });
        let boulder = read_logs(dir.path(), "boulder");
        assert!(boulder.contains("LogServer: line (TrebSource:ServerLog) \n"));
        assert!(!boulder.contains("hidden"));
    }
}
