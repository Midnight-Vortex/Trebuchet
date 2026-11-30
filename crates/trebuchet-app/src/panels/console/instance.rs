//! The console of one server instance (port of `MixedConsoleViewModel`): its log tabs, INI tabs, connected players,
//! the server process it shows, the send box and the label of the server selector.

use super::buffer::{LineSource, LogBuffer, LogLine};
use super::ini::{IniFile, IniTab};
use super::lines;
use crate::i18n::Lang;
use chrono::{DateTime, Utc};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use std::sync::Arc;
use trebuchet_launcher::ProcessState;
use trebuchet_net::{GameLogLine, PlayerSyncSchedule, PlayerTracker, RconLogEntry, route_log_line};

/// History entries kept in `UIConfig.ConsoleHistory`.
pub const HISTORY_LIMIT: usize = 50;
/// Characters of a command (`MaxLength` of the send box).
pub const COMMAND_LIMIT: usize = 4000;

/// A read only log tab (`ConsoleTabKind` without `Ini`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogTab {
    Console,
    Errors,
    Players,
    Chat,
    Mods,
    Steam,
    Trebuchet,
}

impl LogTab {
    pub const ALL: [LogTab; 7] =
        [Self::Console, Self::Errors, Self::Players, Self::Chat, Self::Mods, Self::Steam, Self::Trebuchet];

    pub fn index(self) -> usize {
        self as usize
    }

    /// The name and its tooltip (`Resources.ConsoleTab…`).
    pub fn texts(self, l: Lang) -> (&'static str, &'static str) {
        let (name, tip) = match self {
            Self::Console => ("ConsoleTabConsole", "ConsoleTabConsoleTip"),
            Self::Errors => ("ConsoleTabErrors", "ConsoleTabErrorsTip"),
            Self::Players => ("ConsoleTabPlayers", "ConsoleTabPlayersTip"),
            Self::Chat => ("ConsoleTabChat", "ConsoleTabChatTip"),
            Self::Mods => ("ConsoleTabMods", "ConsoleTabModsTip"),
            Self::Steam => ("ConsoleTabSteam", "ConsoleTabSteamTip"),
            Self::Trebuchet => ("ConsoleTabTrebuchet", "ConsoleTabTrebuchetTip"),
        };
        (l.tr(name), l.tr(tip))
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Console => icon::TERMINAL_WINDOW,
            Self::Errors => icon::WARNING_OCTAGON,
            Self::Players => icon::USERS,
            Self::Chat => icon::CHATS,
            Self::Mods => icon::PUZZLE_PIECE,
            Self::Steam => icon::STEAM_LOGO,
            Self::Trebuchet => icon::FLASK,
        }
    }
}

/// A tab of a console.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Tab {
    Log(LogTab),
    Ini(IniFile),
}

impl Tab {
    /// In the order of the original: the log tabs, then Engine.ini, ServerSettings.ini, Game.ini.
    pub fn all() -> impl Iterator<Item = Tab> {
        LogTab::ALL.into_iter().map(Tab::Log).chain(IniFile::ALL.into_iter().map(Tab::Ini))
    }
}

/// The send box method (`RConMethod`): a raw command, or a message with `broadcast`, `server` (Pippi) or `totpop`.
pub fn command_for(method: usize, input: &str) -> String {
    match method {
        1 => format!("broadcast {input}"),
        2 => format!("server {input}"),
        3 => format!("totpop {input}"),
        _ => input.to_string(),
    }
}

/// Adds a sent text to the history (`AddToHistory`): moved to the end when known, at most 50 entries. False for an
/// empty text.
pub fn add_to_history(history: &mut Vec<String>, command: &str) -> bool {
    if command.trim().is_empty() {
        return false;
    }
    history.retain(|entry| entry != command);
    history.push(command.to_string());
    if history.len() > HISTORY_LIMIT {
        let excess = history.len() - HISTORY_LIMIT;
        history.drain(..excess);
    }
    true
}

/// The server process a console shows (`Process` with its `Infos`).
#[derive(Debug, Clone, PartialEq)]
pub struct ProcessInfo {
    pub state: ProcessState,
    pub pid: u32,
    /// Server name from Engine.ini (`Infos.Title`).
    pub title: String,
    /// RCon port, 0 when the server runs without RCon.
    pub rcon_port: i32,
    /// Players the server query counts.
    pub players: i32,
    /// When the process started: tells two runs apart.
    pub started: Option<DateTime<Utc>>,
}

