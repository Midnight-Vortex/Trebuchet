//! History of the automatic restarts after a crash (`%APPDATA%\totchinuko\trebuchet\crash-restarts.json`, port of
//! `App.ReadCrashRestartHistory` and the limit of `App.TryRestartAfterCrash`).
//!
//! The file is a JSON list of the UTC times of the restarts. It is written atomically; a damaged file counts as empty
//! (throwing there made every later crash end in the crash window, and the file was never repaired).

use crate::dates::{JsonDateTime, format_utc};
use crate::fsutil::write_atomic;
use chrono::{DateTime, Duration, Utc};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};

/// File name of the history in the app config folder.
pub const CRASH_RESTART_HISTORY_FILE: &str = "crash-restarts.json";
/// Restarts allowed within [`CRASH_RESTART_WINDOW`]; one more crash shows the crash window.
pub const MAX_CRASH_RESTARTS: usize = 3;
/// The window of the limit: 30 minutes.
pub const CRASH_RESTART_WINDOW: Duration = Duration::minutes(30);

/// The history file in the app config folder (`AppSetup.GetAppConfigDirectory()`).
pub fn crash_restart_history_path() -> Option<PathBuf> {
    trebuchet_core::paths::app_config_dir().map(|dir| dir.join(CRASH_RESTART_HISTORY_FILE))
}

/// Parses the history like `JsonSerializer.Deserialize<List<DateTime>>`: `None` when it is damaged (not a list, an
/// element that is no date); `null` is an empty list.
pub fn parse_restart_history(text: &str) -> Option<Vec<DateTime<Utc>>> {
    match serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()? {
        Value::Null => Some(Vec::new()),
        Value::Array(items) => {
            items.iter().map(|item| item.as_str().and_then(JsonDateTime::parse).map(|date| date.to_utc())).collect()
        }
        _ => None,
    }
}

/// Reads the history; a missing file is empty, a damaged one too (with a warning in the log).
pub fn read_restart_history(path: &Path) -> Vec<DateTime<Utc>> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(
                exception = error.to_string(),
                "Crash restart history {} is unreadable, starting a new one",
                path.display()
            );
            return Vec::new();
        }
    };
    parse_restart_history(&text).unwrap_or_else(|| {
        tracing::warn!("Crash restart history {} is unreadable, starting a new one", path.display());
        Vec::new()
    })
}

/// The history as JSON: `["2026-11-30T14:58:01.1234567Z", ...]`.
pub fn format_restart_history(history: &[DateTime<Utc>]) -> String {
    Value::Array(history.iter().map(|time| Value::String(format_utc(*time))).collect()).to_string()
}

/// Writes the history atomically (temporary file plus rename; the previous file stays as `.bak`).
pub fn write_restart_history(path: &Path, history: &[DateTime<Utc>]) -> io::Result<()> {
    write_atomic(path, format_restart_history(history).as_bytes(), true)
}

/// Whether one more automatic restart is allowed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestartDecision {
    /// Allowed; the history to save (the restarts of the last 30 minutes plus `now`).
    Allowed(Vec<DateTime<Utc>>),
    /// Not allowed: this many restarts happened within the last 30 minutes.
    TooMany(usize),
}

/// Keeps the restarts less than 30 minutes before `now` and allows one more while there are fewer than 3.
pub fn decide_restart(history: Vec<DateTime<Utc>>, now: DateTime<Utc>) -> RestartDecision {
    let mut recent: Vec<DateTime<Utc>> =
        history.into_iter().filter(|time| now - *time < CRASH_RESTART_WINDOW).collect();
    if recent.len() >= MAX_CRASH_RESTARTS {
        return RestartDecision::TooMany(recent.len());
    }
    recent.push(now);
    RestartDecision::Allowed(recent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(minute: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 30, 12, minute, 0).unwrap()
    }

    #[test]
    fn three_restarts_in_thirty_minutes_at_most() {
        let now = at(40);
        assert_eq!(decide_restart(vec![], now), RestartDecision::Allowed(vec![now]));
        assert_eq!(decide_restart(vec![at(15), at(20)], now), RestartDecision::Allowed(vec![at(15), at(20), now]));
        assert_eq!(decide_restart(vec![at(15), at(20), at(30)], now), RestartDecision::TooMany(3));
        // Exactly 30 minutes ago no longer counts; older entries are dropped from the saved history.
        assert_eq!(
            decide_restart(vec![at(0), at(10), at(20), at(30)], now),
            RestartDecision::Allowed(vec![at(20), at(30), now])
        );
    }

    #[test]
    fn the_file_round_trips_and_damage_counts_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CRASH_RESTART_HISTORY_FILE);
        assert!(read_restart_history(&path).is_empty());
        let history = vec![at(1), at(2) + Duration::milliseconds(250)];
        write_restart_history(&path, &history).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"["2026-11-30T12:01:00Z","2026-11-30T12:02:00.25Z"]"#);
        assert_eq!(read_restart_history(&path), history);
        for damaged in ["", "[", "{}", "[1]", "[null]", "[\"yesterday\"]", "\"2026-11-30T12:01:00Z\""] {
            std::fs::write(&path, damaged).unwrap();
            assert!(read_restart_history(&path).is_empty(), "{damaged:?} counts as empty");
        }
        assert_eq!(parse_restart_history("null"), Some(vec![]));
        assert_eq!(parse_restart_history("[\"2026-11-30T12:01:00\"]"), Some(vec![at(1)]));
    }
}
