//! Rolling log files (port of `Serilog.Sinks.File`'s `RollingFileSink` as Trebuchet configures it).
//!
//! The file name is the template name with the day inserted before the extension (`app.log` → `app20261130.log`);
//! a file that reached the size limit continues in `app20261130_001.log`, `_002` and so on. When a file is opened, the
//! old files of the same template are removed: all but the newest `retained_file_count - 1` beside the current one,
//! and every file whose day is older than `retained_time`, exactly as Serilog's `ApplyRetentionPolicy` decides.

use chrono::{Duration as ChronoDuration, NaiveDate, NaiveDateTime, NaiveTime};
use regex::Regex;
use std::cmp::Reverse;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Megabyte as Trebuchet counts it (`50L * 1024 * 1024`).
const MIB: u64 = 1024 * 1024;

/// What to do with the files of one rolling log (the arguments of Serilog's `WriteTo.File`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RollingFileSpec {
    /// Folder of the files.
    pub directory: PathBuf,
    /// File name before the day (`app`, `debug-`, `boulder`).
    pub prefix: String,
    /// File name after the day and the sequence number (`.log`).
    pub suffix: String,
    /// A file that reached this size takes no more lines (`fileSizeLimitBytes`).
    pub file_size_limit: Option<u64>,
    /// Continue in the next file of the day when the limit is reached (`rollOnFileSizeLimit`); otherwise lines are
    /// dropped until the next day.
    pub roll_on_size_limit: bool,
    /// At most this many files are kept, the current one included (`retainedFileCountLimit`).
    pub retained_file_count: Option<usize>,
    /// Files whose day is older than this are removed (`retainedFileTimeLimit`).
    pub retained_time: Option<ChronoDuration>,
}

impl RollingFileSpec {
    /// A spec from a Serilog path template such as `app.log` (prefix `app`, suffix `.log`), without limits.
    pub fn from_template(directory: impl Into<PathBuf>, template: &str) -> Self {
        // Path.GetFileNameWithoutExtension / Path.GetExtension.
        let (prefix, suffix) = match template.rfind('.') {
            Some(dot) => (&template[..dot], &template[dot..]),
            None => (template, ""),
        };
        Self {
            directory: directory.into(),
            prefix: prefix.to_owned(),
            suffix: suffix.to_owned(),
            file_size_limit: None,
            roll_on_size_limit: false,
            retained_file_count: None,
            retained_time: None,
        }
    }

    /// The application log `app<date>.log`: daily, 50 MB per file, 7 days, at most 60 files (`App.ConfigureServices`).
    pub fn app_log(directory: impl Into<PathBuf>) -> Self {
        Self {
            file_size_limit: Some(50 * MIB),
            roll_on_size_limit: true,
            retained_file_count: Some(60),
            retained_time: Some(ChronoDuration::days(7)),
            ..Self::from_template(directory, "app.log")
        }
    }

    /// The debug log `debug-<date>.log`: daily, 100 MB per file, 14 days, at most 100 files (debug mode).
    pub fn debug_log(directory: impl Into<PathBuf>) -> Self {
        Self {
            file_size_limit: Some(100 * MIB),
            roll_on_size_limit: true,
            retained_file_count: Some(100),
            retained_time: Some(ChronoDuration::days(7 * 2)),
            ..Self::from_template(directory, "debug-.log")
        }
    }

    /// The Boulder log `boulder<date>.log`: daily, 7 days (`Boulder/Program.GetLogger`). The rest are Serilog's
    /// defaults: 1 GB per file without rolling (later lines of the day are dropped) and at most 31 files.
    pub fn boulder_log(directory: impl Into<PathBuf>) -> Self {
        Self {
            file_size_limit: Some(1024 * MIB),
            roll_on_size_limit: false,
            retained_file_count: Some(31),
            retained_time: Some(ChronoDuration::days(7)),
            ..Self::from_template(directory, "boulder.log")
        }
    }

    /// Name of the file of a day, with an optional sequence number (`app20261130.log`, `app20261130_001.log`).
    pub fn file_name(&self, day: NaiveDate, sequence: Option<u32>) -> String {
        let mut name = format!("{}{}", self.prefix, day.format("%Y%m%d"));
        if let Some(sequence) = sequence {
            name.push_str(&format!("_{sequence:03}"));
        }
        name.push_str(&self.suffix);
        name
    }

    fn matcher(&self) -> Regex {
        Regex::new(&format!(
            r"^{}(?P<period>\d{{8}})(?P<sequence>_[0-9]{{3,}})?{}$",
            regex::escape(&self.prefix),
            regex::escape(&self.suffix)
        ))
        .expect("valid log file pattern")
    }

