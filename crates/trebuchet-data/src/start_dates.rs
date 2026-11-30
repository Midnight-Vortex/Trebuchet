//! Start times of the server instances, `<data>/<edition>/ServerInstances/start-dates.json` (port of
//! `TrebuchetLib/StartDates.cs` and `Launcher.LoadStartDates`/`AddStartDate`/`StartDateCount`).
//!
//! Format: compact JSON `[{"Instance":0,"Date":"2026-11-30T15:54:12.1234567Z"}, ...]`, the last 50 starts.

use crate::dotnet::datetime::{min_value, serde_utc};
use crate::json::{read_text, to_string_compact};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::Path;

/// Starts that are kept (`Launcher.AddStartDate`).
pub const MAX_START_DATES: usize = 50;

/// Port of `StartDates`: one start of a server instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StartDate {
    /// `Instance`.
    #[serde(rename = "Instance")]
    pub instance: i32,
    /// `Date` (UTC).
    #[serde(rename = "Date", with = "serde_utc")]
    pub date: DateTime<Utc>,
}

impl Default for StartDate {
    fn default() -> Self {
        StartDate { instance: 0, date: min_value() }
    }
}

/// Port of `Launcher.LoadStartDates`: a missing, empty or unreadable file gives no starts.
pub fn load_start_dates(path: &Path) -> Vec<StartDate> {
    let Ok(json) = read_text(path) else { return Vec::new() };
    if json.is_empty() {
        return Vec::new();
    }
    serde_json::from_str::<Option<Vec<StartDate>>>(&json).ok().flatten().unwrap_or_default()
}

/// The list part of `Launcher.AddStartDate`: adds a start and keeps the last [`MAX_START_DATES`].
pub fn add_start_date(dates: &mut Vec<StartDate>, instance: i32, now: DateTime<Utc>) {
    dates.push(StartDate { instance, date: now });
    if dates.len() > MAX_START_DATES {
        dates.drain(..dates.len() - MAX_START_DATES);
    }
}

/// The file part of `Launcher.AddStartDate`: writes the list (plain write, as `File.WriteAllText`).
pub fn save_start_dates(path: &Path, dates: &[StartDate]) -> io::Result<()> {
    let json = to_string_compact(dates).map_err(io::Error::other)?;
    std::fs::write(path, json)
}

/// Port of `Launcher.StartDateCount`: starts of `instance` after `since` (`now - timeSpan`).
pub fn count_starts_since(dates: &[StartDate], instance: i32, since: DateTime<Utc>) -> usize {
    dates.iter().filter(|d| d.date > since && d.instance == instance).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn keeps_the_last_fifty_and_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("start-dates.json");
        assert!(load_start_dates(&path).is_empty());
        std::fs::write(&path, "").unwrap();
        assert!(load_start_dates(&path).is_empty());
        std::fs::write(&path, "{broken").unwrap();
        assert!(load_start_dates(&path).is_empty());
        std::fs::write(&path, "null").unwrap();
        assert!(load_start_dates(&path).is_empty());

        let now = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);
        let mut dates = Vec::new();
        for i in 0..55 {
            add_start_date(&mut dates, i % 2, now - Duration::minutes(55 - i as i64));
        }
        assert_eq!(dates.len(), 50);
        assert_eq!(dates[0].date, now - Duration::minutes(50));
        save_start_dates(&path, &dates).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with(r#"[{"Instance":1,"Date":"2026-11-30T11:10:00Z"}"#), "{text}");
        assert_eq!(load_start_dates(&path), dates);
        assert_eq!(count_starts_since(&dates, 0, now - Duration::minutes(10)), 5);
    }

    #[test]
    fn reads_csharp_values() {
        let dates: Vec<StartDate> = serde_json::from_str(
            r#"[{"Instance":3,"Date":"2026-11-30T15:54:12.1234567Z"},{"Date":"2026-11-30T15:54:12"}]"#,
        )
        .unwrap();
        assert_eq!(dates[0].instance, 3);
        assert_eq!(dates[1].instance, 0);
        assert_eq!(crate::dotnet::datetime::format_iso_utc(&dates[0].date), "2026-11-30T15:54:12.1234567Z");
    }
}
