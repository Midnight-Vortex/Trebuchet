//! A captured log event (the Rust counterpart of Serilog's `LogEvent` as Trebuchet uses it).

use chrono::{DateTime, Local};
use std::fmt;

/// Name of the field that marks lines of the server consoles (Serilog property `TrebSource`, set by `LogReader.cs`
/// and `Rcon.cs`). Events with it are kept out of the log files and of the crash report ring, but reach the console
/// panel through [`super::InMemoryLog::subscribe`].
pub const TREB_SOURCE_FIELD: &str = "TrebSource";

/// Name of the field with the server instance of a console line (property `instance`).
pub const INSTANCE_FIELD: &str = "instance";

/// A bool field `fatal = true` on an `error!` event raises it to the level Fatal (`LogCritical` in C#).
pub const FATAL_FIELD: &str = "fatal";

/// A field with this name holds the exception text (`{@x}`); values recorded as `&dyn Error` count the same.
pub const EXCEPTION_FIELD: &str = "exception";

/// Source of a console line (port of `TrebuchetLib/ConsoleLogSource.cs`, values as in C#).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConsoleLogSource {
    /// Answers of RCon commands.
    RCon = 0,
    /// Lines of the game server log (`ConanSandbox.log`).
    ServerLog = 1,
    /// Trebuchet's own lines in the console panel.
    Trebuchet = 2,
}

impl ConsoleLogSource {
    /// The enum name, as Serilog renders the property.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RCon => "RCon",
            Self::ServerLog => "ServerLog",
            Self::Trebuchet => "Trebuchet",
        }
    }

    /// Reads the field value back (exact enum name).
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "RCon" => Some(Self::RCon),
            "ServerLog" => Some(Self::ServerLog),
            "Trebuchet" => Some(Self::Trebuchet),
            _ => None,
        }
    }
}

