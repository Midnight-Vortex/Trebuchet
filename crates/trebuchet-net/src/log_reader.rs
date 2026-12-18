//! Game log reader: follows `ConanSandbox.log` of a server and turns its lines into [`GameLogLine`] events.
//!
//! Port of `TrebuchetLib/LogReader.cs`. The file is polled every 500 ms with shared read access (the server keeps
//! writing it), byte offsets are tracked, UTF-8 sequences and lines split between two reads are joined, a truncated
//! (rotated) file is read again from its start and a leading byte order mark is removed.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, SystemTime};

use regex::Regex;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::console::ConsoleLogSource;
use crate::text::utf16_len;

/// Poll interval of the reader (C# `Task.Delay(500)` in `LogReader.BackgroundThread`).
pub const LOG_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// Longest wait of a reader with [`LogReader::with_idle_backoff`] while its file stays as it is.
pub const LOG_IDLE_POLL_MAX: Duration = Duration::from_secs(10);

/// The wait after `idle` reads in a row that brought nothing: 500 ms for the first few, then doubling up to
/// [`LOG_IDLE_POLL_MAX`] (new in Rust, for the logs of stopped servers).
pub fn idle_poll_interval(idle: u32) -> Duration {
    const FULL_SPEED_READS: u32 = 4;
    let doublings = idle.saturating_sub(FULL_SPEED_READS).min(8);
    (LOG_POLL_INTERVAL * 2u32.pow(doublings)).min(LOG_IDLE_POLL_MAX)
}

/// Bytes read at most per poll, and the size of the tail read by [`LogStartMode::LastChunk`] (C# `65536`).
pub const LOG_CHUNK_SIZE: u64 = 65_536;

/// Level of a log event, the `Microsoft.Extensions.Logging.LogLevel` values the C# code logs server lines with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum LogLevel {
    /// `LogLevel.Trace`.
    Trace,
    /// `LogLevel.Debug`.
    Debug,
    /// `LogLevel.Information`: Unreal `Display`, `Log`, `Verbose`, `VeryVerbose` and lines without verbosity.
    #[default]
    Information,
    /// `LogLevel.Warning`: Unreal `Warning`.
    Warning,
    /// `LogLevel.Error`: Unreal `Error`.
    Error,
    /// `LogLevel.Critical`: Unreal `Fatal`.
    Critical,
}

impl LogLevel {
    /// Three letter code of the level as Serilog prints it with `{Level:u3}` (console tab format).
    pub fn short_name(self) -> &'static str {
        match self {
            Self::Trace => "VRB",
            Self::Debug => "DBG",
            Self::Information => "INF",
            Self::Warning => "WRN",
            Self::Error => "ERR",
            Self::Critical => "FTL",
        }
    }
}

/// An Unreal log line split into its parts (C# `LogReader.TryParseLine` out parameters).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedLogLine {
    /// The log category, e.g. `LogNet` (trimmed).
    pub source: String,
    /// Level from the Unreal verbosity; [`LogLevel::Information`] when the line has none.
    pub level: LogLevel,
    /// The message after the category and verbosity, as it stands (it usually starts with a space).
    pub content: String,
}

// Only Unreal's verbosity names count as level: in "LogNet: Join succeeded: Name" the words "Join succeeded" were
// taken as level and cut from the message (C# comment). Same pattern as the C# `LogRegex`.
static LOG_REGEX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^\[([0-9\.\-\:]+)\]\[([0-9\s]+)\]([\w\s]+):(?:\s*(Fatal|Error|Warning|Display|Log|Verbose|VeryVerbose):)?(.+)",
    )
    .expect("valid log line pattern")
});