/// The save of an instance: its name, folder (with the INI files) and game log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveRef {
    pub name: String,
    pub folder: PathBuf,
    pub game_log: Option<PathBuf>,
}

/// The console of one instance.
pub struct InstanceConsole {
    pub instance: usize,
    pub tab: Tab,
    logs: [LogBuffer; 7],
    pub ini: [IniTab; 3],
    /// Connected players, followed from the log and corrected with `ListPlayers`.
    pub players: PlayerTracker,
    pub sync: PlayerSyncSchedule,
    pub process: Option<ProcessInfo>,
    /// The save of the instance (resolved now and then).
    pub save: Option<SaveRef>,
    /// Log file followed while the server is off (`OfflineLogFile`).
    pub offline_log: Option<PathBuf>,
    pub autoscroll: bool,
    /// Scroll to the end with the next frame (new tab, auto scroll turned on).
    pub jump: bool,
    /// Generation of each log tab when it was last shown.
    pub seen: [u64; 7],
    pub command: String,
    pub method: usize,
    history_index: usize,
}

impl InstanceConsole {
    pub fn new(instance: usize, history_len: usize) -> Self {
        Self {
            instance,
            tab: Tab::Log(LogTab::Console),
            logs: Default::default(),
            ini: Default::default(),
            players: PlayerTracker::new(),
            sync: PlayerSyncSchedule::new(),
            process: None,
            save: None,
            offline_log: None,
            autoscroll: true,
            jump: true,
            seen: [0; 7],
            command: String::new(),
            method: 0,
            history_index: history_len,
        }
    }

    pub fn log(&self, tab: LogTab) -> &LogBuffer {
        &self.logs[tab.index()]
    }

    pub fn log_mut(&mut self, tab: LogTab) -> &mut LogBuffer {
        &mut self.logs[tab.index()]
    }

    fn push(&mut self, tab: LogTab, line: &Arc<LogLine>) {
        self.logs[tab.index()].push(Arc::clone(line));
    }

    /// A line of the server log (`WriteLogs` and `RouteServerLine`): the Console tab, and Errors, Chat, Mods and
    /// Players as the rules of the original say. The players change only while a server process runs (the log of a
    /// stopped server is history).
    pub fn push_server_line(&mut self, line: &GameLogLine) {
        let route = route_log_line(line);
        let shown = Arc::new(lines::server_line(line, route.chat));
        self.push(LogTab::Console, &shown);
        if route.errors {
            self.push(LogTab::Errors, &shown);
        }
        if route.chat {
            self.push(LogTab::Chat, &shown);
        }
        if route.mods {
            self.push(LogTab::Mods, &shown);
        }
        let live = self.process.is_some();
        if self.players.track(line.route_content(), live).shown {
            self.push(LogTab::Players, &shown);
        }
    }

    /// An RCon answer: the Console tab.
    pub fn push_rcon(&mut self, entry: &RconLogEntry) {
        self.push(LogTab::Console, &Arc::new(lines::rcon_line(entry)));
    }

    /// The echo of a sent command, or why it could not be sent: the Console tab.
    pub fn push_console(&mut self, line: LogLine) {
        self.push(LogTab::Console, &Arc::new(line));
    }

    /// An event of Trebuchet for every console: Console (filtered when shown), Trebuchet, and Steam.
    pub fn push_trebuchet(&mut self, line: &Arc<LogLine>, steam: bool) {
        self.push(LogTab::Console, line);
        self.push(LogTab::Trebuchet, line);
        if steam {
            self.push(LogTab::Steam, line);
        }
    }

    /// An event about this server only: the Console tab.
    pub fn push_instance_event(&mut self, line: &Arc<LogLine>) {
        self.push(LogTab::Console, line);
    }

    /// A new server process (or none): the player list starts over (`OnProcessChanged`). True when it changed.
    pub fn set_process(&mut self, process: Option<ProcessInfo>) -> bool {
        let same_run = match (&self.process, &process) {
            (Some(old), Some(new)) => old.started == new.started,
            (None, None) => true,
            _ => false,
        };
        self.process = process;
        if !same_run {
            self.players.clear();
            self.sync.reset();
        }
        !same_run
    }

    /// Commands can be sent: a running or online server with RCon (`CanSend`).
    pub fn can_send(&self) -> bool {
        self.process
            .as_ref()
            .is_some_and(|p| p.rcon_port > 0 && matches!(p.state, ProcessState::Running | ProcessState::Online))
    }

