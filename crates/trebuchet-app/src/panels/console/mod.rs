//! Server consoles: one console per server instance with the server selector, the log tabs (mixed console, errors,
//! players, chat, mods, Steam, Trebuchet), the INI tabs, the source filters, the send box with the RCon method and
//! the history, and a pop-out window per instance.
//!
//! | Module | Contents | C# origin |
//! |---|---|---|
//! | `mod.rs` | [`ConsoleView`]: the consoles, what they listen to, selection, sending | `ConsolePanel.cs`, `MixedConsoleViewModel.cs` |
//! | `instance` | The console of one instance: tabs, players, process, label, history | `MixedConsoleViewModel.cs`, `ConsoleTabs.cs` |
//! | `buffer` | The lines of a log tab, at most 500,000 characters | `ConsoleWriter.cs`, `LogTabViewModel` |
//! | `lines` | Line formats and where a Trebuchet log event goes | `MixedConsoleViewModel.Route`, `LogHightlighting.xshd` |
//! | `ini` | Engine.ini, ServerSettings.ini, Game.ini: load, save, highlighting | `IniFileTabViewModel`, `IniHighlighting.xshd` |
//! | `offline` | The log of a stopped server | `ConsolePanel.UpdateOfflineLog` |
//! | `popup` | The pop-out windows | `ConsolePopup`, `MixedConsolePopedOutViewModel` |
//! | `view` | The panel and the console body | `ConsolePanel.axaml`, `MixedConsoleView.axaml`, `MixedConsolePopedOutView.axaml` |
//! | `sample` | Sample data (`--demo`, screenshots): nothing is read or written | |
//!
//! The consoles listen all the time, not only while the panel is open: [`background`] takes the lines of the
//! launcher, of Trebuchet's log and of the offline logs, follows the server processes and shows the pop-out windows.
//! The window calls it every frame; the panel calls it too (once per frame either way).

mod buffer;
mod ini;
mod instance;
mod lines;
mod offline;
mod popup;
mod sample;
mod view;

pub use view::show;

use crate::app::AppState;
use crate::store::File;
use chrono::{DateTime, Utc};
use ini::IniFile;
use instance::{InstanceConsole, ProcessInfo, SaveRef, Tab, add_to_history, command_for};
use lines::EventRoute;
use offline::OfflineLogs;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use trebuchet_data::files::AppFiles;
use trebuchet_launcher::{LauncherEvent, LauncherSnapshot, ProcessState, ServerSnapshot};
use trebuchet_net::{GameLogLine, LogLineSink, PlayerSyncSchedule, parse_list_players};
use trebuchet_support::logging::{InMemoryLog, LogEvent, LogSubscription};

/// Launcher ticks before the offline logs start: the first ticks attach servers that already run, whose log must not
/// be read twice.
const OFFLINE_LOG_TICKS: u64 = 2;

const LOG_BUDGET: Duration = Duration::from_millis(4);

enum LogMsg {
    /// A line of the log of a stopped server.
    ServerLine(GameLogLine),
    /// Events of Trebuchet's log.
    AppLog(Vec<Arc<LogEvent>>),
}

/// Replies must not wait behind a burst of log lines.
enum ConsoleMsg {
    /// The answer of `ListPlayers` (`None`: it failed) for the run that started at `started`.
    Players { instance: usize, started: Option<DateTime<Utc>>, names: Option<Vec<String>> },
    /// A command could not be sent.
    SendFailed { instance: usize, message: String },
}

