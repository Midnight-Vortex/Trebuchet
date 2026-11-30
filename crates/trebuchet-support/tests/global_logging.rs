//! The global logger, the queued JSON repair reports and the panic hook, in a process of their own (they install
//! global state, so they share one test).

use std::sync::Arc;
use std::time::Duration;
use trebuchet_support::crash::{CrashHandler, CrashHandlerConfig, install_panic_hook};
use trebuchet_support::logging::{self, AppLogOptions, LogLevel};
use trebuchet_support::update::AppVersion;

#[test]
fn global_logger_repair_reports_and_panic_hook() {
    let dir = tempfile::tempdir().unwrap();
    let log_dir = dir.path().join("logs");

    // A damaged settings file found before the logger exists waits for it.
    logging::report_repair(Some("expected value at line 1"), "settings.live.json was damaged, the backup was used");

    let logging = logging::init_app_logging(&AppLogOptions::new(&log_dir)).unwrap();
    assert!(logging::init_app_logging(&AppLogOptions::new(&log_dir)).is_err(), "only one global logger");
    logging::log_starting();

    // Panics: only the threads the filter names end Trebuchet; the others are logged.
    let config = CrashHandlerConfig::for_current_process(
        &log_dir,
        dir.path().join("crash-restarts.json"),
        AppVersion::new(0, 9, 39, 0),
    );
    assert_eq!(config.trebuchet_version, "0.9.39.0");
    let handler = Arc::new(
        CrashHandler::new(config)
            .with_memory_log(logging.memory.clone())
            .with_spawner(|_, _| panic!("no restart without an edition"))
            .with_fatal_filter(|name| name == Some("fatal-thread")),
    );
    install_panic_hook(handler.clone());

    let worker = std::thread::Builder::new().name("worker".into()).spawn(|| panic!("worker failed")).unwrap();
    assert!(worker.join().is_err());
    // No edition opened yet and no crash window: the crash is logged, nothing is restarted, the panic goes on.
    let fatal = std::thread::Builder::new().name("fatal-thread".into()).spawn(|| panic!("ui failed")).unwrap();
    assert!(fatal.join().is_err());

    assert!(logging.memory.flush(Duration::from_secs(5)));
    let events = logging.memory.last_logs();
    let repair = events.iter().find(|e| e.message.contains("settings.live.json was damaged")).expect("repair report");
    assert_eq!(repair.level, LogLevel::Warning);
    assert_eq!(repair.short_context(), Some("JsonFile"));
    assert_eq!(repair.exception.as_deref(), Some("expected value at line 1"));
    let worker_event = events.iter().find(|e| e.message == "Unhandled panic in thread worker").expect("worker panic");
    assert!(worker_event.exception.as_deref().unwrap().starts_with("Panic: worker failed"));
    let crash = events.iter().find(|e| e.message == "UnhandledException").expect("fatal panic");
    assert!(crash.exception.as_deref().unwrap().contains("ui failed"));

    // Later reports go out at once.
    logging::report_repair(None, "profile.json was damaged");
    logging.shutdown();
    logging::log_closes();

    let app_log = std::fs::read_dir(&log_dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| path.file_name().unwrap().to_string_lossy().starts_with("app"))
        .map(|path| std::fs::read_to_string(path).unwrap())
        .expect("app log");
    assert!(app_log.contains(
        "[WRN] JsonFile       : settings.live.json was damaged, the backup was used \nexpected value at line 1\n"
    ));
    assert!(app_log.contains("[WRN] JsonFile       : profile.json was damaged \n"));
    assert!(
        app_log.contains("Starting Trebuchet")
            && app_log.contains("Trebuchet off")
            && app_log.contains("Trebuchet closes")
    );
    assert!(
        std::fs::read_dir(&log_dir).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().starts_with("crash-"))
    );
    assert!(logging.memory.is_disposed());
}
