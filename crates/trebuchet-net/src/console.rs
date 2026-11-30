//! Rules of the server console tabs that work on server log lines and RCon answers.
//!
//! Ports of the classification in `Trebuchet/ViewModels/MixedConsoleViewModel.cs` (`RouteServerLine`, `TrackPlayers`,
//! `UpdateOnlinePlayers`, `SyncPlayersAsync`, `ParseListPlayers`) and of `TrebuchetLib/ConsoleLogSource.cs`. The tabs
//! themselves belong to the GUI; these functions decide which tab a line goes to and keep the list of connected players.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::log_reader::{GameLogLine, LogLevel};
use crate::text::{
    cmp_ordinal_ignore_case, contains_ascii_ignore_case, find_ascii_ignore_case, fold_ignore_case,
    starts_with_ascii_ignore_case,
};

/// Where a console line comes from (C# `ConsoleLogSource`; the numbers are stored in the console filter masks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum ConsoleLogSource {
    /// Answers of the server to RCon commands.
    RCon = 0,
    /// Lines of the server log file.
    ServerLog = 1,
    /// Trebuchet's own log.
    Trebuchet = 2,
}

impl ConsoleLogSource {
    /// The stored number.
    pub fn value(self) -> i32 {
        self as i32
    }

    /// The source for a stored number.
    pub fn from_value(value: i32) -> Option<Self> {
        match value {
            0 => Some(Self::RCon),
            1 => Some(Self::ServerLog),
            2 => Some(Self::Trebuchet),
            _ => None,
        }
    }

    /// Name as Serilog renders the enum property (`{TrebSource}` in the console format).
    pub fn name(self) -> &'static str {
        match self {
            Self::RCon => "RCon",
            Self::ServerLog => "ServerLog",
            Self::Trebuchet => "Trebuchet",
        }
    }
}

/// Tabs a server log line goes to besides the Console tab (C# `RouteServerLine`; Players is [`PlayerTracker::track`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ServerLineRoute {
    /// Errors tab.
    pub errors: bool,
    /// Chat tab.
    pub chat: bool,
    /// Mods tab.
    pub mods: bool,
}

/// Errors tab: level Error or higher, or the text contains `Error:` (case-sensitive).
pub fn is_error_line(level: LogLevel, content: &str) -> bool {
    level >= LogLevel::Error || content.contains("Error:")
}

/// Chat tab: `ChatWindow` in the category or the text (any case).
pub fn is_chat_line(source: &str, content: &str) -> bool {
    contains_ascii_ignore_case(source, "ChatWindow") || contains_ascii_ignore_case(content, "ChatWindow")
}

/// Mods tab: a `LogMod…` category, or `mod pak` / `modlist` in the text (any case).
pub fn is_mod_line(source: &str, content: &str) -> bool {
    starts_with_ascii_ignore_case(source, "LogMod")
        || contains_ascii_ignore_case(content, "mod pak")
        || contains_ascii_ignore_case(content, "modlist")
}

/// Which of the Errors, Chat and Mods tabs show a server line.
pub fn route_server_line(level: LogLevel, source: &str, content: &str) -> ServerLineRoute {
    ServerLineRoute {
        errors: is_error_line(level, content),
        chat: is_chat_line(source, content),
        mods: is_mod_line(source, content),
    }
}

/// [`route_server_line`] for a line of the log reader (an unparsed line is classified by its whole text).
pub fn route_log_line(line: &GameLogLine) -> ServerLineRoute {
    route_server_line(line.level, &line.source, line.route_content())
}

/// A line of the Players tab (C# `TrackPlayers`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerLine {
    /// `Join succeeded: <name>`; the name is trimmed and may be empty.
    Joined(String),
    /// `Player disconnected: <name>`; the name is trimmed and may be empty.
    Disconnected(String),
    /// `Login request` or `Player Connected`: shown, the list does not change.
    Connecting,
}