/// Splits an Unreal log line `[date][frame]Category: Verbosity: message` (verbosity optional).
///
/// Port of `LogReader.TryParseLine`; `None` when the line does not have this form.
pub fn try_parse_line(line: &str) -> Option<ParsedLogLine> {
    let captures = LOG_REGEX.captures(line)?;
    let group = |index: usize| captures.get(index).map_or("", |m| m.as_str());
    Some(ParsedLogLine {
        source: group(3).trim().to_owned(),
        level: parse_log_level(group(4)),
        content: group(5).to_owned(),
    })
}

/// Unreal verbosity to level (C# `LogReader.ParseLogLevel`): Fatal, Error and Warning keep their meaning, everything
/// else is information.
fn parse_log_level(verbosity: &str) -> LogLevel {
    match verbosity.trim().to_lowercase().as_str() {
        "fatal" => LogLevel::Critical,
        "error" => LogLevel::Error,
        "warning" => LogLevel::Warning,
        _ => LogLevel::Information,
    }
}

/// One line of a server log, the event the C# reader logs with `TrebSource=ServerLog`, `instance` and `file`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameLogLine {
    /// Server instance the reader belongs to (C# `SetContext("instance", …)`), `None` when not set.
    pub instance: Option<i32>,
    /// Path of the followed log file (C# context property `file`).
    pub file: PathBuf,
    /// When the line was read (the Serilog event time stamp).
    pub time: SystemTime,
    /// Level: from the Unreal verbosity, [`LogLevel::Information`] for other lines.
    pub level: LogLevel,
    /// The Unreal category; empty when the line did not match the Unreal pattern.
    pub source: String,
    /// The message after category and verbosity; empty when the line did not match the Unreal pattern.
    pub content: String,
    /// The whole line as read from the file.
    pub raw: String,
    /// Whether the line matched the Unreal pattern (C# `TryParseLine` result).
    pub parsed: bool,
}

impl GameLogLine {
    /// Builds the event for one line, parsing it like `LogReader.ParseAndSend`.
    pub fn from_line(line: &str, instance: Option<i32>, file: &Path) -> Self {
        let (parsed, level, source, content) = match try_parse_line(line) {
            Some(p) => (true, p.level, p.source, p.content),
            None => (false, LogLevel::Information, String::new(), String::new()),
        };
        Self {
            instance,
            file: file.to_path_buf(),
            time: SystemTime::now(),
            level,
            source,
            content,
            raw: line.to_owned(),
            parsed,
        }
    }

    /// The rendered message: `"{source}: {content}"` for an Unreal line, the raw line otherwise (C# log template).
    pub fn message(&self) -> String {
        if self.parsed { format!("{}: {}", self.source, self.content) } else { self.raw.clone() }
    }

    /// The text the console tabs classify (C# `RouteServerLine`): the content, or the whole line when unparsed.
    pub fn route_content(&self) -> &str {
        if self.parsed { &self.content } else { &self.raw }
    }

    /// Console source of these events (C# `TrebSource` property).
    pub fn treb_source(&self) -> ConsoleLogSource {
        ConsoleLogSource::ServerLog
    }
}

/// Where a reader starts in the file (C# `Start`, `StartAtBeginning`, `StartAtEnd`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LogStartMode {
    /// The last 64 KiB, without the first (partial) line (C# `Start`).
    #[default]
    LastChunk,
    /// The whole file (C# `StartAtBeginning`).
    Beginning,
    /// Only what is written from now on (C# `StartAtEnd`, used when a server just stopped and its log was shown).
    End,
}

/// Receives the lines of a [`LogReader`] (the C# reader writes them to its `ILogger`).
pub type LogLineSink = Arc<dyn Fn(GameLogLine) + Send + Sync>;

/// Incremental UTF-8 decoder: keeps an incomplete trailing sequence for the next call and replaces invalid bytes with
/// U+FFFD, like a .NET `Decoder` called with `flush: false`.
#[derive(Debug, Default, Clone)]
struct Utf8Decoder {
    pending: Vec<u8>,
}

