//! Reports about damaged settings and profiles that were repaired while loading (port of the report queue of
//! `TrebuchetLib/JsonFile.cs` `JsonFileStorage.LogWarning` / `SetLogger`).
//!
//! Settings are loaded before the logger exists. The reports are kept (at most 100) until
//! [`logger_ready`] is called, then written as warnings with the context `JsonFile`; later reports go out at once.

use std::sync::Mutex;

/// Reports kept at most while there is no logger (`PendingLogs.Count < 100`).
pub const MAX_PENDING_REPORTS: usize = 100;

/// The `tracing` target of the reports (`CreateLogger("JsonFile")`).
pub const REPAIR_LOG_TARGET: &str = "JsonFile";

/// One report: the error text (if any) and the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepairReport {
    /// Text of the error that was handled (the exception of the warning).
    pub error: Option<String>,
    /// What was repaired.
    pub message: String,
}

/// The queue behind [`report_repair`] and [`logger_ready`]; separate instances serve tests.
#[derive(Debug, Default)]
pub struct RepairQueue {
    state: Mutex<(bool, Vec<RepairReport>)>,
}

impl RepairQueue {
    /// An empty queue without logger.
    pub const fn new() -> Self {
        Self { state: Mutex::new((false, Vec::new())) }
    }

    /// Writes the report as a warning, or keeps it while there is no logger (`JsonFileStorage.LogWarning`).
    /// Returns the report when it has to be written now (the caller writes it outside the lock).
    pub fn report(&self, report: RepairReport) -> Option<RepairReport> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.0 {
            return Some(report);
        }
        if state.1.len() < MAX_PENDING_REPORTS {
            state.1.push(report);
        }
        None
    }

    /// The logger exists now (`JsonFileStorage.SetLogger`): returns the kept reports, later ones are not kept.
    pub fn set_ready(&self) -> Vec<RepairReport> {
        let mut state = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        state.0 = true;
        std::mem::take(&mut state.1)
    }

    /// Number of kept reports.
    pub fn pending(&self) -> usize {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).1.len()
    }
}

static QUEUE: RepairQueue = RepairQueue::new();

fn write(report: &RepairReport) {
    match &report.error {
        Some(error) => {
            tracing::warn!(target: REPAIR_LOG_TARGET, exception = error.as_str(), "{}", report.message)
        }
        None => tracing::warn!(target: REPAIR_LOG_TARGET, "{}", report.message),
    }
}

/// Reports a repaired file: a warning now when logging runs, otherwise once [`logger_ready`] is called.
pub fn report_repair(error: Option<&str>, message: &str) {
    let report = RepairReport { error: error.map(str::to_owned), message: message.to_owned() };
    if let Some(report) = QUEUE.report(report) {
        write(&report);
    }
}

/// Writes the kept reports; from now on reports go out at once. [`super::init_app_logging`] and
/// [`super::init_boulder_logging`] call it after installing the logger.
pub fn logger_ready() {
    for report in QUEUE.set_ready() {
        write(&report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(message: &str) -> RepairReport {
        RepairReport { error: None, message: message.to_owned() }
    }

    #[test]
    fn reports_wait_for_the_logger_and_are_capped() {
        let queue = RepairQueue::new();
        for i in 0..150 {
            assert!(queue.report(report(&format!("damaged {i}"))).is_none());
        }
        assert_eq!(queue.pending(), MAX_PENDING_REPORTS);
        let kept = queue.set_ready();
        assert_eq!(kept.len(), 100);
        assert_eq!(kept[0].message, "damaged 0");
        assert_eq!(queue.pending(), 0);
        assert_eq!(queue.report(report("later")), Some(report("later")), "after the logger: written at once");
    }
}
