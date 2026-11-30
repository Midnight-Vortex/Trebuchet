//! .NET `DateTime` as System.Text.Json writes and reads it (ISO 8601), and the culture formats Trebuchet shows.

use chrono::{DateTime, Datelike, FixedOffset, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Timelike, Utc};

/// `DateTime.MinValue` (0001-01-01 00:00:00), the value of a `DateTime` field missing in a file.
pub fn min_value() -> DateTime<Utc> {
    NaiveDate::from_ymd_opt(1, 1, 1).and_then(|d| d.and_hms_opt(0, 0, 0)).map(|d| d.and_utc()).unwrap_or_default()
}

/// A UTC time as System.Text.Json writes a `DateTime` of kind UTC: `yyyy-MM-ddTHH:mm:ss[.fffffff]Z`, the fraction
/// in 100 ns ticks with its trailing zeros removed (none at all for whole seconds).
pub fn format_iso_utc(time: &DateTime<Utc>) -> String {
    let mut out = time.format("%Y-%m-%dT%H:%M:%S").to_string();
    let ticks = time.timestamp_subsec_nanos() / 100;
    if ticks > 0 {
        let fraction = format!("{ticks:07}");
        out.push('.');
        out.push_str(fraction.trim_end_matches('0'));
    }
    out.push('Z');
    out
}

fn digits(text: &str, count: usize) -> Option<u32> {
    let part = text.get(..count)?;
    if !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    part.parse().ok()
}

/// Reads a `DateTime` the way System.Text.Json does: `yyyy-MM-dd[THH:mm[:ss[.fraction]]][Z|±HH[:mm]]`.
/// A time with an offset is converted to UTC; a time without one is taken as UTC (the C# code only compares such
/// values with `DateTime.UtcNow`). Digits beyond the seventh of the fraction are dropped.
pub fn parse_iso(text: &str) -> Option<DateTime<Utc>> {
    let date = NaiveDate::from_ymd_opt(
        digits(text, 4)? as i32,
        digits(text.get(5..)?, 2)?,
        digits(text.get(8..)?, 2)?,
    )?;
    if text.as_bytes().get(4) != Some(&b'-') || text.as_bytes().get(7) != Some(&b'-') {
        return None;
    }
    let mut rest = &text[10..];
    let mut time = NaiveTime::MIN;
    if let Some(after) = rest.strip_prefix('T') {
        let hour = digits(after, 2)?;
        if after.as_bytes().get(2) != Some(&b':') {
            return None;
        }
        let minute = digits(after.get(3..)?, 2)?;
        rest = &after[5..];
        let mut second = 0;
        let mut nanos = 0;
        if let Some(after) = rest.strip_prefix(':') {
            second = digits(after, 2)?;
            rest = &after[2..];
            if let Some(after) = rest.strip_prefix('.') {
                let count = after.bytes().take_while(u8::is_ascii_digit).count();
                if count == 0 {
                    return None;
                }
                let kept = &after[..count.min(7)];
                nanos = kept.parse::<u32>().ok()? * 10u32.pow(7 - kept.len() as u32) * 100;
                rest = &after[count..];
            }
        }
        time = NaiveTime::from_hms_nano_opt(hour, minute, second, nanos)?;
    }
    let local = NaiveDateTime::new(date, time);
    let offset_seconds = match rest {
        "" | "Z" => 0,
        _ => {
            let sign = match rest.as_bytes()[0] {
                b'+' => 1,
                b'-' => -1,
                _ => return None,
            };
            let body = &rest[1..];
            let (hours, minutes) = match body.len() {
                2 => (digits(body, 2)?, 0),
                4 => (digits(body, 2)?, digits(&body[2..], 2)?),
                5 if body.as_bytes()[2] == b':' => (digits(body, 2)?, digits(&body[3..], 2)?),
                _ => return None,
            };
            if hours > 14 || minutes > 59 {
                return None;
            }
            sign * (hours as i32 * 3600 + minutes as i32 * 60)
        }
    };
    let offset = FixedOffset::east_opt(offset_seconds)?;
    offset.from_local_datetime(&local).single().map(|t| t.with_timezone(&Utc))
}

/// Serde helpers for a `DateTime<Utc>` field in the System.Text.Json form (`#[serde(with = "...")]`).
pub mod serde_utc {
    use super::{format_iso_utc, parse_iso};
    use chrono::{DateTime, Utc};
    use serde::{Deserialize, Deserializer, Serializer, de};

    /// Writes the time as [`format_iso_utc`].
    pub fn serialize<S: Serializer>(time: &DateTime<Utc>, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format_iso_utc(time))
    }

    /// Reads the time with [`parse_iso`].
    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<DateTime<Utc>, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse_iso(&text).ok_or_else(|| de::Error::custom(format!("'{text}' is not an ISO 8601 date and time")))
    }
}

const WEEKDAYS_EN: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
const WEEKDAYS_DE: [&str; 7] = ["Montag", "Dienstag", "Mittwoch", "Donnerstag", "Freitag", "Samstag", "Sonntag"];
const WEEKDAYS_FR: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const MONTHS_DE: [&str; 12] = [
    "Januar",
    "Februar",
    "März",
    "April",
    "Mai",
    "Juni",
    "Juli",
    "August",
    "September",
    "Oktober",
    "November",
    "Dezember",
];
const MONTHS_FR: [&str; 12] = [
    "janvier",
    "février",
    "mars",
    "avril",
    "mai",
    "juin",
    "juillet",
    "août",
    "septembre",
    "octobre",
    "novembre",
    "décembre",
];

