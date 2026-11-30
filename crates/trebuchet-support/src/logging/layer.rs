//! The `tracing` layer that turns events into [`LogEvent`]s and hands them to the sinks (the Serilog pipeline of
//! `App.ConfigureServices` and `Boulder/Program.GetLogger`).

use super::event::{EXCEPTION_FIELD, FATAL_FIELD, FieldValue, LogEvent, LogLevel};
use super::format::{format_console_line, format_file_line};
use super::memory::InMemoryLog;
use super::rolling::{RollingFile, RollingFileSpec};
use chrono::Local;
use std::error::Error;
use std::fmt;
use std::io::{self, IsTerminal, Write};
use std::sync::{Arc, Mutex};
use tracing::field::{Field, Visit};
use tracing::span::{Attributes, Record};
use tracing::{Event, Id, Subscriber};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;
use tracing_subscriber::registry::LookupSpan;

/// A destination of log events.
pub trait LogSink: Send + Sync {
    /// Takes one event. Must not fail and should not block for long.
    fn emit(&self, event: &Arc<LogEvent>);
}

/// A rolling log file (Serilog `WriteTo.File` inside `WriteTo.Logger`).
pub struct FileSink {
    file: Mutex<RollingFile>,
    exclude_console_sources: bool,
}

impl FileSink {
    /// A file sink; with `exclude_console_sources` the lines of the server consoles (events with a `TrebSource`)
    /// stay out of the file, as in the Trebuchet app log and the debug log (`Filter.ByExcluding(...)`).
    pub fn new(spec: RollingFileSpec, exclude_console_sources: bool) -> Self {
        Self { file: Mutex::new(RollingFile::new(spec)), exclude_console_sources }
    }
}

impl LogSink for FileSink {
    fn emit(&self, event: &Arc<LogEvent>) {
        if self.exclude_console_sources && event.console_source().is_some() {
            return;
        }
        let line = format_file_line(event);
        let mut file = self.file.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        file.write(event.timestamp.naive_local(), &line);
    }
}

/// The in-memory log as a sink (`WriteTo.Sink(_internalLogSink, batchingOptions)`).
pub struct MemorySink(pub InMemoryLog);

impl LogSink for MemorySink {
    fn emit(&self, event: &Arc<LogEvent>) {
        self.0.push(event.clone());
    }
}

/// The coloured console of Boulder (`WriteTo.Console(template, theme: TemplateTheme.Code)`), on standard output.
pub struct ConsoleSink {
    colored: bool,
}

impl ConsoleSink {
    /// Colours only when standard output is a terminal (Serilog does not theme redirected output).
    pub fn new() -> Self {
        let colored = io::stdout().is_terminal() && enable_ansi();
        Self { colored }
    }
}

impl Default for ConsoleSink {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(windows)]
fn enable_ansi() -> bool {
    nu_ansi_term::enable_ansi_support().is_ok()
}

#[cfg(not(windows))]
fn enable_ansi() -> bool {
    true
}

impl LogSink for ConsoleSink {
    fn emit(&self, event: &Arc<LogEvent>) {
        let line = format_console_line(event, self.colored);
        let mut out = io::stdout().lock();
        let _ = out.write_all(line.as_bytes());
        let _ = out.flush();
    }
}

/// Fields of a span, kept in its extensions (Serilog scopes: `BeginScope`).
struct SpanFields(Vec<(String, FieldValue)>);

/// The layer of Trebuchet: builds one [`LogEvent`] per `tracing` event (fields of the event first, then those of
/// its spans, innermost first) and gives it to every sink.
pub struct TrebuchetLayer {
    sinks: Vec<Arc<dyn LogSink>>,
}

impl TrebuchetLayer {
    /// A layer writing to `sinks`.
    pub fn new(sinks: Vec<Arc<dyn LogSink>>) -> Self {
        Self { sinks }
    }

    /// Adds a sink (builder style).
    pub fn with_sink(mut self, sink: Arc<dyn LogSink>) -> Self {
        self.sinks.push(sink);
        self
    }
}

