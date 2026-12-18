//! Why the game ended: its own log (`ConanSandbox\Saved\Logs\ConanSandbox.log`) names the fatal error when it
//! crashed. Trebuchet only saw the process go away; the game showed nothing either when it crashed while loading.
//!
//! A crash of Unreal Engine ends its log with a block like this one, which is what [`parse_crash`] reads:
//!
//! ```text
//! [2026.12.11-15.17.17:386][  0]LogWindows: Error: === Critical error: ===
//! [2026.12.11-15.17.17:386][  0]LogWindows: Error:
//! [2026.12.11-15.17.17:386][  0]LogWindows: Error: Fatal error: [File:C:\...\AsyncLoading2.cpp] [Line: 9843]
//! [2026.12.11-15.17.17:386][  0]LogWindows: Error: ObjectSerializationError: /Game/... Serial size mismatch: ...
//! [2026.12.11-15.17.17:386][  0]LogWindows: Error: [Callstack] 0x00007ff68f6f3dab ConanSandbox-Win64-Shipping.exe!...
//! ```

use chrono::{DateTime, Utc};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// How much of the end of the log is read: the crash block is at its end, the log can be large.
const TAIL_BYTES: u64 = 512 * 1024;
/// At most this many lines of the reason are kept, each at most [`MAX_LINE_CHARS`] long.
const MAX_REASON_LINES: usize = 4;
const MAX_LINE_CHARS: usize = 400;
/// The log may have been written a moment before the start was recorded.
const START_SLACK: Duration = Duration::from_secs(10);

/// What most likely caused the crash, for the advice shown with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashKind {
    /// The game read data that does not fit its version: a mod built for another version of the game, or damaged
    /// game files (`Serial size mismatch`, `Suspected corrupt or missing files`).
    DataMismatch,
    /// Anything else.
    Other,
}

/// A crash of the game, read from its log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameCrash {
    /// The lines that say what went wrong, without time stamps and log categories.
    pub reason: Vec<String>,
    pub kind: CrashKind,
    /// The log they come from.
    pub log: PathBuf,
}

/// The crash of the game that started at `started`, when its log at `log` ends with one. `None` when the game ended
/// normally, was ended by the user, or the log is older than this start (another run wrote it).
pub fn read_game_crash(log: &Path, started: DateTime<Utc>) -> Option<GameCrash> {
    let modified = std::fs::metadata(log).and_then(|m| m.modified()).ok()?;
    if modified + START_SLACK < SystemTime::from(started) {
        return None;
    }
    let text = read_tail(log).ok()?;
    let (reason, kind) = parse_crash(&text)?;
    Some(GameCrash { reason, kind, log: log.to_path_buf() })
}

/// A server refused the game for its mods (new in Rust): the list of the server from the log of the game, the list
/// the game was started with, and how they differ.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientModMismatch {
    pub report: trebuchet_data::mismatch::ModMismatchReport,
    /// The mod list the game was started with.
    pub list: trebuchet_data::files::ProfileRef,
    pub difference: trebuchet_data::mismatch::ModListDifference,
    /// The entries of the list at the start: the list of the server only replaces them while they are unchanged.
    pub entries: Vec<String>,
}

/// The last refusal for mods of the game that started at `started`, compared with the `entries` of `list` it was
/// started with. `None` when the log has none since this start.
pub fn read_mod_mismatch(
    log: &Path,
    started: DateTime<Utc>,
    list: trebuchet_data::files::ProfileRef,
    entries: &[String],
) -> Option<ClientModMismatch> {
    let modified = std::fs::metadata(log).and_then(|m| m.modified()).ok()?;
    if modified + START_SLACK < SystemTime::from(started) {
        return None;
    }
    // The game starts a new log with every start (the old one is kept as a backup), so a log written since this start
    // holds only this run. Its time stamps are not compared: they need not be UTC.
    let report = trebuchet_data::mismatch::find_last_in(log).ok()??;
    let difference = trebuchet_data::mismatch::compare_with_server(&report, entries);
    Some(ClientModMismatch { report, list, difference, entries: entries.to_vec() })
}

