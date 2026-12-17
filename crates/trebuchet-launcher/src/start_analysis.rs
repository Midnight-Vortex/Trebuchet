//! Where the start of a server went: Trebuchet's own preparation (update checks, INI files) and what the server's
//! log (`ConanSandbox\Saved\Logs\ConanSandbox.log` of the instance) shows up to the moment the server answered.
//!
//! Every line of an Unreal log after the engine came up starts with its time stamp:
//!
//! ```text
//! [2026.12.12-05.16.51:645][  0]LogModManager: AddCurrentlyLoadedModControllers
//! [2026.12.12-05.17.40:102][  0]LogLoad: Took 48.211 seconds to LoadMap(/Game/Maps/ConanSandbox/ConanSandbox)
//! ```
//!
//! The known steps give the phases; the longest pauses between two lines show where the server waited, whatever
//! the game calls the step (the line after a pause is what ended it).

use chrono::{DateTime, NaiveDateTime, Utc};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// At most this much of the log is read (the start is at its beginning).
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Pauses shorter than this are normal work, not waiting.
const MIN_PAUSE: Duration = Duration::from_secs(2);
/// The longest pauses that are kept.
const MAX_PAUSES: usize = 5;
const MAX_LINE_CHARS: usize = 160;
/// The log may have been written a moment before the start was recorded.
const START_SLACK: Duration = Duration::from_secs(10);

/// A pause in the log: nothing was written for `took`, then `next` (without its time stamp).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogPause {
    pub took: Duration,
    pub next: String,
}

/// What the server's log tells about its start.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StartLog {
    /// From the first line with a time stamp to the mod controllers (engine, game files and mods mounted).
    pub engine: Option<Duration>,
    /// `LoadMap` of the game's map, as the engine measured it.
    pub map: Option<Duration>,
    /// From the first to the last line with a time stamp.
    pub logged: Duration,
    /// Pak files mounted (the game's and those of the mods).
    pub paks: usize,
    /// The longest pauses, the longest first.
    pub pauses: Vec<LogPause>,
}

/// The start of a server, measured when it answered for the first time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartReport {
    /// From the start request to the server process (Trebuchet's update checks, INI files, scripts).
    pub prepare: Option<Duration>,
    /// From the server process to its first answer.
    pub to_online: Duration,
    /// What its log says; `None` when there is no log of this start.
    pub log: Option<StartLog>,
    pub log_path: PathBuf,
}

impl StartReport {
    /// One line for the application log.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(prepare) = self.prepare {
            parts.push(format!("Trebuchet {}", seconds(prepare)));
        }
        parts.push(format!("server until online {}", seconds(self.to_online)));
        match &self.log {
            Some(log) => {
                if let Some(engine) = log.engine {
                    parts.push(format!("engine and mods {}", seconds(engine)));
                }
                if let Some(map) = log.map {
                    parts.push(format!("map {}", seconds(map)));
                }
                parts.push(format!("{} pak files", log.paks));
                let pauses: Vec<String> =
                    log.pauses.iter().map(|p| format!("{} before \"{}\"", seconds(p.took), p.next)).collect();
                if !pauses.is_empty() {
                    parts.push(format!("longest pauses: {}", pauses.join("; ")));
                }
            }
            None => parts.push(format!("no log of this start at {}", self.log_path.display())),
        }
        parts.join(", ")
    }
}

/// `12.3 s`.
pub fn seconds(duration: Duration) -> String {
    format!("{:.1} s", duration.as_secs_f64())
}

/// Reads the log of a start that began at `started`; `None` when the log is older (another start wrote it) or
/// cannot be read.
pub fn read_start_log(log: &Path, started: DateTime<Utc>) -> Option<StartLog> {
    let modified = std::fs::metadata(log).and_then(|m| m.modified()).ok()?;
    if DateTime::<Utc>::from(modified + START_SLACK) < started {
        return None;
    }
    let mut bytes = Vec::new();
    std::fs::File::open(log).ok()?.take(MAX_BYTES).read_to_end(&mut bytes).ok()?;
    Some(parse_start_log(&String::from_utf8_lossy(&bytes)))
}

/// The duration between two moments, zero when `to` is before `from`.
pub fn between(from: DateTime<Utc>, to: DateTime<Utc>) -> Duration {
    (to - from).to_std().unwrap_or_default()
}

/// [`StartLog`] of a log text.
pub fn parse_start_log(text: &str) -> StartLog {
    let mut first: Option<NaiveDateTime> = None;
    let mut last: Option<NaiveDateTime> = None;
    let mut engine = None;
    let mut map = None;
    let mut paks = 0;
    let mut pauses: Vec<LogPause> = Vec::new();
    for line in text.lines() {
        if line.contains("Mounted Pak file") {
            paks += 1;
        }
        let Some((time, message)) = stamped(line) else { continue };
        let start = *first.get_or_insert(time);
        if engine.is_none() && message.contains("AddCurrentlyLoadedModControllers") {
            engine = (time - start).to_std().ok();
        }
        if map.is_none()
            && let Some(took) = map_seconds(message)
        {
            map = Some(took);
        }
        if let Some(took) = last.and_then(|before| (time - before).to_std().ok())
            && took >= MIN_PAUSE
        {
            pauses.push(LogPause { took, next: shorten(message) });
        }
        last = Some(time);
    }
    pauses.sort_by_key(|p| std::cmp::Reverse(p.took));
    pauses.truncate(MAX_PAUSES);
    let logged = match (first, last) {
        (Some(first), Some(last)) => (last - first).to_std().unwrap_or_default(),
        _ => Duration::ZERO,
    };
    StartLog { engine, map, logged, paks, pauses }
}