/// The consoles and what they listen to (`ConsolePanel`).
pub struct ConsoleView {
    consoles: Vec<InstanceConsole>,
    /// The console shown in the panel (`SelectedConsole`).
    selected: usize,
    /// The user chose a console: no more automatic selection of a running one.
    user_selected: bool,
    events: Option<broadcast::Receiver<LauncherEvent>>,
    logs: mpsc::Sender<LogMsg>,
    incoming: mpsc::Receiver<LogMsg>,
    batch: std::vec::IntoIter<Arc<LogEvent>>,
    sender: mpsc::Sender<ConsoleMsg>,
    receiver: mpsc::Receiver<ConsoleMsg>,
    /// Kept for as long as the console lives: dropping it ends the subscription.
    _log: Option<LogSubscription>,
    offline: OfflineLogs,
    offline_sink: Option<LogLineSink>,
    /// Repaints the window when lines come from another thread.
    repaint: Arc<OnceLock<egui::Context>>,
    last_pass: Option<u64>,
    log_frame: Option<u64>,
    save_check: Option<(u64, u64)>,
    save_paths: SavePaths,
    sample_ready: bool,
}

impl Default for ConsoleView {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        let (logs, incoming) = mpsc::channel();
        Self {
            consoles: Vec::new(),
            selected: 0,
            user_selected: false,
            events: None,
            sender,
            receiver,
            logs,
            incoming,
            batch: Vec::new().into_iter(),
            _log: None,
            offline: OfflineLogs::default(),
            offline_sink: None,
            repaint: Arc::default(),
            last_pass: None,
            log_frame: None,
            save_check: None,
            save_paths: SavePaths::default(),
            sample_ready: false,
        }
    }
}

impl ConsoleView {
    /// Shows Trebuchet's own log in the consoles (`InternalLogSink.LogReceived`): the kept events now, then every
    /// batch. Call once, with the log of the app (`AppLogging.memory`).
    pub fn attach_log(&mut self, log: &InMemoryLog) {
        let _ = self.logs.send(LogMsg::AppLog(log.last_logs()));
        let sender = self.logs.clone();
        let repaint = Arc::clone(&self.repaint);
        self._log = Some(log.subscribe(move |batch| {
            // Never wait here: the logging thread must not hang on the window.
            let _ = sender.send(LogMsg::AppLog(batch.to_vec()));
            if let Some(ctx) = repaint.get() {
                ctx.request_repaint();
            }
        }));
    }

    fn console(&self, instance: usize) -> Option<&InstanceConsole> {
        self.consoles.get(instance)
    }

    fn console_mut(&mut self, instance: usize) -> Option<&mut InstanceConsole> {
        self.consoles.get_mut(instance)
    }

    /// At least one console, one per instance and one per server the launcher knows (`AdjustConsoleListIfNeeded`).
    fn ensure(&mut self, count: usize, history_len: usize) {
        let count = count.max(1);
        while self.consoles.len() < count {
            let instance = self.consoles.len();
            self.consoles.push(InstanceConsole::new(instance, history_len));
        }
    }

    /// The user chose a console (`Select`).
    fn select(&mut self, instance: usize, l: crate::i18n::Lang) {
        if let Some(console) = self.console(instance) {
            tracing::info!("Opening console {}", console.label(l));
            self.user_selected = true;
            self.selected = instance;
        }
    }

    fn sink(&mut self) -> LogLineSink {
        if let Some(sink) = &self.offline_sink {
            return Arc::clone(sink);
        }
        let sender = self.logs.clone();
        let repaint = Arc::clone(&self.repaint);
        let sink: LogLineSink = Arc::new(move |line| {
            let _ = sender.send(LogMsg::ServerLine(line));
            if let Some(ctx) = repaint.get() {
                ctx.request_repaint();
            }
        });
        self.offline_sink = Some(Arc::clone(&sink));
        sink
    }

    fn route_server_line(&mut self, line: &GameLogLine) {
        if let Some(console) = line.instance.and_then(|i| usize::try_from(i).ok()).and_then(|i| self.console_mut(i)) {
            console.push_server_line(line);
        }
    }

