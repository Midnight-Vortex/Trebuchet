//! The server mod list in the client log after a mod mismatch (port of `TrebuchetLib/ModMismatchLog.cs`).
//!
//! A server refuses a client with other mods and sends the list of all its mods (`Name (workshop id)`, in its load
//! order); the client writes it to `ConanSandbox.log`. Trebuchet turns it into a new mod list.

use crate::dotnet::number::parse_u64_digits;
use chrono::{DateTime, NaiveDateTime, Utc};
use regex::Regex;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use trebuchet_core::constants::{FOLDER_GAME_SAVE, FOLDER_GAME_SAVE_LOG};

/// Port of `ModMismatchEntry`: a mod the server named. `workshop_id` is 0 when the server gave none.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModMismatchEntry {
    /// The name of the mod (brackets, commas and colons included).
    pub name: String,
    /// The workshop ID, or 0.
    pub workshop_id: u64,
}

impl ModMismatchEntry {
    /// `new ModMismatchEntry(name, id)`.
    pub fn new(name: impl Into<String>, workshop_id: u64) -> Self {
        ModMismatchEntry { name: name.into(), workshop_id }
    }
}

/// Port of `ModMismatchReport`: the mod list of the last mod mismatch found in a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModMismatchReport {
    /// The log file (only reported back).
    pub log_file: String,
    /// UTC time stamp of the log line, when it has one.
    pub time_utc: Option<DateTime<Utc>>,
    /// The server the client tried to join (`1.2.3.4:7777`), empty when unknown.
    pub server: String,
    /// The mods in the order of the server.
    pub mods: Vec<ModMismatchEntry>,
}

impl ModMismatchReport {
    /// Port of `GetModlist`: workshop IDs in server order, repeats removed, entries without ID left out.
    pub fn modlist(&self) -> Vec<String> {
        let mut list: Vec<String> = Vec::new();
        for entry in self.mods.iter().filter(|m| m.workshop_id != 0) {
            let id = entry.workshop_id.to_string();
            if !list.contains(&id) {
                list.push(id);
            }
        }
        list
    }

    /// Port of `GetEntriesWithoutId`: the names the server sent without a workshop ID (listed for the user).
    pub fn entries_without_id(&self) -> Vec<String> {
        self.mods.iter().filter(|m| m.workshop_id == 0).map(|m| m.name.clone()).collect()
    }

    /// The time of the refusal as the dialog shows it: local `yyyy-MM-dd HH:mm`, `?` without time.
    pub fn local_time_text(&self) -> String {
        match self.time_utc {
            Some(time) => time.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string(),
            None => "?".to_string(),
        }
    }

    /// The suggested name of the new mod list (`ModMismatchListName` of `ModListPanel.OnCreateFromMismatch`):
    /// "Server <address>" ("Serveur" in French), or the local time when the server is unknown. The profile menu makes
    /// it a valid, free name (`files::names::free_profile_name`).
    pub fn suggested_name(&self, language: crate::localized::UiLanguage) -> String {
        let prefix = if language == crate::localized::UiLanguage::French { "Serveur" } else { "Server" };
        let part = if self.server.trim().is_empty() { self.local_time_text() } else { self.server.clone() };
        format!("{prefix} {part}")
    }
}

const CLOSE_MARKER: &str = "from NMT_Failure ModMismatch:";
/// The same list on an Error line, so it is still there when LogNet is filtered down to errors.
const BROADCAST_MARKER: &str = "FailureDetails = ModMismatch, ErrorString = ";
const BROADCAST_END: &str = ", Driver = ";
const FAILURE_MARKER: &str = "Details: ModMismatch Error: '";
const CLOSE_REASON_MARKER: &str = "NMT_CloseReason: (Server Disconnect Reasons) ";
const BROWSE_MARKER: &str = "LogNet: Browse: ";
/// Number of client logs [`find_newest`] reads by default (the game keeps about ten).
pub const DEFAULT_MAX_FILES: usize = 10;