impl<S> Layer<S> for TrebuchetLayer
where
    S: Subscriber + for<'a> LookupSpan<'a>,
{
    fn on_new_span(&self, attrs: &Attributes<'_>, id: &Id, ctx: Context<'_, S>) {
        let mut visitor = FieldCollector::default();
        attrs.record(&mut visitor);
        if let Some(span) = ctx.span(id) {
            span.extensions_mut().insert(SpanFields(visitor.properties));
        }
    }

    fn on_record(&self, id: &Id, values: &Record<'_>, ctx: Context<'_, S>) {
        let mut visitor = FieldCollector::default();
        values.record(&mut visitor);
        if let Some(span) = ctx.span(id) {
            let mut extensions = span.extensions_mut();
            match extensions.get_mut::<SpanFields>() {
                Some(fields) => {
                    for (name, value) in visitor.properties {
                        match fields.0.iter_mut().find(|(key, _)| *key == name) {
                            Some(existing) => existing.1 = value,
                            None => fields.0.push((name, value)),
                        }
                    }
                }
                None => extensions.insert(SpanFields(visitor.properties)),
            }
        }
    }

    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        let mut visitor = FieldCollector::default();
        event.record(&mut visitor);
        let metadata = event.metadata();
        let mut level = LogLevel::from_tracing(metadata.level());
        if visitor.fatal && level == LogLevel::Error {
            level = LogLevel::Fatal;
        }
        let mut properties = visitor.properties;
        if let Some(scope) = ctx.event_scope(event) {
            for span in scope {
                if let Some(fields) = span.extensions().get::<SpanFields>() {
                    for (name, value) in &fields.0 {
                        if !properties.iter().any(|(key, _)| key == name) {
                            properties.push((name.clone(), value.clone()));
                        }
                    }
                }
            }
        }
        let log_event = Arc::new(LogEvent {
            timestamp: Local::now(),
            level,
            source_context: Some(visitor.log_target.unwrap_or_else(|| metadata.target().to_owned())),
            message: visitor.message.unwrap_or_default(),
            properties,
            exception: visitor.exception,
        });
        for sink in &self.sinks {
            sink.emit(&log_event);
        }
    }
}

/// Collects the fields of an event or a span.
#[derive(Default)]
struct FieldCollector {
    message: Option<String>,
    exception: Option<String>,
    fatal: bool,
    log_target: Option<String>,
    properties: Vec<(String, FieldValue)>,
}

impl FieldCollector {
    fn put(&mut self, field: &Field, value: FieldValue) {
        let name = field.name();
        if name == "message" {
            self.message = Some(value.render());
        } else if name == EXCEPTION_FIELD {
            self.exception = Some(value.render());
        } else if name == FATAL_FIELD && matches!(value, FieldValue::Bool(_)) {
            self.fatal = value == FieldValue::Bool(true);
        } else if name == "log.target" {
            // Records of the `log` crate (tracing-log): the real target is a field.
            self.log_target = value.as_str().map(str::to_owned);
        } else if !name.starts_with("log.") {
            self.properties.push((name.to_owned(), value));
        }
    }
}

impl Visit for FieldCollector {
    fn record_f64(&mut self, field: &Field, value: f64) {
        self.put(field, FieldValue::F64(value));
    }
    fn record_i64(&mut self, field: &Field, value: i64) {
        self.put(field, FieldValue::I64(value));
    }
    fn record_u64(&mut self, field: &Field, value: u64) {
        self.put(field, FieldValue::U64(value));
    }
    fn record_i128(&mut self, field: &Field, value: i128) {
        self.put(field, FieldValue::I128(value));
    }
    fn record_u128(&mut self, field: &Field, value: u128) {
        self.put(field, FieldValue::U128(value));
    }
    fn record_bool(&mut self, field: &Field, value: bool) {
        self.put(field, FieldValue::Bool(value));
    }
    fn record_str(&mut self, field: &Field, value: &str) {
        self.put(field, FieldValue::Str(value.to_owned()));
    }
    fn record_error(&mut self, _field: &Field, value: &(dyn Error + 'static)) {
        // An error value is the exception of the event (`LogError(ex, ...)`), with its causes.
        self.exception = Some(describe_error(value));
    }
    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.put(field, FieldValue::Text(format!("{value:?}")));
    }
}

