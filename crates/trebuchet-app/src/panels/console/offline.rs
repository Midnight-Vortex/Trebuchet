//! The log of a stopped server (`ConsolePanel.UpdateOfflineLog`): while the server of an installed instance is off,
//! its save's `ConanSandbox.log` is followed so the console and the log tabs keep working. A running server has the
//! reader of the launcher, so this one stops meanwhile.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use trebuchet_net::{LogLineSink, LogReader};

/// The readers of the instances without a server process.
#[derive(Debug, Default)]
pub struct OfflineLogs {
    readers: HashMap<usize, (LogReader, PathBuf)>,
    /// Instances that had a server process: their log is on screen already.
    had_process: HashSet<usize>,
}

impl OfflineLogs {
    /// Follows or stops the log of `instance` and returns the file followed now (`OfflineLogFile`). `log` is the game
    /// log of the save of the instance (`None`: no save). Needs a tokio runtime (entered by the caller).
    pub fn update(
        &mut self,
        instance: usize,
        has_process: bool,
        log: Option<&Path>,
        sink: &LogLineSink,
    ) -> Option<PathBuf> {
        if has_process {
            self.had_process.insert(instance);
            self.stop(instance);
            return None;
        }
        if let Some((_, current)) = self.readers.get(&instance) {
            if log.is_some_and(|path| same_path(path, current)) {
                return Some(current.clone());
            }
            self.stop(instance);
        }
        let path = log?.to_path_buf();
        let mut reader = LogReader::new(path.clone(), sink.clone()).with_instance(instance as i32).with_idle_backoff();
        // Right after a server stopped its log is displayed already: only what comes next.
        if self.had_process.remove(&instance) {
            reader.start_at_end();
        } else {
            reader.start();
        }
        self.readers.insert(instance, (reader, path.clone()));
        Some(path)
    }

    fn stop(&mut self, instance: usize) {
        // Dropping the reader cancels it.
        self.readers.remove(&instance);
    }

    /// The file followed for an instance.
    #[cfg(test)]
    pub fn following(&self, instance: usize) -> Option<&Path> {
        self.readers.get(&instance).map(|(_, path)| path.as_path())
    }
}

/// Paths compare without case, as on Windows (`StringComparison.OrdinalIgnoreCase`).
fn same_path(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use trebuchet_net::GameLogLine;

    #[test]
    fn follows_the_log_while_the_server_is_off() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().expect("rt");
        let _guard = runtime.enter();
        let dir = tempfile::tempdir().expect("temp dir");
        let log = dir.path().join("ConanSandbox.log");
        std::fs::write(&log, "[2026.11.30-14.02.11:000][  0]LogNet: Join succeeded: Valeria\n").expect("log");
        let seen: Arc<Mutex<Vec<GameLogLine>>> = Arc::default();
        let sink_seen = Arc::clone(&seen);
        let sink: LogLineSink = Arc::new(move |line| sink_seen.lock().expect("lock").push(line));

        let mut logs = OfflineLogs::default();
        assert_eq!(logs.update(0, false, None, &sink), None, "no save, no log");
        assert_eq!(logs.update(0, false, Some(&log), &sink), Some(log.clone()));
        let deadline = Instant::now() + Duration::from_secs(10);
        while seen.lock().expect("lock").is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let lines = seen.lock().expect("lock").clone();
        assert_eq!(lines.len(), 1);
        assert_eq!((lines[0].instance, lines[0].content.trim()), (Some(0), "Join succeeded: Valeria"));
        let upper = PathBuf::from(log.to_string_lossy().to_uppercase());
        assert!(same_path(&upper, &log));

        assert_eq!(logs.update(0, true, Some(&log), &sink), None, "a running server has its own reader");
        assert!(logs.following(0).is_none());
        assert_eq!(logs.update(0, false, Some(&log), &sink), Some(log.clone()));
        assert!(logs.had_process.is_empty(), "after a stop only the new lines are read");
        assert_eq!(logs.following(0), Some(log.as_path()));
    }
}
