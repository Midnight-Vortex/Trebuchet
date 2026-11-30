//! Dates and durations the way the C# Trebuchet writes them into its JSON files.
//!
//! System.Text.Json writes a `DateTime` in the round-trip format with the fraction of the 100 ns ticks trimmed of its
//! trailing zeros (`2026-11-30T14:58:01.1234567Z`, `2026-11-30T14:58:01Z`) and a `TimeSpan` in the constant format
//! `"c"` (`[-][d.]hh:mm:ss[.fffffff]`). The crash restart history, the session marker, the crash reports and the
//! converted settings of an old installation all use these formats.

use chrono::{DateTime, Datelike, FixedOffset, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};
use regex::Regex;
use std::sync::LazyLock;

/// Ticks (100 ns) per second, as in .NET.
const TICKS_PER_SECOND: i64 = 10_000_000;

/// How a parsed `DateTime` was qualified (C# `DateTimeKind` after System.Text.Json read it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JsonDateKind {
    /// Written with `Z`.
    Utc,
    /// Written with an offset: System.Text.Json converts it to the local time of the machine.
    Local,
    /// Written without any zone.
    Unspecified,
}

/// A `DateTime` read from JSON like System.Text.Json reads it (port of the `DateTime` handling of
/// `System.Text.Json.Serialization.Converters.DateTimeConverter`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JsonDateTime {
    /// The clock time in the zone given by [`JsonDateTime::kind`] (UTC, the local zone or none).
    pub time: NaiveDateTime,
    /// The kind of the value.
    pub kind: JsonDateKind,
    /// The offset written for a [`JsonDateKind::Local`] value (the local offset at that time).
    pub offset: Option<FixedOffset>,
}

impl JsonDateTime {
    /// The UTC instant of a `DateTime` (C# `DateTime.UtcNow`), as System.Text.Json writes it again.
    pub fn from_utc(time: DateTime<Utc>) -> Self {
        Self { time: time.naive_utc(), kind: JsonDateKind::Utc, offset: None }
    }

    /// `DateTime.MinValue` (`0001-01-01T00:00:00`), the value of a missing `DateTime` property.
    pub fn min_value() -> Self {
        let date = NaiveDate::from_ymd_opt(1, 1, 1).expect("valid date");
        Self { time: date.and_time(NaiveTime::MIN), kind: JsonDateKind::Unspecified, offset: None }
    }

    /// Reads a JSON string value (ISO 8601 as System.Text.Json accepts it). `None` when it is not a valid date.
    pub fn parse(text: &str) -> Option<Self> {
        static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"^(\d{4})-(\d{2})-(\d{2})(?:T(\d{2}):(\d{2})(?::(\d{2})(?:\.(\d{1,16}))?)?)?(Z|[+-]\d{2}:\d{2})?$",
            )
            .expect("valid date pattern")
        });
        let captures = PATTERN.captures(text)?;
        let number = |index: usize| captures.get(index).map(|m| m.as_str().parse::<u32>()).transpose().ok();
        let year = captures.get(1)?.as_str().parse::<i32>().ok()?;
        let date = NaiveDate::from_ymd_opt(year, number(2)??, number(3)??)?;
        let hour = number(4)?.unwrap_or(0);
        let minute = number(5)?.unwrap_or(0);
        let second = number(6)?.unwrap_or(0);
        let nanos = match captures.get(7) {
            Some(fraction) => {
                // Only 7 digits (the ticks) count; System.Text.Json drops the rest.
                let digits: String = fraction.as_str().chars().take(7).collect();
                let ticks: u32 = format!("{digits:0<7}").parse().ok()?;
                ticks * 100
            }
            None => 0,
        };
        let time = date.and_time(NaiveTime::from_hms_nano_opt(hour, minute, second, nanos)?);
        match captures.get(8).map(|m| m.as_str()) {
            None => Some(Self { time, kind: JsonDateKind::Unspecified, offset: None }),
            Some("Z") => Some(Self { time, kind: JsonDateKind::Utc, offset: None }),
            Some(zone) => {
                let sign = if zone.starts_with('-') { -1 } else { 1 };
                let hours: i32 = zone[1..3].parse().ok()?;
                let minutes: i32 = zone[4..6].parse().ok()?;
                let offset = FixedOffset::east_opt(sign * (hours * 3600 + minutes * 60))?;
                let instant = offset.from_local_datetime(&time).single()?;
                let local = instant.with_timezone(&Local);
                Some(Self { time: local.naive_local(), kind: JsonDateKind::Local, offset: Some(*local.offset()) })
            }
        }
    }

    /// The instant in UTC. An unspecified value counts as UTC, as the C# subtraction `DateTime.UtcNow - x` does.
    pub fn to_utc(&self) -> DateTime<Utc> {
        match (self.kind, self.offset) {
            (JsonDateKind::Local, Some(offset)) => match offset.from_local_datetime(&self.time).single() {
                Some(instant) => instant.with_timezone(&Utc),
                None => Utc.from_utc_datetime(&self.time),
            },
            _ => Utc.from_utc_datetime(&self.time),
        }
    }

    /// The value as System.Text.Json writes it (without the quotes).
    pub fn to_json_string(&self) -> String {
        let base = format_naive(&self.time);
        match (self.kind, self.offset) {
            (JsonDateKind::Utc, _) => format!("{base}Z"),
            (JsonDateKind::Local, Some(offset)) => format!("{base}{}", format_offset(offset)),
            _ => base,
        }
    }
}