/// The time stamp of a line (`[2026.12.12-05.16.51:645][  0]`) and the rest after the frame counter.
fn stamped(line: &str) -> Option<(NaiveDateTime, &str)> {
    let rest = line.trim_start_matches('\u{feff}').strip_prefix('[')?;
    let (stamp, rest) = rest.split_once(']')?;
    let time = NaiveDateTime::parse_from_str(stamp, "%Y.%m.%d-%H.%M.%S:%3f").ok()?;
    let message = rest.strip_prefix('[').and_then(|r| r.split_once(']')).map_or(rest, |(_, message)| message);
    Some((time, message.trim()))
}

/// `LogLoad: Took 48.211 seconds to LoadMap(/Game/Maps/...)`: the seconds.
fn map_seconds(message: &str) -> Option<Duration> {
    let rest = message.strip_prefix("LogLoad: Took ")?;
    let (number, rest) = rest.split_once(' ')?;
    if !rest.starts_with("seconds to LoadMap(") || rest.contains("/Entry") {
        return None;
    }
    Duration::try_from_secs_f64(number.parse().ok()?).ok()
}

fn shorten(message: &str) -> String {
    if message.chars().count() <= MAX_LINE_CHARS {
        return message.to_string();
    }
    let mut short: String = message.chars().take(MAX_LINE_CHARS - 1).collect();
    short.push('…');
    short
}

/// The moment a file was last written, for tests.
#[cfg(test)]
fn touched(path: &Path) -> DateTime<Utc> {
    DateTime::<Utc>::from(
        std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(std::time::SystemTime::UNIX_EPOCH),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    const LOG: &str = "\u{feff}Log file open, 12/12/26 06:16:40\n\
        LogPakFile: Display: Mounted Pak file '../../../ConanSandbox/Content/Paks/pakchunk0-Windows.pak', mount point: '/'\n\
        LogPakFile: Display: Mounted Pak file 'D:/Workshop/123/Mod.pak', mount point: '/'\n\
        [2026.12.12-05.16.40:000][  0]LogConfig: Applying CVar settings\n\
        [2026.12.12-05.16.41:000][  0]LogInit: Display: Starting Game.\n\
        [2026.12.12-05.16.52:500][  0]LogModManager: AddCurrentlyLoadedModControllers\n\
        [2026.12.12-05.16.53:000][  0]LogLoad: Took 0.100 seconds to LoadMap(/Game/Maps/Entry)\n\
        [2026.12.12-05.17.33:000][  0]LogDatabase: Loading game.db\n\
        [2026.12.12-05.17.40:000][  0]LogLoad: Took 47.000 seconds to LoadMap(/Game/Maps/ConanSandbox/ConanSandbox)\n\
        [2026.12.12-05.17.41:000][ 12]LogNet: listening on port 7777\n";

    #[test]
    fn the_phases_and_the_longest_pauses_are_read_from_the_log() {
        let log = parse_start_log(LOG);
        assert_eq!(log.paks, 2);
        assert_eq!(log.engine, Some(Duration::from_millis(12_500)));
        assert_eq!(log.map, Some(Duration::from_secs(47)), "the entry map does not count");
        assert_eq!(log.logged, Duration::from_secs(61));
        let pauses: Vec<(u64, &str)> = log.pauses.iter().map(|p| (p.took.as_secs(), p.next.as_str())).collect();
        assert_eq!(
            pauses,
            [
                (40, "LogDatabase: Loading game.db"),
                (11, "LogModManager: AddCurrentlyLoadedModControllers"),
                (7, "LogLoad: Took 47.000 seconds to LoadMap(/Game/Maps/ConanSandbox/ConanSandbox)"),
            ]
        );
    }

    #[test]
    fn a_log_without_time_stamps_gives_nothing_but_the_paks() {
        let log = parse_start_log("Log file open\nLogPakFile: Display: Mounted Pak file 'a.pak'\n");
        assert_eq!(log, StartLog { paks: 1, ..StartLog::default() });
    }

    #[test]
    fn the_summary_names_every_part() {
        let report = StartReport {
            prepare: Some(Duration::from_millis(2_300)),
            to_online: Duration::from_secs(95),
            log: Some(parse_start_log(LOG)),
            log_path: PathBuf::from("ConanSandbox.log"),
        };
        let summary = report.summary();
        assert!(summary.starts_with("Trebuchet 2.3 s, server until online 95.0 s, engine and mods 12.5 s, map 47.0 s"));
        assert!(summary.contains("longest pauses: 40.0 s before \"LogDatabase: Loading game.db\""));
    }

    #[test]
    fn only_the_log_of_this_start_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("ConanSandbox.log");
        std::fs::write(&path, LOG).unwrap();
        let written = touched(&path);
        assert!(read_start_log(&path, written).is_some());
        assert!(read_start_log(&path, written + TimeDelta::minutes(5)).is_none(), "an older log is not read");
        assert!(read_start_log(&dir.path().join("missing.log"), written).is_none());
    }
}