impl Utf8Decoder {
    fn decode(&mut self, input: &[u8]) -> String {
        let mut buffer = std::mem::take(&mut self.pending);
        buffer.extend_from_slice(input);
        let mut out = String::with_capacity(buffer.len());
        let mut rest = buffer.as_slice();
        loop {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    out.push_str(text);
                    break;
                }
                Err(error) => {
                    let (valid, after) = rest.split_at(error.valid_up_to());
                    out.push_str(&String::from_utf8_lossy(valid));
                    match error.error_len() {
                        Some(invalid) => {
                            out.push('\u{FFFD}');
                            rest = &after[invalid..];
                        }
                        None => {
                            self.pending = after.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    fn reset(&mut self) {
        self.pending.clear();
    }
}

/// Tail state of one log file: the synchronous part of the C# `LogReader.Read`.
#[derive(Debug, Clone, Default)]
pub(crate) struct LogTail {
    offset: Option<u64>,
    start_at_end: bool,
    skip_partial_line: bool,
    pending_line: String,
    decoder: Utf8Decoder,
}

impl LogTail {
    pub(crate) fn new(mode: LogStartMode) -> Self {
        Self {
            offset: (mode == LogStartMode::Beginning).then_some(0),
            start_at_end: mode == LogStartMode::End,
            ..Self::default()
        }
    }

    /// Reads what was appended since the last call; returns complete lines only (possibly empty).
    pub(crate) fn read(&mut self, path: &Path) -> io::Result<String> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        let mut offset = match self.offset {
            None if self.start_at_end => {
                self.offset = Some(length);
                return Ok(String::new());
            }
            None => {
                let start = length.saturating_sub(LOG_CHUNK_SIZE);
                self.skip_partial_line = start > 0;
                start
            }
            Some(offset) => offset,
        };
        if length < offset {
            // Truncated or replaced by a shorter file: start again from its beginning.
            offset = 0;
            self.pending_line.clear();
            self.skip_partial_line = false;
            self.decoder.reset();
        }
        self.offset = Some(offset);
        let to_read = LOG_CHUNK_SIZE.min(length - offset) as usize;
        if to_read == 0 {
            return Ok(String::new());
        }
        file.seek(SeekFrom::Start(offset))?;
        let mut bytes = vec![0u8; to_read];
        let count = file.read(&mut bytes)?;
        // File offsets count bytes, not decoded characters.
        self.offset = Some(offset + count as u64);
        let decoded = self.decoder.decode(&bytes[..count]);
        let mut text = std::mem::take(&mut self.pending_line);
        text.push_str(&decoded);
        if self.skip_partial_line {
            let Some(first_newline) = text.find('\n') else {
                return Ok(String::new());
            };
            text.drain(..=first_newline);
            self.skip_partial_line = false;
        }
        match text.rfind('\n') {
            None if utf16_len(&text) < LOG_CHUNK_SIZE as usize => {
                self.pending_line = text;
                Ok(String::new())
            }
            // A line longer than a chunk is given out as it is.
            None => Ok(text.trim_start_matches('\u{FEFF}').to_owned()),
            Some(last_newline) => {
                self.pending_line = text[last_newline + 1..].to_owned();
                text.truncate(last_newline + 1);
                Ok(text.trim_start_matches('\u{FEFF}').to_owned())
            }
        }
    }
}

/// Splits a chunk into the lines the C# `ParseAndSend` logs: trimmed chunk, split at `\r\n`, `\r` or `\n`, empty lines
/// dropped.
pub(crate) fn split_lines(chunk: &str) -> impl Iterator<Item = &str> {
    chunk.trim().split(['\r', '\n']).filter(|line| !line.is_empty())
}

/// Follows a server log file in the background and sends each line to a sink.
///
/// Port of `TrebuchetLib/LogReader.cs`. Needs a tokio runtime to start; stops when cancelled or dropped. A missing or
/// locked file is retried every 500 ms; an access denied error is logged ("Could not read logs") and ends the reader,
/// like a non-`IOException` in C#.
pub struct LogReader {
    path: PathBuf,
    instance: Option<i32>,
    sink: LogLineSink,
    idle_backoff: bool,
    running: Option<(CancellationToken, JoinHandle<()>)>,
}

impl LogReader {
    /// A reader for `path` (C# `new LogReader(logger, logPath)`); nothing is read before a `start…` call.
    pub fn new(path: impl Into<PathBuf>, sink: LogLineSink) -> Self {
        Self { path: path.into(), instance: None, sink, idle_backoff: false, running: None }
    }

    /// Tags every line with the server instance (C# `SetContext("instance", …)`).
    pub fn with_instance(mut self, instance: i32) -> Self {
        self.instance = Some(instance);
        self
    }

    /// A file that stays as it is is read less often (see [`idle_poll_interval`]); new lines bring it back to 500 ms.
    /// For the logs of stopped servers.
    pub fn with_idle_backoff(mut self) -> Self {
        self.idle_backoff = true;
        self
    }

    /// The followed file (C# `LogPath`).
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether the background reader runs.
    pub fn is_running(&self) -> bool {
        self.running.as_ref().is_some_and(|(_, task)| !task.is_finished())
    }

    /// Starts with the last 64 KiB of the file (C# `Start`). Does nothing when already started.
    pub fn start(&mut self) {
        self.start_with(LogStartMode::LastChunk);
    }

    /// Starts at the beginning of the file (C# `StartAtBeginning`).
    pub fn start_at_beginning(&mut self) {
        self.start_with(LogStartMode::Beginning);
    }

    /// Follows only what is written from now on (C# `StartAtEnd`).
    pub fn start_at_end(&mut self) {
        self.start_with(LogStartMode::End);
    }

    /// Starts the background reader in the given mode; does nothing when already started or outside a tokio runtime
    /// (the latter is logged).
    pub fn start_with(&mut self, mode: LogStartMode) {
        if self.running.is_some() {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(file = %self.path.display(), "The log reader needs a tokio runtime");
            return;
        };
        let cancel = CancellationToken::new();
        let task = runtime.spawn(follow(
            self.path.clone(),
            self.instance,
            Arc::clone(&self.sink),
            LogTail::new(mode),
            self.idle_backoff,
            cancel.clone(),
        ));
        self.running = Some((cancel, task));
    }

    /// Stops the reader (C# `Cancel`). A later `start…` begins again in its own mode (Trebuchet always creates a new
    /// reader instead).
    pub fn cancel(&mut self) {
        if let Some((cancel, _)) = self.running.take() {
            cancel.cancel();
        }
    }
}

impl Drop for LogReader {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl std::fmt::Debug for LogReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogReader")
            .field("path", &self.path)
            .field("instance", &self.instance)
            .field("running", &self.running.is_some())
            .finish()
    }
}

/// The background loop (C# `LogReader.BackgroundThread`).
async fn follow(
    path: PathBuf,
    instance: Option<i32>,
    sink: LogLineSink,
    mut tail: LogTail,
    idle_backoff: bool,
    cancel: CancellationToken,
) {
    let path = Arc::new(path);
    let mut idle = 0u32;
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let read_path = Arc::clone(&path);
        let joined = tokio::task::spawn_blocking(move || {
            let result = tail.read(&read_path);
            (tail, result)
        })
        .await;
        let result = match joined {
            Ok((returned, result)) => {
                tail = returned;
                result
            }
            Err(error) => {
                tracing::error!(treb_source = "ServerLog", file = %path.display(), ?instance, %error, "Could not read logs");
                return;
            }
        };
        match result {
            Ok(chunk) if !chunk.is_empty() => {
                idle = 0;
                if cancel.is_cancelled() {
                    return;
                }
                for line in split_lines(&chunk) {
                    sink(GameLogLine::from_line(line, instance, &path));
                }
            }
            Ok(_) => idle = idle.saturating_add(1),
            // Not an IOException in .NET (UnauthorizedAccessException): logged, and the reader ends.
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => {
                tracing::error!(treb_source = "ServerLog", file = %path.display(), ?instance, %error, "Could not read logs");
                return;
            }
            // Missing file, sharing violation…: tried again at the next poll.
            Err(_) => idle = idle.saturating_add(1),
        }
        let wait = if idle_backoff { idle_poll_interval(idle) } else { LOG_POLL_INTERVAL };
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(wait) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;
    use std::time::Instant;

    #[test]
    fn a_quiet_log_is_read_less_often_up_to_ten_seconds() {
        assert_eq!(idle_poll_interval(0), LOG_POLL_INTERVAL);
        assert_eq!(idle_poll_interval(4), LOG_POLL_INTERVAL, "the first reads stay at full speed");
        assert_eq!(idle_poll_interval(5), Duration::from_secs(1));
        assert_eq!(idle_poll_interval(8), Duration::from_secs(8));
        assert_eq!(idle_poll_interval(9), LOG_IDLE_POLL_MAX);
        assert_eq!(idle_poll_interval(u32::MAX), LOG_IDLE_POLL_MAX);
    }

    fn append(path: &Path, bytes: &[u8]) {
        let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
        file.write_all(bytes).unwrap();
    }

    // ModListDisplayChecks: "Unreal log lines: only real verbosities are taken as level".
    #[test]
    fn parses_unreal_lines() {
        let join =
            try_parse_line("[2026.10.18-14.56.39:205][162]LogNet: Join succeeded: Blackhearts [MVX]#24594").unwrap();
        assert_eq!(join.source, "LogNet");
        assert_eq!(join.level, LogLevel::Information);
        assert_eq!(join.content.trim(), "Join succeeded: Blackhearts [MVX]#24594", "Join line keeps its text");

        let leave = try_parse_line("[2026.10.18-14.55.17:520][106]LogNet: Player disconnected: Unknown").unwrap();
        assert_eq!(leave.content.trim(), "Player disconnected: Unknown", "Disconnect line keeps its text");

        let error =
            try_parse_line("[2026.10.18-14.53.32:000][  1]LogTemp: Error: Character 'X' is in an unsafe movement")
                .unwrap();
        assert_eq!(error.source, "LogTemp");
        assert_eq!(error.level, LogLevel::Error, "Verbosity is still taken as level");
        assert!(error.content.trim().starts_with("Character"));

        let display = try_parse_line(
            "[2026.10.18-14.56.39:204][162]Login: Display: [FunCombat_PlayerController_C] User logged in.",
        )
        .unwrap();
        assert_eq!(display.source, "Login");
        assert!(display.content.trim().starts_with("[FunCombat"), "Display verbosity is removed from the message");
    }

    #[test]
    fn verbosity_names_and_unmatched_lines() {
        let fatal = try_parse_line("[2026.01.01-00.00.00:000][  0]LogCore: Fatal: boom").unwrap();
        assert_eq!(fatal.level, LogLevel::Critical);
        let warning = try_parse_line("[2026.01.01-00.00.00:000][  0]LogCore: Warning: careful").unwrap();
        assert_eq!(warning.level, LogLevel::Warning);
        let verbose = try_parse_line("[2026.01.01-00.00.00:000][  0]LogCore: VeryVerbose: details").unwrap();
        assert_eq!((verbose.level, verbose.content.as_str()), (LogLevel::Information, " details"));
        // "Critical" is no Unreal verbosity: it stays in the message.
        let critical = try_parse_line("[2026.01.01-00.00.00:000][  0]LogCore: Critical: x").unwrap();
        assert_eq!((critical.level, critical.content.as_str()), (LogLevel::Information, " Critical: x"));
        assert!(try_parse_line("Log file open, 10/18/26 14:53:31").is_none());
        assert!(try_parse_line("[2026.01.01-00.00.00:000][  0]NoColon").is_none());

        let line = GameLogLine::from_line(
            "[2026.01.01-00.00.00:000][  0]ChatWindow: Character Conan said: hi",
            None,
            Path::new("x.log"),
        );
        assert_eq!(line.message(), "ChatWindow:  Character Conan said: hi");
        let other = GameLogLine::from_line("plain text", Some(1), Path::new("x.log"));
        assert_eq!(
            (other.message(), other.route_content(), other.instance),
            ("plain text".to_owned(), "plain text", Some(1))
        );
    }

    #[test]
    fn splits_chunks_like_parse_and_send() {
        let lines: Vec<_> = split_lines("\u{FEFF}a\r\nb\rc\n\n  d  \n").collect();
        assert_eq!(lines, ["\u{FEFF}a", "b", "c", "  d"]);
    }

    #[test]
    fn tail_reads_new_lines_once_and_waits_for_complete_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::write(&path, "existing old log\n").unwrap();
        let mut tail = LogTail::new(LogStartMode::LastChunk);
        assert_eq!(tail.read(&path).unwrap(), "existing old log\n");
        assert_eq!(tail.read(&path).unwrap(), "");

        append(&path, "Grüße 😀\n".as_bytes());
        assert_eq!(tail.read(&path).unwrap(), "Grüße 😀\n");
        assert_eq!(tail.read(&path).unwrap(), "", "UTF-8 byte offsets never duplicate Unicode lines");

        let split = "split €\n".as_bytes();
        append(&path, &split[..7]);
        assert_eq!(tail.read(&path).unwrap(), "", "Incomplete UTF-8 and lines wait for completion");
        append(&path, &split[7..]);
        assert_eq!(tail.read(&path).unwrap(), "split €\n", "UTF-8 decoder resumes across reads");

        append(&path, b"partial");
        assert_eq!(tail.read(&path).unwrap(), "");
        append(&path, b" line\r\nnext");
        assert_eq!(tail.read(&path).unwrap(), "partial line\r\n");

        std::fs::write(&path, "rotated\n").unwrap();
        assert_eq!(tail.read(&path).unwrap(), "rotated\n", "Truncated log resumes from start");
    }

    #[test]
    fn tail_start_modes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let mut big = String::new();
        let mut index = 0;
        while big.len() < 70_000 {
            big.push_str(&format!("line {index:05} {}\n", "x".repeat(40)));
            index += 1;
        }
        std::fs::write(&path, &big).unwrap();

        // Last 64 KiB: the cut first line is skipped, the rest is complete.
        let mut tail = LogTail::new(LogStartMode::LastChunk);
        let chunk = tail.read(&path).unwrap();
        assert!(chunk.len() <= LOG_CHUNK_SIZE as usize && big.ends_with(&chunk));
        assert!(chunk.starts_with("line ") && big.contains(&format!("\n{}", &chunk[..20])));

        // From the beginning: everything, read in chunks of at most 64 KiB.
        let mut tail = LogTail::new(LogStartMode::Beginning);
        let mut all = String::new();
        loop {
            let chunk = tail.read(&path).unwrap();
            if chunk.is_empty() {
                break;
            }
            all.push_str(&chunk);
        }
        assert_eq!(all, big);

        // From the end: only new lines.
        let mut tail = LogTail::new(LogStartMode::End);
        assert_eq!(tail.read(&path).unwrap(), "");
        append(&path, b"new line\n");
        assert_eq!(tail.read(&path).unwrap(), "new line\n");
    }