    /// The state as the label says it (`ConsoleOnline`, `ConsoleRunning`, or the state name).
    pub fn state_text(&self, l: Lang) -> Option<String> {
        self.process.as_ref().map(|p| match p.state {
            ProcessState::Online => l.tr("ConsoleOnline").to_string(),
            ProcessState::Running => l.tr("ConsoleRunning").to_string(),
            other => other.name().to_string(),
        })
    }

    /// The server name: the title of the running server, else the save of the instance.
    pub fn title(&self, l: Lang) -> String {
        match &self.process {
            Some(p) if !p.title.trim().is_empty() => p.title.clone(),
            Some(_) => l.tr("PanelServerConsoles").to_string(),
            None => self.save.as_ref().map_or_else(|| "–".to_string(), |save| save.name.clone()),
        }
    }

    /// The label of the console (`ServerLabel`, `RefreshLabel`): the window title of the pop-out.
    pub fn label(&self, l: Lang) -> String {
        let instance = format!("{} {}", l.tr("Instance"), self.instance);
        match &self.process {
            None => {
                let mut label = format!("{} - {instance}", l.tr("ConsoleNoLocalServer"));
                if self.offline_log.is_some() {
                    label.push_str(&format!(" - {}", l.tr("ConsoleOfflineLog")));
                }
                label
            }
            Some(p) => {
                let state = self.state_text(l).unwrap_or_default();
                let mut label = format!("{} - {instance} - {state} - PID {}", self.title(l), p.pid);
                if self.can_send() {
                    label.push_str(&format!(" - RCON 127.0.0.1:{}", p.rcon_port));
                } else if p.rcon_port <= 0 {
                    label.push_str(&format!(" - {}", l.tr("ConsoleRconDisabled")));
                }
                label
            }
        }
    }

    /// Up (-1) or Down (+1) in the history (`BrowseHistory`); past the newest entry the box is empty.
    pub fn browse_history(&mut self, history: &[String], direction: i32) {
        if history.is_empty() {
            return;
        }
        let index = (self.history_index as i64 + i64::from(direction)).clamp(0, history.len() as i64) as usize;
        self.history_index = index;
        self.command = history.get(index).cloned().unwrap_or_default();
    }

    /// After a send: the next Up shows the last entry.
    pub fn reset_history(&mut self, history_len: usize) {
        self.history_index = history_len;
    }