const JOIN_MARKER: &str = "Join succeeded:";
const LEAVE_MARKER: &str = "Player disconnected:";

/// Classifies a log line text for the Players tab; `None` when it does not belong there. Markers match in any case.
pub fn classify_player_line(content: &str) -> Option<PlayerLine> {
    if let Some(index) = find_ascii_ignore_case(content, JOIN_MARKER) {
        return Some(PlayerLine::Joined(content[index + JOIN_MARKER.len()..].trim().to_owned()));
    }
    if let Some(index) = find_ascii_ignore_case(content, LEAVE_MARKER) {
        return Some(PlayerLine::Disconnected(content[index + LEAVE_MARKER.len()..].trim().to_owned()));
    }
    (contains_ascii_ignore_case(content, "Login request") || contains_ascii_ignore_case(content, "Player Connected"))
        .then_some(PlayerLine::Connecting)
}

/// Result of [`PlayerTracker::track`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrackOutcome {
    /// The line belongs to the Players tab.
    pub shown: bool,
    /// The list of connected players changed (the label must be refreshed).
    pub changed: bool,
}

/// Connected players of one server, followed from the log and corrected with RCon `ListPlayers`.
///
/// Port of the `_players` set of `MixedConsoleViewModel` (names compared without case, the first spelling is kept).
#[derive(Debug, Clone, Default)]
pub struct PlayerTracker {
    players: HashMap<String, String>,
}

impl PlayerTracker {
    /// An empty list.
    pub fn new() -> Self {
        Self::default()
    }

    /// Follows a log line text (C# `TrackPlayers`). With `live` false (the log of a stopped server, history only) the
    /// line is shown but nobody is added or removed.
    pub fn track(&mut self, content: &str, live: bool) -> TrackOutcome {
        let Some(line) = classify_player_line(content) else {
            return TrackOutcome::default();
        };
        let changed = live
            && match &line {
                PlayerLine::Joined(name) => !name.is_empty() && self.add(name),
                PlayerLine::Disconnected(name) => self.remove(name),
                PlayerLine::Connecting => false,
            };
        TrackOutcome { shown: true, changed }
    }

    /// Adds a player; false when the name (any case) is already listed.
    pub fn add(&mut self, name: &str) -> bool {
        let key = fold_ignore_case(name);
        if self.players.contains_key(&key) {
            return false;
        }
        self.players.insert(key, name.to_owned());
        true
    }

    /// Removes a player (any case); false when not listed.
    pub fn remove(&mut self, name: &str) -> bool {
        self.players.remove(&fold_ignore_case(name)).is_some()
    }

    /// Whether the name (any case) is listed.
    pub fn contains(&self, name: &str) -> bool {
        self.players.contains_key(&fold_ignore_case(name))
    }

    /// Replaces the list with the answer of RCon `ListPlayers` (C# `SyncPlayersAsync`).
    pub fn replace_all<I, S>(&mut self, names: I)
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.players.clear();
        for name in names {
            self.add(name.as_ref());
        }
    }

    /// Empties the list (a new server process).
    pub fn clear(&mut self) {
        self.players.clear();
    }

    /// Number of connected players.
    pub fn len(&self) -> usize {
        self.players.len()
    }

    /// Whether nobody is connected.
    pub fn is_empty(&self) -> bool {
        self.players.is_empty()
    }

    /// The names, sorted without case.
    pub fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.players.values().cloned().collect();
        names.sort_by(|a, b| cmp_ordinal_ignore_case(a, b));
        names
    }

    /// The label of the Players tab (C# `OnlinePlayers`): empty, or `"2: Bob, Conan"`.
    pub fn online_label(&self) -> String {
        if self.players.is_empty() {
            return String::new();
        }
        format!("{}: {}", self.players.len(), self.names().join(", "))
    }
}

