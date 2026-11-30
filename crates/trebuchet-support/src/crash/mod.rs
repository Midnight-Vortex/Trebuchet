//! Crash handling (port of the crash parts of `Trebuchet/App.axaml.cs` and of `tot-gui-lib/CrashHandler*.cs`).
//!
//! * [`CrashHandler::process_crash`]: logs the crash, saves `logs/crash-<yyyyMMdd-HHmmss>.json` and starts a new
//!   Trebuchet with `--restart` (at most 3 times in 30 minutes, see [`history`]); otherwise the crash window gets the
//!   [`CrashPayload`]. The process then ends with exit code 1.
//! * [`install_panic_hook`]: feeds panics into the handler.

pub mod handler;
pub mod history;

pub use handler::{
    CRASH_EXIT_CODE, CrashHandler, CrashHandlerConfig, CrashOutcome, RestartResult, install_panic_hook, spawn_process,
};
pub use history::{
    CRASH_RESTART_HISTORY_FILE, CRASH_RESTART_WINDOW, MAX_CRASH_RESTARTS, RestartDecision, crash_restart_history_path,
    decide_restart, read_restart_history, write_restart_history,
};

use crate::dates::{JsonDateTime, format_utc};
use crate::logging::LogEvent;
use chrono::{DateTime, Utc};
use serde::ser::{SerializeMap, Serializer};
use serde::{Deserialize, Serialize};
use std::any::Any;
use std::backtrace::Backtrace;
use std::error::Error;
use std::io;
use std::panic::PanicHookInfo;
use std::path::Path;

/// File name the "Save report" dialog suggests.
pub const SUGGESTED_REPORT_FILE_NAME: &str = "Report.json";

/// Line break of the call stack text (`Environment.NewLine` on Windows, where the C# reports come from).
const NEW_LINE: &str = "\r\n";

/// What crashed: the Rust counterpart of the .NET exception that reached the crash handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CrashInfo {
    /// Kind of the failure, the title of the crash window (`ex.GetType().Name`): `Panic` or the error type.
    pub kind: String,
    /// The message (`ex.Message`).
    pub message: String,
    /// Where it happened (`file:line:column` of a panic).
    pub location: Option<String>,
    /// The captured backtrace (`ex.StackTrace`).
    pub backtrace: Option<String>,
    /// Messages of the causes, outermost first (inner exceptions).
    pub causes: Vec<String>,
}

impl CrashInfo {
    /// A crash with a message only.
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self { kind: kind.into(), message: message.into(), location: None, backtrace: None, causes: Vec::new() }
    }

    /// A panic, with its location and a freshly captured backtrace.
    pub fn from_panic(info: &PanicHookInfo<'_>) -> Self {
        Self {
            kind: "Panic".to_owned(),
            message: panic_message(info.payload()),
            location: info.location().map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column())),
            backtrace: Some(Backtrace::force_capture().to_string()),
            causes: Vec::new(),
        }
    }

    /// An error that ends the application, with the messages of its sources as causes.
    pub fn from_error(kind: impl Into<String>, error: &(dyn Error + 'static)) -> Self {
        let mut causes = Vec::new();
        let mut source = error.source();
        while let Some(inner) = source {
            causes.push(inner.to_string());
            source = inner.source();
        }
        Self { kind: kind.into(), message: error.to_string(), location: None, backtrace: None, causes }
    }

    /// The text of `ex.ToString()`: kind and message, the causes (` ---> `), the location and the backtrace.
    pub fn exception_text(&self) -> String {
        let mut text = format!("{}: {}", self.kind, self.message);
        for cause in &self.causes {
            text.push_str("\n ---> ");
            text.push_str(cause);
        }
        if let Some(location) = &self.location {
            text.push_str("\n   at ");
            text.push_str(location);
        }
        if let Some(backtrace) = self.backtrace.as_deref().filter(|b| !b.trim().is_empty()) {
            text.push('\n');
            text.push_str(backtrace.trim_end());
        }
        text
    }

    /// The text of `tot_lib.Utils.GetAllExceptions`: `EXCEPTION #n:`, the message and the stack of each exception,
    /// separated by `============` lines.
    pub fn all_exceptions(&self) -> String {
        let mut stack = String::new();
        if let Some(location) = &self.location {
            stack.push_str("   at ");
            stack.push_str(location);
        }
        if let Some(backtrace) = self.backtrace.as_deref().filter(|b| !b.trim().is_empty()) {
            if !stack.is_empty() {
                stack.push_str(NEW_LINE);
            }
            stack.push_str(&backtrace.trim_end().replace("\r\n", "\n").replace('\n', NEW_LINE));
        }
        let mut text = format!("EXCEPTION #1:{NEW_LINE}{}{NEW_LINE}============{NEW_LINE}{stack}", self.message);
        for (index, cause) in self.causes.iter().enumerate() {
            text.push_str(&format!(
                "{NEW_LINE}============{NEW_LINE}EXCEPTION #{}:{NEW_LINE}{cause}{NEW_LINE}============{NEW_LINE}",
                index + 2
            ));
        }
        text
    }

    /// The call stack lines of the crash window and the payload (`GetAllExceptions().Split(Environment.NewLine)`).
    pub fn call_stack(&self) -> Vec<String> {
        self.all_exceptions().split(NEW_LINE).map(str::to_owned).collect()
    }
}

