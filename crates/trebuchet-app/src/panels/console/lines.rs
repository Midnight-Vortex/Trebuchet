//! Console lines from what the server and Trebuchet log: the formats of `MixedConsoleViewModel` (`_textFormater`,
//! `_serverLineFormater`, `_trebFormater`) in the columns of the design, and where a Trebuchet log event goes
//! (`MixedConsoleViewModel.Route`, `IsSteamEvent`).

use super::buffer::{LineSource, LineStyle, LogLine};
use chrono::{DateTime, Local};
use std::sync::Arc;
use trebuchet_net::{GameLogLine, LogLevel, RconLogEntry};
use trebuchet_support::logging::{ConsoleLogSource, FieldValue, LogEvent, LogLevel as EventLevel};

/// Category column of RCon answers and commands.
pub const RCON_CATEGORY: &str = "RCon";
/// Category of Trebuchet events without a context.
const TREBUCHET_CATEGORY: &str = "Trebuchet";

fn hms(time: DateTime<Local>) -> String {
    time.format("%H:%M:%S").to_string()
}

fn now() -> String {
    hms(Local::now())
}

/// A line of a server log: its Unreal category and message (the whole line when it has no Unreal form).
pub fn server_line(line: &GameLogLine, chat: bool) -> LogLine {
    let (category, text) = if line.parsed {
        (line.source.clone(), line.content.trim_start().to_string())
    } else {
        (String::new(), line.raw.clone())
    };
    let style = match line.level {
        LogLevel::Error | LogLevel::Critical => LineStyle::Error,
        LogLevel::Warning => LineStyle::Warning,
        _ if chat => LineStyle::Chat,
        _ => LineStyle::Normal,
    };
    LogLine { time: hms(DateTime::<Local>::from(line.time)), source: LineSource::Server, style, category, text }
}

/// An answer of the server to an RCon command (an error when it could not be read).
pub fn rcon_line(entry: &RconLogEntry) -> LogLine {
    LogLine {
        time: now(),
        source: LineSource::Rcon,
        style: if entry.is_error { LineStyle::Error } else { LineStyle::Rcon },
        category: RCON_CATEGORY.into(),
        text: entry.message.trim_end().to_string(),
    }
}

/// The echo of a sent command (`> command`).
pub fn input_line(command: &str) -> LogLine {
    LogLine {
        time: now(),
        source: LineSource::Input,
        style: LineStyle::Input,
        category: RCON_CATEGORY.into(),
        text: format!("> {command}"),
    }
}

/// A command that could not be sent (`RCON: <message>`).
pub fn failure_line(message: &str) -> LogLine {
    LogLine {
        time: now(),
        source: LineSource::Input,
        style: LineStyle::Error,
        category: RCON_CATEGORY.into(),
        text: message.to_string(),
    }
}

/// A Trebuchet log event: its context (the last part of the logger name), the message and the error below it.
pub fn event_line(event: &LogEvent) -> LogLine {
    let style = match event.level {
        EventLevel::Error | EventLevel::Fatal => LineStyle::Error,
        EventLevel::Warning => LineStyle::Warning,
        _ => LineStyle::Trebuchet,
    };
    let mut text = event.message.clone();
    if let Some(exception) = &event.exception {
        text.push('\n');
        text.push_str(exception);
    }
    LogLine {
        time: hms(event.timestamp),
        source: LineSource::Trebuchet,
        style,
        category: event.short_context().unwrap_or(TREBUCHET_CATEGORY).to_string(),
        text,
    }
}

/// Where a Trebuchet log event goes.
#[derive(Debug, Clone, PartialEq)]
pub enum EventRoute {
    /// An event of Trebuchet: the Console tab of every console (shown with the Trebuchet filter), its Trebuchet tab,
    /// and the Steam tab when it is about Steam or downloads.
    Everyone { line: Arc<LogLine>, steam: bool },
    /// An event about one server (`TrebSource` with an instance): only the Console tab of its console.
    Instance { instance: usize, line: Arc<LogLine> },
    /// Shown by other means (RCon answers come from the launcher) or of no instance.
    Skip,
}

/// Port of `MixedConsoleViewModel.Route` for one event.
pub fn route_event(event: &LogEvent) -> EventRoute {
    let source = event.console_source().or_else(|| {
        // The network crate marks its console lines with `treb_source`.
        event.property("treb_source").and_then(FieldValue::as_str).and_then(ConsoleLogSource::parse)
    });
    match source {
        None => EventRoute::Everyone { line: Arc::new(event_line(event)), steam: is_steam_event(event) },
        Some(ConsoleLogSource::RCon) => EventRoute::Skip,
        Some(source) => match event_instance(event) {
            Some(instance) => {
                let mut line = event_line(event);
                if source == ConsoleLogSource::ServerLog {
                    line.source = LineSource::Server;
                }
                EventRoute::Instance { instance, line: Arc::new(line) }
            }
            None => EventRoute::Skip,
        },
    }
}

