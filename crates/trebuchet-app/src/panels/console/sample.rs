//! Sample data of the consoles (`--demo`, screenshots): the sample lines of `demo.rs` go through the same routing as
//! real ones, the servers come from the sample dashboard, the INI tabs show sample files. Nothing is read or written.

use super::buffer::{LineSource, LineStyle, LogLine};
use super::ini::IniFile;
use super::instance::{InstanceConsole, LogTab, ProcessInfo, SaveRef};
use super::lines;
use crate::app::AppState;
use crate::demo::{Level, Line, ServerState, Source};
use crate::i18n::LangExt;
use chrono::{DateTime, Local, NaiveTime, TimeZone, Utc};
use std::path::Path;
use std::sync::Arc;
use std::time::SystemTime;
use trebuchet_launcher::ProcessState;
use trebuchet_net::GameLogLine;

/// Lines of the Steam tab (the sample log has none about downloads).
const STEAM_LINES: [(&str, &str, &str); 3] = [
    ("14:01:02", "steamroom", "Checking 24 workshop items of PvE-Hauptliste for updates"),
    ("14:01:05", "steamroom", "Update found: Glutschmiede – Crafting Overhaul (3051234567)"),
    ("14:01:41", "steamroom", "Downloaded Glutschmiede – Crafting Overhaul: 412 MB in 36 s"),
];

const ENGINE_INI: &str = "[OnlineSubsystem]\nServerName=Exiled Lands · PvE\nServerPassword=\n\n[URL]\nPort=7777\n\n\
[OnlineSubsystemSteam]\nGameServerQueryPort=27015\n";
const SERVER_SETTINGS_INI: &str = "[ServerSettings]\n; Managed by Trebuchet on every start\nserverRegion=0\n\
AdminPassword=••••••\nIsBattlEyeEnabled=False\nIsVACEnabled=True\nPVPEnabled=False\nMaxNudity=2\n";
const GAME_INI: &str = "[/Script/Engine.GameSession]\nMaxPlayers=40\n\n[RconPlugin]\nRconEnabled=True\n\
RconPort=25575\nRconPassword=••••••\nRconMaxKarma=60\n";

/// Follows the sample servers (their state can change on the sample dashboard) and fills the consoles once.
pub fn update(s: &mut AppState) {
    let lang = s.lang;
    for console in &mut s.console.consoles {
        let server = s.demo.servers.get(console.instance);
        let process = server.and_then(|server| {
            let state = match server.state {
                ServerState::Online => ProcessState::Online,
                ServerState::Starting => ProcessState::Running,
                ServerState::Stopped | ServerState::Crashed => return None,
            };
            Some(ProcessInfo {
                state,
                pid: 14_236 + 1_117 * console.instance as u32,
                title: server.name.to_string(),
                rcon_port: 25_575 + console.instance as i32,
                players: server.players as i32,
                started: DateTime::<Utc>::from_timestamp(1_764_500_000, 0),
            })
        });
        if console.save.is_none() {
            console.save = server.map(|server| SaveRef {
                name: server.name.to_string(),
                folder: Default::default(),
                game_log: None,
            });
        }
        console.set_process(process);
    }
    if !s.console.sample_ready {
        s.console.sample_ready = true;
        for console in &mut s.console.consoles {
            fill(console, &s.demo.console, lang);
        }
    }
}

fn at(time: &str) -> SystemTime {
    let time = NaiveTime::parse_from_str(time, "%H:%M:%S").unwrap_or_default();
    let local = Local.from_local_datetime(&Local::now().date_naive().and_time(time)).earliest();
    local.map_or_else(SystemTime::now, SystemTime::from)
}

