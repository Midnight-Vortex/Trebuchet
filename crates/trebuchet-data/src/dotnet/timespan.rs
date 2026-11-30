//! .NET `TimeSpan` with the JSON form of System.Text.Json: the constant ("c") format `[-][d.]hh:mm:ss[.fffffff]`.

use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use std::time::Duration;

/// A .NET `TimeSpan`: a signed number of 100 ns ticks. Kept as ticks so every value of a C# file survives a round
/// trip, negative ones included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct TimeSpan {
    ticks: i64,
}

impl TimeSpan {
    /// `TimeSpan.TicksPerMillisecond` (a tick is 100 ns).
    pub const TICKS_PER_MILLISECOND: i64 = 10_000;
    /// `TimeSpan.TicksPerSecond`.
    pub const TICKS_PER_SECOND: i64 = 10_000_000;
    /// `TimeSpan.TicksPerMinute`.
    pub const TICKS_PER_MINUTE: i64 = 60 * Self::TICKS_PER_SECOND;
    /// `TimeSpan.TicksPerHour`.
    pub const TICKS_PER_HOUR: i64 = 60 * Self::TICKS_PER_MINUTE;
    /// `TimeSpan.TicksPerDay`.
    pub const TICKS_PER_DAY: i64 = 24 * Self::TICKS_PER_HOUR;
    /// `TimeSpan.Zero`.
    pub const ZERO: TimeSpan = TimeSpan { ticks: 0 };
    /// `TimeSpan.MaxValue`.
    pub const MAX: TimeSpan = TimeSpan { ticks: i64::MAX };
    /// `TimeSpan.MinValue`.
    pub const MIN: TimeSpan = TimeSpan { ticks: i64::MIN };

    /// `new TimeSpan(ticks)`.
    pub const fn from_ticks(ticks: i64) -> Self {
        TimeSpan { ticks }
    }

    /// `TimeSpan.FromSeconds` for whole seconds.
    pub const fn from_seconds(seconds: i64) -> Self {
        TimeSpan { ticks: seconds * Self::TICKS_PER_SECOND }
    }

    /// `TimeSpan.FromMinutes` for whole minutes.
    pub const fn from_minutes(minutes: i64) -> Self {
        TimeSpan { ticks: minutes * Self::TICKS_PER_MINUTE }
    }

    /// `TimeSpan.FromHours` for whole hours.
    pub const fn from_hours(hours: i64) -> Self {
        TimeSpan { ticks: hours * Self::TICKS_PER_HOUR }
    }

    /// `TimeSpan.FromDays` for whole days.
    pub const fn from_days(days: i64) -> Self {
        TimeSpan { ticks: days * Self::TICKS_PER_DAY }
    }

    /// `TimeSpan.Ticks`.
    pub const fn ticks(self) -> i64 {
        self.ticks
    }

    /// `TimeSpan.TotalMinutes`.
    pub fn total_minutes(self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_MINUTE as f64
    }

    /// `TimeSpan.TotalSeconds`.
    pub fn total_seconds(self) -> f64 {
        self.ticks as f64 / Self::TICKS_PER_SECOND as f64
    }

    /// The span as a [`Duration`]; `None` when it is negative.
    pub fn to_duration(self) -> Option<Duration> {
        let ticks = u64::try_from(self.ticks).ok()?;
        Some(Duration::new(ticks / Self::TICKS_PER_SECOND as u64, (ticks % Self::TICKS_PER_SECOND as u64) as u32 * 100))
    }

    /// A [`Duration`] as a span (rounded down to 100 ns, saturating at [`TimeSpan::MAX`]).
    pub fn from_duration(duration: Duration) -> Self {
        let ticks = duration.as_nanos() / 100;
        TimeSpan { ticks: i64::try_from(ticks).unwrap_or(i64::MAX) }
    }