    #[test]
    fn tail_strips_bom_and_reports_missing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        let mut tail = LogTail::new(LogStartMode::LastChunk);
        assert_eq!(tail.read(&path).unwrap_err().kind(), io::ErrorKind::NotFound);
        std::fs::write(&path, "\u{FEFF}first\nsecond\n").unwrap();
        assert_eq!(tail.read(&path).unwrap(), "first\nsecond\n");
    }

    #[test]
    fn decoder_replaces_invalid_bytes() {
        let mut decoder = Utf8Decoder::default();
        assert_eq!(decoder.decode(b"a\xFFb"), "a\u{FFFD}b");
        assert_eq!(decoder.decode(&[0xF0, 0x9F]), "");
        assert_eq!(decoder.decode(&[0x98, 0x80, b'!']), "😀!");
    }

    async fn until(lines: &Mutex<Vec<GameLogLine>>, condition: impl Fn(&[GameLogLine]) -> bool) {
        let start = Instant::now();
        while !condition(&lines.lock().unwrap()) {
            assert!(start.elapsed() < Duration::from_secs(5), "Timed out waiting for server log output");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    fn capture() -> (Arc<Mutex<Vec<GameLogLine>>>, LogLineSink) {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let target = Arc::clone(&lines);
        (lines, Arc::new(move |line| target.lock().unwrap().push(line)))
    }

    fn messages(lines: &Mutex<Vec<GameLogLine>>) -> Vec<String> {
        lines.lock().unwrap().iter().map(GameLogLine::message).collect()
    }

    // ModListDisplayChecks --console-checks, RunIo: the log reader part.
    #[tokio::test]
    async fn reader_follows_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("server.log");
        std::fs::write(&path, "existing old log\n").unwrap();
        let (lines, sink) = capture();
        let mut reader = LogReader::new(&path, sink).with_instance(3);
        reader.start();
        until(&lines, |l| l.iter().any(|x| x.raw == "existing old log")).await;
        {
            let first = &lines.lock().unwrap()[0];
            assert_eq!((first.instance, first.file.as_path(), first.parsed), (Some(3), path.as_path(), false));
        }

        append(&path, "Grüße 😀\n".as_bytes());
        until(&lines, |l| l.iter().any(|x| x.raw == "Grüße 😀")).await;
        tokio::time::sleep(Duration::from_millis(650)).await;
        assert_eq!(messages(&lines), ["existing old log", "Grüße 😀"]);

        let split = "split €\n".as_bytes();
        append(&path, &split[..7]);
        tokio::time::sleep(Duration::from_millis(650)).await;
        assert_eq!(lines.lock().unwrap().len(), 2, "Incomplete UTF-8 and log lines wait for completion");
        append(&path, &split[7..]);
        until(&lines, |l| l.iter().any(|x| x.raw == "split €")).await;

        std::fs::write(&path, "rotated\n").unwrap();
        until(&lines, |l| l.iter().any(|x| x.raw == "rotated")).await;

        append(&path, b"[2026.10.18-14.56.39:205][162]LogNet: Join succeeded: Conan\n");
        until(&lines, |l| l.iter().any(|x| x.parsed && x.source == "LogNet")).await;
        let last = lines.lock().unwrap().last().cloned().unwrap();
        assert_eq!(last.message(), "LogNet:  Join succeeded: Conan");

        reader.cancel();
        assert!(!reader.is_running());
    }

    #[tokio::test]
    async fn reader_waits_for_a_missing_file_and_stops_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("later.log");
        let (lines, sink) = capture();
        let mut reader = LogReader::new(&path, sink);
        reader.start_at_end();
        tokio::time::sleep(Duration::from_millis(100)).await;
        std::fs::write(&path, "old\n").unwrap();
        tokio::time::sleep(Duration::from_millis(700)).await;
        append(&path, b"new\n");
        until(&lines, |l| !l.is_empty()).await;
        assert_eq!(messages(&lines), ["new"]);
        drop(reader);
        tokio::time::sleep(Duration::from_millis(100)).await;
        append(&path, b"after drop\n");
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert_eq!(messages(&lines), ["new"], "A dropped reader stops reading");
    }

    #[test]
    fn start_outside_a_runtime_does_nothing() {
        let (_, sink) = capture();
        let mut reader = LogReader::new("missing.log", sink);
        reader.start();
        assert!(!reader.is_running());
    }
}