/// The message of a panic payload (`&str` or `String`, otherwise a placeholder).
pub fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(text) = payload.downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = payload.downcast_ref::<String>() {
        text.clone()
    } else {
        "Box<dyn Any>".to_owned()
    }
}

/// One log event in a crash report (port of `tot-gui-lib/CrashHandlerLog.cs`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CrashLogEntry {
    /// The properties as Serilog's `ToString()` renders them (strings quoted), `SourceContext` included.
    #[serde(deserialize_with = "deserialize_properties")]
    pub properties: Vec<(String, String)>,
    /// The rendered message.
    pub message: String,
    /// `Verbose`, `Debug`, `Information`, `Warning`, `Error` or `Fatal`.
    pub log_level: String,
    /// The time of the event in UTC.
    #[serde(deserialize_with = "deserialize_date")]
    pub date: DateTime<Utc>,
}

fn deserialize_date<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<DateTime<Utc>, D::Error> {
    let text = String::deserialize(deserializer)?;
    JsonDateTime::parse(&text).map(|date| date.to_utc()).ok_or_else(|| serde::de::Error::custom("invalid date"))
}

/// Reads the `Properties` object keeping the order of the file.
fn deserialize_properties<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Vec<(String, String)>, D::Error> {
    struct Ordered;
    impl<'de> serde::de::Visitor<'de> for Ordered {
        type Value = Vec<(String, String)>;
        fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            formatter.write_str("an object of strings")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut properties = Vec::new();
            while let Some((key, value)) = map.next_entry::<String, Option<String>>()? {
                properties.push((key, value.unwrap_or_default()));
            }
            Ok(properties)
        }
    }
    deserializer.deserialize_map(Ordered)
}

impl Serialize for CrashLogEntry {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        struct Properties<'a>(&'a [(String, String)]);
        impl Serialize for Properties<'_> {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                let mut map = serializer.serialize_map(Some(self.0.len()))?;
                for (key, value) in self.0 {
                    map.serialize_entry(key, value)?;
                }
                map.end()
            }
        }
        let mut map = serializer.serialize_map(Some(4))?;
        map.serialize_entry("Properties", &Properties(&self.properties))?;
        map.serialize_entry("Message", &self.message)?;
        map.serialize_entry("LogLevel", &self.log_level)?;
        map.serialize_entry("Date", &format_utc(self.date))?;
        map.end()
    }
}

impl From<&LogEvent> for CrashLogEntry {
    /// `App.HandleCrash`: properties as text, message, level name, UTC time.
    fn from(event: &LogEvent) -> Self {
        let mut properties: Vec<(String, String)> =
            event.properties.iter().map(|(name, value)| (name.clone(), value.render_quoted())).collect();
        if let Some(context) = &event.source_context {
            properties.push(("SourceContext".to_owned(), format!("\"{}\"", context.replace('"', "\\\""))));
        }
        Self {
            properties,
            message: event.message.clone(),
            log_level: event.level.name().to_owned(),
            date: event.timestamp.with_timezone(&Utc),
        }
    }
}

/// The report written before an automatic restart (`crash-<yyyyMMdd-HHmmss>.json`, indented).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct CrashReport {
    /// `ex.Message`.
    pub message: String,
    /// `ex.ToString()`.
    pub exception: String,
    /// `TrebuchetApp.VersionHeader` (`0.9.39.0`, ` [Dev]` in debug builds).
    pub version: String,
    /// The last events of the in-memory log.
    pub logs: Vec<CrashLogEntry>,
}

impl CrashReport {
    /// The report of a crash.
    pub fn new(crash: &CrashInfo, version: &str, logs: Vec<CrashLogEntry>) -> Self {
        Self { message: crash.message.clone(), exception: crash.exception_text(), version: version.to_owned(), logs }
    }

    /// The report as written to the file (indented like `WriteIndented = true`).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default()
    }
}

