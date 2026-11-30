//! The clock of the launcher (`DateTime.UtcNow`/`DateTime.Now` of the C# version) and the conversions between .NET
//! `TimeSpan`, chrono and std durations.
//!
//! Every decision that compares wall clock times (start dates, the daily restart schedule, pauses, countdown ends)
//! reads the [`Clock`]; waiting uses tokio timers. [`TokioClock`] follows tokio's clock, so tests with paused time see
//! a consistent world when they advance it.

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeDelta, TimeZone, Utc};
use std::time::Duration;
use trebuchet_data::TimeSpan;

/// Wall clock of the launcher.
pub trait Clock: Send + Sync {
    /// `DateTime.UtcNow`.
    fn now_utc(&self) -> DateTime<Utc>;
    /// The local time of a UTC time (`ToLocalTime`).
    fn utc_to_local(&self, utc: DateTime<Utc>) -> NaiveDateTime;
    /// The UTC time of a local time (`DateTime.SpecifyKind(local, Local).ToUniversalTime()`).
    fn local_to_utc(&self, local: NaiveDateTime) -> DateTime<Utc>;

    /// `DateTime.Now`.
    fn now_local(&self) -> NaiveDateTime {
        self.utc_to_local(self.now_utc())
    }
}

/// The system clock and the time zone of the system.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_utc(&self) -> DateTime<Utc> {
        Utc::now()
    }

    fn utc_to_local(&self, utc: DateTime<Utc>) -> NaiveDateTime {
        utc.with_timezone(&Local).naive_local()
    }

    fn local_to_utc(&self, local: NaiveDateTime) -> DateTime<Utc> {
        // A time that does not exist (spring forward) or exists twice (fall back) takes the earlier reading, like
        // .NET does for an ambiguous time; a missing one is moved by an hour.
        match Local.from_local_datetime(&local).earliest() {
            Some(time) => time.with_timezone(&Utc),
            None => Local
                .from_local_datetime(&(local + TimeDelta::hours(1)))
                .earliest()
                .map_or_else(|| local.and_utc(), |time| time.with_timezone(&Utc)),
        }
    }
}

/// A clock that starts at a given UTC time and moves with tokio's clock, in a fixed time zone. With paused time
/// (`tokio::time::pause`, `#[tokio::test(start_paused = true)]`) it moves only when tokio's time is advanced, so the
/// timers of the launcher and its clock agree.
#[derive(Debug, Clone)]
pub struct TokioClock {
    base: DateTime<Utc>,
    start: tokio::time::Instant,
    offset: FixedOffset,
}

impl TokioClock {
    /// A clock reading `base` now, with local time `offset` east of UTC.
    pub fn new(base: DateTime<Utc>, offset: FixedOffset) -> Self {
        Self { base, start: tokio::time::Instant::now(), offset }
    }
}

impl Clock for TokioClock {
    fn now_utc(&self) -> DateTime<Utc> {
        let elapsed = tokio::time::Instant::now().saturating_duration_since(self.start);
        self.base + TimeDelta::from_std(elapsed).unwrap_or(TimeDelta::MAX)
    }

    fn utc_to_local(&self, utc: DateTime<Utc>) -> NaiveDateTime {
        utc.with_timezone(&self.offset).naive_local()
    }

    fn local_to_utc(&self, local: NaiveDateTime) -> DateTime<Utc> {
        (local - TimeDelta::seconds(i64::from(self.offset.local_minus_utc()))).and_utc()
    }
}

/// A .NET `TimeSpan` as a chrono span (100 ns ticks, saturating).
pub fn span(value: TimeSpan) -> TimeDelta {
    TimeDelta::microseconds(value.ticks() / 10)
}

/// A chrono span as a .NET `TimeSpan`.
pub fn time_span(value: TimeDelta) -> TimeSpan {
    TimeSpan::from_ticks(
        value
            .num_microseconds()
            .map_or(if value < TimeDelta::zero() { i64::MIN } else { i64::MAX }, |us| us.saturating_mul(10)),
    )
}

/// A std duration as a chrono span (saturating).
pub fn delta(value: Duration) -> TimeDelta {
    TimeDelta::from_std(value).unwrap_or(TimeDelta::MAX)
}

/// A chrono span as a std duration to sleep; negative spans are zero.
pub fn to_std(value: TimeDelta) -> Duration {
    value.to_std().unwrap_or(Duration::ZERO)
}

/// Total minutes of a span (`TimeSpan.TotalMinutes`).
pub fn total_minutes(value: TimeDelta) -> f64 {
    value.num_milliseconds() as f64 / 60_000.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    #[test]
    fn conversions() {
        assert_eq!(span(TimeSpan::from_minutes(5)), TimeDelta::minutes(5));
        assert_eq!(span(TimeSpan::from_ticks(15)), TimeDelta::microseconds(1));
        assert_eq!(time_span(TimeDelta::hours(2)), TimeSpan::from_hours(2));
        assert_eq!(to_std(TimeDelta::seconds(-3)), Duration::ZERO);
        assert_eq!(delta(Duration::from_secs(90)), TimeDelta::seconds(90));
        assert!((total_minutes(TimeDelta::seconds(90)) - 1.5).abs() < f64::EPSILON);
    }

    #[tokio::test(start_paused = true)]
    async fn tokio_clock_follows_paused_time() {
        let base = DateTime::parse_from_rfc3339("2026-11-30T12:00:00Z").unwrap().with_timezone(&Utc);
        let clock = TokioClock::new(base, FixedOffset::east_opt(3600).unwrap());
        assert_eq!(clock.now_utc(), base);
        tokio::time::advance(Duration::from_secs(120)).await;
        assert_eq!(clock.now_utc(), base + TimeDelta::minutes(2));
        let local = clock.now_local();
        assert_eq!(local, NaiveDate::from_ymd_opt(2026, 11, 30).unwrap().and_hms_opt(13, 2, 0).unwrap());
        assert_eq!(clock.local_to_utc(local), clock.now_utc());
    }
}
