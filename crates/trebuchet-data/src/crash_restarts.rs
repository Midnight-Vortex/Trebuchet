//! History of automatic restarts after a crash of Trebuchet, `%AppData%\totchinuko\trebuchet\crash-restarts.json`
//! (port of `App.TryRestartAfterCrash` and `App.ReadCrashRestartHistory` in `Trebuchet/App.axaml.cs`).
//!
//! Format: compact JSON `["<UTC time>", ...]`. At most 3 restarts within 30 minutes, then the crash window shows.

use crate::dotnet::datetime::{format_iso_utc, parse_iso};
use crate::json::{read_text, write_all_text_atomic};
use chrono::{DateTime, Duration, Utc};
use std::io;
use std::path::{Path, PathBuf};

/// File name of the history in the settings folder.
pub const CRASH_RESTARTS_FILE: &str = "crash-restarts.json";
/// Restarts allowed within [`CRASH_RESTART_WINDOW_MINUTES`].
pub const CRASH_RESTART_LIMIT: usize = 3;
/// The window of the limit, in minutes.
pub const CRASH_RESTART_WINDOW_MINUTES: i64 = 30;

/// Path of the history in the settings folder.
pub fn crash_restarts_path(config_dir: &Path) -> PathBuf {
    config_dir.join(CRASH_RESTARTS_FILE)
}

/// Port of `App.ReadCrashRestartHistory`: a missing file is empty; a damaged one counts as empty too (with a warning),
/// so a crash during its write never blocks the restarts for good.
pub fn read_crash_restart_history(path: &Path) -> Vec<DateTime<Utc>> {
    if !path.exists() {
        return Vec::new();
    }
    let parsed = read_text(path).map_err(|e| e.to_string()).and_then(|json| {
        let texts = serde_json::from_str::<Option<Vec<String>>>(&json).map_err(|e| e.to_string())?.unwrap_or_default();
        texts.iter().map(|t| parse_iso(t).ok_or_else(|| format!("'{t}' is no date"))).collect::<Result<Vec<_>, _>>()
    });
    parsed.unwrap_or_else(|error| {
        tracing::warn!(%error, "Crash restart history {} is unreadable, starting a new one", path.display());
        Vec::new()
    })
}

/// The decision of `App.TryRestartAfterCrash`: the restarts of the last 30 minutes (`now - x < 30 min`, times in the
/// future included) and whether one more is allowed (fewer than 3).
pub fn crash_restart_allowed(history: &[DateTime<Utc>], now: DateTime<Utc>) -> (Vec<DateTime<Utc>>, bool) {
    let window = Duration::minutes(CRASH_RESTART_WINDOW_MINUTES);
    let recent: Vec<DateTime<Utc>> = history.iter().copied().filter(|time| now - *time < window).collect();
    let allowed = recent.len() < CRASH_RESTART_LIMIT;
    (recent, allowed)
}

/// Port of the history part of `App.TryRestartAfterCrash`: reads the history and, when a restart is allowed, adds
/// `now` and writes it (temporary file and rename). Returns whether Trebuchet may restart itself.
pub fn record_crash_restart(path: &Path, now: DateTime<Utc>) -> io::Result<bool> {
    let (mut recent, allowed) = crash_restart_allowed(&read_crash_restart_history(path), now);
    if !allowed {
        return Ok(false);
    }
    recent.push(now);
    let texts: Vec<String> = recent.iter().map(format_iso_utc).collect();
    let json = crate::json::to_string_compact(&texts).map_err(io::Error::other)?;
    write_all_text_atomic(path, &json, true)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_restarts_in_thirty_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let path = crash_restarts_path(dir.path());
        let start = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);
        for minute in [0, 5, 10] {
            assert!(record_crash_restart(&path, start + Duration::minutes(minute)).unwrap());
        }
        assert!(!record_crash_restart(&path, start + Duration::minutes(20)).unwrap(), "the fourth within 30 minutes");
        assert_eq!(read_crash_restart_history(&path).len(), 3);
        assert!(record_crash_restart(&path, start + Duration::minutes(31)).unwrap(), "the first one left the window");
        assert_eq!(read_crash_restart_history(&path).len(), 3);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(r#"["2026-11-30T12:05:00Z","#), "{text}");

        std::fs::write(&path, "[\"2026-11-30T12:00").unwrap();
        assert!(read_crash_restart_history(&path).is_empty(), "a damaged history counts as empty");
        std::fs::write(&path, r#"["2026-11-30T12:00:00.5Z"]"#).unwrap();
        assert_eq!(read_crash_restart_history(&path).len(), 1);
    }
}