/// What the crash window shows and "Save report" writes (port of `tot-gui-lib/CrashHandlerPayload.cs`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct CrashPayload {
    /// `ex.Message`.
    pub message: String,
    /// Lines of `GetAllExceptions()`.
    pub call_stack: Vec<String>,
    /// Description of the operating system.
    pub operating_system: String,
    /// Path of the executable.
    pub process_path: String,
    /// Whether the process ran elevated.
    pub run_as: bool,
    /// Version of Trebuchet (`AppVersion.ToString()`: four numbers).
    pub trebuchet_version: String,
    /// The last events of the in-memory log.
    pub logs: Vec<CrashLogEntry>,
}

impl CrashPayload {
    /// The payload as "Save report" writes it (not indented, as in C#).
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// "Save report": writes the payload to the file the user picked.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        std::fs::write(path, self.to_json())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::{FieldValue, LogLevel};
    use chrono::TimeZone;

    #[derive(Debug)]
    struct Wrapper(io::Error);
    impl std::fmt::Display for Wrapper {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("Main window could not be built")
        }
    }
    impl Error for Wrapper {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn exceptions_are_described_like_dotnet() {
        let crash = CrashInfo {
            kind: "Panic".into(),
            message: "index out of bounds".into(),
            location: Some("src/main.rs:3:5".into()),
            backtrace: Some("   0: main\n   1: start\n".into()),
            causes: vec!["inner".into()],
        };
        assert_eq!(
            crash.exception_text(),
            "Panic: index out of bounds\n ---> inner\n   at src/main.rs:3:5\n   0: main\n   1: start"
        );
        assert_eq!(
            crash.call_stack(),
            [
                "EXCEPTION #1:",
                "index out of bounds",
                "============",
                "   at src/main.rs:3:5",
                "   0: main",
                "   1: start",
                "============",
                "EXCEPTION #2:",
                "inner",
                "============",
                ""
            ]
        );
        let error = Wrapper(io::Error::other("access denied"));
        let from_error = CrashInfo::from_error("InvalidOperationException", &error);
        assert_eq!(from_error.message, "Main window could not be built");
        assert_eq!(from_error.causes, ["access denied"]);
        assert_eq!(CrashInfo::new("X", "m").call_stack(), ["EXCEPTION #1:", "m", "============", ""]);
    }

    #[test]
    fn log_entries_keep_the_csharp_shape() {
        let mut event = LogEvent::new(LogLevel::Warning, Some("Trebuchet.Services.Operations"), "Update failed")
            .with_property("UpdateName", FieldValue::Str("v0.9.40".into()))
            .with_property("instance", FieldValue::I64(2));
        event.timestamp = Utc.with_ymd_and_hms(2026, 11, 30, 14, 0, 0).unwrap().with_timezone(&chrono::Local);
        let entry = CrashLogEntry::from(&event);
        let json = serde_json::to_string(&entry).unwrap();
        assert_eq!(
            json,
            r#"{"Properties":{"UpdateName":"\"v0.9.40\"","instance":"2","SourceContext":"\"Trebuchet.Services.Operations\""},"Message":"Update failed","LogLevel":"Warning","Date":"2026-11-30T14:00:00Z"}"#
        );
        let back: CrashLogEntry = serde_json::from_str(&json).unwrap();
        assert_eq!(back, entry);
    }

    #[test]
    fn reports_and_payloads_have_the_csharp_properties() {
        let crash = CrashInfo::new("Panic", "boom");
        let report = CrashReport::new(&crash, "0.9.39.0 [Dev]", Vec::new());
        let json = report.to_json();
        assert!(json.starts_with("{\n  \"Message\": \"boom\",\n  \"Exception\": \"Panic: boom\",\n  \"Version\": \"0.9.39.0 [Dev]\",\n  \"Logs\": []"));
        let payload = CrashPayload {
            message: crash.message.clone(),
            call_stack: crash.call_stack(),
            operating_system: "windows x86_64".into(),
            process_path: r"C:\Trebuchet\Trebuchet.exe".into(),
            run_as: false,
            trebuchet_version: "0.9.39.0".into(),
            logs: Vec::new(),
        };
        let json = payload.to_json();
        assert!(json.starts_with(r#"{"Message":"boom","CallStack":["EXCEPTION #1:","boom","============",""],"OperatingSystem":"windows x86_64","ProcessPath":"C:\\Trebuchet\\Trebuchet.exe","RunAs":false,"TrebuchetVersion":"0.9.39.0","Logs":[]}"#));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SUGGESTED_REPORT_FILE_NAME);
        payload.save(&path).unwrap();
        let back: CrashPayload = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        assert_eq!(back, payload);
    }
}
