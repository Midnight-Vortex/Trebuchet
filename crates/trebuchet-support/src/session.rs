//! The marker of the running session (port of `Trebuchet/Utils/SessionMarker.cs`).
//!
//! A hard end of Trebuchet (killed from outside, a console event, power loss, a native crash) runs no code, so no crash
//! report and no log line can be written at that moment. Trebuchet leaves `logs/running.session` while it runs and
//! removes it on every normal exit. A marker still there at the next start, from a process that is gone, is the sign
//! of such an end: it becomes `logs/crash-unclean-<time>.json` with the last 60 lines of the newest app log, and the
//! start logs a warning (see [`crate::logging::log_unclean_previous_session`]).

use crate::dates::{JsonDateTime, file_stamp, now_local};
use crate::fsutil::truncate_chars;
use chrono::Utc;
use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// File name of the marker in the log folder.
pub const SESSION_FILE_NAME: &str = "running.session";
/// Lines of the log in a report.
pub const REPORT_LOG_LINES: usize = 60;
/// Reports kept (`crash-unclean-*.json`).
pub const KEPT_REPORTS: usize = 20;
/// Longest log line in a report (characters).
pub const MAX_REPORT_LINE: usize = 600;
/// Message of a report.
pub const UNCLEAN_EXIT_MESSAGE: &str = "Trebuchet ended without a clean exit: killed from outside, a console event, power loss or a native crash. No exception was raised, so this report only holds the last lines of the log.";

/// Contents of the marker (`record Marker(int Pid, DateTime StartedUtc, string Version)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerContent {
    /// Process id of the session.
    pub pid: i32,
    /// Start of the session.
    pub started_utc: JsonDateTime,
    /// Version of Trebuchet (`null` when missing in the file).
    pub version: Option<String>,
}

impl MarkerContent {
    /// The marker of a session that starts now.
    pub fn now(pid: i32, version: &str) -> Self {
        Self { pid, started_utc: JsonDateTime::from_utc(Utc::now()), version: Some(version.to_owned()) }
    }

    /// The marker as the C# version writes it: `{"Pid":1234,"StartedUtc":"...Z","Version":"0.9.39.0"}`.
    pub fn to_json(&self) -> String {
        #[derive(Serialize)]
        #[serde(rename_all = "PascalCase")]
        struct Json<'a> {
            pid: i32,
            started_utc: &'a JsonDateTime,
            version: &'a Option<String>,
        }
        let json = Json { pid: self.pid, started_utc: &self.started_utc, version: &self.version };
        serde_json::to_string(&json).unwrap_or_default()
    }

    /// Reads a marker like `JsonSerializer.Deserialize<Marker>`: names are case sensitive, missing properties take
    /// their default (`0`, `DateTime.MinValue`, `null`), a wrong type or invalid JSON gives `None`, as does `null`.
    pub fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
        let object = value.as_object()?;
        let pid = match object.get("Pid") {
            None => 0,
            Some(value) => i32::try_from(value.as_i64()?).ok()?,
        };
        let started_utc = match object.get("StartedUtc") {
            None => JsonDateTime::min_value(),
            Some(value) => JsonDateTime::parse(value.as_str()?)?,
        };
        let version = match object.get("Version") {
            None | Some(Value::Null) => None,
            Some(value) => Some(value.as_str()?.to_owned()),
        };
        Some(Self { pid, started_utc, version })
    }
}

/// The report of a session that ended without a clean exit (written indented, as in C#).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct UncleanExitReport {
    /// [`UNCLEAN_EXIT_MESSAGE`].
    pub message: String,
    /// Process id of the session that ended.
    pub previous_process_id: i32,
    /// Its start.
    pub previous_start_utc: JsonDateTime,
    /// Its version.
    pub previous_version: Option<String>,
    /// The last lines of its log.
    pub last_log_lines: Vec<String>,
}

/// The marker of this session. Never fails: a diagnostic must not stop the program.
#[derive(Debug, Clone, Default)]
pub struct SessionMarker {
    path: Option<PathBuf>,
    pid: i32,
    previous_report: Option<PathBuf>,
}