    /// Route at most one event, keeping the rest of a batch for the next pass.
    fn next_log(&mut self) -> bool {
        if self.batch.len() == 0 {
            match self.incoming.try_recv() {
                Ok(LogMsg::ServerLine(line)) => {
                    self.route_server_line(&line);
                    return true;
                }
                Ok(LogMsg::AppLog(events)) => self.batch = events.into_iter(),
                Err(_) => return false,
            }
        }
        let Some(event) = self.batch.next() else { return true };
        match lines::route_event(&event) {
            EventRoute::Everyone { line, steam } => {
                self.consoles.iter_mut().for_each(|console| console.push_trebuchet(&line, steam));
            }
            EventRoute::Instance { instance, line } => {
                if let Some(console) = self.console_mut(instance) {
                    console.push_instance_event(&line);
                }
            }
            EventRoute::Skip => {}
        }
        true
    }

    fn next_launcher(&mut self) -> bool {
        let Some(receiver) = &mut self.events else { return false };
        match receiver.try_recv() {
            Ok(LauncherEvent::ServerLog(line)) => self.route_server_line(&line),
            Ok(LauncherEvent::Rcon(entry)) => {
                let instance = entry.instance.and_then(|i| usize::try_from(i).ok());
                if let Some(console) = instance.and_then(|i| self.console_mut(i)) {
                    console.push_rcon(&entry);
                }
            }
            Ok(_) => {}
            Err(broadcast::error::TryRecvError::Empty) => return false,
            Err(broadcast::error::TryRecvError::Lagged(missed)) => {
                tracing::debug!("The console missed {missed} launcher events");
            }
            Err(broadcast::error::TryRecvError::Closed) => {
                self.events = None;
                return false;
            }
        }
        true
    }

    fn drain_frame(&mut self, frame: u64, budget: Duration) {
        // A discarded layout pass must not spend the same frame's budget again.
        if self.log_frame != Some(frame) {
            self.log_frame = Some(frame);
            self.drain_logs(budget);
        }
    }

    /// Give both sources a turn even when one is continuously busy.
    fn drain_logs(&mut self, budget: Duration) {
        let start = Instant::now();
        while self.next_launcher() | self.next_log() {
            if start.elapsed() >= budget {
                if let Some(ctx) = self.repaint.get() {
                    ctx.request_repaint();
                }
                break;
            }
        }
    }

    /// What came from other threads.
    fn drain_messages(&mut self) {
        while let Ok(message) = self.receiver.try_recv() {
            match message {
                ConsoleMsg::Players { instance, started, names } => {
                    let Some(console) = self.console_mut(instance) else { continue };
                    let Some(query) = console.process.as_ref().filter(|p| p.started == started).map(|p| p.players)
                    else {
                        continue;
                    };
                    let success = names.is_some();
                    if let Some(names) = names {
                        console.players.replace_all(names);
                    }
                    console.sync.finish(Instant::now(), success, query, console.players.len());
                }
                ConsoleMsg::SendFailed { instance, message } => {
                    if let Some(console) = self.console_mut(instance) {
                        console.push_console(lines::failure_line(&message));
                    }
                }
            }
        }
    }
}

/// Keeps the consoles up to date and shows the pop-out windows; once per frame, whoever calls it.
pub fn background(ctx: &egui::Context, s: &mut AppState) {
    let pass = ctx.cumulative_pass_nr_for(egui::ViewportId::ROOT);
    if s.console.last_pass == Some(pass) {
        return;
    }
    s.console.last_pass = Some(pass);
    let _ = s.console.repaint.set(ctx.clone());
    crate::profile_menu::background(ctx, s);
    update(s, ctx.cumulative_frame_nr());
    popup::show_windows(ctx, s);
}