/// Name, then the ID in brackets, then a comma or the end; matched at the current position (`\G` in C#). The lazy
/// name keeps brackets that belong to it ("Grit (Weapons) (123)").
static ENTRY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?P<name>.*?)\s*\((?P<id>\d{1,20})\)\s*(?:,|$)").expect("valid regex"));
/// Unreal log time stamp "[2026.11.06-16.08.52:113]", written in UTC.
static TIME_STAMP: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\[(?P<t>\d{4}\.\d{2}\.\d{2}-\d{2}\.\d{2}\.\d{2}):\d{3}\]").expect("valid regex"));

/// Port of `GetListText`: the mod list text of a mismatch line, or `None` when the line is not one.
pub fn list_text(line: &str) -> Option<&str> {
    if let Some(index) = line.find(CLOSE_MARKER) {
        return Some(&line[index + CLOSE_MARKER.len()..]);
    }
    if let Some(index) = line.find(BROADCAST_MARKER) {
        let list = &line[index + BROADCAST_MARKER.len()..];
        return Some(match list.rfind(BROADCAST_END) {
            Some(end) => &list[..end],
            None => list,
        });
    }
    let index = line.find(FAILURE_MARKER)?;
    let text = line[index + FAILURE_MARKER.len()..].trim_end();
    Some(text.strip_suffix('\'').unwrap_or(text))
}

/// Port of `ParseList`: splits "Name (id), Name (id), ...". The dot at the end goes; text that has no ID is kept as
/// one entry with ID 0.
pub fn parse_list(text: &str) -> Vec<ModMismatchEntry> {
    let mut list = text.trim();
    if let Some(stripped) = list.strip_suffix('.') {
        list = stripped.trim_end();
    }
    let mut entries = Vec::new();
    let mut position = 0;
    while let Some(captures) = ENTRY.captures(&list[position..]) {
        let whole = captures.get(0).map_or(0, |m| m.end());
        if whole == 0 {
            break;
        }
        let name = captures.name("name").map_or("", |m| m.as_str()).trim();
        let id = captures.name("id").and_then(|m| parse_u64_digits(m.as_str())).unwrap_or(0);
        entries.push(ModMismatchEntry::new(name, id));
        position += whole;
    }
    let rest = list[position..].trim().trim_matches(',').trim();
    if !rest.is_empty() {
        entries.push(ModMismatchEntry::new(rest, 0));
    }
    entries
}

/// Port of `GetServer`: the server the client tried to join, from "NMT_CloseReason: ... 1.2.3.4:7777" or
/// "LogNet: Browse: 1.2.3.4/Game/..." (a local map, "Browse: /Game/...", gives an empty server).
fn server_of(line: &str) -> Option<String> {
    if let Some(index) = line.find(CLOSE_REASON_MARKER) {
        return Some(line[index + CLOSE_REASON_MARKER.len()..].trim().to_string());
    }
    let index = line.find(BROWSE_MARKER)?;
    let target = line[index + BROWSE_MARKER.len()..].trim();
    Some(match target.find('/') {
        Some(0) => String::new(),
        Some(slash) => target[..slash].to_string(),
        None => target.to_string(),
    })
}

/// Port of `GetTimeUtc`: the UTC time of the `[yyyy.MM.dd-HH.mm.ss:fff]` prefix.
fn time_utc(line: &str) -> Option<DateTime<Utc>> {
    let captures = TIME_STAMP.captures(line)?;
    NaiveDateTime::parse_from_str(captures.name("t")?.as_str(), "%Y.%m.%d-%H.%M.%S").ok().map(|t| t.and_utc())
}

/// Port of `FindLast`: the last mod mismatch in the lines, or `None`. One refusal writes the list on up to three
/// lines; of those the longest list is kept. A new join attempt (a "Browse" or close reason line) starts a new
/// refusal. `log_file` is only reported back.
pub fn find_last<I, S>(lines: I, log_file: &str) -> Option<ModMismatchReport>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut last: Option<ModMismatchReport> = None;
    let mut server = String::new();
    let mut new_attempt = true;
    for line in lines {
        let line = line.as_ref();
        if let Some(found) = server_of(line) {
            server = found;
            new_attempt = true;
            continue;
        }
        let Some(text) = list_text(line) else { continue };
        let mods = parse_list(text);
        if mods.is_empty() {
            continue;
        }
        if new_attempt || last.as_ref().is_none_or(|report| mods.len() > report.mods.len()) {
            last = Some(ModMismatchReport {
                log_file: log_file.to_string(),
                time_utc: time_utc(line),
                server: server.clone(),
                mods,
            });
        }
        new_attempt = false;
    }
    last
}

