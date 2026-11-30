//! The timing rules of automatic restarts as pure functions (port of `Launcher.GetRestartStartTimes`,
//! `GetNextDailyRestart`, `PlanRestartPostponement`, `GetUpdateCountdown`, `GetRestartWarningLead`,
//! `GetAutoRestartMinUptime` and the warnings of `BuildTimedCountdown`).

use crate::clock::span;
use chrono::{DateTime, NaiveDateTime, NaiveTime, TimeDelta, Timelike, Utc};
use trebuchet_data::{RestartWarning, ServerProfile, TimeSpan};

/// After a daily restart time the tick still starts the restart during this window (`DailyRestartWindow`).
pub const DAILY_RESTART_WINDOW: TimeDelta = TimeDelta::minutes(5);
/// A pause shorter than this is no pause (`MinimumPause`).
pub const MINIMUM_PAUSE: TimeDelta = TimeDelta::minutes(1);
/// The shortest minimum uptime before a scheduled restart (`GetAutoRestartMinUptime`).
pub const MINIMUM_AUTO_RESTART_UPTIME: TimeDelta = TimeDelta::minutes(10);

const DAY: TimeDelta = TimeDelta::days(1);

/// A warning of a countdown: the message sent this long before the end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning {
    pub before: TimeDelta,
    pub message: String,
}

impl Warning {
    pub fn new(before: TimeDelta, message: impl Into<String>) -> Self {
        Self { before, message: message.into() }
    }

    /// A warning of a save.
    pub fn from_profile(warning: &RestartWarning) -> Self {
        Self::new(span(warning.before), warning.message.clone())
    }
}

/// The time of day of a span (`TimeSpan` of `TimeOfDay`); `None` outside a day.
pub fn time_of_day(value: TimeDelta) -> Option<NaiveTime> {
    if value < TimeDelta::zero() || value >= DAY {
        return None;
    }
    NaiveTime::from_hms_opt(0, 0, 0).map(|midnight| midnight + value)
}

/// The span since midnight of a time of day (`DateTime.TimeOfDay`).
pub fn since_midnight(time: NaiveTime) -> TimeDelta {
    TimeDelta::seconds(i64::from(time.num_seconds_from_midnight()))
        + TimeDelta::nanoseconds(i64::from(time.nanosecond() % 1_000_000_000))
}

/// The times of day the restarts of the schedule begin (`GetRestartStartTimes`): the time of the schedule is when the
/// server goes down, so the countdown begins one warning `lead` earlier. Times that do not fit a day are left out;
/// the start of a time just after midnight is the evening before.
pub fn restart_start_times(daily_times: &[TimeSpan], lead: TimeDelta) -> Vec<TimeDelta> {
    daily_times
        .iter()
        .filter(|time| time.ticks() >= 0 && time.ticks() < TimeSpan::TICKS_PER_DAY)
        .map(|&time| span(time))
        .map(|time| {
            let day = DAY.num_microseconds().unwrap_or(i64::MAX);
            let value = (time - lead).num_microseconds().unwrap_or(0);
            TimeDelta::microseconds(((value % day) + day) % day)
        })
        .collect()
}

/// When daily start times start the next automatic restart, as the tick checks them (`GetNextDailyRestart`): the
/// first moment from `now_local` on that lies in the 5 minute window after a start time and not before
/// `not_before_local` (minimum uptime, pause). Looks at today and tomorrow; all times are local. `today_full`: the
/// restarts allowed per day are used up today.
pub fn next_daily_restart(
    start_times: &[TimeDelta],
    now_local: NaiveDateTime,
    not_before_local: NaiveDateTime,
    today_full: bool,
) -> Option<NaiveDateTime> {
    let mut next: Option<NaiveDateTime> = None;
    let earliest = if not_before_local > now_local { not_before_local } else { now_local };
    let today = now_local.date().and_hms_opt(0, 0, 0)?;
    for day in (if today_full { 1 } else { 0 })..=1 {
        let date = today + TimeDelta::days(day);
        for &time in start_times {
            if time < TimeDelta::zero() || time >= DAY {
                continue;
            }
            let window_start = date + time;
            // The tick compares the time of day: the window ends at midnight.
            let mut window_end = window_start + DAILY_RESTART_WINDOW;
            if window_end >= date + DAY {
                window_end = date + DAY - TimeDelta::nanoseconds(100);
            }
            let at = if earliest > window_start { earliest } else { window_start };
            if at <= window_end && next.is_none_or(|n| at < n) {
                next = Some(at);
            }
        }
    }
    next
}

/// The time of day lies in the window of a start time (the check of `PerformAutomaticRestarts`).
pub fn in_restart_window(start_times: &[TimeDelta], time_of_day: TimeDelta) -> bool {
    start_times.iter().any(|&start| time_of_day >= start && time_of_day <= start + DAILY_RESTART_WINDOW)
}