/// `TickPanel` and the log events of `MixedConsoleViewModel`, every frame.
fn update(s: &mut AppState, frame: u64) {
    let handle = s.handle();
    let snapshot: Arc<LauncherSnapshot> = handle.as_ref().map(|h| h.snapshot()).unwrap_or_default();
    let count = s.instance_count().max(snapshot.servers.len());
    s.console.ensure(count, s.store.ui.console_history.len());
    if s.sample {
        sample::update(s);
        return;
    }
    if s.console.events.is_none()
        && let Some(handle) = &handle
    {
        s.console.events = Some(handle.subscribe_events());
    }
    s.console.drain_messages();
    s.console.drain_frame(frame, LOG_BUDGET);

    let now = Instant::now();
    let check = (snapshot.ticks, s.store.config_version);
    if s.console.save_check != Some(check) {
        let config_changed = s.console.save_check.is_none_or(|(_, version)| version != check.1);
        s.console.save_check = Some(check);
        resolve_saves(s, config_changed);
    }
    follow_processes(s, &snapshot);

    // Logs of the stopped servers, once the launcher attached the running ones.
    if handle.is_none() || snapshot.ticks >= OFFLINE_LOG_TICKS {
        let sink = s.console.sink();
        let _runtime = s.rt.enter();
        let view = &mut s.console;
        for console in &mut view.consoles {
            let log = console.save.as_ref().and_then(|save| save.game_log.clone());
            console.offline_log =
                view.offline.update(console.instance, console.process.is_some(), log.as_deref(), &sink);
        }
    }

    // The first running server, until the user chose a console.
    let view = &mut s.console;
    if !view.user_selected
        && view.console(view.selected).is_none_or(|c| c.process.is_none())
        && let Some(running) = view.consoles.iter().position(|c| c.process.is_some())
    {
        view.selected = running;
    }

    if let Some(handle) = handle {
        sync_players(s, &handle, now);
    }
}

/// A tick checks just the common directory for external additions, removals and renames.
#[derive(Default)]
struct SavePaths {
    root: PathBuf,
    modified: Option<std::time::SystemTime>,
    references: Vec<String>,
    configured: i32,
}

impl SavePaths {
    fn changed(
        &mut self,
        root: &std::path::Path,
        modified: Option<std::time::SystemTime>,
        config: &trebuchet_data::Config,
    ) -> bool {
        if self.root == root
            && self.modified == modified
            && self.configured == config.server_instance_count
            && self.references == config.selected_server_profiles
        {
            return false;
        }
        self.root = root.to_path_buf();
        self.modified = modified;
        self.configured = config.server_instance_count;
        self.references.clone_from(&config.selected_server_profiles);
        true
    }
}

/// The save of each configured instance (`ResolveGameLogPath`, `ResolveIniPath`).
fn resolve_saves(s: &mut AppState, config_changed: bool) {
    // Building AppPaths also asks Windows for the user's folders. Reuse the root on plain ticks.
    let files = config_changed.then(|| AppFiles::new(&s.store.paths()));
    let root = files.as_ref().map_or(s.console.save_paths.root.as_path(), |f| f.server.base_folder());
    let modified = root.metadata().and_then(|m| m.modified()).ok();
    if !config_changed && modified == s.console.save_paths.modified {
        return;
    }
    let files = files.unwrap_or_else(|| AppFiles::new(&s.store.paths()));
    let config = &s.store.config;
    if !s.console.save_paths.changed(files.server.base_folder(), modified, config) {
        return;
    }
    let configured = config.server_instance_count.max(0) as usize;
    let mut resolved = std::collections::HashMap::new();
    for console in &mut s.console.consoles {
        let i = console.instance;
        console.save = if i < configured {
            resolved
                .entry(config.instance_profile(i))
                .or_insert_with(|| resolve_save(&files, config, i, configured))
                .clone()
        } else {
            None
        };
    }
}

fn resolve_save(
    files: &AppFiles,
    config: &trebuchet_data::Config,
    instance: usize,
    configured: usize,
) -> Option<SaveRef> {
    if instance >= configured {
        return None;
    }
    let name = files.server.try_resolve(config.instance_profile(instance))?;
    Some(SaveRef { folder: files.server.directory(&name), game_log: files.server.game_log(&name), name })
}

/// The INI file of an instance, looked up now.
fn ini_file_path(s: &AppState, instance: usize, file: IniFile) -> Option<PathBuf> {
    let files = AppFiles::new(&s.store.paths());
    let configured = s.store.config.server_instance_count.max(0) as usize;
    resolve_save(&files, &s.store.config, instance, configured).map(|save| ini::ini_path(&save.folder, file))
}