/// When to ask RCon `ListPlayers` to correct the player list (C# `SyncPlayersAsync`): the log only shows joins made
/// while Trebuchet follows it, so the list is asked when the server query counts a different number of players.
#[derive(Debug, Clone, Default)]
pub struct PlayerSyncSchedule {
    synced: bool,
    running: bool,
    next: Option<Instant>,
}

impl PlayerSyncSchedule {
    /// At most one request every 15 s.
    pub const INTERVAL: Duration = Duration::from_secs(15);
    /// After a sync that still disagrees with the query (blocked query, players joining), wait 2 minutes.
    pub const RETRY_WHEN_DIFFERENT: Duration = Duration::from_secs(120);
    /// Timeout of the `ListPlayers` request.
    pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

    /// A new schedule (nothing synced yet).
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether to send `ListPlayers` now for an ONLINE server with RCon; marks the request as running. `query_players`
    /// is the player count of the server query, `known` the size of the tracked list.
    pub fn begin(&mut self, now: Instant, query_players: i32, known: usize) -> bool {
        if self.synced && usize::try_from(query_players).is_ok_and(|count| count == known) {
            return false;
        }
        if self.running || self.next.is_some_and(|next| now < next) {
            return false;
        }
        self.next = Some(now + Self::INTERVAL);
        self.running = true;
        true
    }

    /// Ends a request started by [`Self::begin`]; `success` when the list was replaced, `known` its new size.
    pub fn finish(&mut self, now: Instant, success: bool, query_players: i32, known: usize) {
        self.running = false;
        if !success {
            return;
        }
        self.synced = true;
        if !usize::try_from(query_players).is_ok_and(|count| count == known) {
            self.next = Some(now + Self::RETRY_WHEN_DIFFERENT);
        }
    }