/// The minimum uptime before a scheduled restart: the setting of the save, at least 10 minutes.
pub fn auto_restart_min_uptime(profile: &ServerProfile) -> TimeDelta {
    let configured = span(profile.auto_restart_min_uptime);
    if configured < MINIMUM_AUTO_RESTART_UPTIME { MINIMUM_AUTO_RESTART_UPTIME } else { configured }
}

/// The countdown a scheduled restart begins with (`GetRestartWarningLead`): the longest warning of the save when its
/// warnings are on, zero with a custom stopping sequence (its length is not known) or without warnings.
pub fn restart_warning_lead(profile: &ServerProfile) -> TimeDelta {
    if !profile.stopping_sequence.actions.is_empty() || !profile.use_restart_warnings {
        return TimeDelta::zero();
    }
    profile.restart_warnings.iter().map(|w| span(w.before)).filter(|&b| b > TimeDelta::zero()).max().unwrap_or_default()
}

/// How long the players are warned before a restart for an update (`GetUpdateCountdown`). Only a save that warns its
/// players at all (warnings on, at least one with a time, no stopping sequence of its own) gets a countdown, and only
/// when the configured time (at most 6 hours) is longer than its own longest warning. Zero: the warnings of the save
/// decide.
pub fn update_countdown(profile: Option<&ServerProfile>, configured: TimeDelta) -> TimeDelta {
    let Some(profile) = profile else { return TimeDelta::zero() };
    if !profile.use_restart_warnings || !profile.stopping_sequence.actions.is_empty() {
        return TimeDelta::zero();
    }
    let maximum = span(trebuchet_data::Config::UPDATE_RESTART_COUNTDOWN_MAXIMUM);
    let configured = configured.min(maximum);
    let own = restart_warning_lead(profile);
    if own > TimeDelta::zero() && configured > own { configured } else { TimeDelta::zero() }
}

/// When a restart countdown is postponed by `shift` (`PlanRestartPostponement`): the restart goes down at the old end
/// plus the shift (an end that has passed counts as now). The pause ends one warning lead before that. Returns the
/// pause (`None` when it would be shorter than a minute: the countdown is then replaced by one that ends at the new
/// time) and the new end.
pub fn plan_restart_postponement(
    planned_end: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
    shift: TimeDelta,
    warning_lead: TimeDelta,
) -> (Option<TimeDelta>, DateTime<Utc>) {
    let start = match planned_end {
        Some(planned) if planned > now => planned,
        _ => now,
    };
    let new_end = start + shift;
    let pause = new_end - warning_lead - now;
    ((pause >= MINIMUM_PAUSE).then_some(pause), new_end)
}

/// `max(1, ceil(minutes))` as text, for `{minutes}` of the countdown messages.
pub fn minutes_text(value: TimeDelta) -> String {
    let minutes = (value.num_milliseconds() as f64 / 60_000.0).ceil();
    (minutes.max(1.0) as i64).to_string()
}