impl SessionMarker {
    /// Called once at the start of the running Trebuchet (`SessionMarker.Begin`), with the log folder and the
    /// version: reports a previous session that ended without a clean exit, then leaves the marker of this process.
    pub fn begin(log_dir: &Path, version: &str) -> Self {
        Self::begin_with(log_dir, version, std::process::id() as i32, &process_is_alive)
    }

    /// [`SessionMarker::begin`] with the process id of this session and the check whether a process still runs.
    pub fn begin_with(log_dir: &Path, version: &str, pid: i32, is_alive: &dyn Fn(i32) -> bool) -> Self {
        let mut marker = Self { path: None, pid, previous_report: None };
        if fs::create_dir_all(log_dir).is_err() {
            return marker;
        }
        let path = log_dir.join(SESSION_FILE_NAME);
        marker.previous_report = report_previous(log_dir, &path, is_alive);
        if fs::write(&path, MarkerContent::now(pid, version).to_json()).is_ok() {
            marker.path = Some(path);
        }
        marker
    }

    /// The report written at this start for the previous session, `None` when it ended normally.
    pub fn previous_report(&self) -> Option<&Path> {
        self.previous_report.as_deref()
    }

    /// Path of the marker of this session, when it could be written.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// A normal exit (`SessionMarker.End`): removes the marker of this process. A marker of a newer instance (a
    /// Trebuchet that restarted itself) stays. Safe to call more than once.
    pub fn end(&self) {
        let Some(path) = &self.path else { return };
        if !path.exists() {
            return;
        }
        if let Some(content) = fs::read_to_string(path).ok().and_then(|text| MarkerContent::parse(&text))
            && content.pid != self.pid
        {
            return;
        }
        let _ = fs::remove_file(path);
    }
}

fn report_previous(log_dir: &Path, marker_path: &Path, is_alive: &dyn Fn(i32) -> bool) -> Option<PathBuf> {
    let text = fs::read_to_string(marker_path).ok()?;
    // A damaged marker says nothing. A process that still runs is a Trebuchet that restarted itself.
    let previous = MarkerContent::parse(&text)?;
    if previous.pid > 0 && is_alive(previous.pid) {
        return None;
    }
    let report = UncleanExitReport {
        message: UNCLEAN_EXIT_MESSAGE.to_owned(),
        previous_process_id: previous.pid,
        previous_start_utc: previous.started_utc,
        previous_version: previous.version,
        last_log_lines: last_log_lines(log_dir),
    };
    let path = log_dir.join(format!("crash-unclean-{}.json", file_stamp(&now_local())));
    let json = serde_json::to_string_pretty(&report).ok()?;
    fs::write(&path, json).ok()?;
    delete_old_reports(log_dir);
    Some(path)
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH)
}