    /// Reads a file name of this log: `None` when it is not one, otherwise its day (`None` for an impossible date)
    /// and its sequence number.
    pub fn parse_file_name(&self, name: &str) -> Option<(Option<NaiveDate>, Option<u32>)> {
        parse_with(&self.matcher(), name)
    }
}

fn parse_with(matcher: &Regex, name: &str) -> Option<(Option<NaiveDate>, Option<u32>)> {
    let captures = matcher.captures(name)?;
    let day = NaiveDate::parse_from_str(&captures["period"], "%Y%m%d").ok();
    let sequence = match captures.name("sequence") {
        Some(m) => Some(m.as_str()[1..].parse::<u32>().ok()?),
        None => None,
    };
    Some((day, sequence))
}

struct OpenLogFile {
    file: File,
    path: PathBuf,
    length: u64,
    sequence: Option<u32>,
}

/// A rolling log file. Writing never fails: a line that cannot be written is dropped (Serilog only reports such
/// errors to its self log).
pub struct RollingFile {
    spec: RollingFileSpec,
    matcher: Regex,
    current: Option<OpenLogFile>,
    next_checkpoint: Option<NaiveDateTime>,
}

/// Opening attempts on a locked file before giving up (Serilog `maxAttempts`).
const MAX_OPEN_ATTEMPTS: u32 = 3;

impl RollingFile {
    /// A rolling file; nothing is opened before the first line.
    pub fn new(spec: RollingFileSpec) -> Self {
        let matcher = spec.matcher();
        Self { spec, matcher, current: None, next_checkpoint: None }
    }

    /// The spec of this file.
    pub fn spec(&self) -> &RollingFileSpec {
        &self.spec
    }

    /// Path of the file written last.
    pub fn current_path(&self) -> Option<&Path> {
        self.current.as_ref().map(|file| file.path.as_path())
    }

    /// Writes `text` (one or more complete lines) into the file of the day of `now` (local time).
    pub fn write(&mut self, now: NaiveDateTime, text: &str) {
        self.align_to(now, false);
        // Serilog: `while (!EmitOrOverflow(e) && rollOnFileSizeLimit) AlignCurrentFileTo(now, nextSequence: true)`.
        let mut rolls = 0;
        loop {
            match self.try_emit(text) {
                Some(true) | None => return,
                Some(false) if self.spec.roll_on_size_limit && rolls < 1000 => {
                    rolls += 1;
                    self.align_to(now, true);
                }
                Some(false) => return,
            }
        }
    }

    /// `Some(true)` written, `Some(false)` the file is full, `None` no file (dropped).
    fn try_emit(&mut self, text: &str) -> Option<bool> {
        let limit = self.spec.file_size_limit;
        let current = self.current.as_mut()?;
        if limit.is_some_and(|limit| current.length >= limit) {
            return Some(false);
        }
        if current.file.write_all(text.as_bytes()).is_ok() {
            current.length += text.len() as u64;
        }
        Some(true)
    }

    fn align_to(&mut self, now: NaiveDateTime, next_sequence: bool) {
        match self.next_checkpoint {
            None => self.open(now, None),
            Some(checkpoint) if next_sequence || now >= checkpoint => {
                let min_sequence = if next_sequence {
                    Some(self.current.as_ref().and_then(|file| file.sequence).map_or(1, |sequence| sequence + 1))
                } else {
                    None
                };
                self.current = None;
                self.open(now, min_sequence);
            }
            Some(_) => {}
        }
    }

    fn open(&mut self, now: NaiveDateTime, min_sequence: Option<u32>) {
        let today = now.date();
        let next_day = today.succ_opt().unwrap_or(today).and_time(NaiveTime::MIN);
        // Serilog only retries at the next checkpoint (the next day). A folder that is briefly unavailable then
        // stopped the log for the rest of the day; here the next attempt comes after a minute.
        self.next_checkpoint = Some(next_day.min(now + ChronoDuration::minutes(1)));

        let latest = self
            .existing_names()
            .iter()
            .filter_map(|name| parse_with(&self.matcher, name))
            .filter(|(day, _)| *day == Some(today))
            .map(|(_, sequence)| sequence)
            .max();
        let mut sequence = latest.flatten();
        if let Some(min) = min_sequence
            && sequence.is_none_or(|sequence| sequence < min)
        {
            sequence = Some(min);
        }

        if fs::create_dir_all(&self.spec.directory).is_err() {
            return;
        }
        for _ in 0..MAX_OPEN_ATTEMPTS {
            let path = self.spec.directory.join(self.spec.file_name(today, sequence));
            match open_shared_read(&path) {
                Ok(file) => {
                    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
                    self.current = Some(OpenLogFile { file, path: path.clone(), length, sequence });
                    self.next_checkpoint = Some(next_day);
                    self.apply_retention(&path, now);
                    return;
                }
                Err(error) if crate::fsutil::is_file_locked(&error) => {
                    // Another Trebuchet (e.g. the one that is restarting) still writes it: the next in sequence.
                    sequence = Some(sequence.unwrap_or(0) + 1);
                }
                Err(_) => return,
            }
        }
    }

