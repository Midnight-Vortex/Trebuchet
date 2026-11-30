//! Text of the log lines (ports of the Serilog `ExpressionTemplate`s of `App.ConfigureServices` and
//! `Boulder/Program.GetLogger`).

use super::event::{LogEvent, LogLevel, TREB_SOURCE_FIELD};
use crate::dates::format_offset;

/// Width of the `SourceContext` column (`{...,-15}`).
const CONTEXT_WIDTH: usize = 15;

/// A line of the log files, template
/// `{@t:yyyy-MM-dd HH:mm:ss.fff zzz} [{@l:u3}] {Context,-15}: {@m} {(name:value) }...{\n@x}\n`:
///
/// ```text
/// 2026-11-30 15:58:01.123 +01:00 [INF] App            : Starting Trebuchet (Prop:value) \n
/// ```
///
/// The context column is left out for an event without context. The properties are the fields of the event and of
/// its spans (`Rest(true)`); the exception follows on its own lines.
pub fn format_file_line(event: &LogEvent) -> String {
    let mut line = format!(
        "{} {} [{}]",
        event.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
        format_offset(*event.timestamp.offset()),
        event.level.short_name()
    );
    if let Some(context) = event.short_context() {
        line.push(' ');
        line.push_str(context);
        for _ in context.chars().count()..CONTEXT_WIDTH {
            line.push(' ');
        }
        line.push(':');
    }
    line.push(' ');
    line.push_str(&event.message);
    line.push(' ');
    for (name, value) in &event.properties {
        line.push('(');
        line.push_str(name);
        line.push(':');
        line.push_str(&value.render());
        line.push_str(") ");
    }
    if let Some(exception) = &event.exception {
        line.push('\n');
        line.push_str(exception);
    }
    line.push('\n');
    line
}

/// ANSI styles of Serilog's `TemplateTheme.Code`.
mod theme {
    pub const RESET: &str = "\x1b[0m";
    pub const TEXT: &str = "\x1b[38;5;0253m";
    pub const SECONDARY_TEXT: &str = "\x1b[38;5;0246m";
    pub const TERTIARY_TEXT: &str = "\x1b[38;5;0242m";
    pub const NAME: &str = "\x1b[38;5;0081m";
    pub const LEVEL_VERBOSE: &str = "\x1b[37m";
    pub const LEVEL_DEBUG: &str = "\x1b[37m";
    pub const LEVEL_INFORMATION: &str = "\x1b[37;1m";
    pub const LEVEL_WARNING: &str = "\x1b[38;5;0229m";
    pub const LEVEL_ERROR: &str = "\x1b[38;5;0197m\x1b[48;5;0238m";
}

fn level_style(level: LogLevel) -> &'static str {
    match level {
        LogLevel::Verbose => theme::LEVEL_VERBOSE,
        LogLevel::Debug => theme::LEVEL_DEBUG,
        LogLevel::Information => theme::LEVEL_INFORMATION,
        LogLevel::Warning => theme::LEVEL_WARNING,
        LogLevel::Error | LogLevel::Fatal => theme::LEVEL_ERROR,
    }
}