impl serde::Serialize for JsonDateTime {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_json_string())
    }
}

/// A UTC instant as System.Text.Json writes a `DateTime` of kind UTC: `2026-11-30T14:58:01.1234567Z`.
pub fn format_utc(time: DateTime<Utc>) -> String {
    format!("{}Z", format_naive(&time.naive_utc()))
}

/// `yyyy-MM-ddTHH:mm:ss` plus the trimmed fraction of the ticks.
fn format_naive(time: &NaiveDateTime) -> String {
    let mut text = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        time.year(),
        time.month(),
        time.day(),
        time.hour(),
        time.minute(),
        time.second()
    );
    // A leap second (nanosecond >= 1e9) cannot occur in .NET: clamp it to the last tick of the second.
    let ticks = (time.nanosecond().min(999_999_999) / 100) as i64;
    if ticks != 0 {
        let fraction = format!("{ticks:07}");
        text.push('.');
        text.push_str(fraction.trim_end_matches('0'));
    }
    text
}

/// `+01:00`, `-05:30`, `+00:00` (the .NET `zzz` format).
pub fn format_offset(offset: FixedOffset) -> String {
    let seconds = offset.local_minus_utc();
    let sign = if seconds < 0 { '-' } else { '+' };
    let seconds = seconds.abs();
    format!("{sign}{:02}:{:02}", seconds / 3600, (seconds % 3600) / 60)
}

/// Reads a `TimeSpan` in the constant format `"c"` the way System.Text.Json does (`[-]d`, `[-][d.]hh:mm`,
/// `[-][d.]hh:mm:ss[.fffffff]`). Returns the value in ticks of 100 ns, `None` for anything else.
pub fn parse_timespan(text: &str) -> Option<i64> {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(-)?(?:(\d+)\.)?(\d+):(\d+)(?::(\d+)(?:\.(\d+))?)?$").expect("valid time span pattern")
    });
    static DAYS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(-)?(\d+)$").expect("valid days pattern"));

    if let Some(captures) = DAYS.captures(text) {
        let days: i64 = captures[2].parse::<u32>().ok()?.into();
        let ticks = days.checked_mul(86_400 * TICKS_PER_SECOND)?;
        return Some(if captures.get(1).is_some() { -ticks } else { ticks });
    }
    let captures = PATTERN.captures(text)?;
    let part = |index: usize| -> Option<i64> {
        match captures.get(index) {
            Some(m) => m.as_str().parse::<u32>().ok().map(i64::from),
            None => Some(0),
        }
    };
    let (days, hours, minutes, seconds) = (part(2)?, part(3)?, part(4)?, part(5)?);
    if hours > 23 || minutes > 59 || seconds > 59 {
        return None;
    }
    let fraction = match captures.get(6) {
        Some(m) if m.as_str().len() > 7 => return None,
        Some(m) => format!("{:0<7}", m.as_str()).parse::<i64>().ok()?,
        None => 0,
    };
    let ticks = days
        .checked_mul(86_400)?
        .checked_add(hours * 3600 + minutes * 60 + seconds)?
        .checked_mul(TICKS_PER_SECOND)?
        .checked_add(fraction)?;
    Some(if captures.get(1).is_some() { -ticks } else { ticks })
}

/// Writes ticks of 100 ns as a `TimeSpan` in the constant format `"c"`: `00:05:00`, `1.02:03:04.5000000`.
pub fn format_timespan(ticks: i64) -> String {
    let negative = ticks < 0;
    let ticks = ticks.unsigned_abs();
    let fraction = ticks % TICKS_PER_SECOND as u64;
    let total_seconds = ticks / TICKS_PER_SECOND as u64;
    let days = total_seconds / 86_400;
    let hours = (total_seconds / 3600) % 24;
    let minutes = (total_seconds / 60) % 60;
    let seconds = total_seconds % 60;
    let mut text = String::new();
    if negative {
        text.push('-');
    }
    if days != 0 {
        text.push_str(&format!("{days}."));
    }
    text.push_str(&format!("{hours:02}:{minutes:02}:{seconds:02}"));
    if fraction != 0 {
        text.push_str(&format!(".{fraction:07}"));
    }
    text
}

