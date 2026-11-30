//! Small helpers shared by the modules: lengths counted like .NET strings (UTF-16 units), `string.Format`-style
//! templates, UTC times and the clock that tests replace.

use chrono::{DateTime, TimeDelta, Utc};
use std::sync::Arc;
use std::time::Duration;

/// A point in time in UTC (C# `DateTime` with `DateTimeKind.Utc`).
pub type UtcTime = DateTime<Utc>;

/// Where the current time comes from (C# `Func<DateTime>` clocks). Tests pass a clock they move by hand.
pub type Clock = Arc<dyn Fn() -> UtcTime + Send + Sync>;

/// The real clock (`DateTime.UtcNow`).
pub fn system_clock() -> Clock {
    Arc::new(Utc::now)
}

/// The length of a text as .NET counts it (UTF-16 code units). Discord and the C# limits count this way.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The start of `text` with at most `max` UTF-16 units, never ending in half a surrogate pair
/// (`BotDiscordRenderer.Cut`).
pub fn cut_utf16(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        let n = c.len_utf16();
        if units + n > max {
            return &text[..index];
        }
        units += n;
    }
    text
}

/// Replaces `{0}`, `{1}` … like `string.Format` with the invariant culture. Other braces stay as they are.
pub fn format_template(template: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(template.len() + 16);
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let digits: usize = after.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && after[digits..].starts_with('}') {
            let index: usize = after[..digits].parse().unwrap_or(usize::MAX);
            if let Some(arg) = args.get(index) {
                out.push_str(arg);
            }
            rest = &after[digits + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Whole seconds since 1970 (`DateTimeOffset.ToUnixTimeSeconds`).
pub fn unix_seconds(time: UtcTime) -> i64 {
    time.timestamp()
}

/// A time from unix seconds, capped at the last second of year 9999 like `DateTimeOffset.FromUnixTimeSeconds`.
pub fn from_unix(seconds: u64) -> UtcTime {
    let capped = seconds.min(253_402_300_799) as i64;
    DateTime::from_timestamp(capped, 0).unwrap_or_default()
}

/// `TimeSpan.TotalMinutes`.
pub fn total_minutes(span: TimeDelta) -> f64 {
    span.num_milliseconds() as f64 / 60_000.0
}

/// `TimeSpan.TotalSeconds`.
pub fn total_seconds(span: TimeDelta) -> f64 {
    span.num_milliseconds() as f64 / 1_000.0
}

/// A non-negative span as a std duration (negative spans are zero).
pub fn to_std(span: TimeDelta) -> Duration {
    span.to_std().unwrap_or(Duration::ZERO)
}

/// A std duration as a span (saturating).
pub fn from_std(duration: Duration) -> TimeDelta {
    TimeDelta::from_std(duration).unwrap_or(TimeDelta::MAX)
}

/// `TimeSpan.FromMinutes`.
pub fn minutes(value: i64) -> TimeDelta {
    TimeDelta::minutes(value)
}

/// `TimeSpan.FromSeconds`.
pub fn seconds(value: i64) -> TimeDelta {
    TimeDelta::seconds(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_cut_never_splits_a_pair() {
        assert_eq!(utf16_len("a😀"), 3);
        assert_eq!(cut_utf16("ab😀", 3), "ab");
        assert_eq!(cut_utf16("ab😀", 4), "ab😀");
        assert_eq!(cut_utf16("abc", 10), "abc");
    }

    #[test]
    fn templates_replace_numbered_arguments() {
        assert_eq!(
            format_template("{0} um <t:{1}:t> (<t:{1}:R>)", &["Neustart", "42"]),
            "Neustart um <t:42:t> (<t:42:R>)"
        );
        assert_eq!(format_template("{x} {0", &["a"]), "{x} {0");
    }
}