/// The sample lines in a console, the INI tabs with the sample files.
fn fill(console: &mut InstanceConsole, sample: &[Line], lang: crate::i18n::Lang) {
    // The lines of a stopped server are history: nobody is connected.
    let running = console.process.is_some();
    for (time, category, text) in STEAM_LINES {
        let line = Arc::new(LogLine {
            time: time.to_string(),
            source: LineSource::Trebuchet,
            style: LineStyle::Trebuchet,
            category: category.to_string(),
            text: text.to_string(),
        });
        // Only in the Steam and Trebuchet tabs: the Console tab starts as in the design.
        console.log_mut(LogTab::Steam).push(Arc::clone(&line));
        console.log_mut(LogTab::Trebuchet).push(line);
    }
    for line in sample {
        match line.source {
            Source::Server => {
                let verbosity = match line.level {
                    Level::Warning => "Warning: ",
                    Level::Error => "Error: ",
                    Level::Info | Level::Chat => "",
                };
                let raw = format!("[2026.11.30-{}:000][  0]{}: {verbosity}{}", line.time, line.category, line.text);
                let mut parsed =
                    GameLogLine::from_line(&raw, Some(console.instance as i32), Path::new("ConanSandbox.log"));
                parsed.time = at(line.time);
                console.push_server_line(&parsed);
            }
            Source::Rcon => {
                let input = line.text.starts_with("> ");
                console.push_console(LogLine {
                    time: line.time.to_string(),
                    source: if input { LineSource::Input } else { LineSource::Rcon },
                    style: if input { LineStyle::Input } else { LineStyle::Rcon },
                    category: lines::RCON_CATEGORY.to_string(),
                    text: line.text.to_string(),
                });
            }
            Source::Trebuchet => {
                let shown = Arc::new(LogLine {
                    time: line.time.to_string(),
                    source: LineSource::Trebuchet,
                    style: LineStyle::Trebuchet,
                    category: line.category.to_string(),
                    text: line.text.to_string(),
                });
                console.push_trebuchet(&shown, false);
            }
        }
    }
    if running {
        // As `ListPlayers` would correct the list after a restart of Trebuchet.
        console.players.replace_all(["Valeria", "Kalanthes", "Pallantides"]);
    }
    for file in IniFile::ALL {
        let tab = &mut console.ini[file.index()];
        tab.set_loaded(
            match file {
                IniFile::Engine => ENGINE_INI,
                IniFile::ServerSettings => SERVER_SETTINGS_INI,
                IniFile::Game => GAME_INI,
            }
            .to_string(),
        );
        tab.path = Some(super::ini::ini_path(Path::new("Server-Speicherstände/PvE-Hauptwelt"), file));
        tab.loaded_once = true;
        tab.status = lang.t("Beispieldaten: nichts wird gespeichert", "Sample data: nothing is saved").to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_lines_fill_the_tabs() {
        let demo = crate::demo::Demo::new();
        let mut console = InstanceConsole::new(0, 0);
        console.set_process(Some(ProcessInfo {
            state: ProcessState::Online,
            pid: 1,
            title: "Exiled Lands".into(),
            rcon_port: 25_575,
            players: 3,
            started: None,
        }));
        fill(&mut console, &demo.console, crate::i18n::Lang::En);
        assert_eq!(console.log(LogTab::Console).lines().len(), demo.console.len());
        assert!(!console.log(LogTab::Chat).lines().is_empty());
        assert!(!console.log(LogTab::Errors).lines().is_empty());
        assert!(!console.log(LogTab::Players).lines().is_empty());
        assert!(!console.log(LogTab::Mods).lines().is_empty());
        assert_eq!(console.log(LogTab::Steam).lines().len(), STEAM_LINES.len());
        let first = &console.log(LogTab::Console).lines()[0];
        assert_eq!((first.time.as_str(), first.category.as_str()), ("14:02:11", "LogServerStats"));
        assert!(console.ini.iter().all(|tab| !tab.is_dirty() && tab.text.starts_with('[')));
        assert_eq!(console.players.len(), 3);

        let mut stopped = InstanceConsole::new(2, 0);
        fill(&mut stopped, &demo.console, crate::i18n::Lang::En);
        assert!(stopped.players.is_empty(), "the log of a stopped server adds nobody");
        assert!(!stopped.log(LogTab::Players).lines().is_empty());
    }
}