    /// Starts over (a new server process).
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Player names from the RCon `ListPlayers` table (the name `Join succeeded` shows: the player name, else the
/// character name). Port of `MixedConsoleViewModel.ParseListPlayers`.
///
/// The table reads `Idx | Char name | Player name | User ID | Platform ID | Platform Name`; rows whose first column is
/// no number (the header) are skipped.
pub fn parse_list_players(response: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in response.split('\n').map(str::trim).filter(|line| !line.is_empty()) {
        let columns: Vec<&str> = line.split('|').map(str::trim).collect();
        if columns.len() < 3 || columns[0].parse::<i32>().is_err() {
            continue;
        }
        let name = if columns[2].is_empty() { columns[1] } else { columns[2] };
        if !name.is_empty() {
            names.push(name.to_owned());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_sources_keep_their_numbers() {
        assert_eq!(ConsoleLogSource::RCon.value(), 0);
        assert_eq!(ConsoleLogSource::from_value(1), Some(ConsoleLogSource::ServerLog));
        assert_eq!(ConsoleLogSource::from_value(2).map(ConsoleLogSource::name), Some("Trebuchet"));
        assert_eq!(ConsoleLogSource::from_value(3), None);
    }

    // ModListDisplayChecks --console-checks, RunUi: the routing of server lines.
    #[test]
    fn routes_server_lines_to_tabs() {
        let chat = route_server_line(LogLevel::Information, "ChatWindow", "Character Conan said: hello");
        assert!(chat.chat && !chat.mods && !chat.errors, "Chat tab only shows chat lines");
        let mods = route_server_line(LogLevel::Information, "LogModManager", "Mounting mod pak file: C:/mods/a.pak");
        assert!(mods.mods && !mods.chat, "Mods tab shows mod loading lines");
        assert!(route_server_line(LogLevel::Information, "LogTemp", "Loaded Modlist.txt").mods);
        let error = route_server_line(LogLevel::Error, "LogNet", "Error: Ping socket bind failed");
        assert!(error.errors);
        assert!(is_error_line(LogLevel::Information, "x Error: y"));
        assert!(!is_error_line(LogLevel::Warning, "error: lower case"));
        assert!(is_error_line(LogLevel::Critical, ""));
        assert_eq!(
            route_server_line(LogLevel::Information, "LogNet", "Join succeeded: Valeria"),
            ServerLineRoute::default(),
            "Errors tab only shows errors"
        );
    }

    #[test]
    fn players_follow_joins_and_disconnections() {
        let mut players = PlayerTracker::new();
        let lines = [
            " Join succeeded: Conan",
            " Character Conan said: hello",
            " Join succeeded: Valeria",
            " Player disconnected: CONAN",
        ];
        let shown: Vec<bool> = lines.iter().map(|line| players.track(line, true).shown).collect();
        assert_eq!(shown, [true, false, true, true]);
        assert_eq!(players.online_label(), "1: Valeria", "Connected player list follows joins and disconnections");

        assert_eq!(players.track("Join succeeded: valeria", true), TrackOutcome { shown: true, changed: false });
        assert_eq!(players.track("Login request: ?Name=Bob", true), TrackOutcome { shown: true, changed: false });
        assert_eq!(players.track("Join succeeded:   ", true), TrackOutcome { shown: true, changed: false });

        let mut offline = PlayerTracker::new();
        assert_eq!(offline.track("Join succeeded: Ghost", false), TrackOutcome { shown: true, changed: false });
        assert_eq!(offline.online_label(), "", "Offline log lines are shown without inventing connected players");
    }

    #[test]
    fn player_list_is_sorted_and_replaced() {
        let mut players = PlayerTracker::new();
        players.replace_all(["zed", "Bob 🔥", "alice", "ALICE"]);
        assert_eq!(players.names(), ["alice", "Bob 🔥", "zed"]);
        assert_eq!(players.online_label(), "3: alice, Bob 🔥, zed");
        assert!(players.contains("BOB 🔥"));
        players.clear();
        assert!(players.is_empty() && players.online_label().is_empty());
    }

    // ModListDisplayChecks: "RCon ListPlayers table gives the player names".
    #[test]
    fn parses_list_players() {
        let listed = parse_list_players(
            "Idx | Char name |             Player name |     User ID |       Platform ID | Platform Name\n  0 |      test | Blackhearts [MVX]#24594 | A-2XNIEBERC | 76561190000000000 |         STEAM\n",
        );
        assert_eq!(listed, ["Blackhearts [MVX]#24594"]);
        assert!(
            parse_list_players("Idx | Char name | Player name | User ID | Platform ID | Platform Name\n").is_empty(),
            "Empty ListPlayers gives no players"
        );
        assert_eq!(parse_list_players("Idx | Char name | Player name\n0 | Conan | Bob 🔥\n"), ["Bob 🔥"]);
        assert_eq!(
            parse_list_players("\r\n1 | Conan |  \r\n2 | |\r\n3|x"),
            ["Conan"],
            "Character name when no player name"
        );
    }

    #[test]
    fn player_sync_schedule() {
        let start = Instant::now();
        let mut schedule = PlayerSyncSchedule::new();
        assert!(schedule.begin(start, 2, 0));
        assert!(!schedule.begin(start, 2, 0), "One request at a time");
        schedule.finish(start, true, 2, 2);
        assert!(!schedule.begin(start + Duration::from_secs(60), 2, 2), "Nothing to do while the counts agree");
        assert!(!schedule.begin(start + Duration::from_secs(10), 3, 2), "At most every 15 s");
        assert!(schedule.begin(start + Duration::from_secs(16), 3, 2));
        schedule.finish(start + Duration::from_secs(16), true, 3, 2);
        assert!(!schedule.begin(start + Duration::from_secs(60), 3, 2), "Two minutes when the query still disagrees");
        assert!(schedule.begin(start + Duration::from_secs(137), 3, 2));
        schedule.finish(start + Duration::from_secs(137), false, 3, 2);
        schedule.reset();
        assert!(schedule.begin(start + Duration::from_secs(138), 0, 0), "A new process syncs again");
    }
}