    fn existing_names(&self) -> Vec<String> {
        match fs::read_dir(&self.spec.directory) {
            Ok(entries) => entries
                .filter_map(Result::ok)
                .filter_map(|entry| entry.file_name().into_string().ok())
                .filter(|name| name.starts_with(&self.spec.prefix) && name.ends_with(&self.spec.suffix))
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Serilog's `ApplyRetentionPolicy`: newest first by day, then by sequence number; the current file never goes.
    fn apply_retention(&self, current: &Path, now: NaiveDateTime) {
        if self.spec.retained_file_count.is_none() && self.spec.retained_time.is_none() {
            return;
        }
        let current_name = current.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_owned();
        let mut names = self.existing_names();
        if !names.iter().any(|name| name == &current_name) {
            names.push(current_name.clone());
        }
        for name in obsolete_files(&self.spec, &self.matcher, &names, &current_name, now) {
            let _ = fs::remove_file(self.spec.directory.join(name));
        }
    }
}

/// The names Serilog's retention removes from `names` when `current` was just opened at `now`.
fn obsolete_files(
    spec: &RollingFileSpec,
    matcher: &Regex,
    names: &[String],
    current: &str,
    now: NaiveDateTime,
) -> Vec<String> {
    let mut files: Vec<(String, Option<NaiveDate>, Option<u32>)> = names
        .iter()
        .filter_map(|name| parse_with(matcher, name).map(|(day, sequence)| (name.clone(), day, sequence)))
        .collect();
    files.sort_by_key(|(_, day, sequence)| (Reverse(*day), Reverse(*sequence)));
    let limit = spec.retained_time.map(|time| now - time);
    let mut obsolete = Vec::new();
    let mut retaining = true;
    for (index, (name, day, _)) in
        files.into_iter().filter(|(name, _, _)| !name.eq_ignore_ascii_case(current)).enumerate()
    {
        if retaining {
            let over_count = spec.retained_file_count.is_some_and(|count| index + 1 >= count);
            let too_old = matches!((limit, day), (Some(limit), Some(day)) if day.and_time(NaiveTime::MIN) < limit);
            retaining = !over_count && !too_old;
        }
        if !retaining {
            obsolete.push(name);
        }
    }
    obsolete
}

/// Opens a log file for appending. On Windows other programs may read it but not write it (Serilog's
/// `FileShare.Read`): a second Trebuchet then gets a sharing violation and writes the next file in sequence.
fn open_shared_read(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.append(true).create(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x0000_0001;
        options.share_mode(FILE_SHARE_READ);
    }
    options.open(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: u32, hour: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, day).unwrap().and_hms_opt(hour, 0, 0).unwrap()
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> =
            fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn names_follow_serilog() {
        let spec = RollingFileSpec::app_log("/logs");
        let day = NaiveDate::from_ymd_opt(2026, 11, 30).unwrap();
        assert_eq!(spec.file_name(day, None), "app20261130.log");
        assert_eq!(spec.file_name(day, Some(1)), "app20261130_001.log");
        assert_eq!(spec.file_name(day, Some(1234)), "app20261130_1234.log");
        assert_eq!(RollingFileSpec::debug_log("/l").file_name(day, None), "debug-20261130.log");
        assert_eq!(RollingFileSpec::boulder_log("/l").file_name(day, None), "boulder20261130.log");
        assert_eq!(spec.parse_file_name("app20261130_002.log"), Some((Some(day), Some(2))));
        assert_eq!(spec.parse_file_name("app20261399.log"), Some((None, None)));
        assert_eq!(spec.parse_file_name("app20261130_02.log"), None);
        assert_eq!(spec.parse_file_name("boulder20261130.log"), None);
        assert_eq!(spec.parse_file_name("App20261130.log"), None, "case sensitive like the Serilog pattern");
    }

    #[test]
    fn limits_of_the_three_logs() {
        let app = RollingFileSpec::app_log("/l");
        assert_eq!((app.file_size_limit, app.retained_file_count), (Some(50 * MIB), Some(60)));
        assert_eq!(app.retained_time, Some(ChronoDuration::days(7)));
        assert!(app.roll_on_size_limit);
        let debug = RollingFileSpec::debug_log("/l");
        assert_eq!((debug.file_size_limit, debug.retained_file_count), (Some(100 * MIB), Some(100)));
        assert_eq!(debug.retained_time, Some(ChronoDuration::days(14)));
        let boulder = RollingFileSpec::boulder_log("/l");
        assert_eq!(boulder.retained_time, Some(ChronoDuration::days(7)));
        assert!(!boulder.roll_on_size_limit);
    }

    #[test]
    fn rolls_daily_and_on_size() {
        let dir = tempfile::tempdir().unwrap();
        let spec = RollingFileSpec { file_size_limit: Some(20), ..RollingFileSpec::app_log(dir.path()) };
        let mut file = RollingFile::new(spec);
        file.write(at(30, 10), "0123456789\n");
        file.write(at(30, 10), "0123456789\n");
        // The file has 22 bytes now (>= 20): the next line goes into the next file of the day.
        file.write(at(30, 11), "third\n");
        assert_eq!(files(dir.path()), ["app20261130.log", "app20261130_001.log"]);
        assert_eq!(fs::read_to_string(dir.path().join("app20261130_001.log")).unwrap(), "third\n");
        // A new day starts without a sequence number.
        let next = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap().and_hms_opt(0, 0, 1).unwrap();
        file.write(next, "december\n");
        assert_eq!(file.current_path().unwrap().file_name().unwrap(), "app20261201.log");
    }

    #[test]
    fn a_restart_continues_the_latest_file_of_the_day() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app20261130.log"), "a\n").unwrap();
        fs::write(dir.path().join("app20261130_003.log"), "b\n").unwrap();
        let mut file = RollingFile::new(RollingFileSpec::app_log(dir.path()));
        file.write(at(30, 12), "c\n");
        assert_eq!(fs::read_to_string(dir.path().join("app20261130_003.log")).unwrap(), "b\nc\n");
    }

    #[test]
    fn without_rolling_a_full_file_drops_lines() {
        let dir = tempfile::tempdir().unwrap();
        let spec = RollingFileSpec { file_size_limit: Some(4), ..RollingFileSpec::boulder_log(dir.path()) };
        let mut file = RollingFile::new(spec);
        file.write(at(30, 1), "1234\n");
        file.write(at(30, 1), "dropped\n");
        assert_eq!(files(dir.path()), ["boulder20261130.log"]);
        assert_eq!(fs::read_to_string(dir.path().join("boulder20261130.log")).unwrap(), "1234\n");
    }

    #[test]
    fn retention_keeps_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        for day in 18..30 {
            fs::write(dir.path().join(format!("app202611{day:02}.log")), "x").unwrap();
        }
        fs::write(dir.path().join("app20261122_001.log"), "x").unwrap();
        fs::write(dir.path().join("boulder20261101.log"), "x").unwrap();
        fs::write(dir.path().join("crash-20261101-000000.json"), "x").unwrap();
        let mut file = RollingFile::new(RollingFileSpec::app_log(dir.path()));
        file.write(at(30, 15), "today\n");
        // now - 7 days = 23rd 15:00: the 23rd (midnight) is older and goes, the 24th stays.
        let names = files(dir.path());
        assert_eq!(
            names,
            [
                "app20261124.log",
                "app20261125.log",
                "app20261126.log",
                "app20261127.log",
                "app20261128.log",
                "app20261129.log",
                "app20261130.log",
                "boulder20261101.log",
                "crash-20261101-000000.json"
            ]
        );
    }

