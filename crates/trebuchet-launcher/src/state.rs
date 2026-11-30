//! Small value types of the launcher (port of `ProcessState.cs`, `SequenceProgress.cs`, the `ProcessState`
//! extensions of `Tools.cs`) and the label the log uses for a server.

use std::fmt;

/// State of a game or server process (`ProcessState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProcessState {
    /// Just attached, not refreshed yet.
    New,
    /// The start failed (becomes [`ProcessState::Crashed`] with the next refresh).
    Failed,
    /// The process runs; for a server, the query does not answer yet.
    Running,
    /// The server answers the query.
    Online,
    /// The process exited without being asked to, or was killed as a zombie.
    Crashed,
    /// A stop was requested and is under way.
    Stopping,
    /// The process exited after a stop request.
    Stopped,
}

impl ProcessState {
    /// `IsRunning`: running, online or stopping.
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running | Self::Stopping | Self::Online)
    }

    /// `IsStopping`.
    pub fn is_stopping(self) -> bool {
        self == Self::Stopping
    }

    /// The C# name (`ONLINE`, `CRASHED` ...), as the log shows it.
    pub fn name(self) -> &'static str {
        match self {
            Self::New => "NEW",
            Self::Failed => "FAILED",
            Self::Running => "RUNNING",
            Self::Online => "ONLINE",
            Self::Crashed => "CRASHED",
            Self::Stopping => "STOPPING",
            Self::Stopped => "STOPPED",
        }
    }
}

impl fmt::Display for ProcessState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Progress of the sequence of an instance (`SequenceProgress`): `current` of `total` actions done; `(0, 0)` when it
/// ended (finished, failed or cancelled).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct SequenceProgress {
    pub instance: i32,
    pub current: usize,
    pub total: usize,
}

impl SequenceProgress {
    pub fn new(instance: i32, current: usize, total: usize) -> Self {
        Self { instance, current, total }
    }

    /// The sequence ended (`(0, 0)`).
    pub fn is_done(&self) -> bool {
        self.total == 0
    }
}

/// Longest text of a log label (`BotInputRules.MaxLogTextLength`).
pub const MAX_LOG_TEXT_LENGTH: usize = 200;

/// `BotInputRules.SanitizeForLog`: one clean line of at most 200 characters. Control and format characters (zero
/// width, text direction), separators and private use characters are dropped; line breaks, tabs and runs of spaces
/// become one space.
pub fn sanitize_for_log(text: &str) -> String {
    let mut clean = String::with_capacity(text.len().min(MAX_LOG_TEXT_LENGTH * 2));
    let mut last_was_space = false;
    let mut count = 0;
    for c in text.chars() {
        if count >= MAX_LOG_TEXT_LENGTH * 2 {
            break;
        }
        if is_dropped(c) {
            if matches!(c, '\n' | '\r' | '\t') && !last_was_space {
                clean.push(' ');
                count += 1;
                last_was_space = true;
            }
            continue;
        }
        if c.is_whitespace() {
            if last_was_space {
                continue;
            }
            clean.push(' ');
            count += 1;
            last_was_space = true;
            continue;
        }
        clean.push(c);
        count += 1;
        last_was_space = false;
    }
    let trimmed = clean.trim();
    if trimmed.chars().count() <= MAX_LOG_TEXT_LENGTH {
        return trimmed.to_string();
    }
    trimmed.chars().take(MAX_LOG_TEXT_LENGTH).collect::<String>().trim_end().to_string()
}

/// Control, format, line and paragraph separators and private use characters.
fn is_dropped(c: char) -> bool {
    c.is_control()
        || matches!(c, '\u{00AD}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{206F}' | '\u{FEFF}' | '\u{FFF9}'..='\u{FFFB}'
            | '\u{2028}' | '\u{2029}' | '\u{E000}'..='\u{F8FF}' | '\u{F0000}'..='\u{10FFFF}')
}

/// How the log names a server: `0`, or `0 (Name of the server)` when its save has a name of its own
/// (`Launcher.GetInstanceLabel`, `ConanServerProcess.Label`).
pub fn instance_label(instance: i32, server_name: &str) -> String {
    let name = sanitize_for_log(server_name);
    if name.is_empty() || name == trebuchet_data::ServerProfile::SERVER_NAME_DEFAULT {
        instance.to_string()
    } else {
        format!("{instance} ({name})")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_and_stopping() {
        assert!(ProcessState::Running.is_running());
        assert!(ProcessState::Online.is_running());
        assert!(ProcessState::Stopping.is_running());
        assert!(!ProcessState::Crashed.is_running());
        assert!(!ProcessState::Stopped.is_running());
        assert!(!ProcessState::New.is_running());
        assert!(ProcessState::Stopping.is_stopping());
        assert_eq!(ProcessState::Online.to_string(), "ONLINE");
    }

    #[test]
    fn labels() {
        assert_eq!(instance_label(0, ""), "0");
        assert_eq!(instance_label(1, "Conan Exiles Dedicated Server"), "1");
        assert_eq!(instance_label(2, "  Exiles\n\u{200B}Nord\t\t RP "), "2 (Exiles Nord RP)");
        assert_eq!(instance_label(3, &"x".repeat(500)).len(), "3 ()".len() + MAX_LOG_TEXT_LENGTH);
        assert_eq!(sanitize_for_log("a\u{202E}b\u{E000}c"), "abc");
    }
}