/// Port of `GetClientLogFolder` without the junction resolution: `<client>\ConanSandbox\Saved\Logs`. Reading through
/// the `Saved` junction works with the standard file functions; resolving it is left to `trebuchet-os`.
pub fn client_log_folder(client_path: &Path) -> PathBuf {
    client_path.join(FOLDER_GAME_SAVE).join(FOLDER_GAME_SAVE_LOG)
}

/// Errors of [`find_newest`].
#[derive(Debug, thiserror::Error)]
pub enum MismatchScanError {
    /// A log could not be listed or read.
    #[error("{0}")]
    Io(#[from] io::Error),
    /// The caller cancelled the scan.
    #[error("the scan of the client logs was cancelled")]
    Cancelled,
}

/// `ConanSandbox*.log`, compared without case as on Windows.
fn is_client_log(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.starts_with("conansandbox") && lower.ends_with(".log")
}

/// Lines of a log as `StreamReader.ReadLine` gives them: the encoding follows the byte order mark (UTF-8 without
/// one, invalid bytes become U+FFFD), lines end at `\n`, `\r\n` or `\r`.
fn for_each_line(
    path: &Path,
    mut on_line: impl FnMut(&str) -> Result<(), MismatchScanError>,
) -> Result<(), MismatchScanError> {
    let file = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, file);
    let start = reader.fill_buf()?;
    if start.starts_with(&[0xFF, 0xFE]) || start.starts_with(&[0xFE, 0xFF]) {
        // UTF-16 (rare for game logs): read the whole file.
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes)?;
        let text = crate::json::storage::decode_text(&bytes);
        for line in text.split('\n') {
            for part in line.strip_suffix('\r').unwrap_or(line).split('\r') {
                on_line(part)?;
            }
        }
        return Ok(());
    }
    if start.starts_with(&[0xEF, 0xBB, 0xBF]) {
        reader.consume(3);
    }
    let mut buffer = Vec::new();
    loop {
        buffer.clear();
        if reader.read_until(b'\n', &mut buffer)? == 0 {
            return Ok(());
        }
        if buffer.last() == Some(&b'\n') {
            buffer.pop();
        }
        if buffer.last() == Some(&b'\r') {
            buffer.pop();
        }
        let line = String::from_utf8_lossy(&buffer);
        for part in line.split('\r') {
            on_line(part)?;
        }
    }
}

/// Port of `FindNewest`: the newest mod mismatch in the client logs of `log_directory`: the `ConanSandbox*.log` files,
/// newest (last written) first, at most `max_files` of them; the first file with a refusal wins. `None` for a missing
/// folder. The running game keeps its log open for writing; it shares it for reading, which is all that is needed here.
/// `cancelled` is asked before each file and line. A client log reaches 100 MB and more: call this off the UI thread.
pub fn find_newest(
    log_directory: &Path,
    max_files: usize,
    cancelled: &dyn Fn() -> bool,
) -> Result<Option<ModMismatchReport>, MismatchScanError> {
    if !log_directory.is_dir() {
        return Ok(None);
    }
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(log_directory)?
        .filter_map(Result::ok)
        .filter(|entry| is_client_log(&entry.file_name().to_string_lossy()))
        .filter_map(|entry| {
            let metadata = entry.metadata().ok()?;
            metadata.is_file().then(|| (metadata.modified().unwrap_or(std::time::UNIX_EPOCH), entry.path()))
        })
        .collect();
    files.sort_by_key(|file| std::cmp::Reverse(file.0));
    for (_, file) in files.into_iter().take(max_files) {
        if cancelled() {
            return Err(MismatchScanError::Cancelled);
        }
        let mut lines = Vec::new();
        // Only the lines that matter are kept: a log has hundreds of thousands of them.
        for_each_line(&file, |line| {
            if cancelled() {
                return Err(MismatchScanError::Cancelled);
            }
            if server_of(line).is_some() || list_text(line).is_some() {
                lines.push(line.to_string());
            }
            Ok(())
        })?;
        if let Some(report) = find_last(&lines, &file.to_string_lossy()) {
            return Ok(Some(report));
        }
    }
    Ok(None)
}