/// The instance of a console event: a number, or `Some(n)` as `?instance` records an `Option`.
fn event_instance(event: &LogEvent) -> Option<usize> {
    if let Some(number) = event.instance() {
        return usize::try_from(number).ok();
    }
    let text = event.property(trebuchet_support::logging::INSTANCE_FIELD)?.render();
    let text = text.strip_prefix("Some(").and_then(|t| t.strip_suffix(')')).unwrap_or(&text);
    text.trim().parse().ok()
}

/// Port of `IsSteamEvent`: the Steam service, steamroom or DepotDownloader logged it, or it speaks of Steam or the
/// content downloader.
pub fn is_steam_event(event: &LogEvent) -> bool {
    let context = event.source_context.as_deref().unwrap_or_default();
    let lower = context.to_ascii_lowercase();
    context.ends_with(".Steam")
        || lower.contains("steam")
        || lower.contains("depotdownloader")
        || event.message.contains("ContentDownloader")
        || event.message.contains("Steam")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use trebuchet_support::logging::{INSTANCE_FIELD, TREB_SOURCE_FIELD};

    #[test]
    fn server_lines_show_category_and_message() {
        let line = GameLogLine::from_line(
            "[2026.11.30-14.02.11:000][  0]LogNet: Warning: Join succeeded: Valeria",
            Some(0),
            Path::new("ConanSandbox.log"),
        );
        let shown = server_line(&line, false);
        assert_eq!((shown.category.as_str(), shown.text.as_str()), ("LogNet", "Join succeeded: Valeria"));
        assert_eq!(shown.style, LineStyle::Warning);
        let raw = GameLogLine::from_line("Log file open", Some(0), Path::new("x"));
        let shown = server_line(&raw, true);
        assert_eq!((shown.category.as_str(), shown.text.as_str(), shown.style), ("", "Log file open", LineStyle::Chat));
        assert_eq!(shown.time.len(), 8);
    }

    #[test]
    fn rcon_and_input_lines() {
        let entry = RconLogEntry { instance: Some(1), id: 3, message: "Message sent\n".into(), is_error: false };
        assert_eq!(rcon_line(&entry).text, "Message sent");
        assert_eq!(rcon_line(&RconLogEntry { is_error: true, ..entry }).style, LineStyle::Error);
        assert_eq!(input_line("broadcast hi").text, "> broadcast hi");
        assert_eq!(failure_line("RCON: refused").style, LineStyle::Error);
    }

    #[test]
    fn events_go_to_every_console_or_to_their_instance() {
        let plain = LogEvent::new(EventLevel::Information, Some("trebuchet_launcher::launcher"), "Tick");
        match route_event(&plain) {
            EventRoute::Everyone { line, steam } => {
                assert!(!steam);
                assert_eq!((line.category.as_str(), line.style), ("launcher", LineStyle::Trebuchet));
            }
            other => panic!("{other:?}"),
        }
        let steam = LogEvent::new(EventLevel::Warning, Some("trebuchet_steam::steamroom"), "Download stalled");
        assert!(matches!(route_event(&steam), EventRoute::Everyone { steam: true, .. }));
        let content = LogEvent::new(EventLevel::Information, Some("x"), "ContentDownloader: 4 files");
        assert!(is_steam_event(&content));

        let rcon = LogEvent::new(EventLevel::Information, None, "answer")
            .with_property("treb_source", FieldValue::Str("RCon".into()))
            .with_property(INSTANCE_FIELD, FieldValue::Text("Some(0)".into()));
        assert_eq!(route_event(&rcon), EventRoute::Skip, "RCon answers come from the launcher");

        let server = LogEvent::new(EventLevel::Error, None, "Could not read logs")
            .with_property("treb_source", FieldValue::Str("ServerLog".into()))
            .with_property(INSTANCE_FIELD, FieldValue::Text("Some(2)".into()));
        match route_event(&server) {
            EventRoute::Instance { instance, line } => {
                assert_eq!(instance, 2);
                assert_eq!((line.source, line.style), (LineSource::Server, LineStyle::Error));
            }
            other => panic!("{other:?}"),
        }
        let trebuchet = LogEvent::new(EventLevel::Information, None, "for one")
            .with_property(TREB_SOURCE_FIELD, FieldValue::Str("Trebuchet".into()))
            .with_property(INSTANCE_FIELD, FieldValue::I64(1));
        assert!(matches!(route_event(&trebuchet), EventRoute::Instance { instance: 1, .. }));
        let lost = LogEvent::new(EventLevel::Information, None, "no instance")
            .with_property(TREB_SOURCE_FIELD, FieldValue::Str("ServerLog".into()));
        assert_eq!(route_event(&lost), EventRoute::Skip);
    }

    #[test]
    fn exceptions_follow_the_message() {
        let mut event = LogEvent::new(EventLevel::Error, None, "failed");
        event.exception = Some("io error".into());
        let line = event_line(&event);
        assert_eq!((line.text.as_str(), line.category.as_str()), ("failed\nio error", "Trebuchet"));
    }
}