/// The server process of each console (`console.Process = …`, `RefreshLabel`). Title and RCon port are read from the
/// INI files of the save when a run begins, as the launcher does when it starts or attaches the server.
fn follow_processes(s: &mut AppState, snapshot: &LauncherSnapshot) {
    for console in &mut s.console.consoles {
        let server = snapshot.server(console.instance as i32);
        let process = server.and_then(|server| {
            let state = server.status.state?;
            let started = server.status.started_utc;
            let (title, rcon_port) = match &console.process {
                Some(known) if known.started == started => (known.title.clone(), known.rcon_port),
                _ => server_infos(console, server),
            };
            Some(ProcessInfo {
                state,
                pid: server.stats.as_ref().map_or(0, |stats| stats.pid),
                title,
                rcon_port,
                players: server.status.players,
                started,
            })
        });
        console.set_process(process);
    }
}

/// Server name and RCon port (0: no RCon) as the INI files of the save of the instance say.
fn server_infos(console: &InstanceConsole, server: &ServerSnapshot) -> (String, i32) {
    let fallback = || (server.status.server_name.clone(), 0);
    let Some(save) = &console.save else { return fallback() };
    match trebuchet_ini::read_server_infos(console.instance as i32, &save.folder) {
        Ok(infos) => (infos.title, infos.rcon_port),
        Err(e) => {
            tracing::debug!("Could not read the server infos of instance {}: {e}", console.instance);
            fallback()
        }
    }
}

/// `SyncPlayersAsync`: when the query counts other players than the log, RCon `ListPlayers` gives the real list.
fn sync_players(s: &mut AppState, handle: &trebuchet_launcher::LauncherHandle, now: Instant) {
    for console in &mut s.console.consoles {
        let Some(process) = &console.process else { continue };
        if process.state != ProcessState::Online || process.rcon_port <= 0 {
            continue;
        }
        if !console.sync.begin(now, process.players, console.players.len()) {
            continue;
        }
        let (instance, started) = (console.instance, process.started);
        let (sender, handle) = (s.console.sender.clone(), handle.clone());
        s.rt.spawn(async move {
            let request = handle.rcon(instance as i32, "ListPlayers".to_string());
            let names = match tokio::time::timeout(PlayerSyncSchedule::REQUEST_TIMEOUT, request).await {
                Ok(Ok(response)) if response.is_ok() => Some(parse_list_players(&response.response)),
                Ok(Ok(response)) => {
                    tracing::debug!("Could not list the players: {}", response.response);
                    None
                }
                Ok(Err(e)) => {
                    tracing::debug!("Could not list the players: {e}");
                    None
                }
                Err(_) => None,
            };
            let _ = sender.send(ConsoleMsg::Players { instance, started, names });
        });
    }
}

/// The send box (`OnSendCommand`, `Send`): the text goes to the history, then to the server with the chosen method;
/// the console shows `> command`, the answer comes as an RCon line.
fn send(s: &mut AppState, instance: usize) {
    let handle = s.handle();
    let sample = s.sample;
    let Some(console) = s.console.consoles.get_mut(instance) else { return };
    let text = std::mem::take(&mut console.command);
    if add_to_history(&mut s.store.ui.console_history, &text) {
        s.store.changed(File::Ui);
    }
    console.reset_history(s.store.ui.console_history.len());
    if text.is_empty() || !console.can_send() {
        return;
    }
    let command = command_for(console.method, &text);
    tracing::info!("Send {command}");
    console.push_console(lines::input_line(&command));
    if sample {
        return;
    }
    let sender = s.console.sender.clone();
    let failed = move |message: String| {
        let _ = sender.send(ConsoleMsg::SendFailed { instance, message: format!("RCON: {message}") });
    };
    let Some(handle) = handle else {
        failed(trebuchet_launcher::LauncherError::Stopped.to_string());
        return;
    };
    s.rt.spawn(async move {
        match handle.rcon(instance as i32, command).await {
            Ok(response) if !response.is_ok() => failed(response.response),
            Ok(_) => {}
            Err(e) => failed(e.to_string()),
        }
    });
}