fn files_matching(log_dir: &Path, prefix: &str, suffix: &str) -> Vec<PathBuf> {
    match fs::read_dir(log_dir) {
        Ok(entries) => entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
            .filter(|entry| {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                name.starts_with(prefix) && name.ends_with(suffix)
            })
            .map(|entry| entry.path())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// The last [`REPORT_LOG_LINES`] lines of the newest `app*.log` (by write time), each cut to 600 characters.
/// The log is read line by line (it can be 50 MB); invalid UTF-8 is replaced.
pub fn last_log_lines(log_dir: &Path) -> Vec<String> {
    let Some(newest) = files_matching(log_dir, "app", ".log").into_iter().max_by_key(|path| modified(path)) else {
        return Vec::new();
    };
    let Ok(file) = File::open(&newest) else { return Vec::new() };
    let mut reader = BufReader::new(file);
    let mut lines = VecDeque::with_capacity(REPORT_LOG_LINES + 1);
    let mut buffer = Vec::new();
    let mut first = true;
    loop {
        buffer.clear();
        match reader.read_until(b'\n', &mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        if buffer.last() == Some(&b'\n') {
            buffer.pop();
        }
        if buffer.last() == Some(&b'\r') {
            buffer.pop();
        }
        let text = String::from_utf8_lossy(&buffer);
        let line = if first { text.trim_start_matches('\u{feff}') } else { &text };
        first = false;
        lines.push_back(truncate_chars(line, MAX_REPORT_LINE).to_owned());
        if lines.len() > REPORT_LOG_LINES {
            lines.pop_front();
        }
    }
    lines.into()
}

fn delete_old_reports(log_dir: &Path) {
    let mut reports = files_matching(log_dir, "crash-unclean-", ".json");
    reports.sort_by_key(|path| std::cmp::Reverse(modified(path)));
    for old in reports.into_iter().skip(KEPT_REPORTS) {
        let _ = fs::remove_file(old);
    }
}

/// Whether a process with this id still runs (`ProcessSafety.IsPidAlive`). When it cannot be told, the process counts
/// as running (C#: a process that exists but cannot be queried), so no false report is written.
pub fn process_is_alive(pid: i32) -> bool {
    if pid <= 0 {
        return false;
    }
    platform_process_is_alive(pid as u32)
}

#[cfg(target_os = "linux")]
fn platform_process_is_alive(pid: u32) -> bool {
    Path::new("/proc").join(pid.to_string()).exists()
}

#[cfg(windows)]
fn platform_process_is_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output();
    match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
        }
        _ => true,
    }
}

#[cfg(all(unix, not(target_os = "linux")))]
fn platform_process_is_alive(pid: u32) -> bool {
    match std::process::Command::new("kill").args(["-0", &pid.to_string()]).output() {
        Ok(output) => output.status.success() || !String::from_utf8_lossy(&output.stderr).contains("No such process"),
        Err(_) => true,
    }
}