    /// `TimeSpan.ToString("c")`: `[-][d.]hh:mm:ss[.fffffff]`, the fraction with all seven digits when it is not 0.
    pub fn to_constant_string(self) -> String {
        let negative = self.ticks < 0;
        let ticks = self.ticks.unsigned_abs();
        let per_day = Self::TICKS_PER_DAY as u64;
        let days = ticks / per_day;
        let rest = ticks % per_day;
        let hours = rest / Self::TICKS_PER_HOUR as u64;
        let minutes = rest / Self::TICKS_PER_MINUTE as u64 % 60;
        let seconds = rest / Self::TICKS_PER_SECOND as u64 % 60;
        let fraction = rest % Self::TICKS_PER_SECOND as u64;
        let mut out = String::new();
        if negative {
            out.push('-');
        }
        if days > 0 {
            out.push_str(&format!("{days}."));
        }
        out.push_str(&format!("{hours:02}:{minutes:02}:{seconds:02}"));
        if fraction > 0 {
            out.push_str(&format!(".{fraction:07}"));
        }
        out
    }

    /// Reads the constant format as System.Text.Json does (`Utf8Parser.TryParse(..., 'c')` over the whole text):
    /// `[-][d.]hh:mm[:ss[.f{1,7}]]` or `[-]d`, 8 to 26 characters, hours below 24, minutes and seconds below 60.
    pub fn parse_constant(text: &str) -> Option<Self> {
        if !(8..=26).contains(&text.len()) {
            return None;
        }
        let (negative, body) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let number = |s: &str| -> Option<u64> {
            if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            s.parse().ok()
        };
        let (days, time) = match body.find(':') {
            None => (number(body)?, None),
            Some(colon) => match body[..colon].find('.') {
                Some(dot) => (number(&body[..dot])?, Some(&body[dot + 1..])),
                None => (0, Some(body)),
            },
        };
        let (mut hours, mut minutes, mut seconds, mut fraction) = (0u64, 0u64, 0u64, 0u64);
        if let Some(time) = time {
            let (clock, fraction_text) = match time.find('.') {
                Some(dot) => (&time[..dot], Some(&time[dot + 1..])),
                None => (time, None),
            };
            let parts: Vec<&str> = clock.split(':').collect();
            if !(2..=3).contains(&parts.len()) || (fraction_text.is_some() && parts.len() != 3) {
                return None;
            }
            hours = number(parts[0])?;
            minutes = number(parts[1])?;
            if parts.len() == 3 {
                seconds = number(parts[2])?;
            }
            if let Some(digits) = fraction_text {
                if digits.len() > 7 {
                    return None;
                }
                fraction = number(digits)? * 10u64.pow(7 - digits.len() as u32);
            }
            if hours > 23 || minutes > 59 || seconds > 59 {
                return None;
            }
        }
        let total = days
            .checked_mul(Self::TICKS_PER_DAY as u64)?
            .checked_add(hours * Self::TICKS_PER_HOUR as u64 + minutes * Self::TICKS_PER_MINUTE as u64)?
            .checked_add(seconds * Self::TICKS_PER_SECOND as u64 + fraction)?;
        let ticks = if negative {
            if total == 1u64 << 63 { i64::MIN } else { -i64::try_from(total).ok()? }
        } else {
            i64::try_from(total).ok()?
        };
        Some(TimeSpan { ticks })
    }
}

impl std::ops::Add for TimeSpan {
    type Output = TimeSpan;
    fn add(self, rhs: TimeSpan) -> TimeSpan {
        TimeSpan { ticks: self.ticks.saturating_add(rhs.ticks) }
    }
}

impl std::ops::Sub for TimeSpan {
    type Output = TimeSpan;
    fn sub(self, rhs: TimeSpan) -> TimeSpan {
        TimeSpan { ticks: self.ticks.saturating_sub(rhs.ticks) }
    }
}

impl From<Duration> for TimeSpan {
    fn from(duration: Duration) -> Self {
        TimeSpan::from_duration(duration)
    }
}