/// Opens the pop-out window of a console (`PopOut`); remembered as bit 31 of its filter (`SetInstancePopup`).
fn pop_out(s: &mut AppState, instance: usize) {
    s.store.ui.set_instance_popup(instance, true);
    s.store.changed(File::Ui);
}

/// Closes the pop-out window: the console is shown in the panel again.
fn dock(s: &mut AppState, instance: usize) {
    s.store.ui.set_instance_popup(instance, false);
    s.store.changed(File::Ui);
}

/// Opens the `index`th tab of the console of `instance` for tests outside; false past the last tab.
#[cfg(test)]
pub(crate) fn select_tab_at(s: &mut AppState, instance: usize, index: usize) -> bool {
    let Some(tab) = Tab::all().nth(index) else { return false };
    select_tab(s, instance, tab);
    true
}

/// Opens a tab (`OnSelectTab`): an INI tab loads its file unless it holds unsaved changes.
fn select_tab(s: &mut AppState, instance: usize, tab: Tab) {
    let path = match tab {
        Tab::Ini(file) if !s.sample => Some(ini_file_path(s, instance, file)),
        _ => None,
    };
    let lang = s.lang;
    let Some(console) = s.console.console_mut(instance) else { return };
    if console.tab != tab {
        console.jump = true;
    }
    console.tab = tab;
    if let (Tab::Ini(file), Some(path)) = (tab, path) {
        console.ini[file.index()].load_if_clean(path, lang);
    }
}