/// The last mod mismatch in one client log (the log of the game that just ended), new in Rust. `None` for a missing
/// file. Call it off the UI thread: a client log can be large.
pub fn find_last_in(file: &Path) -> Result<Option<ModMismatchReport>, MismatchScanError> {
    if !file.is_file() {
        return Ok(None);
    }
    let mut lines = Vec::new();
    for_each_line(file, |line| {
        if server_of(line).is_some() || list_text(line).is_some() {
            lines.push(line.to_string());
        }
        Ok(())
    })?;
    Ok(find_last(&lines, &file.to_string_lossy()))
}

/// How the mod list the game loaded differs from the list of the server that refused it, new in Rust: the game only
/// says "mod mismatch", which a wrong order and a missing mod both cause. Positions count from 1.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModListDifference {
    /// Mods of the server the list does not have: `(position at the server, mod)`.
    pub missing: Vec<(usize, ModMismatchEntry)>,
    /// Entries of the list the server does not have: `(position in the list, entry)`.
    pub extra: Vec<(usize, String)>,
    /// Mods of both that stand elsewhere: `(mod, position in the list, position at the server)`, in server order. The
    /// fewest that explain the order: moving these to the place of the server gives its order.
    pub moved: Vec<(ModMismatchEntry, usize, usize)>,
}

impl ModListDifference {
    /// No difference was found (the server refused for another reason, for example another version of a mod).
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty() && self.moved.is_empty()
    }
}

/// Compares the entries of a mod list (workshop IDs or paths) with the mods of the server in `report`.
pub fn compare_with_server(report: &ModMismatchReport, entries: &[String]) -> ModListDifference {
    let mut server: Vec<(usize, &ModMismatchEntry)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut difference = ModListDifference::default();
    for (index, entry) in report.mods.iter().enumerate() {
        if entry.workshop_id == 0 {
            // A local mod of the server: it has no ID to look for in the list.
            difference.missing.push((index + 1, entry.clone()));
        } else if seen.insert(entry.workshop_id) {
            server.push((index + 1, entry));
        }
    }
    let server_ids: std::collections::HashSet<u64> = server.iter().map(|(_, e)| e.workshop_id).collect();
    let mut list: Vec<(usize, u64)> = Vec::new();
    let mut listed = std::collections::HashSet::new();
    for (index, entry) in entries.iter().enumerate() {
        match crate::modlist::try_parse_mod_id(entry) {
            // A second entry of the same mod counts as one the server does not have.
            Some(id) if server_ids.contains(&id) && listed.insert(id) => list.push((index + 1, id)),
            _ => difference.extra.push((index + 1, entry.clone())),
        }
    }
    difference
        .missing
        .extend(server.iter().filter(|(_, e)| !listed.contains(&e.workshop_id)).map(|(p, e)| (*p, (*e).clone())));
    difference.missing.sort_by_key(|(position, _)| *position);
    // The mods of both, once in the order of the list and once in that of the server: those outside their longest
    // common order are the ones that moved.
    let common: Vec<(usize, &ModMismatchEntry)> =
        server.iter().filter(|(_, e)| listed.contains(&e.workshop_id)).copied().collect();
    let kept = longest_common_order(&list, &common);
    let in_list: std::collections::HashMap<u64, usize> = list.iter().map(|(p, id)| (*id, *p)).collect();
    difference.moved = common
        .iter()
        .filter(|(_, e)| !kept.contains(&e.workshop_id))
        .map(|(position, e)| ((*e).clone(), in_list[&e.workshop_id], *position))
        .collect();
    difference
}