/// A line of the Boulder console, template `[{@t:HH:mm:ss} {@l:u3}] {TrebSource}:{@m}\n{@x}` with the colours of
/// `TemplateTheme.Code` when `colored` (Serilog leaves them out when the output is redirected).
///
/// Unlike the template, an exception is followed by a line break, so the next line does not start behind it.
pub fn format_console_line(event: &LogEvent, colored: bool) -> String {
    let paint = |style: &str, text: &str| -> String {
        if colored { format!("{style}{text}{}", theme::RESET) } else { text.to_owned() }
    };
    let mut line = String::new();
    line.push_str(&paint(theme::TERTIARY_TEXT, "["));
    line.push_str(&paint(theme::SECONDARY_TEXT, &event.timestamp.format("%H:%M:%S").to_string()));
    line.push(' ');
    line.push_str(&paint(level_style(event.level), event.level.short_name()));
    line.push_str(&paint(theme::TERTIARY_TEXT, "]"));
    line.push(' ');
    if let Some(source) = event.property(TREB_SOURCE_FIELD) {
        line.push_str(&paint(theme::NAME, &source.render()));
        line.push_str(&paint(theme::TERTIARY_TEXT, ":"));
    }
    line.push_str(&paint(theme::TEXT, &event.message));
    line.push('\n');
    if let Some(exception) = &event.exception {
        line.push_str(exception);
        line.push('\n');
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::logging::event::FieldValue;
    use chrono::{FixedOffset, Local, TimeZone};

    fn event_at(level: LogLevel, context: Option<&str>, message: &str) -> LogEvent {
        let offset = FixedOffset::east_opt(3600).unwrap();
        let time = offset.with_ymd_and_hms(2026, 11, 30, 15, 58, 1).unwrap() + chrono::Duration::milliseconds(123);
        let mut event = LogEvent::new(level, context, message);
        event.timestamp = time.with_timezone(&Local);
        event
    }

    fn local_prefix(event: &LogEvent) -> String {
        format!(
            "{} {}",
            event.timestamp.format("%Y-%m-%d %H:%M:%S%.3f"),
            crate::dates::format_offset(*event.timestamp.offset())
        )
    }

    #[test]
    fn file_lines_follow_the_serilog_template() {
        let event = event_at(LogLevel::Information, Some("Trebuchet.App"), "Starting Trebuchet");
        assert_eq!(
            format_file_line(&event),
            format!("{} [INF] App            : Starting Trebuchet \n", local_prefix(&event))
        );

        let with_props = event_at(LogLevel::Warning, Some("JsonFile"), "Damaged")
            .with_property("Path", FieldValue::Str("C:\\x.json".into()))
            .with_property("Count", FieldValue::I64(3));
        assert_eq!(
            format_file_line(&with_props),
            format!("{} [WRN] JsonFile       : Damaged (Path:C:\\x.json) (Count:3) \n", local_prefix(&with_props))
        );

        let mut no_context = event_at(LogLevel::Error, None, "Boom");
        no_context.exception = Some("Error: inner\n   at here".into());
        assert_eq!(
            format_file_line(&no_context),
            format!("{} [ERR] Boom \nError: inner\n   at here\n", local_prefix(&no_context))
        );

        // A context longer than the column is not cut.
        let long = event_at(LogLevel::Debug, Some("A.VeryLongContextNameHere"), "m");
        assert!(format_file_line(&long).contains("[DBG] VeryLongContextNameHere: m \n"));
    }

    #[test]
    fn the_offset_is_written_like_zzz() {
        let event = event_at(LogLevel::Information, None, "m");
        let line = format_file_line(&event);
        let offset = &line[24..30];
        assert!(offset.starts_with('+') || offset.starts_with('-'), "{line}");
        assert_eq!(&offset[3..4], ":");
    }

    #[test]
    fn console_lines_show_the_source_and_optional_colours() {
        let line = event_at(LogLevel::Information, Some("TrebuchetLib.LogReader"), "LogServer: ready")
            .with_property(TREB_SOURCE_FIELD, FieldValue::Str("ServerLog".into()));
        let time = line.timestamp.format("%H:%M:%S").to_string();
        assert_eq!(format_console_line(&line, false), format!("[{time} INF] ServerLog:LogServer: ready\n"));
        let plain = event_at(LogLevel::Error, None, "failed");
        assert_eq!(format_console_line(&plain, false), format!("[{time} ERR] failed\n"));
        let colored = format_console_line(&plain, true);
        assert!(colored.contains("\x1b[38;5;0197m\x1b[48;5;0238mERR\x1b[0m") && colored.ends_with("\x1b[0m\n"));
    }
}