/// The end of the file, as text.
fn read_tail(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(TAIL_BYTES)))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The reason of the last crash in the text of a game log, when there is one.
pub fn parse_crash(text: &str) -> Option<(Vec<String>, CrashKind)> {
    let lines: Vec<&str> = text.lines().collect();
    let reason = critical_error_block(&lines).or_else(|| fatal_line(&lines))?;
    let mismatch = ["Serial size mismatch", "Suspected corrupt or missing files", "ObjectSerializationError"];
    let kind = if mismatch.iter().any(|m| text.contains(m)) { CrashKind::DataMismatch } else { CrashKind::Other };
    Some((reason, kind))
}

/// The lines after the last `=== Critical error: ===` up to the call stack.
fn critical_error_block(lines: &[&str]) -> Option<Vec<String>> {
    let start = lines.iter().rposition(|line| line.contains("=== Critical error: ==="))?;
    let mut reason = Vec::new();
    for line in &lines[start + 1..] {
        let message = message_of(line);
        if message.starts_with("[Callstack]") || !is_error_line(line) {
            break;
        }
        push_reason(&mut reason, &message);
        if reason.len() == MAX_REASON_LINES {
            break;
        }
    }
    (!reason.is_empty()).then_some(reason)
}

/// Without the block: the last line that names a fatal error, and the line after it.
fn fatal_line(lines: &[&str]) -> Option<Vec<String>> {
    let markers = ["appError called:", "Fatal error:", "Assertion failed:", "Unhandled Exception:"];
    let index = lines.iter().rposition(|line| markers.iter().any(|m| line.contains(m)))?;
    let mut reason = Vec::new();
    for line in lines.iter().skip(index).take(2) {
        push_reason(&mut reason, &message_of(line));
    }
    (!reason.is_empty()).then_some(reason)
}

/// A line of the error block (`LogWindows: Error:`), or a continuation line of its message without a category.
fn is_error_line(line: &str) -> bool {
    let rest = strip_stamp(line);
    rest.contains(": Error:") || !rest.starts_with("Log")
}

/// Keeps a line of the reason: without the source file of the engine, and not when nothing else is left.
fn push_reason(reason: &mut Vec<String>, message: &str) {
    let cleaned = remove_source_location(message);
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "Fatal error:" || cleaned == "Error:" {
        return;
    }
    let short: String = cleaned.chars().take(MAX_LINE_CHARS).collect();
    if reason.last() != Some(&short) {
        reason.push(short);
    }
}

/// The text of a log line: without `[time][frame]` and without `Category: Error:`.
fn message_of(line: &str) -> String {
    let rest = strip_stamp(line);
    let rest = match rest.find(": Error:") {
        Some(at) if rest[..at].starts_with("Log") => &rest[at + ": Error:".len()..],
        _ => rest,
    };
    rest.trim().to_string()
}

/// Removes the `[2026.12.11-15.17.17:386][  0]` in front of a line.
fn strip_stamp(line: &str) -> &str {
    let mut rest = line.trim_start();
    for _ in 0..2 {
        if rest.starts_with('[')
            && let Some(end) = rest.find(']')
        {
            rest = &rest[end + 1..];
        }
    }
    rest
}