/// The current local time with its offset (C# `DateTime.Now` / `DateTimeOffset.Now`).
pub fn now_local() -> DateTime<Local> {
    Local::now()
}

/// File name stamp `yyyyMMdd-HHmmss` of the crash reports (`DateTime.Now:yyyyMMdd-HHmmss`).
pub fn file_stamp(time: &DateTime<Local>) -> String {
    time.format("%Y%m%d-%H%M%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates_are_written_like_system_text_json() {
        let time = Utc.with_ymd_and_hms(2026, 11, 30, 14, 58, 1).unwrap();
        assert_eq!(format_utc(time), "2026-11-30T14:58:01Z");
        let precise = time + chrono::Duration::nanoseconds(123_456_700);
        assert_eq!(format_utc(precise), "2026-11-30T14:58:01.1234567Z");
        let trimmed = time + chrono::Duration::milliseconds(120);
        assert_eq!(format_utc(trimmed), "2026-11-30T14:58:01.12Z");
        // Below the 100 ns tick: not written.
        assert_eq!(format_utc(time + chrono::Duration::nanoseconds(99)), "2026-11-30T14:58:01Z");
    }

    #[test]
    fn dates_are_read_like_system_text_json() {
        let utc = JsonDateTime::parse("2026-10-23T18:00:00.5Z").unwrap();
        assert_eq!(utc.kind, JsonDateKind::Utc);
        assert_eq!(utc.to_json_string(), "2026-10-23T18:00:00.5Z");
        assert_eq!(
            utc.to_utc(),
            Utc.with_ymd_and_hms(2026, 10, 23, 18, 0, 0).unwrap() + chrono::Duration::milliseconds(500)
        );

        let unspecified = JsonDateTime::parse("2026-10-23T18:00:00").unwrap();
        assert_eq!(unspecified.kind, JsonDateKind::Unspecified);
        assert_eq!(unspecified.to_json_string(), "2026-10-23T18:00:00");

        let date_only = JsonDateTime::parse("2026-10-23").unwrap();
        assert_eq!(date_only.to_json_string(), "2026-10-23T00:00:00");

        let offset = JsonDateTime::parse("2026-10-23T20:00:00+02:00").unwrap();
        assert_eq!(offset.kind, JsonDateKind::Local);
        assert_eq!(offset.to_utc(), Utc.with_ymd_and_hms(2026, 10, 23, 18, 0, 0).unwrap());

        // More than 7 digits: the rest is dropped.
        let long = JsonDateTime::parse("2026-10-23T18:00:00.123456789Z").unwrap();
        assert_eq!(long.to_json_string(), "2026-10-23T18:00:00.1234567Z");

        for bad in
            ["", "x", "2026-13-01T00:00:00Z", "2026-02-30", "2026-10-23 18:00:00", "18:00", "2026-10-23T25:00:00"]
        {
            assert!(JsonDateTime::parse(bad).is_none(), "{bad} is no date");
        }
        assert_eq!(JsonDateTime::min_value().to_json_string(), "0001-01-01T00:00:00");
    }

    #[test]
    fn offsets_are_written_like_zzz() {
        assert_eq!(format_offset(FixedOffset::east_opt(3600).unwrap()), "+01:00");
        assert_eq!(format_offset(FixedOffset::west_opt(5 * 3600 + 1800).unwrap()), "-05:30");
        assert_eq!(format_offset(FixedOffset::east_opt(0).unwrap()), "+00:00");
    }

    #[test]
    fn time_spans_use_the_constant_format() {
        let minute = 60 * TICKS_PER_SECOND;
        assert_eq!(parse_timespan("00:05:00"), Some(5 * minute));
        assert_eq!(format_timespan(5 * minute), "00:05:00");
        assert_eq!(format_timespan(15 * minute), "00:15:00");
        assert_eq!(parse_timespan("1.02:03:04.5"), Some(((86_400 + 2 * 3600 + 3 * 60 + 4) * 10 + 5) * 1_000_000));
        assert_eq!(format_timespan(parse_timespan("1.02:03:04.5").unwrap()), "1.02:03:04.5000000");
        assert_eq!(parse_timespan("2"), Some(2 * 86_400 * TICKS_PER_SECOND));
        assert_eq!(parse_timespan("1:2"), Some(3600 * TICKS_PER_SECOND + 2 * minute));
        assert_eq!(parse_timespan("-00:00:01"), Some(-TICKS_PER_SECOND));
        assert_eq!(format_timespan(-TICKS_PER_SECOND), "-00:00:01");
        for bad in
            ["", "x", "24:00:00", "00:60:00", "00:00:60", "00:00:00.12345678", "00:05:00 ", " 00:05:00", "1:2:3:4"]
        {
            assert_eq!(parse_timespan(bad), None, "{bad:?} is no time span");
        }
    }
}