/// The IDs of the longest subsequence the list and the server share (both hold the same IDs). Of equally long ones
/// the one with the most mods at the same place is taken, so a mod is not named as moved from a place to itself.
fn longest_common_order(
    list: &[(usize, u64)],
    server: &[(usize, &ModMismatchEntry)],
) -> std::collections::HashSet<u64> {
    let (n, m) = (list.len(), server.len());
    let mut table = vec![vec![(0u32, 0u32); m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if list[i].1 == server[j].1.workshop_id {
                let (length, same) = table[i + 1][j + 1];
                (length + 1, same + u32::from(list[i].0 == server[j].0))
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let (mut i, mut j, mut kept) = (0, 0, std::collections::HashSet::new());
    while i < n && j < m {
        let matched = list[i].1 == server[j].1.workshop_id;
        if matched {
            let (length, same) = table[i + 1][j + 1];
            if table[i][j] == (length + 1, same + u32::from(list[i].0 == server[j].0)) {
                kept.insert(list[i].1);
                i += 1;
                j += 1;
                continue;
            }
        }
        if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    // From a real Enhanced client log (2026-11-06), shortened to five of the 64 mods (ModMismatchLogChecks).
    const CLOSE_LINE: &str = concat!(
        "[2026.11.06-16.08.52:113][996]LogNet: NetConnection::Close() [PendingNetDriver] [NoPC] [No Owner] from NMT_Failure ModMismatch: ",
        "ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752), Cookies Bits & Bobs Enhanced | 1.0.7 (3738419983), ",
        "Ostavar: Salon (3734199233), Tot ! Enhanced Module Death 1.0.19 (3769293165)."
    );
    const BROADCAST_LINE: &str = concat!(
        "[2026.11.06-16.08.52:114][996]LogNet: Error: UEngine::BroadcastNetworkFailure: FailureType = PendingConnectionFailure, ",
        "FailureDetails = ModMismatch, ErrorString = ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752)., ",
        "Driver = Name:PendingNetDriver Def:GameNetDriver IpNetDriver_2147480524"
    );
    const FAILURE_LINE: &str = concat!(
        "[2026.11.06-16.08.52:114][996]LogNet: NetworkFailure: PendingConnectionFailure, Details: ModMismatch Error: ",
        "'ModControlPanel (Enhanced) (3722388367), Grit & Grease (Weapon Infusions) (3801774752).'"
    );

    fn session() -> Vec<&'static str> {
        vec![
            "[2026.11.06-16.06.47:768][  0]LogNet: Browse: /Game/Maps/Startup?Name=Player",
            "[2026.11.06-16.08.51:459][981]LogGlobalStatus: UEngine::Browse Started Browse: \"54.38.92.192/Game/Maps/Startup?Name=Player?Password=\"",
            "[2026.11.06-16.08.51:459][981]LogNet: Browse: 54.38.92.192/Game/Maps/Startup?Name=Player?Password=",
            "[2026.11.06-16.08.52:113][996]LogNet: NMT_CloseReason: (Server Disconnect Reasons) 54.38.92.192:7777",
            CLOSE_LINE,
            BROADCAST_LINE,
            FAILURE_LINE,
            "[2026.11.06-16.08.53:001][997]LogNet: Browse: /Game/Maps/MainMenu/MainMenuLevel",
        ]
    }

    #[test]
    fn parses_the_three_line_shapes() {
        let five = parse_list(list_text(CLOSE_LINE).unwrap());
        let ids: Vec<u64> = five.iter().map(|e| e.workshop_id).collect();
        assert_eq!(ids, [3722388367, 3801774752, 3738419983, 3734199233, 3769293165], "every id in server order");
        assert_eq!(five[0].name, "ModControlPanel (Enhanced)");
        assert_eq!(five[1].name, "Grit & Grease (Weapon Infusions)");
        assert_eq!(five[2].name, "Cookies Bits & Bobs Enhanced | 1.0.7");
        assert_eq!(five[3].name, "Ostavar: Salon");
        assert_eq!(five[4].name, "Tot ! Enhanced Module Death 1.0.19", "the dot at the end goes");

        let broadcast = parse_list(list_text(BROADCAST_LINE).unwrap());
        assert_eq!(broadcast.len(), 2);
        assert_eq!(broadcast[1], ModMismatchEntry::new("Grit & Grease (Weapon Infusions)", 3801774752));
        assert_eq!(parse_list(list_text(FAILURE_LINE).unwrap()), broadcast, "the quoted list gives the same mods");

        assert!(list_text("[2026.11.06-16.06.46:383][  0]LogMaterial: Error: MaterialInstance [MI_Potato] clearing bHasStaticPermutationResource to avoid shadermap/blendmode mismatch with default material.").is_none());
        assert!(list_text("[2026.11.06-16.08.52:114][996]LogNet: Warning: Network Failure: PendingNetDriver[PendingConnectionFailure]: Server full").is_none());
    }

    #[test]
    fn list_rules() {
        let comma = parse_list("Swords, Shields and More (123456789), Lamps (987654321).");
        assert_eq!(
            comma,
            [ModMismatchEntry::new("Swords, Shields and More", 123456789), ModMismatchEntry::new("Lamps", 987654321)]
        );
        let no_id = parse_list("Lamps (987654321), My local mod");
        assert_eq!(no_id, [ModMismatchEntry::new("Lamps", 987654321), ModMismatchEntry::new("My local mod", 0)]);
        let mut mods =
            vec![ModMismatchEntry::new("A", 2), ModMismatchEntry::new("B", 1), ModMismatchEntry::new("A again", 2)];
        mods.extend(no_id);
        let report =
            ModMismatchReport { log_file: "ConanSandbox.log".into(), time_utc: None, server: String::new(), mods };
        assert_eq!(report.modlist(), ["2", "1", "987654321"]);
        assert_eq!(report.entries_without_id(), ["My local mod"]);
        assert!(parse_list("").is_empty() && parse_list(" . ").is_empty());
        assert_eq!(
            parse_list("Big (123456789012345678901)"),
            [ModMismatchEntry::new("Big (123456789012345678901)", 0)]
        );
        assert_eq!(parse_list("Huge (99999999999999999999)"), [ModMismatchEntry::new("Huge", 0)]);
    }

    #[test]
    fn finds_the_last_refusal() {
        let found = find_last(session(), "ConanSandbox.log").unwrap();
        assert_eq!(
            (found.server.as_str(), found.mods.len(), found.log_file.as_str()),
            ("54.38.92.192:7777", 5, "ConanSandbox.log")
        );
        assert_eq!(
            found.time_utc,
            Some(DateTime::parse_from_rfc3339("2026-11-06T16:08:52Z").unwrap().with_timezone(&Utc))
        );
        assert_eq!(found.suggested_name(crate::localized::UiLanguage::German), "Server 54.38.92.192:7777");
        assert_eq!(found.suggested_name(crate::localized::UiLanguage::French), "Serveur 54.38.92.192:7777");

        let mut later = session();
        later.push("[2026.11.06-17.00.00:000][  5]LogNet: Browse: 1.2.3.4:7779/Game/Maps/Startup?Name=Player");
        later.push(FAILURE_LINE);
        let later = find_last(later, "x.log").unwrap();
        assert_eq!(
            (later.server.as_str(), later.mods.len()),
            ("1.2.3.4:7779", 2),
            "a later attempt replaces the earlier refusal"
        );
        assert!(find_last(["[2026.11.06-16.08.51:459][981]LogNet: Browse: 1.2.3.4/Game"], "x.log").is_none());
    }

    #[test]
    fn scans_the_newest_logs() {
        let never = || false;
        let dir = tempfile::tempdir().unwrap();
        assert!(find_newest(&dir.path().join("missing"), DEFAULT_MAX_FILES, &never).unwrap().is_none());

        let backup = dir.path().join("ConanSandbox-backup-2026.11.06-16.09.14.log");
        fs::write(&backup, session().join("\r\n")).unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        File::options().write(true).open(&backup).unwrap().set_modified(old).unwrap();
        let current = dir.path().join("ConanSandbox.log");
        fs::write(&current, "\u{FEFF}[2026.11.07-10.00.00:000][  0]LogInit: Display: Starting Game.\n").unwrap();
        File::options()
            .write(true)
            .open(&current)
            .unwrap()
            .set_modified(old + std::time::Duration::from_secs(3600))
            .unwrap();
        fs::write(dir.path().join("notes.txt"), CLOSE_LINE).unwrap();

        let from_backup = find_newest(dir.path(), DEFAULT_MAX_FILES, &never).unwrap().unwrap();
        assert_eq!(from_backup.log_file, backup.to_string_lossy());
        assert_eq!(from_backup.mods.len(), 5, "without a refusal in the current log the backup is read");
        assert!(find_newest(dir.path(), 1, &never).unwrap().is_none(), "only the newest logs are read");

        // The game appends to its log while it runs.
        let mut game = File::options().append(true).open(&current).unwrap();
        writeln!(game, "[2026.11.07-10.05.00:000][ 50]LogNet: Browse: 9.8.7.6:7777/Game/Maps/Startup?Name=Player")
            .unwrap();
        writeln!(game, "{FAILURE_LINE}").unwrap();
        game.flush().unwrap();
        let from_current = find_newest(dir.path(), DEFAULT_MAX_FILES, &never).unwrap().unwrap();
        assert_eq!((from_current.server.as_str(), from_current.mods.len()), ("9.8.7.6:7777", 2));
        assert_eq!(from_current.log_file, current.to_string_lossy());
        assert!(matches!(find_newest(dir.path(), DEFAULT_MAX_FILES, &|| true), Err(MismatchScanError::Cancelled)));

        assert_eq!(client_log_folder(Path::new("C")), Path::new("C").join(r"ConanSandbox\Saved").join("Logs"));
    }

    fn report_of(ids: &[u64]) -> ModMismatchReport {
        ModMismatchReport {
            log_file: String::new(),
            time_utc: None,
            server: String::new(),
            mods: ids.iter().map(|id| ModMismatchEntry::new(format!("Mod {id}"), *id)).collect(),
        }
    }

    fn list_of(ids: &[u64]) -> Vec<String> {
        ids.iter().map(u64::to_string).collect()
    }

    // A player could not join (2026-12-18): one mod stood six places too early, and the game only said "mismatch".
    #[test]
    fn one_mod_at_the_wrong_place_is_named_with_both_places() {
        let server: Vec<u64> = (1..=69).collect();
        let mut list: Vec<u64> = (1..=68).collect();
        list.insert(62, 69);
        let difference = compare_with_server(&report_of(&server), &list_of(&list));
        assert!(difference.missing.is_empty() && difference.extra.is_empty());
        assert_eq!(difference.moved, [(ModMismatchEntry::new("Mod 69", 69), 63, 69)]);
        assert!(compare_with_server(&report_of(&server), &list_of(&server)).is_empty());
    }

    #[test]
    fn missing_and_extra_mods_are_named_and_do_not_count_as_moved() {
        let mut report = report_of(&[10, 20, 30, 40]);
        report.mods.push(ModMismatchEntry::new("Local Thing", 0));
        let list = vec!["10".into(), r"C:\Mods\mine.pak".into(), "30".into(), "99".into(), "40".into(), "10".into()];
        let difference = compare_with_server(&report, &list);
        assert_eq!(
            difference.missing,
            [(2, ModMismatchEntry::new("Mod 20", 20)), (5, ModMismatchEntry::new("Local Thing", 0))]
        );
        assert_eq!(
            difference.extra,
            [(2, r"C:\Mods\mine.pak".to_string()), (4, "99".to_string()), (6, "10".to_string())]
        );
        assert!(difference.moved.is_empty(), "{:?}", difference.moved);
    }

    #[test]
    fn swapped_mods_name_the_fewest_moves() {
        let difference = compare_with_server(&report_of(&[1, 2, 3, 4, 5]), &list_of(&[2, 1, 3, 4, 5]));
        assert_eq!(difference.moved.len(), 1);
        let difference = compare_with_server(&report_of(&[1, 2, 3, 4, 5]), &list_of(&[5, 4, 3, 2, 1]));
        assert_eq!(difference.moved.len(), 4);
        assert!(!difference.moved.iter().any(|(m, _, _)| m.workshop_id == 3), "3 stands at its place");
        let difference = compare_with_server(&report_of(&[1, 2, 3]), &list_of(&[3, 2, 1]));
        assert!(difference.moved.iter().all(|(_, here, there)| here != there), "{:?}", difference.moved);
    }

    #[test]
    fn a_mod_listed_twice_is_one_too_many() {
        let difference = compare_with_server(&report_of(&[1, 2]), &list_of(&[1, 1, 2]));
        assert_eq!(difference.extra, [(2, "1".to_string())]);
        assert!(!difference.is_empty());
    }

    #[test]
    fn the_last_refusal_of_one_log_is_read() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("ConanSandbox.log");
        assert_eq!(find_last_in(&file).unwrap(), None);
        std::fs::write(&file, format!("\u{feff}Log file open\r\n{CLOSE_LINE}\r\n")).unwrap();
        assert!(find_last_in(&file).unwrap().is_some_and(|r| r.mods.len() == 5));
    }
}