impl fmt::Display for ConsoleLogSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Level of a log event (Serilog `LogEventLevel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum LogLevel {
    /// `trace!`
    Verbose,
    /// `debug!`
    Debug,
    /// `info!`
    Information,
    /// `warn!`
    Warning,
    /// `error!`
    Error,
    /// `error!(fatal = true, ...)`
    Fatal,
}

impl LogLevel {
    /// Three upper case letters of the log lines (`{@l:u3}`): VRB, DBG, INF, WRN, ERR, FTL.
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Verbose => "VRB",
            Self::Debug => "DBG",
            Self::Information => "INF",
            Self::Warning => "WRN",
            Self::Error => "ERR",
            Self::Fatal => "FTL",
        }
    }

    /// The enum name (`Enum.GetName(log.Level)`), used by the crash reports.
    pub fn name(self) -> &'static str {
        match self {
            Self::Verbose => "Verbose",
            Self::Debug => "Debug",
            Self::Information => "Information",
            Self::Warning => "Warning",
            Self::Error => "Error",
            Self::Fatal => "Fatal",
        }
    }

    /// Maps a `tracing` level.
    pub fn from_tracing(level: &tracing::Level) -> Self {
        match *level {
            tracing::Level::TRACE => Self::Verbose,
            tracing::Level::DEBUG => Self::Debug,
            tracing::Level::INFO => Self::Information,
            tracing::Level::WARN => Self::Warning,
            _ => Self::Error,
        }
    }
}

/// Value of an event field (a Serilog scalar property).
#[derive(Debug, Clone, PartialEq)]
pub enum FieldValue {
    /// A string (`field = "x"` or a `&str`).
    Str(String),
    /// A signed number.
    I64(i64),
    /// An unsigned number.
    U64(u64),
    /// A 128 bit signed number.
    I128(i128),
    /// A 128 bit unsigned number.
    U128(u128),
    /// A floating point number.
    F64(f64),
    /// A bool (rendered `True`/`False` like C#).
    Bool(bool),
    /// A value recorded with `%` or `?` (already formatted).
    Text(String),
}

impl FieldValue {
    /// The value as text, without quotes (`{value}` of the file template).
    pub fn render(&self) -> String {
        match self {
            Self::Str(s) | Self::Text(s) => s.clone(),
            Self::I64(v) => v.to_string(),
            Self::U64(v) => v.to_string(),
            Self::I128(v) => v.to_string(),
            Self::U128(v) => v.to_string(),
            Self::F64(v) => v.to_string(),
            Self::Bool(true) => "True".to_owned(),
            Self::Bool(false) => "False".to_owned(),
        }
    }

    /// The value as Serilog's `LogEventPropertyValue.ToString()` gives it: strings in double quotes (inner quotes
    /// escaped), everything else plain. Used for the `Properties` of the crash reports.
    pub fn render_quoted(&self) -> String {
        match self {
            Self::Str(s) => format!("\"{}\"", s.replace('"', "\\\"")),
            other => other.render(),
        }
    }

    /// The value as a string, when it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) | Self::Text(s) => Some(s),
            _ => None,
        }
    }

    /// The value as a signed number, when it is an integer that fits.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::I64(v) => Some(*v),
            Self::U64(v) => i64::try_from(*v).ok(),
            Self::I128(v) => i64::try_from(*v).ok(),
            Self::U128(v) => i64::try_from(*v).ok(),
            _ => None,
        }
    }
}

impl fmt::Display for FieldValue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

/// One log event as the sinks see it (port of the parts of Serilog's `LogEvent` that Trebuchet uses).
#[derive(Debug, Clone, PartialEq)]
pub struct LogEvent {
    /// Local time with offset (`@t`).
    pub timestamp: DateTime<Local>,
    /// Level (`@l`).
    pub level: LogLevel,
    /// The `tracing` target (Serilog `SourceContext`, the logger category in C#).
    pub source_context: Option<String>,
    /// The rendered message (`@m`).
    pub message: String,
    /// Further fields of the event and of its spans (Serilog properties and scopes), in order.
    pub properties: Vec<(String, FieldValue)>,
    /// Text of the error recorded with the event (`@x`).
    pub exception: Option<String>,
}

impl LogEvent {
    /// A plain event at the current time (handy for tests and for events made outside `tracing`).
    pub fn new(level: LogLevel, source_context: Option<&str>, message: impl Into<String>) -> Self {
        Self {
            timestamp: Local::now(),
            level,
            source_context: source_context.map(str::to_owned),
            message: message.into(),
            properties: Vec::new(),
            exception: None,
        }
    }

    /// Adds a property (builder style).
    pub fn with_property(mut self, name: &str, value: FieldValue) -> Self {
        self.properties.push((name.to_owned(), value));
        self
    }

    /// The value of a property.
    pub fn property(&self, name: &str) -> Option<&FieldValue> {
        self.properties.iter().find(|(key, _)| key == name).map(|(_, value)| value)
    }

    /// The console source of a server console line (`Matching.WithProperty<ConsoleLogSource>("TrebSource", ...)`):
    /// only a known enum name counts, as only values of that enum matched in C#.
    pub fn console_source(&self) -> Option<ConsoleLogSource> {
        self.property(TREB_SOURCE_FIELD).and_then(FieldValue::as_str).and_then(ConsoleLogSource::parse)
    }

    /// The server instance of a console line (`instance` property).
    pub fn instance(&self) -> Option<i64> {
        self.property(INSTANCE_FIELD).and_then(FieldValue::as_i64)
    }

    /// `SourceContext` as the log line shows it: the part after the last `.` or `::`.
    pub fn short_context(&self) -> Option<&str> {
        let context = self.source_context.as_deref()?;
        let after_colons = context.rsplit("::").next().unwrap_or(context);
        Some(after_colons.rsplit('.').next().unwrap_or(after_colons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_sources_are_recognised_by_their_enum_name() {
        let line = LogEvent::new(LogLevel::Information, Some("TrebuchetLib.LogReader"), "line")
            .with_property(TREB_SOURCE_FIELD, FieldValue::Str("ServerLog".into()))
            .with_property(INSTANCE_FIELD, FieldValue::I64(2));
        assert_eq!(line.console_source(), Some(ConsoleLogSource::ServerLog));
        assert_eq!(line.instance(), Some(2));
        let other = LogEvent::new(LogLevel::Information, None, "x")
            .with_property(TREB_SOURCE_FIELD, FieldValue::Str("Something".into()));
        assert_eq!(other.console_source(), None);
        for source in [ConsoleLogSource::RCon, ConsoleLogSource::ServerLog, ConsoleLogSource::Trebuchet] {
            assert_eq!(ConsoleLogSource::parse(source.as_str()), Some(source));
        }
    }

    #[test]
    fn levels_and_contexts_render_like_serilog() {
        assert_eq!(LogLevel::Information.short_name(), "INF");
        assert_eq!(LogLevel::Fatal.short_name(), "FTL");
        assert_eq!(LogLevel::Warning.name(), "Warning");
        let event = LogEvent::new(LogLevel::Debug, Some("Trebuchet.Services.Operations"), "m");
        assert_eq!(event.short_context(), Some("Operations"));
        let rust = LogEvent::new(LogLevel::Debug, Some("trebuchet_app::panels::console"), "m");
        assert_eq!(rust.short_context(), Some("console"));
        assert_eq!(FieldValue::Str("a \"b\"".into()).render_quoted(), "\"a \\\"b\\\"\"");
        assert_eq!(FieldValue::Bool(true).render(), "True");
        assert_eq!(FieldValue::I64(-3).render_quoted(), "-3");
    }
}