/// An error and its sources, like .NET's `Exception.ToString()` lists inner exceptions (` ---> `).
pub fn describe_error(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(inner) = source {
        text.push_str("\n ---> ");
        text.push_str(&inner.to_string());
        source = inner.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tracing_subscriber::layer::SubscriberExt;

    #[derive(Default)]
    struct Collect(StdMutex<Vec<Arc<LogEvent>>>);

    impl LogSink for Collect {
        fn emit(&self, event: &Arc<LogEvent>) {
            self.0.lock().unwrap().push(event.clone());
        }
    }

    #[derive(Debug)]
    struct Outer(std::io::Error);
    impl fmt::Display for Outer {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("could not copy")
        }
    }
    impl Error for Outer {
        fn source(&self) -> Option<&(dyn Error + 'static)> {
            Some(&self.0)
        }
    }

    #[test]
    fn events_carry_message_fields_scopes_and_errors() {
        let collect = Arc::new(Collect::default());
        let subscriber = tracing_subscriber::registry().with(TrebuchetLayer::new(vec![collect.clone()]));
        tracing::subscriber::with_default(subscriber, || {
            let span = tracing::info_span!("update", UpdateName = "v0.9.40");
            let _entered = span.enter();
            tracing::info!(target: "Trebuchet.Services.Operations", count = 3, "Update found");
            let error = Outer(std::io::Error::other("disk full"));
            tracing::error!(error = &error as &dyn Error, fatal = true, "Copy failed");
            tracing::warn!(TrebSource = "ServerLog", instance = 1, "line");
        });
        let events = collect.0.lock().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].message, "Update found");
        assert_eq!(events[0].short_context(), Some("Operations"));
        assert_eq!(events[0].level, LogLevel::Information);
        assert_eq!(
            events[0].properties,
            [("count".to_owned(), FieldValue::I64(3)), ("UpdateName".to_owned(), FieldValue::Str("v0.9.40".into()))]
        );
        assert_eq!(events[1].level, LogLevel::Fatal);
        assert_eq!(events[1].exception.as_deref(), Some("could not copy\n ---> disk full"));
        assert!(events[1].property("fatal").is_none());
        assert_eq!(events[2].console_source(), Some(super::super::event::ConsoleLogSource::ServerLog));
        assert_eq!(events[2].instance(), Some(1));
    }

    #[test]
    fn file_sinks_leave_out_console_lines_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        let app = Arc::new(FileSink::new(RollingFileSpec::app_log(dir.path()), true));
        let boulder = Arc::new(FileSink::new(RollingFileSpec::boulder_log(dir.path()), false));
        let subscriber = tracing_subscriber::registry().with(TrebuchetLayer::new(vec![app, boulder]));
        tracing::subscriber::with_default(subscriber, || {
            tracing::info!(target: "Trebuchet.App", "Starting Trebuchet");
            tracing::info!(TrebSource = "ServerLog", "LogServer: hello");
        });
        let read = |prefix: &str| -> String {
            let entry = std::fs::read_dir(dir.path())
                .unwrap()
                .map(|e| e.unwrap())
                .find(|e| e.file_name().to_string_lossy().starts_with(prefix))
                .unwrap();
            std::fs::read_to_string(entry.path()).unwrap()
        };
        let app_log = read("app");
        assert!(app_log.contains("[INF] App            : Starting Trebuchet \n"), "{app_log}");
        assert!(!app_log.contains("LogServer"));
        let boulder_log = read("boulder");
        assert!(boulder_log.contains("LogServer: hello (TrebSource:ServerLog) \n"), "{boulder_log}");
    }
}