/// The warnings of a timed stop or restart (`BuildTimedCountdown`): the warnings of the save that fit into `delay`
/// (restarts keep their texts, stops get `template`), and a first message at `delay` from `template` unless a warning
/// of the save is at exactly that time. `{minutes}` of the template is replaced.
pub fn timed_countdown_warnings(
    warnings: &[RestartWarning],
    delay: TimeDelta,
    restart: bool,
    template: &str,
) -> Vec<Warning> {
    let message_at = |before: TimeDelta| template.replace("{minutes}", &minutes_text(before));
    let mut list: Vec<Warning> = warnings
        .iter()
        .map(Warning::from_profile)
        .filter(|w| w.before > TimeDelta::zero() && w.before <= delay)
        .map(|w| if restart { w } else { Warning::new(w.before, message_at(w.before)) })
        .collect();
    if !list.iter().any(|w| w.before == delay) {
        list.push(Warning::new(delay, message_at(delay)));
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{NaiveDate, TimeZone};
    use trebuchet_data::sequence::{MainAction, SequenceAction};

    fn at(day: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap().and_hms_opt(h, m, 0).unwrap()
    }

    #[test]
    fn start_times_begin_one_lead_earlier_and_wrap() {
        let times =
            [TimeSpan::from_hours(12), TimeSpan::from_minutes(3), TimeSpan::from_hours(30), TimeSpan::from_ticks(-1)];
        assert_eq!(
            restart_start_times(&times, TimeDelta::minutes(5)),
            [TimeDelta::minutes(11 * 60 + 55), TimeDelta::minutes(24 * 60 - 2)]
        );
        assert_eq!(restart_start_times(&times[..1], TimeDelta::zero()), [TimeDelta::hours(12)]);
    }

    #[test]
    fn next_daily_restart_today_tomorrow_and_full_days() {
        let times = [TimeDelta::hours(12)];
        assert_eq!(next_daily_restart(&times, at(30, 9, 0), at(30, 9, 0), false), Some(at(30, 12, 0)));
        assert_eq!(
            next_daily_restart(&times, at(30, 12, 2), at(30, 9, 0), false),
            Some(at(30, 12, 2)),
            "inside the window"
        );
        assert_eq!(
            next_daily_restart(&times, at(30, 12, 6), at(30, 9, 0), false),
            Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(12, 0, 0).unwrap()),
            "today passed: tomorrow"
        );
        assert_eq!(
            next_daily_restart(&[TimeDelta::hours(12), TimeDelta::hours(20)], at(30, 12, 6), at(30, 9, 0), false),
            Some(at(30, 20, 0))
        );
        assert_eq!(
            next_daily_restart(&times, at(30, 9, 0), at(30, 9, 0), true),
            Some(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(12, 0, 0).unwrap())
        );
        assert_eq!(
            next_daily_restart(&times, at(30, 9, 0), at(30, 12, 3), false),
            Some(at(30, 12, 3)),
            "minimum uptime inside the window"
        );
        assert_eq!(
            next_daily_restart(&[TimeDelta::minutes(23 * 60 + 58)], at(30, 23, 59), at(30, 0, 0), false),
            Some(at(30, 23, 59))
        );
        assert!(in_restart_window(&times, TimeDelta::minutes(12 * 60 + 5)));
        assert!(!in_restart_window(&times, TimeDelta::minutes(12 * 60 + 6)));
        assert!(!in_restart_window(&times, TimeDelta::minutes(11 * 60 + 59)));
    }

    #[test]
    fn leads_and_countdowns() {
        let mut profile = ServerProfile::default();
        assert_eq!(restart_warning_lead(&profile), TimeDelta::zero(), "warnings are off by default");
        profile.use_restart_warnings = true;
        assert_eq!(restart_warning_lead(&profile), TimeDelta::minutes(5));
        assert_eq!(update_countdown(Some(&profile), TimeDelta::minutes(15)), TimeDelta::minutes(15));
        assert_eq!(update_countdown(Some(&profile), TimeDelta::minutes(4)), TimeDelta::zero(), "shorter than the own");
        assert_eq!(update_countdown(Some(&profile), TimeDelta::hours(10)), TimeDelta::hours(6), "at most 6 hours");
        assert_eq!(update_countdown(None, TimeDelta::minutes(15)), TimeDelta::zero());
        profile.stopping_sequence.actions.push(SequenceAction::MainAction(MainAction {}));
        assert_eq!(restart_warning_lead(&profile), TimeDelta::zero());
        assert_eq!(update_countdown(Some(&profile), TimeDelta::minutes(15)), TimeDelta::zero());
        profile.auto_restart_min_uptime = TimeSpan::from_minutes(3);
        assert_eq!(auto_restart_min_uptime(&profile), TimeDelta::minutes(10));
        profile.auto_restart_min_uptime = TimeSpan::from_hours(2);
        assert_eq!(auto_restart_min_uptime(&profile), TimeDelta::hours(2));
    }

    #[test]
    fn postponement_plan() {
        let now = Utc.with_ymd_and_hms(2026, 11, 30, 12, 0, 0).unwrap();
        let (pause, end) = plan_restart_postponement(
            Some(now + TimeDelta::minutes(4)),
            now,
            TimeDelta::minutes(30),
            TimeDelta::minutes(5),
        );
        assert_eq!(end, now + TimeDelta::minutes(34));
        assert_eq!(pause, Some(TimeDelta::minutes(29)));
        let (pause, end) = plan_restart_postponement(
            Some(now - TimeDelta::minutes(4)),
            now,
            TimeDelta::minutes(5),
            TimeDelta::minutes(5),
        );
        assert_eq!((pause, end), (None, now + TimeDelta::minutes(5)), "too short for a pause");
        let (pause, _) = plan_restart_postponement(None, now, TimeDelta::minutes(2), TimeDelta::zero());
        assert_eq!(pause, Some(TimeDelta::minutes(2)));
    }

    #[test]
    fn timed_warnings() {
        let warnings = ServerProfile::restart_warnings_default();
        let stop = timed_countdown_warnings(&warnings, TimeDelta::minutes(4), false, "stop in {minutes} min");
        assert_eq!(
            stop,
            [
                Warning::new(TimeDelta::minutes(3), "stop in 3 min"),
                Warning::new(TimeDelta::minutes(1), "stop in 1 min"),
                Warning::new(TimeDelta::minutes(4), "stop in 4 min"),
            ]
        );
        let restart = timed_countdown_warnings(&warnings, TimeDelta::minutes(5), true, "restart in {minutes} min");
        assert_eq!(restart.len(), 3, "the save has a warning at exactly the delay");
        assert_eq!(restart[0].message, warnings[0].message);
        assert_eq!(minutes_text(TimeDelta::seconds(61)), "2");
        assert_eq!(minutes_text(TimeDelta::seconds(5)), "1");
        assert_eq!(time_of_day(TimeDelta::hours(25)), None);
        assert_eq!(since_midnight(NaiveTime::from_hms_opt(1, 2, 3).unwrap()), TimeDelta::seconds(3723));
    }
}