/// Reload or Save of an INI tab.
fn ini_action(s: &mut AppState, instance: usize, file: IniFile, save: bool) {
    let lang = s.lang;
    if s.sample {
        if let Some(console) = s.console.console_mut(instance)
            && save
        {
            console.ini[file.index()].saved(lang);
        }
        return;
    }
    let path = ini_file_path(s, instance, file);
    let Some(console) = s.console.console_mut(instance) else { return };
    let tab = &mut console.ini[file.index()];
    if save {
        tab.save(path, lang);
    } else {
        tab.reload(path, lang);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Options;
    use instance::LogTab;
    use std::path::Path;
    use trebuchet_net::RconLogEntry;
    use trebuchet_support::logging::{BatchOptions, LogLevel};

    /// The app on sample data, with the fonts of the design for rendering.
    fn sample() -> (egui::Context, AppState) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let state = AppState::new(&Options { demo: true, ..Default::default() }, ctx.clone(), rt.handle().clone());
        std::mem::forget(rt);
        (ctx, state)
    }

    fn frame(ctx: &egui::Context, s: &mut AppState) {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| show(ui, s));
        // Headless: no renderer takes the font textures.
        output.textures_delta.clear();
    }

    fn started(seconds: i64) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(seconds, 0)
    }

    #[test]
    fn every_tab_and_the_pop_out_render_on_sample_data() {
        let (ctx, mut s) = sample();
        frame(&ctx, &mut s);
        assert_eq!(s.console.consoles.len(), s.demo.servers.len());
        assert_eq!(s.console.selected, 0, "the running server is selected");
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.set_theme(theme);
            for tab in Tab::all() {
                select_tab(&mut s, 0, tab);
                frame(&ctx, &mut s);
                frame(&ctx, &mut s);
            }
        }
        // Popped out: the panel shows the dock button, the console its window (embedded without a native backend).
        pop_out(&mut s, 0);
        assert!(s.store.ui.instance_popup(0));
        frame(&ctx, &mut s);
        dock(&mut s, 0);
        assert!(!s.store.ui.instance_popup(0));
        frame(&ctx, &mut s);
        // A stopped server: no process, nothing to send to.
        s.console.select(2, s.lang);
        frame(&ctx, &mut s);
        assert!(s.console.console(2).is_some_and(|c| c.process.is_none() && !c.can_send()));
        assert_eq!(s.console.selected, 2, "the user's choice stays");
    }

    #[test]
    fn sending_echoes_the_command_and_keeps_the_history() {
        let (ctx, mut s) = sample();
        frame(&ctx, &mut s);
        let console = &mut s.console.consoles[0];
        console.method = 1;
        console.command = "Restart in 10 minutes".into();
        send(&mut s, 0);
        let console = &s.console.consoles[0];
        assert!(console.command.is_empty());
        let last = console.log(LogTab::Console).lines().back().map(|l| l.text.clone());
        assert_eq!(last.as_deref(), Some("> broadcast Restart in 10 minutes"));
        assert_eq!(s.store.ui.console_history.last().map(String::as_str), Some("Restart in 10 minutes"));

        // A stopped server takes nothing, the text still goes to the history.
        s.console.consoles[2].command = "ListPlayers".into();
        let before = s.console.consoles[2].log(LogTab::Console).lines().len();
        send(&mut s, 2);
        assert_eq!(s.console.consoles[2].log(LogTab::Console).lines().len(), before);
        assert_eq!(s.store.ui.console_history.last().map(String::as_str), Some("ListPlayers"));
    }

    #[test]
    fn filters_and_ini_tabs_on_sample_data() {
        let (ctx, mut s) = sample();
        frame(&ctx, &mut s);
        assert!(s.store.ui.instance_filter(1, trebuchet_data::ui_config::ConsoleLogSource::Trebuchet));
        select_tab(&mut s, 1, Tab::Ini(IniFile::Game));
        let tab = &mut s.console.consoles[1].ini[IniFile::Game.index()];
        tab.text.push_str("ExtraKey=1\n");
        assert!(tab.is_dirty());
        ini_action(&mut s, 1, IniFile::Game, true);
        assert!(!s.console.consoles[1].ini[IniFile::Game.index()].is_dirty(), "sample data saves nothing, quietly");
    }

    #[test]
    fn unchanged_ticks_reuse_paths_until_the_directory_or_selection_changes() {
        let mut paths = SavePaths::default();
        let mut config = trebuchet_data::Config::default();
        let root = Path::new("servers");
        let stamp = Some(std::time::SystemTime::UNIX_EPOCH);
        assert!(paths.changed(root, stamp, &config));
        assert!(!paths.changed(root, stamp, &config));
        config.set_instance_profile(0, "trebuchet://servers/A");
        assert!(paths.changed(root, stamp, &config));
        assert!(!paths.changed(root, stamp, &config));
        config.server_instance_count += 1;
        assert!(paths.changed(root, stamp, &config));
        assert!(paths.changed(root, None, &config));
        assert!(paths.changed(Path::new("moved"), None, &config));
    }

    #[test]
    fn launcher_lines_reach_their_console() {
        let mut view = ConsoleView::default();
        view.ensure(2, 0);
        let (handle, channels) = trebuchet_launcher::handle::handle_channels();
        view.events = Some(handle.subscribe_events());
        let line = |instance| {
            GameLogLine::from_line(
                "[2026.11.30-14.02.11:000][  0]LogNet: Join succeeded: Valeria",
                instance,
                Path::new("ConanSandbox.log"),
            )
        };
        for event in [
            LauncherEvent::ServerLog(Arc::new(line(Some(1)))),
            LauncherEvent::ServerLog(Arc::new(line(Some(7)))),
            LauncherEvent::ServerLog(Arc::new(line(None))),
            LauncherEvent::Rcon(Arc::new(RconLogEntry {
                instance: Some(1),
                id: 2,
                message: "ok".into(),
                is_error: false,
            })),
            LauncherEvent::StateChanged,
        ] {
            channels.events.send(event).expect("listener");
        }
        view.drain_logs(Duration::MAX);
        assert_eq!(view.consoles[1].log(LogTab::Console).lines().len(), 2);
        assert_eq!(view.consoles[1].log(LogTab::Players).lines().len(), 1);
        assert!(view.consoles[0].log(LogTab::Console).lines().is_empty());
        drop(channels);
        drop(handle);
        view.drain_logs(Duration::MAX);
        assert!(view.events.is_none(), "a closed launcher is let go");
    }

    #[test]
    fn trebuchet_log_reaches_every_console() {
        let log =
            InMemoryLog::with_options(BatchOptions { time_limit: Duration::from_millis(20), ..Default::default() });
        log.push(Arc::new(LogEvent::new(LogLevel::Information, Some("trebuchet_app::app"), "Starting")));
        assert!(log.flush(Duration::from_secs(5)));
        let mut view = ConsoleView::default();
        view.attach_log(&log);
        view.ensure(2, 0);
        log.push(Arc::new(LogEvent::new(LogLevel::Warning, Some("trebuchet_steam::backend"), "Steam is slow")));
        assert!(log.flush(Duration::from_secs(5)));
        view.drain_logs(Duration::MAX);
        for console in &view.consoles {
            assert_eq!(console.log(LogTab::Trebuchet).lines().len(), 2);
            assert_eq!(console.log(LogTab::Console).lines().len(), 2);
            assert_eq!(console.log(LogTab::Steam).lines().len(), 1);
        }
    }

    #[test]
    fn log_budget_preserves_batches_and_gives_both_sources_a_turn() {
        let mut view = ConsoleView::default();
        view.ensure(1, 0);
        let (handle, channels) = trebuchet_launcher::handle::handle_channels();
        view.events = Some(handle.subscribe_events());
        let event = Arc::new(LogEvent::new(LogLevel::Information, Some("trebuchet_app::app"), "Starting"));
        view.logs.send(LogMsg::AppLog(vec![event; 3])).unwrap();
        for id in 0..3 {
            channels
                .events
                .send(LauncherEvent::Rcon(Arc::new(RconLogEntry {
                    instance: Some(0),
                    id,
                    message: "ok".into(),
                    is_error: false,
                })))
                .unwrap();
        }
        view.drain_frame(1, Duration::ZERO);
        view.drain_frame(1, Duration::MAX);
        assert_eq!(view.batch.len(), 2);
        assert_eq!(view.consoles[0].log(LogTab::Console).lines().len(), 2);
        view.drain_frame(2, Duration::MAX);
        assert_eq!(view.consoles[0].log(LogTab::Console).lines().len(), 6);
    }

    #[test]
    fn player_answers_and_send_failures() {
        let mut view = ConsoleView::default();
        view.ensure(1, 0);
        view.consoles[0].set_process(Some(ProcessInfo {
            state: ProcessState::Online,
            pid: 1,
            title: String::new(),
            rcon_port: 25_575,
            players: 2,
            started: started(10),
        }));
        assert!(view.consoles[0].sync.begin(Instant::now(), 2, 0));
        let event = Arc::new(LogEvent::new(LogLevel::Information, Some("trebuchet_app::app"), "Starting"));
        view.logs.send(LogMsg::AppLog(vec![event; 100])).unwrap();
        view.drain_logs(Duration::ZERO);
        let names = Some(vec!["Conan".to_string(), "Valeria".to_string()]);
        let _ = view.sender.send(ConsoleMsg::Players { instance: 0, started: started(9), names: names.clone() });
        view.drain_messages();
        assert!(view.consoles[0].players.is_empty(), "the answer of an older run is dropped");
        let _ = view.sender.send(ConsoleMsg::Players { instance: 0, started: started(10), names });
        let _ = view.sender.send(ConsoleMsg::SendFailed { instance: 0, message: "RCON: refused".into() });
        view.drain_messages();
        assert_eq!(view.consoles[0].players.online_label(), "2: Conan, Valeria");
        let last = view.consoles[0].log(LogTab::Console).lines().back().map(|l| l.text.clone());
        assert_eq!(last.as_deref(), Some("RCON: refused"));
    }
}