    #[test]
    fn retention_counts_the_current_file() {
        let spec = RollingFileSpec {
            retained_file_count: Some(3),
            retained_time: None,
            ..RollingFileSpec::app_log("/unused")
        };
        let matcher = spec.matcher();
        let names: Vec<String> =
            ["app20261130.log", "app20261130_001.log", "app20261129.log", "app20261128.log", "x.log"]
                .iter()
                .map(|s| s.to_string())
                .collect();
        // Newest first: _001 (current), app20261130, 29th, 28th. Two beside the current one stay.
        let obsolete = obsolete_files(&spec, &matcher, &names, "app20261130_001.log", at(30, 12));
        assert_eq!(obsolete, ["app20261128.log"]);
        // Once a file goes, every older one goes too (SkipWhile).
        let spec = RollingFileSpec { retained_file_count: None, retained_time: Some(ChronoDuration::days(1)), ..spec };
        let names: Vec<String> =
            ["app20261130.log", "app20261128.log", "app20261399.log"].iter().map(|s| s.to_string()).collect();
        let obsolete = obsolete_files(&spec, &matcher, &names, "app20261130.log", at(30, 12));
        assert_eq!(obsolete, ["app20261128.log", "app20261399.log"]);
    }

    #[test]
    fn an_unwritable_folder_drops_lines_without_failing() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("logs");
        fs::write(&blocker, "a file, not a folder").unwrap();
        let mut file = RollingFile::new(RollingFileSpec::app_log(&blocker));
        file.write(at(30, 12), "lost\n");
        assert!(file.current_path().is_none());
    }
}