/// `[File:C:\...\AsyncLoading2.cpp] [Line: 9843]` says where in the engine, nothing a player can use.
fn remove_source_location(message: &str) -> String {
    let mut out = message.to_string();
    for marker in ["[File:", "[Line:"] {
        while let Some(start) = out.find(marker) {
            let Some(len) = out[start..].find(']') else { break };
            out.replace_range(start..=start + len, "");
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CRASH: &str = r"[2026.12.11-15.17.01:909][  0]LogMaterial: Error: MaterialInstance [MI_FTDD_FeatherDuster] clearing bHasStaticPermutationResource
[2026.12.11-15.17.16:533][  0]LogGenericPlatformMisc: Error: Suspected corrupt or missing files. Context: [Serialized data mismatch. See following fatal log for details.]
[2026.12.11-15.17.16:534][  0]LogWindows: Error: appError called: Fatal error: [File:C:\HordeAgent\Sandbox\cee.full\Sync\Engine\Source\Runtime\CoreUObject\Private\Serialization\AsyncLoading2.cpp] [Line: 9843]
ObjectSerializationError: /Game/Characters/BaseBPCombat (0xCDEAB3F9043ED400) - BP_CollisionComponent_C: Serial size mismatch: Expected read size 22, Actual read size 32



[2026.12.11-15.17.16:534][  0]LogWindows: Windows GetLastError: Der Vorgang wurde erfolgreich beendet. (0)
[2026.12.11-15.17.17:386][  0]LogThreadingWindows: Error: Runnable thread FAsyncLoadingThread crashed.
[2026.12.11-15.17.17:386][  0]LogWindows: Error: === Critical error: ===
[2026.12.11-15.17.17:386][  0]LogWindows: Error:
[2026.12.11-15.17.17:386][  0]LogWindows: Error: Fatal error: [File:C:\HordeAgent\Sandbox\cee.full\Sync\Engine\Source\Runtime\CoreUObject\Private\Serialization\AsyncLoading2.cpp] [Line: 9843]
[2026.12.11-15.17.17:386][  0]LogWindows: Error: ObjectSerializationError: /Game/Characters/BaseBPCombat (0xCDEAB3F9043ED400) - BP_CollisionComponent_C: Serial size mismatch: Expected read size 22, Actual read size 32
[2026.12.11-15.17.17:386][  0]LogWindows: Error:
[2026.12.11-15.17.17:386][  0]LogWindows: Error:
[2026.12.11-15.17.17:386][  0]LogWindows: Error: [Callstack] 0x00007ff68f6f3dab ConanSandbox-Win64-Shipping.exe!UnknownFunction []
[2026.12.11-15.17.17:386][  0]LogWindows: Error: Crash in runnable thread FAsyncLoadingThread
[2026.12.11-15.17.17:407][  0]LogExit: Executing StaticShutdownAfterError
";

    #[test]
    fn the_critical_error_block_gives_the_reason_without_engine_paths() {
        let (reason, kind) = parse_crash(CRASH).unwrap();
        assert_eq!(
            reason,
            [
                "ObjectSerializationError: /Game/Characters/BaseBPCombat (0xCDEAB3F9043ED400) - BP_CollisionComponent_C: \
              Serial size mismatch: Expected read size 22, Actual read size 32"
            ]
        );
        assert_eq!(kind, CrashKind::DataMismatch);
    }

    #[test]
    fn without_the_block_the_fatal_line_is_used() {
        let text = "[2026.12.11-15.00.00:000][  0]LogInit: Display: Starting\n\
                    [2026.12.11-15.00.01:000][  0]LogWindows: Error: Assertion failed: IsValid(Thing) [File:X.cpp] [Line: 12]\n\
                    [2026.12.11-15.00.01:000][  0]LogWindows: Error: Something broke\n";
        let (reason, kind) = parse_crash(text).unwrap();
        assert_eq!(reason, ["Assertion failed: IsValid(Thing)", "Something broke"]);
        assert_eq!(kind, CrashKind::Other);
    }

    #[test]
    fn a_normal_end_is_no_crash() {
        let text = "[2026.12.11-15.00.00:000][  0]LogMaterial: Error: MaterialInstance [MI_X] clearing\n\
                    [2026.12.11-15.30.00:000][  0]LogExit: Exiting.\nLog file closed, 12/11/26 16:30:00\n";
        assert_eq!(parse_crash(text), None);
    }

    #[test]
    fn a_log_older_than_the_start_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("ConanSandbox.log");
        std::fs::write(&log, CRASH).unwrap();
        let now = Utc::now();
        let crash = read_game_crash(&log, now).unwrap();
        assert_eq!(crash.kind, CrashKind::DataMismatch);
        assert_eq!(crash.log, log);
        assert_eq!(read_game_crash(&log, now + chrono::Duration::minutes(5)), None);
        assert_eq!(read_game_crash(&dir.path().join("missing.log"), now), None);
    }

    #[test]
    fn only_the_end_of_a_large_log_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("ConanSandbox.log");
        let filler = "[2026.12.11-15.00.00:000][  0]LogStreaming: Display: loading something\n".repeat(20_000);
        std::fs::write(&log, format!("{filler}{CRASH}")).unwrap();
        assert!(std::fs::metadata(&log).unwrap().len() > TAIL_BYTES);
        assert!(read_game_crash(&log, Utc::now()).is_some());
    }
}