    /// Whether a line of the Console tab is shown with these source filters (RCon answers and commands always).
    pub fn console_shows(line: &LogLine, server_log: bool, trebuchet: bool) -> bool {
        match line.source {
            LineSource::Server => server_log,
            LineSource::Trebuchet => trebuchet,
            LineSource::Rcon | LineSource::Input => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn server(text: &str) -> GameLogLine {
        GameLogLine::from_line(&format!("[2026.11.30-14.02.11:000][  0]{text}"), Some(0), Path::new("ConanSandbox.log"))
    }

    fn texts(console: &InstanceConsole, tab: LogTab) -> Vec<String> {
        console.log(tab).lines().iter().map(|l| l.text.clone()).collect()
    }

    fn running(started: i64) -> ProcessInfo {
        ProcessInfo {
            state: ProcessState::Online,
            pid: 4242,
            title: "Exiled Lands".into(),
            rcon_port: 25575,
            players: 1,
            started: DateTime::from_timestamp(started, 0),
        }
    }

    // ModListDisplayChecks --console-checks: the routing of server lines into the tabs.
    #[test]
    fn server_lines_go_to_their_tabs() {
        let mut console = InstanceConsole::new(0, 0);
        console.set_process(Some(running(1)));
        for line in [
            "LogNet: Join succeeded: Valeria",
            "ChatWindow: Character Valeria said: hello",
            "LogModManager: Mounting mod pak file: C:/mods/a.pak",
            "LogNet: Error: Ping socket bind failed",
            "LogStreaming: Error: Couldn't find file",
            "LogNet: Player disconnected: Kalanthes",
        ] {
            console.push_server_line(&server(line));
        }
        assert_eq!(console.log(LogTab::Console).lines().len(), 6);
        assert_eq!(texts(&console, LogTab::Chat), ["Character Valeria said: hello"]);
        assert_eq!(texts(&console, LogTab::Mods), ["Mounting mod pak file: C:/mods/a.pak"]);
        assert_eq!(texts(&console, LogTab::Errors).len(), 2);
        assert_eq!(texts(&console, LogTab::Players), ["Join succeeded: Valeria", "Player disconnected: Kalanthes"]);
        assert_eq!(console.players.online_label(), "1: Valeria");
        console.log_mut(LogTab::Errors).clear();
        assert!(console.log(LogTab::Errors).lines().is_empty(), "Clear only empties the selected tab");
        assert_eq!(console.log(LogTab::Console).lines().len(), 6);

        // A new run starts with an empty list; the log of a stopped server adds nobody.
        assert!(console.set_process(Some(running(2))));
        assert!(console.players.is_empty());
        assert!(!console.set_process(Some(running(2))));
        console.set_process(None);
        console.push_server_line(&server("LogNet: Join succeeded: Ghost"));
        assert!(console.players.is_empty());
        assert_eq!(console.log(LogTab::Players).lines().len(), 3, "the line is shown all the same");
    }

    #[test]
    fn trebuchet_and_rcon_lines() {
        let mut console = InstanceConsole::new(1, 0);
        let line = Arc::new(lines::input_line("x"));
        console.push_trebuchet(&line, true);
        console.push_trebuchet(&line, false);
        console.push_instance_event(&line);
        console.push_rcon(&RconLogEntry { instance: Some(1), id: 1, message: "ok".into(), is_error: false });
        assert_eq!(console.log(LogTab::Console).lines().len(), 4);
        assert_eq!(console.log(LogTab::Trebuchet).lines().len(), 2);
        assert_eq!(console.log(LogTab::Steam).lines().len(), 1);
        let event = lines::event_line(&trebuchet_support::logging::LogEvent::new(
            trebuchet_support::logging::LogLevel::Information,
            None,
            "x",
        ));
        assert!(!InstanceConsole::console_shows(&event, true, false));
        assert!(InstanceConsole::console_shows(&event, false, true));
        assert!(InstanceConsole::console_shows(&lines::input_line("x"), false, false));
    }

    #[test]
    fn label_and_send_state_follow_the_process() {
        let l = Lang::En;
        let mut console = InstanceConsole::new(2, 0);
        assert_eq!(console.label(l), "No local server running - Instance 2");
        console.offline_log = Some("ConanSandbox.log".into());
        assert_eq!(console.label(l), "No local server running - Instance 2 - server off, showing its log");
        assert!(!console.can_send());
        console.set_process(Some(running(1)));
        assert!(console.can_send());
        assert_eq!(console.label(l), "Exiled Lands - Instance 2 - Online - PID 4242 - RCON 127.0.0.1:25575");
        console.set_process(Some(ProcessInfo { rcon_port: 0, title: " ".into(), ..running(1) }));
        assert!(!console.can_send());
        assert_eq!(console.label(l), "Server Consoles - Instance 2 - Online - PID 4242 - RCON disabled");
        console.set_process(Some(ProcessInfo { state: ProcessState::Stopping, ..running(1) }));
        assert!(!console.can_send());
        assert_eq!(console.label(l), "Exiled Lands - Instance 2 - STOPPING - PID 4242");
    }

    #[test]
    fn methods_and_history() {
        assert_eq!(command_for(0, "ListPlayers"), "ListPlayers");
        assert_eq!(command_for(1, "Hi"), "broadcast Hi");
        assert_eq!(command_for(2, "Hi"), "server Hi");
        assert_eq!(command_for(3, "Hi"), "totpop Hi");

        let mut history: Vec<String> = (0..50).map(|i| i.to_string()).collect();
        assert!(!add_to_history(&mut history, "  "));
        assert!(add_to_history(&mut history, "new"));
        assert_eq!((history.len(), history[0].as_str(), history[49].as_str()), (50, "1", "new"));
        assert!(add_to_history(&mut history, "1"));
        assert_eq!((history[0].as_str(), history[49].as_str()), ("2", "1"), "a known entry moves to the end");

        let history = vec!["a".to_string(), "b".to_string()];
        let mut console = InstanceConsole::new(0, history.len());
        console.browse_history(&history, -1);
        assert_eq!(console.command, "b");
        console.browse_history(&history, -1);
        console.browse_history(&history, -1);
        assert_eq!(console.command, "a");
        console.browse_history(&history, 1);
        console.browse_history(&history, 1);
        assert_eq!(console.command, "", "past the newest entry the box is empty");
        console.browse_history(&[], -1);
        assert_eq!(console.command, "");
    }
}