#[cfg(not(any(unix, windows)))]
fn platform_process_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dates::format_utc;

    const ME: i32 = 4242;

    fn marker_json(pid: i32, started: chrono::DateTime<Utc>, version: &str) -> String {
        MarkerContent { pid, started_utc: JsonDateTime::from_utc(started), version: Some(version.to_owned()) }.to_json()
    }
    const GONE: i32 = 1_999_999_999;

    fn alive(pid: i32) -> bool {
        pid == ME
    }

    fn read_json(path: &Path) -> Value {
        serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
    }

    fn unclean_reports(dir: &Path) -> usize {
        files_matching(dir, "crash-unclean-", ".json").len()
    }

    #[test]
    fn session_marker_checks() {
        // Port of Tests/ModListDisplayChecks/SessionMarkerChecks.cs.
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let marker_path = folder.join(SESSION_FILE_NAME);

        // First start ever: no marker, no report, and a marker of this process.
        let first = SessionMarker::begin_with(folder, "1.0", ME, &alive);
        assert!(first.previous_report().is_none() && marker_path.exists());
        assert_eq!(read_json(&marker_path)["Pid"], ME);

        // A normal exit removes it; twice is fine.
        first.end();
        assert!(!marker_path.exists());
        first.end();

        // The marker of a process that is gone, with a log of the last session: that is a hard end.
        let lines: Vec<String> =
            (1..=100).map(|i| format!("2026-10-23 20:00:{:02} [INF] Launcher : line {i}", i % 60)).collect();
        fs::write(folder.join("app20261023.log"), lines.join("\r\n") + "\r\n").unwrap();
        let started = Utc::now() - chrono::Duration::hours(2);
        fs::write(&marker_path, marker_json(GONE, started, "0.9.21")).unwrap();
        let second = SessionMarker::begin_with(folder, "0.9.22", ME, &alive);
        let report = second.previous_report().expect("a marker of a process that is gone is reported");
        assert!(report.exists());
        assert!(report.file_name().unwrap().to_string_lossy().starts_with("crash-unclean-"));
        let json = read_json(report);
        let last: Vec<&str> = json["LastLogLines"].as_array().unwrap().iter().map(|l| l.as_str().unwrap()).collect();
        assert_eq!(last.len(), 60);
        assert!(last[59].ends_with("line 100") && last[0].ends_with("line 41"));
        assert_eq!(json["PreviousVersion"], "0.9.21");
        assert_eq!(json["PreviousProcessId"], GONE);
        assert_eq!(json["PreviousStartUtc"], format_utc(started));
        assert!(json["Message"].as_str().unwrap().contains("without a clean exit"));
        assert_eq!(read_json(&marker_path)["Pid"], ME, "the new session replaces the marker");
        let text = fs::read_to_string(report).unwrap();
        assert!(text.starts_with("{\n  \"Message\": "), "written indented with the C# property order");

        // A marker of a process that still runs (a Trebuchet that restarted itself) is no report.
        let before = unclean_reports(folder);
        let third = SessionMarker::begin_with(folder, "0.9.22", ME, &alive);
        assert!(third.previous_report().is_none() && unclean_reports(folder) == before);

        // A marker of another instance stays when this one exits.
        fs::write(&marker_path, marker_json(ME + 1, Utc::now(), "x")).unwrap();
        third.end();
        assert!(marker_path.exists());

        // Damaged markers say nothing, and nothing ever fails.
        for damaged in ["", "not json", "{", "{\"Pid\": \"x\"}", "null"] {
            fs::write(&marker_path, damaged).unwrap();
            let marker = SessionMarker::begin_with(folder, "0.9.22", ME, &alive);
            assert!(marker.previous_report().is_none(), "a damaged marker ({damaged:?}) is no report");
        }
        let unwritable = folder.join("app20261023.log");
        let marker = SessionMarker::begin_with(&unwritable, "0.9.22", ME, &alive);
        assert!(marker.path().is_none(), "a log folder that is a file does not stop the start");

        // Only the newest reports are kept.
        for _ in 0..30 {
            fs::write(&marker_path, marker_json(GONE, Utc::now(), "x")).unwrap();
            SessionMarker::begin_with(folder, "0.9.22", ME, &alive);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(unclean_reports(folder) <= KEPT_REPORTS);
    }

    #[test]
    fn markers_are_read_like_system_text_json() {
        let parsed =
            MarkerContent::parse(r#"{"Pid":12,"StartedUtc":"2026-10-23T18:00:00.5Z","Version":"0.9.21"}"#).unwrap();
        assert_eq!(parsed.pid, 12);
        assert_eq!(parsed.started_utc.to_json_string(), "2026-10-23T18:00:00.5Z");
        // Missing properties take the defaults; pid 0 never runs, so such a marker is reported.
        let empty = MarkerContent::parse("{}").unwrap();
        assert_eq!((empty.pid, empty.version.clone()), (0, None));
        assert_eq!(empty.started_utc.to_json_string(), "0001-01-01T00:00:00");
        // Names are case sensitive: `pid` is unknown and ignored.
        assert_eq!(MarkerContent::parse(r#"{"pid":12}"#).unwrap().pid, 0);
        for bad in
            [r#"{"Pid":1.5}"#, r#"{"Pid":3000000000}"#, r#"{"StartedUtc":"yesterday"}"#, r#"{"Version":1}"#, "[]"]
        {
            assert!(MarkerContent::parse(bad).is_none(), "{bad}");
        }
        let written = MarkerContent::now(7, "0.9.39.0").to_json();
        assert!(written.starts_with(r#"{"Pid":7,"StartedUtc":""#) && written.ends_with(r#"Z","Version":"0.9.39.0"}"#));
    }

    #[test]
    fn long_log_lines_are_cut() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("app20261023.log"), format!("{}\nshort\n", "x".repeat(700))).unwrap();
        let lines = last_log_lines(dir.path());
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), MAX_REPORT_LINE);
        assert!(last_log_lines(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn this_process_is_alive() {
        assert!(process_is_alive(std::process::id() as i32));
        assert!(!process_is_alive(0) && !process_is_alive(-5));
        #[cfg(target_os = "linux")]
        assert!(!process_is_alive(GONE));
    }
}