impl fmt::Display for TimeSpan {
    /// The constant ("c") format, as in the JSON files.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_constant_string())
    }
}

/// Error of [`TimeSpan::from_str`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("'{0}' is not a TimeSpan in the format [-][d.]hh:mm:ss[.fffffff]")]
pub struct ParseTimeSpanError(pub String);

impl FromStr for TimeSpan {
    type Err = ParseTimeSpanError;
    fn from_str(text: &str) -> Result<Self, Self::Err> {
        TimeSpan::parse_constant(text).ok_or_else(|| ParseTimeSpanError(text.to_string()))
    }
}

impl Serialize for TimeSpan {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_constant_string())
    }
}

impl<'de> Deserialize<'de> for TimeSpan {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TimeSpanVisitor;
        impl Visitor<'_> for TimeSpanVisitor {
            type Value = TimeSpan;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a TimeSpan string like \"00:05:00\"")
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<TimeSpan, E> {
                TimeSpan::parse_constant(value).ok_or_else(|| E::custom(ParseTimeSpanError(value.to_string())))
            }
        }
        deserializer.deserialize_str(TimeSpanVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn constant_format() {
        assert_eq!(TimeSpan::from_minutes(5).to_string(), "00:05:00");
        assert_eq!(TimeSpan::from_days(1).to_string(), "1.00:00:00");
        assert_eq!(TimeSpan::from_hours(2).to_string(), "02:00:00");
        assert_eq!(TimeSpan::from_ticks(15_000_000).to_string(), "00:00:01.5000000");
        assert_eq!(TimeSpan::from_ticks(-TimeSpan::TICKS_PER_DAY - 1).to_string(), "-1.00:00:00.0000001");
        assert_eq!(TimeSpan::MAX.to_string(), "10675199.02:48:05.4775807");
        assert_eq!(TimeSpan::MIN.to_string(), "-10675199.02:48:05.4775808");
    }

    #[test]
    fn parse_constant_format() {
        let parse = |s: &str| TimeSpan::parse_constant(s);
        assert_eq!(parse("00:05:00"), Some(TimeSpan::from_minutes(5)));
        assert_eq!(parse("1.00:00:00"), Some(TimeSpan::from_days(1)));
        assert_eq!(parse("00:00:01.5"), Some(TimeSpan::from_ticks(15_000_000)));
        assert_eq!(parse("00:00:01.5000000"), Some(TimeSpan::from_ticks(15_000_000)));
        assert_eq!(parse("-00:01:00"), Some(TimeSpan::from_minutes(-1)));
        assert_eq!(parse("01.12:30"), Some(TimeSpan::from_days(1) + TimeSpan::from_minutes(750)));
        assert_eq!(parse("10675199.02:48:05.4775807"), Some(TimeSpan::MAX));
        assert_eq!(parse("-10675199.02:48:05.4775808"), Some(TimeSpan::MIN));
        for bad in
            ["5", "00:60:00", "24:00:00", "00:00:00.12345678", "2021-06-18", "aa:bb:cc", "00:00:00 ", " 00:00:00"]
        {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn json_round_trip() {
        let values = vec![TimeSpan::from_hours(12), TimeSpan::from_ticks(1), TimeSpan::ZERO];
        let json = serde_json::to_string(&values).unwrap();
        assert_eq!(json, r#"["12:00:00","00:00:00.0000001","00:00:00"]"#);
        assert_eq!(serde_json::from_str::<Vec<TimeSpan>>(&json).unwrap(), values);
        assert!(serde_json::from_str::<TimeSpan>("300").is_err());
    }

    #[test]
    fn durations() {
        assert_eq!(TimeSpan::from_minutes(5).to_duration(), Some(Duration::from_secs(300)));
        assert_eq!(TimeSpan::from_seconds(-1).to_duration(), None);
        assert_eq!(TimeSpan::from(Duration::from_millis(1500)), TimeSpan::from_ticks(15_000_000));
    }
}