/// `DateTime.ToString("f", culture)` (long date, short time) for the cultures Trebuchet ships:
/// `en`/`en-US` "Monday, November 30, 2026 3:54 PM", other `en-*` "Monday, 30 November 2026 15:54",
/// `de-*` "Montag, 30. November 2026 15:54", `fr-*` "lundi 30 novembre 2026 15:54", anything else the invariant
/// culture "Monday, 30 November 2026 15:54".
pub fn format_full_short(time: &NaiveDateTime, culture: &str) -> String {
    let weekday = time.weekday().num_days_from_monday() as usize;
    let month = time.month0() as usize;
    let (day, year, hour, minute) = (time.day(), time.year(), time.hour(), time.minute());
    let culture = culture.to_ascii_lowercase();
    let language = culture.split(['-', '_']).next().unwrap_or_default();
    match language {
        "de" => format!("{}, {day}. {} {year:04} {hour:02}:{minute:02}", WEEKDAYS_DE[weekday], MONTHS_DE[month]),
        "fr" => format!("{} {day} {} {year:04} {hour:02}:{minute:02}", WEEKDAYS_FR[weekday], MONTHS_FR[month]),
        "en" if culture == "en" || culture == "en-us" => {
            let (hour12, suffix) = match hour {
                0 => (12, "AM"),
                1..=11 => (hour, "AM"),
                12 => (12, "PM"),
                _ => (hour - 12, "PM"),
            };
            format!("{}, {} {day}, {year:04} {hour12}:{minute:02} {suffix}", WEEKDAYS_EN[weekday], MONTHS_EN[month])
        }
        "en" => format!("{}, {day} {} {year:04} {hour:02}:{minute:02}", WEEKDAYS_EN[weekday], MONTHS_EN[month]),
        _ => format!("{}, {day:02} {} {year:04} {hour:02}:{minute:02}", WEEKDAYS_EN[weekday], MONTHS_EN[month]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn writes_like_system_text_json() {
        assert_eq!(format_iso_utc(&utc("2026-11-30T15:54:12Z")), "2026-11-30T15:54:12Z");
        assert_eq!(format_iso_utc(&utc("2026-11-30T15:54:12.1234567Z")), "2026-11-30T15:54:12.1234567Z");
        assert_eq!(format_iso_utc(&utc("2026-11-30T15:54:12.120Z")), "2026-11-30T15:54:12.12Z");
        assert_eq!(format_iso_utc(&utc("2026-11-30T15:54:12.123456789Z")), "2026-11-30T15:54:12.1234567Z");
        assert_eq!(format_iso_utc(&min_value()), "0001-01-01T00:00:00Z");
    }

    #[test]
    fn reads_like_system_text_json() {
        assert_eq!(parse_iso("2026-11-30T15:54:12.1234567Z"), Some(utc("2026-11-30T15:54:12.1234567Z")));
        assert_eq!(parse_iso("2026-11-30T15:54:12Z"), Some(utc("2026-11-30T15:54:12Z")));
        assert_eq!(parse_iso("2026-11-30T15:54:12"), Some(utc("2026-11-30T15:54:12Z")));
        assert_eq!(parse_iso("2026-11-30T16:54:12+01:00"), Some(utc("2026-11-30T15:54:12Z")));
        assert_eq!(parse_iso("2026-11-30T14:54:12-0100"), Some(utc("2026-11-30T15:54:12Z")));
        assert_eq!(parse_iso("2026-11-30"), Some(utc("2026-11-30T00:00:00Z")));
        assert_eq!(parse_iso("2026-11-30T15:54"), Some(utc("2026-11-30T15:54:00Z")));
        assert_eq!(parse_iso("2026-11-30T15:54:12.123456789Z"), Some(utc("2026-11-30T15:54:12.1234567Z")));
        for bad in ["", "2026-13-01", "2026/11/30", "2026-11-30 15:54:12", "2026-11-30T15:54:12X", "yesterday"] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
    }

    #[test]
    fn full_date_short_time() {
        let time = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(15, 4, 0).unwrap();
        assert_eq!(format_full_short(&time, "en-US"), "Monday, November 30, 2026 3:04 PM");
        assert_eq!(format_full_short(&time, "en-GB"), "Monday, 30 November 2026 15:04");
        assert_eq!(format_full_short(&time, "de-DE"), "Montag, 30. November 2026 15:04");
        assert_eq!(format_full_short(&time, "fr-FR"), "lundi 30 novembre 2026 15:04");
        assert_eq!(format_full_short(&time, ""), "Monday, 30 November 2026 15:04");
        let morning = NaiveDate::from_ymd_opt(2026, 3, 1).unwrap().and_hms_opt(0, 5, 0).unwrap();
        assert_eq!(format_full_short(&morning, "en"), "Sunday, March 1, 2026 12:05 AM");
        assert_eq!(format_full_short(&morning, "de"), "Sonntag, 1. März 2026 00:05");
    }
}
