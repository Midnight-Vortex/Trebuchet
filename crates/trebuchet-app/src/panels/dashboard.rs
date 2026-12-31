//! Dashboard: totals, the game client and one card per server instance (`DashboardPanel`, `ServerInstanceDashboard`,
//! `ClientInstanceDashboard` of the original). The cards show the launcher's snapshot (refreshed with every tick) and
//! send the buttons to the launcher; with sample data they show the sample servers.

use crate::app::{AppEvent, AppState};
use crate::demo::{self, ServerState};
use crate::dialogs::DelayRequest;
use crate::i18n::{Lang, LangExt};
use crate::store::File;
use crate::theme::{self, Palette};
use crate::widgets::{
    self, Kind, Tone, button, button_enabled, caps, field, icon_button, pill, stat_tile, status_card,
};
use chrono::{DateTime, Local, Utc};
use egui::{Align, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use egui_phosphor::regular as icon;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};
use trebuchet_data::config::is_same_reference;
use trebuchet_data::files::{ProfileKind, ProfileRef, ProfileStore};
use trebuchet_data::{ClientProfile, ServerProfile};
use trebuchet_launcher::start_analysis::{LogPause, StartLog, StartReport, seconds};
use trebuchet_launcher::{LauncherSnapshot, ProcessState};

/// Samples of the load kept for the sparklines.
const HISTORY: usize = 40;
/// External edits are picked up while the dashboard stays open.
const PROFILE_REFRESH: Duration = Duration::from_secs(10);

/// What the dashboard keeps between frames.
#[derive(Default)]
pub struct DashView {
    /// CPU (percent) and memory (bytes) per instance; the client is `-1`.
    cpu: HashMap<i32, VecDeque<f32>>,
    ram: HashMap<i32, VecDeque<f32>>,
    seen_tick: u64,
    /// Map, name and ports of the server saves, read again after a few seconds.
    saves: HashMap<String, (Instant, Option<SaveInfo>)>,
    /// Saves and mod lists the settings name, resolved on the disk (`Resolve`, `ResolveModList`): again after a few
    /// seconds, at once when the settings changed. Drawing must not look at the disk every frame.
    resolved: HashMap<String, (Instant, Option<String>)>,
    resolved_version: u64,
    last_frame: Option<u64>,
    selected_entries: Vec<String>,
    /// The workshop mods of the mod lists the cards show, read again after a few seconds.
    list_mods: HashMap<String, (Instant, Vec<u64>)>,
}

impl DashView {
    /// Other panels edit profiles without changing the settings. Refresh when returning from them.
    fn begin_frame(&mut self, frame: u64, version: u64, entries: &[String]) {
        if self.resolved_version != version || self.last_frame.is_some_and(|last| frame > last + 1) {
            self.resolved_version = version;
            self.resolved.clear();
            self.saves.clear();
            self.list_mods.clear();
        }
        self.last_frame = Some(frame);
        // A workshop request can also finish while the dashboard is visible.
        if self.selected_entries != entries {
            self.selected_entries = entries.to_vec();
            self.list_mods.clear();
        }
    }
}

/// The workshop mods of the mod list `uri`.
fn list_mods(view: &mut DashView, files: &trebuchet_data::files::AppFiles, uri: &str) -> Vec<u64> {
    if let Some((at, ids)) = view.list_mods.get(uri)
        && at.elapsed() < PROFILE_REFRESH
    {
        return ids.clone();
    }
    let ids = files.resolve_mod_list(uri).map(|r| files.mods_from_list(&r)).unwrap_or_default();
    view.list_mods.insert(uri.to_string(), (Instant::now(), ids.clone()));
    ids
}

/// The mods of `ids` that need a download by what Steam said last (`HasModListUpdates`, also a mod that was just
/// added and is missing): an update, missing or damaged, and a file on the workshop to get.
fn outdated_of(details: &HashMap<u64, trebuchet_steam::PublishedMod>, ids: &[u64]) -> Vec<u64> {
    ids.iter()
        .copied()
        .filter(|id| {
            details
                .get(id)
                .is_some_and(|d| d.has_workshop_file && d.status.status != trebuchet_steam::UgcStatus::UpToDate)
        })
        .collect()
}

/// A cached reference, or `resolve` when the entry expired.
fn cached(view: &mut DashView, key: String, resolve: impl FnOnce() -> Option<String>) -> Option<String> {
    if let Some((at, value)) = view.resolved.get(&key)
        && at.elapsed() < PROFILE_REFRESH
    {
        return value.clone();
    }
    let value = resolve();
    view.resolved.insert(key, (Instant::now(), value.clone()));
    value
}

#[derive(Clone)]
struct SaveInfo {
    server_name: String,
    map: String,
    ports: (i32, i32, i32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunState {
    Stopped,
    Starting,
    Online,
    Stopping,
    Crashed,
}

impl RunState {
    fn running(self) -> bool {
        matches!(self, Self::Starting | Self::Online | Self::Stopping)
    }
}

struct Countdown {
    restart: bool,
    automatic: bool,
    remaining: Duration,
}

/// One server card.
struct ServerRow {
    instance: usize,
    title: String,
    map: String,
    state: RunState,
    players: i32,
    max_players: i32,
    uptime: Option<Duration>,
    cpu: Vec<f32>,
    ram: Option<u64>,
    ports: (i32, i32, i32),
    countdown: Option<Countdown>,
    sequence: Option<(usize, usize)>,
    update: bool,
    paused_until: Option<DateTime<Utc>>,
    next_restart: Option<DateTime<Utc>>,
    installed: bool,
    save: Option<usize>,
    modlist: Option<usize>,
    /// Where the last start of the server went.
    start: Option<std::sync::Arc<StartReport>>,
}

/// The game client.
struct ClientRow {
    running: bool,
    uptime: Option<Duration>,
    cpu: Vec<f32>,
    ram: Vec<f32>,
    peak: Option<u64>,
    pid: Option<u32>,
    save: Option<usize>,
    modlist: Option<usize>,
    update: bool,
}

/// A profile to choose: its name and its reference in the settings.
#[derive(Clone)]
struct Choice {
    label: String,
    uri: String,
}

struct Model {
    servers: Vec<ServerRow>,
    client: ClientRow,
    client_saves: Vec<Choice>,
    server_saves: Vec<Choice>,
    lists: Vec<Choice>,
    outdated_mods: usize,
    server_update: bool,
    steam_busy: bool,
    /// `TaskBlocker.CanDownloadMods`: Steam idle, no server and not the game running.
    can_download_mods: bool,
    /// `TaskBlocker.CanDownloadServer`: Steam idle and no server running.
    can_download_server: bool,
}

/// What a button asks for.
enum Act {
    Launch(usize),
    Close(usize),
    Restart(usize),
    Pause(usize, bool),
    Resume(usize),
    Kill(usize),
    Cancel(usize),
    Postpone(usize, bool),
    CopyInfo(usize),
    UpdateInstance(usize),
    /// The mods of the game's mod list (`ClientInstanceDashboard.UpdateModsCommand`).
    UpdateClientMods,
    LaunchAll,
    CloseAll,
    KillAll,
    Verify,
    UpdateMods,
    UpdateServers,
    ClientLaunch(bool),
    ClientKill,
    ServerSave(usize, usize),
    ServerList(usize, usize),
    ClientSave(usize),
    ClientList(usize),
}

pub fn show(ui: &mut Ui, s: &mut AppState) {
    let l = s.lang;
    let model = if s.sample {
        sample_model(s)
    } else {
        let entries = s.mod_lists.profile.as_ref().map_or(&[][..], |p| p.modlist.as_slice());
        s.dash.begin_frame(ui.ctx().cumulative_frame_nr(), s.store.config_version, entries);
        real_model(s)
    };
    let mut acts: Vec<Act> = Vec::new();

    tiles(ui, l, &model);
    ui.add_space(12.0);
    if s.client_ready() {
        widgets::section_header(
            ui,
            l.t("Spiel", "Game"),
            Some(l.t("Conan Exiles auf diesem PC", "Conan Exiles on this PC")),
            |_| {},
        );
        client_card(ui, s, &model, &mut acts);
        ui.add_space(12.0);
    }
    if !model.servers.is_empty() {
        let subtitle = match l {
            Lang::De => format!("{} Instanzen", model.servers.len()),
            Lang::En | Lang::Fr => format!("{} instances", model.servers.len()),
        };
        let (can_mods, can_server) = (model.can_download_mods, model.can_download_server);
        widgets::section_header(ui, l.t("Server-Instanzen", "Server instances"), Some(&subtitle), |ui| {
            let mut enabled_icon = |ui: &mut Ui, enabled: bool, glyph: &str, tip: &str, act: Act| {
                if ui.add_enabled_ui(enabled, |ui| icon_button(ui, glyph, tip)).inner.clicked() {
                    acts.push(act);
                }
            };
            enabled_icon(ui, can_mods, icon::CHECK_CIRCLE, l.tr("VerifyFiles"), Act::Verify);
            enabled_icon(ui, can_server, icon::CLOUD_ARROW_DOWN, l.tr("UpdateServers"), Act::UpdateServers);
            // `UpdateAllModsCommand`: every mod the game and the servers use; stands out when one needs an update.
            let any_update = model.outdated_mods > 0;
            let kind = if any_update { Kind::Primary } else { Kind::Secondary };
            if button_enabled(ui, kind, Some(icon::ARROWS_CLOCKWISE), l.tr("UpdateAllMods"), can_mods).clicked() {
                acts.push(Act::UpdateMods);
            }
            ui.add_space(6.0);
            if button(ui, Kind::Danger, Some(icon::SKULL), l.tr("KillAll")).clicked() {
                acts.push(Act::KillAll);
            }
            if button(ui, Kind::Secondary, Some(icon::STOP), l.t("Alle schließen", "Close all")).clicked() {
                acts.push(Act::CloseAll);
            }
            if button_enabled(ui, Kind::Secondary, Some(icon::PLAY), l.tr("LaunchAll"), can_server).clicked() {
                acts.push(Act::LaunchAll);
            }
        });
        ui.add_space(4.0);
        let cols = if ui.available_width() > 1050.0 { 2 } else { 1 };
        let show_load = s.store.ui.display_process_performance;
        ui.columns(cols, |columns| {
            for (i, row) in model.servers.iter().enumerate() {
                let col = &mut columns[i % cols];
                server_card(col, l, row, &model, show_load, &mut acts);
                col.add_space(4.0);
            }
        });
    }
    for act in acts {
        run(s, &model, act);
    }
}

fn tiles(ui: &mut Ui, l: Lang, model: &Model) {
    let online = model.servers.iter().filter(|x| x.state == RunState::Online).count();
    let starting = model.servers.iter().filter(|x| x.state == RunState::Starting).count();
    let crashed = model.servers.iter().filter(|x| x.state == RunState::Crashed).count();
    let players: i32 = model.servers.iter().map(|x| x.players).sum();
    let slots: i32 = model.servers.iter().map(|x| x.max_players).sum();
    let next = model
        .servers
        .iter()
        .filter_map(|x| {
            x.countdown
                .as_ref()
                .map(|c| Utc::now() + chrono::Duration::from_std(c.remaining).unwrap_or_default())
                .or(x.next_restart)
                .map(|t| (t, x.instance))
        })
        .min();
    let cols = if ui.available_width() > 1000.0 { 4 } else { 2 };
    let tiles: [(&str, Tone, &str, String, String); 4] = [
        (
            icon::HARD_DRIVES,
            Tone::Success,
            l.t("Server online", "Servers online"),
            format!("{online} / {}", model.servers.len()),
            match l {
                Lang::De => format!("{starting} startet · {crashed} abgestürzt"),
                Lang::En | Lang::Fr => format!("{starting} starting · {crashed} crashed"),
            },
        ),
        (
            icon::USERS,
            Tone::Info,
            l.t("Spieler", "Players"),
            format!("{players} / {slots}"),
            l.t("auf allen Instanzen", "on all instances").to_owned(),
        ),
        (
            icon::PUZZLE_PIECE,
            Tone::Warning,
            l.t("Updates", "Updates"),
            model.outdated_mods.to_string(),
            if model.server_update {
                l.t("Mods · Server-Update verfügbar", "mods · server update available").to_owned()
            } else {
                l.t("Mods zu laden", "mods to download").to_owned()
            },
        ),
        (
            icon::CLOCK_COUNTDOWN,
            Tone::Accent,
            l.t("Nächster Neustart", "Next restart"),
            next.map_or_else(|| "–".into(), |(t, _)| t.with_timezone(&Local).format("%H:%M").to_string()),
            next.map_or_else(String::new, |(_, i)| format!("{} {i}", l.t("Instanz", "Instance"))),
        ),
    ];
    ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
    for row in tiles.chunks(cols) {
        ui.columns(cols, |columns| {
            for (col, (glyph, tone, label, value, sub)) in columns.iter_mut().zip(row) {
                stat_tile(col, glyph, *tone, label, value, sub);
            }
        });
    }
}

fn client_card(ui: &mut Ui, s: &mut AppState, model: &Model, acts: &mut Vec<Act>) {
    let l = s.lang;
    let p = Palette::current(ui.ctx());
    let c = &model.client;
    let edge = if c.running { p.success } else { p.neutral };
    status_card(ui, edge, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::icon_tile(ui, icon::GAME_CONTROLLER, p.accent, 52.0);
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Conan Exiles").font(theme::bold(18.0)).color(p.text));
                    widgets::chip(ui, Tone::Accent, s.edition.display_name());
                    if c.running {
                        pill(ui, Tone::Success, l.t("Läuft", "Running"), false);
                    } else {
                        pill(ui, Tone::Neutral, l.t("Läuft nicht", "Not running"), false);
                    }
                    if c.update {
                        widgets::chip(ui, Tone::Warning, &format!("{}  {}", icon::ARROW_LINE_DOWN, l.tr("Update")));
                    }
                });
                let path = if s.sample {
                    r"D:\SteamLibrary\steamapps\common\Conan Exiles".to_string()
                } else {
                    s.store.config.client_path.clone()
                };
                ui.label(
                    RichText::new(format!("{}  {path}", icon::FOLDER)).font(theme::regular(12.0)).color(p.text_muted),
                );
            });
        });
        if s.store.ui.display_process_performance {
            ui.add_space(8.0);
            client_load(ui, l, c);
        }
        ui.add_space(10.0);
        let narrow = ui.available_width() < 1000.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            field(ui, l.t("Spiel-Speicherstand", "Game save"), |ui| {
                let mut index = c.save.unwrap_or(usize::MAX);
                if choice_combo(ui, "client-save", &model.client_saves, &mut index, 220.0, !c.running) {
                    acts.push(Act::ClientSave(index));
                }
            });
            field(ui, l.t("Mod-Liste", "Mod list"), |ui| {
                let mut index = c.modlist.unwrap_or(usize::MAX);
                if choice_combo(ui, "client-mods", &model.lists, &mut index, 220.0, !c.running) {
                    acts.push(Act::ClientList(index));
                }
            });
            field(ui, "BattlEye", |ui| {
                ui.horizontal(|ui| {
                    ui.set_height(32.0);
                    widgets::toggle(ui, &mut s.client.battleye);
                })
            });
            if !narrow {
                ui.with_layout(Layout::right_to_left(Align::Max), |ui| client_actions(ui, l, c, model, acts));
            }
        });
        if narrow {
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| client_actions(ui, l, c, model, acts));
        }
    });
}

/// CPU, memory, peak and uptime of the game client (`ProcessStatsLight`).
fn client_load(ui: &mut Ui, l: Lang, c: &ClientRow) {
    let p = Palette::current(ui.ctx());
    if !c.running {
        ui.label(
            RichText::new(format!(
                "{}  {}",
                icon::PULSE,
                l.t("Die Auslastung erscheint, sobald das Spiel läuft.", "The load shows as soon as the game runs.")
            ))
            .font(theme::regular(12.0))
            .color(p.text_muted),
        );
        return;
    }
    let dash = || "–".to_owned();
    let w = (ui.available_width() - 30.0) / 4.0;
    ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let value = c.cpu.last().map(|v| format!("{v:.0} %")).unwrap_or_else(dash);
        metric(ui, w, icon::CPU, l.tr("CPU_CentralProcessorUnit"), &value, |ui| {
            widgets::sparkline(ui, &c.cpu, p.accent, vec2(w - 8.0, 22.0));
        });
        let value = c.ram.last().map(|b| l.size(*b as u64)).unwrap_or_else(dash);
        metric(ui, w, icon::MEMORY, l.tr("Memory"), &value, |ui| {
            widgets::sparkline_tight(ui, &c.ram, p.info, vec2(w - 8.0, 22.0));
        });
        let value = c.peak.map(|b| l.size(b)).unwrap_or_else(dash);
        metric(ui, w, icon::ARROW_LINE_DOWN, l.tr("Peak"), &value, |ui| {
            if let (Some(now), Some(peak)) = (c.ram.last(), c.peak) {
                widgets::progress(ui, *now / peak.max(1) as f32, p.warning, w - 8.0);
            }
        });
        let value = c.uptime.map(|d| demo::duration(l, (d.as_secs() / 60) as u32)).unwrap_or_else(dash);
        metric(ui, w, icon::CLOCK, l.tr("Uptime"), &value, |ui| {
            if let Some(pid) = c.pid {
                ui.label(
                    RichText::new(format!("{} {pid}", l.tr("PID_ProcessID")))
                        .font(theme::regular(11.5))
                        .color(p.text_muted),
                );
            }
        });
    });
}

fn client_actions(ui: &mut Ui, l: Lang, c: &ClientRow, model: &Model, acts: &mut Vec<Act>) {
    if c.running {
        if button(ui, Kind::Danger, Some(icon::SKULL), l.tr("Kill")).clicked() {
            acts.push(Act::ClientKill);
        }
    } else {
        let can = !model.steam_busy;
        if button_enabled(ui, Kind::Primary, Some(icon::PLAY), l.t("Spiel starten", "Launch game"), can).clicked() {
            acts.push(Act::ClientLaunch(false));
        }
        if button_enabled(
            ui,
            Kind::Secondary,
            Some(icon::PLUGS_CONNECTED),
            l.t("Starten & verbinden", "Launch & connect"),
            can,
        )
        .clicked()
        {
            acts.push(Act::ClientLaunch(true));
        }
        if c.update
            && button_enabled(
                ui,
                Kind::Secondary,
                Some(icon::DOWNLOAD_SIMPLE),
                l.tr("UpdateMods"),
                model.can_download_mods,
            )
            .clicked()
        {
            acts.push(Act::UpdateClientMods);
        }
    }
}

fn state_tone(state: RunState) -> (Tone, bool) {
    match state {
        RunState::Online => (Tone::Success, false),
        RunState::Starting => (Tone::Warning, true),
        RunState::Stopping => (Tone::Warning, true),
        RunState::Stopped => (Tone::Neutral, false),
        RunState::Crashed => (Tone::Danger, false),
    }
}

fn state_label(l: Lang, state: RunState) -> &'static str {
    match state {
        RunState::Online => "Online",
        RunState::Starting => l.t("Startet", "Starting"),
        RunState::Stopping => l.t("Stoppt", "Stopping"),
        RunState::Stopped => l.t("Gestoppt", "Stopped"),
        RunState::Crashed => l.t("Abgestürzt", "Crashed"),
    }
}

/// The parts of the last start of a server, for the hover text of its start time.
fn start_details(l: Lang, report: &StartReport) -> String {
    let mut lines = Vec::new();
    if let Some(prepare) = report.prepare {
        lines.push(format!(
            "{}: {}",
            l.t("Trebuchet (Update-Prüfung, INI, Skripte)", "Trebuchet (update check, INI, scripts)"),
            seconds(prepare)
        ));
    }
    lines.push(format!("{}: {}", l.t("Server bis online", "Server until online"), seconds(report.to_online)));
    match &report.log {
        Some(StartLog { engine, map, paks, pauses, .. }) => {
            if let Some(engine) = engine {
                lines.push(format!("  {}: {}", l.t("Engine und Mods", "Engine and mods"), seconds(*engine)));
            }
            if let Some(map) = map {
                lines.push(format!("  {}: {}", l.t("Karte laden", "Loading the map"), seconds(*map)));
            }
            lines.push(format!("  {}: {paks}", l.t("Pak-Dateien", "Pak files")));
            if !pauses.is_empty() {
                lines.push(String::new());
                lines.push(l.t("Längste Pausen im Server-Log:", "Longest pauses in the server log:").to_string());
                for LogPause { took, next } in pauses {
                    lines.push(format!("  {}  {} {next}", seconds(*took), l.t("vor", "before")));
                }
            }
        }
        None => lines.push(l.t("Kein Server-Log zu diesem Start", "No server log of this start").to_string()),
    }
    lines.join("\n")
}

/// A start as the demo shows it.
fn demo_start_report() -> std::sync::Arc<StartReport> {
    std::sync::Arc::new(StartReport {
        prepare: Some(Duration::from_millis(2_400)),
        to_online: Duration::from_secs(148),
        log: Some(StartLog {
            engine: Some(Duration::from_secs(31)),
            map: Some(Duration::from_secs(97)),
            logged: Duration::from_secs(140),
            paks: 214,
            pauses: vec![
                LogPause { took: Duration::from_secs(58), next: "LogGameState: Loading buildings from game.db".into() },
                LogPause {
                    took: Duration::from_secs(12),
                    next: "LogModManager: AddCurrentlyLoadedModControllers".into(),
                },
            ],
        }),
        log_path: std::path::PathBuf::from("ConanSandbox.log"),
    })
}

fn server_card(ui: &mut Ui, l: Lang, row: &ServerRow, model: &Model, show_load: bool, acts: &mut Vec<Act>) {
    let p = Palette::current(ui.ctx());
    let (tone, pulse) = state_tone(row.state);
    let running = row.state.running();
    let i = row.instance;
    status_card(ui, tone.color(p), |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(10.0, 8.0);
        ui.horizontal(|ui| {
            caps(ui, &format!("{} {}", l.t("Instanz", "Instance"), i));
            pill(ui, tone, state_label(l, row.state), pulse);
            if row.update {
                widgets::chip(ui, Tone::Warning, &format!("{}  {}", icon::ARROW_LINE_DOWN, l.tr("Update")));
            }
            if !row.installed {
                widgets::chip(ui, Tone::Danger, l.t("Nicht installiert", "Not installed"));
            }
        });
        ui.label(RichText::new(&row.title).font(theme::bold(19.0)).color(p.text));
        ui.label(
            RichText::new(format!(
                "{}  {}     {}  {} / {}     {}  RCon {}",
                icon::MAP_PIN,
                row.map,
                icon::GLOBE,
                row.ports.0,
                row.ports.1,
                icon::TERMINAL_WINDOW,
                row.ports.2
            ))
            .font(theme::regular(12.0))
            .color(p.text_muted),
        );
        ui.add_space(4.0);

        let w = (ui.available_width() - 30.0) / 4.0;
        ui.with_layout(Layout::left_to_right(Align::Min), |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            metric(
                ui,
                w,
                icon::USERS,
                l.t("Spieler", "Players"),
                &format!("{} / {}", row.players, row.max_players),
                |ui| {
                    let v = row.players as f32 / row.max_players.max(1) as f32;
                    widgets::progress(ui, v, p.info, w - 8.0);
                },
            );
            let uptime = row.uptime.map_or_else(|| "–".into(), |d| demo::duration(l, (d.as_secs() / 60) as u32));
            metric(ui, w, icon::CLOCK, l.t("Betriebszeit", "Uptime"), &uptime, |ui| {
                if let Some(report) = &row.start {
                    let total = report.prepare.unwrap_or_default() + report.to_online;
                    ui.label(
                        RichText::new(format!("{}  {} {}", icon::ROCKET_LAUNCH, l.t("Start", "Start"), seconds(total)))
                            .font(theme::regular(11.5))
                            .color(p.text_muted),
                    )
                    .on_hover_text(start_details(l, report));
                }
            });
            if show_load {
                let cpu = row.cpu.last().map(|c| format!("{c:.0} %")).unwrap_or_else(|| "–".into());
                metric(ui, w, icon::CPU, "CPU", &cpu, |ui| {
                    widgets::sparkline(ui, &row.cpu, p.accent, vec2(w - 8.0, 22.0));
                });
                let ram = row.ram.map_or_else(|| "–".into(), |b| l.size(b));
                metric(ui, w, icon::MEMORY, "RAM", &ram, |_| {});
            }
        });

        if let Some(c) = &row.countdown {
            ui.add_space(2.0);
            let what = if c.restart { l.t("Neustart in", "Restart in") } else { l.t("Stopp in", "Stop in") };
            let title = format!("{what} {}", demo::clock(c.remaining.as_secs() as u32));
            let text = if c.automatic {
                l.t("Automatisch · Spieler werden gewarnt", "Automatic · players are warned")
            } else {
                l.t("Von Hand · Spieler werden gewarnt", "Manual · players are warned")
            };
            banner(ui, p.warning, icon::TIMER, &title, text, None, 300.0, |ui| {
                if button(ui, Kind::Ghost, Some(icon::X), l.tr("Cancel")).clicked() {
                    acts.push(Act::Cancel(i));
                }
                if button(ui, Kind::Secondary, Some(icon::PAUSE), l.t("Verschieben", "Postpone")).clicked() {
                    acts.push(Act::Postpone(i, c.restart));
                }
            });
        }
        if let Some(until) = row.paused_until {
            ui.add_space(2.0);
            let time = until.with_timezone(&Local).format("%H:%M").to_string();
            let title = l.tf("ResumeRestarts", &[&time]);
            banner(
                ui,
                p.info,
                icon::PAUSE_CIRCLE,
                l.t("Automatische Neustarts pausiert", "Automatic restarts paused"),
                &title,
                None,
                130.0,
                |ui| {
                    if button(ui, Kind::Secondary, Some(icon::PLAY), l.t("Fortsetzen", "Resume")).clicked() {
                        acts.push(Act::Resume(i));
                    }
                },
            );
        }
        if let Some((step, steps)) = row.sequence {
            ui.add_space(2.0);
            let title = match l {
                Lang::De => format!("Sequenz · Schritt {step} von {steps}"),
                Lang::En | Lang::Fr => format!("Sequence · step {step} of {steps}"),
            };
            let progress = step as f32 / steps.max(1) as f32;
            banner(ui, p.warning, icon::HOURGLASS, &title, "", Some(progress), 0.0, |_| {});
        }
        if row.state == RunState::Crashed {
            ui.add_space(2.0);
            banner(
                ui,
                p.danger,
                icon::WARNING,
                l.t("Abgestürzt", "Crashed"),
                l.t(
                    "Neustart nach Absturz laut Save, höchstens 3-mal in 15 min",
                    "Restart after a crash as the save says, at most 3 times in 15 min",
                ),
                None,
                0.0,
                |_| {},
            );
        }

        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let half = ((ui.available_width() - 12.0) / 2.0).min(260.0);
            field(ui, l.t("Server-Speicherstand", "Server save"), |ui| {
                let mut index = row.save.unwrap_or(usize::MAX);
                if choice_combo(ui, ("server-save", i), &model.server_saves, &mut index, half, !running) {
                    acts.push(Act::ServerSave(i, index));
                }
            });
            field(ui, l.t("Mod-Liste", "Mod list"), |ui| {
                let mut index = row.modlist.unwrap_or(usize::MAX);
                if choice_combo(ui, ("server-mods", i), &model.lists, &mut index, half, !running) {
                    acts.push(Act::ServerList(i, index));
                }
            });
        });

        let line_y = ui.cursor().top() + 4.0;
        let rect = ui.max_rect();
        ui.painter().line_segment(
            [egui::pos2(rect.left(), line_y), egui::pos2(rect.right(), line_y)],
            Stroke::new(1.0, p.border),
        );
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if running {
                if button(ui, Kind::Secondary, Some(icon::STOP), l.tr("Close")).clicked() {
                    acts.push(Act::Close(i));
                }
                if button(ui, Kind::Secondary, Some(icon::ARROW_COUNTER_CLOCKWISE), l.tr("Restart")).clicked() {
                    acts.push(Act::Restart(i));
                }
                if button_enabled(ui, Kind::Ghost, Some(icon::PAUSE), l.tr("PauseStart"), row.state == RunState::Online)
                    .on_hover_text(l.tr("PauseRestartsTip"))
                    .clicked()
                {
                    acts.push(Act::Pause(i, row.countdown.is_some()));
                }
                if button(ui, Kind::Danger, Some(icon::SKULL), "").on_hover_text(l.tr("Kill")).clicked() {
                    acts.push(Act::Kill(i));
                }
            } else if button_enabled(ui, Kind::Primary, Some(icon::PLAY), l.tr("Launch"), !model.steam_busy).clicked() {
                acts.push(Act::Launch(i));
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, icon::CLIPBOARD_TEXT, l.tr("CopyConnectionInfo")).clicked() {
                    acts.push(Act::CopyInfo(i));
                }
                // `UpdateModsCommand` of the card: with its text when the mod list needs an update and the server is
                // stopped (a running server gets its mods at the next restart; the "Update" mark above shows it).
                let can = !running && !model.steam_busy;
                let (kind, text) =
                    if row.update && can { (Kind::Primary, l.tr("UpdateMods")) } else { (Kind::Ghost, "") };
                if button_enabled(ui, kind, Some(icon::DOWNLOAD_SIMPLE), text, can)
                    .on_hover_text(l.t("Mods dieser Instanz aktualisieren", "Update the mods of this instance"))
                    .clicked()
                {
                    acts.push(Act::UpdateInstance(i));
                }
            });
        });
    });
}

fn metric(ui: &mut Ui, width: f32, glyph: &str, label: &str, value: &str, extra: impl FnOnce(&mut Ui)) {
    let p = Palette::current(ui.ctx());
    ui.allocate_ui(vec2(width, 64.0), |ui| {
        ui.set_width(width);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(RichText::new(glyph).size(13.0).color(p.text_faint));
                caps(ui, label);
            });
            ui.label(RichText::new(value).font(theme::semibold(15.0)).color(p.text));
            extra(ui);
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn banner(
    ui: &mut Ui,
    color: egui::Color32,
    glyph: &str,
    title: &str,
    text: &str,
    progress: Option<f32>,
    actions_width: f32,
    actions: impl FnOnce(&mut Ui),
) {
    let p = Palette::current(ui.ctx());
    Frame::new()
        .fill(p.soft(color))
        .stroke(Stroke::new(1.0, crate::theme::tint(color, 0.25)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // Too narrow for text and buttons side by side: the buttons get a row of their own below.
            let below = actions_width > 0.0 && ui.available_width() - 30.0 - actions_width < 220.0;
            let mut actions = Some(actions);
            ui.horizontal(|ui| {
                ui.label(RichText::new(glyph).size(20.0).color(color));
                let text_width =
                    if below { ui.available_width() } else { (ui.available_width() - actions_width).max(120.0) };
                ui.allocate_ui_with_layout(vec2(text_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 1.0;
                    ui.label(RichText::new(title).font(theme::semibold(13.5)).color(p.text));
                    if !text.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(text).font(theme::regular(12.0)).color(p.text_muted)).wrap(),
                        );
                    }
                });
                if !below && let Some(actions) = actions.take() {
                    ui.with_layout(Layout::right_to_left(Align::Center), actions);
                }
            });
            if let Some(actions) = actions.take().filter(|_| below) {
                let width = ui.available_width();
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::right_to_left(Align::Center), actions);
            }
            if let Some(v) = progress {
                ui.add_space(2.0);
                widgets::progress(ui, v, color, ui.available_width());
            }
        });
}

/// A combo box with the width of the design; disabled while the instance runs (as in the original).
pub fn combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    items: &[&str],
    selected: &mut usize,
    width: f32,
    enabled: bool,
) {
    ui.add_enabled_ui(enabled, |ui| {
        egui::ComboBox::from_id_salt(id)
            .width(width)
            .selected_text(RichText::new(*items.get(*selected).unwrap_or(&"–")).font(theme::regular(13.5)))
            .show_ui(ui, |ui| {
                for (i, item) in items.iter().enumerate() {
                    ui.selectable_value(selected, i, *item);
                }
            });
    });
}

/// [`combo`] over profiles; true when another one was chosen.
fn choice_combo(
    ui: &mut Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    choices: &[Choice],
    selected: &mut usize,
    width: f32,
    enabled: bool,
) -> bool {
    let before = *selected;
    let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
    combo(ui, id, &labels, selected, width, enabled);
    *selected != before
}

// The model.

fn sample_model(s: &AppState) -> Model {
    let d = &s.demo;
    let choices = |names: &[&str]| names.iter().map(|n| Choice { label: n.to_string(), uri: n.to_string() }).collect();
    let servers: Vec<ServerRow> = d
        .servers
        .iter()
        .map(|x| ServerRow {
            instance: x.instance,
            title: x.name.to_string(),
            map: x.map.to_string(),
            state: match x.state {
                ServerState::Online => RunState::Online,
                ServerState::Starting => RunState::Starting,
                ServerState::Stopped => RunState::Stopped,
                ServerState::Crashed => RunState::Crashed,
            },
            players: x.players as i32,
            max_players: x.max_players as i32,
            uptime: x.state.is_active().then(|| Duration::from_secs(u64::from(x.uptime_min) * 60)),
            cpu: x.cpu.clone(),
            ram: (x.ram_gb > 0.0).then_some((x.ram_gb * 1e9) as u64),
            ports: (i32::from(x.ports.0), i32::from(x.ports.1), i32::from(x.ports.2)),
            countdown: x.countdown.as_ref().map(|c| Countdown {
                restart: c.restart,
                automatic: true,
                remaining: Duration::from_secs(u64::from(c.remaining_s)),
            }),
            sequence: x.sequence.map(|(a, b, _)| (a as usize, b as usize)),
            update: x.update_needed,
            paused_until: None,
            next_restart: None,
            start: (x.state == ServerState::Online).then(demo_start_report),
            installed: true,
            save: Some(x.save),
            modlist: Some(x.modlist),
        })
        .collect();
    let running = s.client.running;
    let stats = &d.client_stats;
    let now = egui::Context::default();
    let _ = now;
    let can_download_server = !servers.iter().any(|x| x.state.running());
    let can_download_mods = can_download_server && !s.client.running;
    Model {
        servers,
        client: ClientRow {
            running,
            uptime: running.then(|| Duration::from_secs(u64::from(stats.uptime_min) * 60)),
            cpu: if running { stats.cpu(1.0) } else { Vec::new() },
            ram: if running { stats.ram_gb(1.0).into_iter().map(|g| g * 1e9).collect() } else { Vec::new() },
            peak: running.then_some((stats.peak_gb * 1e9) as u64),
            pid: running.then_some(stats.pid),
            save: Some(s.client.save),
            modlist: Some(s.client.modlist),
            update: false,
        },
        client_saves: choices(&d.saves),
        server_saves: choices(&d.server_saves),
        lists: choices(&d.modlists),
        outdated_mods: d.count(|m| matches!(m.status, demo::ModStatus::Update | demo::ModStatus::Missing)),
        server_update: false,
        steam_busy: false,
        can_download_mods,
        can_download_server,
    }
}

fn run_state(snap: Option<&trebuchet_launcher::ServerSnapshot>) -> RunState {
    match snap.and_then(|x| x.status.state) {
        _ if snap.is_some_and(|x| x.status.crashed) => RunState::Crashed,
        Some(ProcessState::Online) => RunState::Online,
        Some(ProcessState::New | ProcessState::Running) => RunState::Starting,
        Some(ProcessState::Stopping) => RunState::Stopping,
        Some(ProcessState::Crashed | ProcessState::Failed) => RunState::Crashed,
        _ if snap.is_some_and(|x| x.status.starting) => RunState::Starting,
        _ => RunState::Stopped,
    }
}

fn real_model(s: &mut AppState) -> Model {
    let snapshot: std::sync::Arc<LauncherSnapshot> =
        s.launcher.as_ref().map(|t| t.handle.snapshot()).unwrap_or_default();
    record_load(&mut s.dash, &snapshot);
    let paths = s.store.paths();
    let config = s.store.config.clone();
    let server_saves: Vec<Choice> = s
        .server_saves
        .list
        .iter()
        .map(|n| Choice { label: n.clone(), uri: ProfileRef::new(ProfileKind::Server, n).uri() })
        .collect();
    let client_saves: Vec<Choice> = s
        .client_saves
        .list
        .iter()
        .map(|n| Choice { label: n.clone(), uri: ProfileRef::new(ProfileKind::Client, n).uri() })
        .collect();
    let mut lists: Vec<Choice> = s
        .mod_lists
        .list
        .iter()
        .map(|n| Choice { label: n.clone(), uri: ProfileRef::new(ProfileKind::ModList, n).uri() })
        .collect();
    lists.extend(
        s.sync_lists
            .list
            .iter()
            .map(|n| Choice { label: format!("{n} (Sync)"), uri: ProfileRef::new(ProfileKind::Sync, n).uri() }),
    );
    // What is chosen, or what the launcher would take when nothing (or something gone) is chosen: the default save,
    // the first mod list (`Resolve`, `ResolveModList`).
    let files = trebuchet_data::files::AppFiles::new(&paths);
    let index_of = |choices: &[Choice], value: &str| choices.iter().position(|c| is_same_reference(&c.uri, value));
    let list_index = |dash: &mut DashView, value: &str| {
        index_of(&lists, value).or_else(|| {
            cached(dash, format!("list:{value}"), || files.resolve_mod_list(value).ok().map(|r| r.uri()))
                .and_then(|uri| index_of(&lists, &uri))
        })
    };
    let count = config.server_instance_count.max(0) as usize;
    let servers_store: ProfileStore<ServerProfile> = ProfileStore::for_paths(&paths);
    let now = Utc::now();
    // Outdated mods by the launcher's last check, and by what Steam said in the app since (a mod added in the Mods
    // panel shows as missing at once, not only at the next check of the launcher).
    let mut outdated: std::collections::HashSet<u64> = snapshot.outdated_mods.iter().copied().collect();
    let mut without_details: Vec<u64> = Vec::new();
    let mut list_outdated = |dash: &mut DashView, details: &HashMap<u64, trebuchet_steam::PublishedMod>, uri: &str| {
        let ids = list_mods(dash, &files, uri);
        without_details.extend(ids.iter().filter(|id| !details.contains_key(id)));
        let found = outdated_of(details, &ids);
        outdated.extend(found.iter().copied());
        !found.is_empty()
    };
    let mut servers = Vec::with_capacity(count);
    for instance in 0..count {
        let snap = snapshot.server(instance as i32);
        let save_uri = config.instance_profile(instance).to_string();
        let save_name =
            cached(&mut s.dash, format!("server:{save_uri}"), || servers_store.resolve_reference(&save_uri).ok())
                .unwrap_or_default();
        let info = save_info(&mut s.dash, &servers_store, &save_name);
        let state = run_state(snap);
        let status = snap.map(|x| &x.status);
        let countdown = status.filter(|x| x.countdown_running).map(|x| Countdown {
            restart: x.countdown_restarts,
            automatic: x.countdown_automatic,
            remaining: x.countdown_ends_utc.map_or(Duration::ZERO, |end| (end - now).to_std().unwrap_or_default()),
        });
        servers.push(ServerRow {
            instance,
            title: status
                .map(|x| x.server_name.clone())
                .filter(|n| !n.is_empty())
                .or_else(|| info.as_ref().map(|i| i.server_name.clone()))
                .unwrap_or_else(|| save_name.clone()),
            map: info.as_ref().map(|i| map_name(&s.maps, &i.map)).unwrap_or_default(),
            state,
            players: status.map_or(0, |x| x.players),
            max_players: status.map_or(0, |x| x.max_players),
            uptime: status
                .filter(|_| state.running())
                .and_then(|x| x.started_utc)
                .and_then(|t| (now - t).to_std().ok()),
            cpu: s.dash.cpu.get(&(instance as i32)).map(|v| v.iter().copied().collect()).unwrap_or_default(),
            ram: snap.and_then(|x| x.stats.as_ref()).map(|x| x.memory),
            ports: info.as_ref().map_or((0, 0, 0), |i| i.ports),
            countdown,
            sequence: snap.and_then(|x| x.sequence.as_ref()).map(|q| (q.current, q.total)),
            update: status.is_some_and(|x| x.update_pending)
                || snap.is_some_and(|x| x.mod_list_update)
                || list_outdated(&mut s.dash, &s.mod_details, config.instance_modlist(instance)),
            paused_until: status.and_then(|x| x.paused_until_utc).filter(|t| *t > now),
            next_restart: status.and_then(|x| x.next_scheduled_restart_utc),
            start: status.and_then(|x| x.last_start.clone()),
            installed: status.is_none_or(|x| x.installed),
            save: server_saves.iter().position(|c| c.label == save_name),
            modlist: list_index(&mut s.dash, config.instance_modlist(instance)),
        });
    }
    let client = snapshot.client.as_ref().filter(|c| c.state != ProcessState::Stopped);
    let client_modlist = list_index(&mut s.dash, &config.selected_client_modlist);
    let client_outdated =
        s.client_install_valid() && list_outdated(&mut s.dash, &s.mod_details, &config.selected_client_modlist);
    let client_uri = &config.selected_client_profile;
    let client_save =
        cached(&mut s.dash, format!("client:{client_uri}"), || files.client.resolve_reference(client_uri).ok());
    let model = Model {
        servers,
        client: ClientRow {
            running: client.is_some() || snapshot.client_crash_window,
            uptime: client.and_then(|c| (now - c.started_utc).to_std().ok()),
            cpu: s.dash.cpu.get(&-1).map(|v| v.iter().copied().collect()).unwrap_or_default(),
            ram: s.dash.ram.get(&-1).map(|v| v.iter().copied().collect()).unwrap_or_default(),
            peak: client.map(|c| c.stats.peak_memory),
            pid: client.map(|c| c.stats.pid),
            save: client_save.and_then(|name| client_saves.iter().position(|c| c.label == name)),
            modlist: client_modlist,
            update: client_outdated
                || client_modlist
                    .and_then(|i| lists.get(i))
                    .is_some_and(|c| snapshot.mod_lists_with_updates.iter().any(|x| is_same_reference(x, &c.uri))),
        },
        client_saves,
        server_saves,
        lists,
        outdated_mods: outdated.len(),
        server_update: snapshot.server_update,
        steam_busy: !snapshot.can_launch(),
        can_download_mods: snapshot.can_download_mods(),
        can_download_server: snapshot.can_download_server(),
    };
    // What Steam has not said anything about yet is asked for (at most once a minute per mod, see `ensure_details`).
    if !without_details.is_empty() {
        let entries: Vec<String> = without_details.iter().map(u64::to_string).collect();
        super::mods::ensure_details(s, &entries, false);
    }
    model
}

/// The name of a map path from the map list (`MapField`), else the last part of the path.
fn map_name(maps: &[trebuchet_data::maps::MapPreset], path: &str) -> String {
    maps.iter()
        .find(|m| m.path.eq_ignore_ascii_case(path))
        .map(|m| m.name.clone())
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_string())
}

/// Map, name and ports of a server save, read again every few seconds.
fn save_info(view: &mut DashView, store: &ProfileStore<ServerProfile>, name: &str) -> Option<SaveInfo> {
    if name.is_empty() {
        return None;
    }
    if let Some((at, info)) = view.saves.get(name)
        && at.elapsed() < PROFILE_REFRESH
    {
        return info.clone();
    }
    let info = store.try_load(name).map(|p| SaveInfo {
        server_name: p.server_name.clone(),
        map: p.map.clone(),
        ports: (p.game_client_port, p.source_query_port, p.rcon_port),
    });
    view.saves.insert(name.to_string(), (Instant::now(), info.clone()));
    info
}

/// Adds the load of the last tick to the sparklines.
fn record_load(view: &mut DashView, snapshot: &LauncherSnapshot) {
    if snapshot.ticks == view.seen_tick {
        return;
    }
    view.seen_tick = snapshot.ticks;
    let push = |map: &mut HashMap<i32, VecDeque<f32>>, key: i32, value: f32| {
        let history = map.entry(key).or_default();
        history.push_back(value);
        while history.len() > HISTORY {
            history.pop_front();
        }
    };
    for server in &snapshot.servers {
        match &server.stats {
            Some(stats) => {
                push(&mut view.cpu, server.status.instance, stats.cpu_percent as f32);
                push(&mut view.ram, server.status.instance, stats.memory as f32);
            }
            None => {
                view.cpu.remove(&server.status.instance);
                view.ram.remove(&server.status.instance);
            }
        }
    }
    match &snapshot.client {
        Some(client) => {
            push(&mut view.cpu, -1, client.stats.cpu_percent as f32);
            push(&mut view.ram, -1, client.stats.memory as f32);
        }
        None => {
            view.cpu.remove(&-1);
            view.ram.remove(&-1);
        }
    }
}

// The actions.

fn verification_summary(l: Lang, result: &trebuchet_launcher::system::FileVerification) -> String {
    use trebuchet_launcher::system::FileVerification;
    use trebuchet_steam::{InstanceError, SteamError};
    let cache_ok = l.t("Steam-Cache geleert.", "Steam cache cleared.");
    let no_mods = l.t("Mods wurden nicht geprüft.", "Mods were not checked.");
    match result {
        FileVerification::Busy => l
            .t(
                "Prüfung nicht gestartet. Beende Spiel und Server und warte, bis Steam bereit ist.",
                "Verification did not start. Close the game and servers and wait for Steam to be ready.",
            )
            .into(),
        FileVerification::CacheFailed(error) => format!(
            "{}\n{error}",
            l.t(
                "Steam-Cache konnte nicht geleert werden. Server und Mods wurden nicht geprüft.",
                "Could not clear the Steam cache. Server files and mods were not checked.",
            )
        ),
        FileVerification::ServerFailed(error) => {
            let reason = match error {
                None => l
                    .t("Serverdownload fehlgeschlagen oder abgebrochen.", "Server download failed or was cancelled.")
                    .into(),
                Some(SteamError::Instance(InstanceError::Cancelled)) => {
                    l.t("Serverprüfung abgebrochen.", "Server verification cancelled.").into()
                }

                Some(error) => {
                    format!("{}\n{error}", l.t("Serverprüfung fehlgeschlagen.", "Server verification failed."))
                }
            };
            format!("{cache_ok}\n{reason}\n{no_mods}")
        }
        FileVerification::Finished(mods) => {
            let server_ok = l.t("Serverdateien geprüft.", "Server files checked.");
            let (_, summary) = super::mods::update_summary(l, mods, &HashMap::new());
            let reason = trebuchet_steam::BackendError::Cancelled.to_string();
            let cancelled = if mods.error.as_ref() == Some(&reason) || mods.failed.iter().any(|f| f.reason == reason) {
                l.t("Mod-Prüfung abgebrochen.\n", "Mod verification cancelled.\n")
            } else {
                ""
            };
            format!("{cache_ok}\n{server_ok}\n{cancelled}{summary}")
        }
    }
}

fn run(s: &mut AppState, model: &Model, act: Act) {
    if s.sample {
        run_sample(s, act);
        return;
    }
    let l = s.lang;
    let Some(handle) = s.handle() else { return };
    let kill_warning = s.store.ui.display_warning_on_kill;
    let i32_of = |i: usize| i as i32;
    match act {
        Act::ServerSave(instance, index) => {
            if let Some(choice) = model.server_saves.get(index) {
                s.store.config.set_instance_profile(instance, &choice.uri);
                s.store.changed(File::Config);
            }
        }
        Act::ServerList(instance, index) => {
            if let Some(choice) = model.lists.get(index) {
                s.store.config.set_instance_modlist(instance, &choice.uri);
                s.store.changed(File::Config);
                spawn_quiet(s, handle, |h| async move { h.check_mod_updates().await.map(drop) });
            }
        }
        Act::ClientSave(index) => {
            if let Some(choice) = model.client_saves.get(index) {
                s.store.config.selected_client_profile = choice.uri.clone();
                s.store.changed(File::Config);
            }
        }
        Act::ClientList(index) => {
            if let Some(choice) = model.lists.get(index) {
                s.store.config.selected_client_modlist = choice.uri.clone();
                s.store.changed(File::Config);
                spawn_quiet(s, handle, |h| async move { h.check_mod_updates().await.map(drop) });
            }
        }
        Act::Launch(i) => spawn_reported(s, handle, move |h| async move { h.catapult_server(i32_of(i)).await }),
        Act::LaunchAll => {
            for row in model.servers.iter().filter(|r| !r.state.running()) {
                let instance = i32_of(row.instance);
                spawn_reported(s, handle.clone(), move |h| async move { h.catapult_server(instance).await });
            }
        }
        Act::CloseAll => {
            for row in model.servers.iter().filter(|r| r.state.running()) {
                let instance = i32_of(row.instance);
                spawn_reported(s, handle.clone(), move |h| async move { h.close_server(instance, None).await });
            }
        }
        Act::Close(i) => s.spawn(move |dialogs, _| async move {
            let Some(delay) = dialogs.delay(DelayRequest::stop(l, i)).await else { return };
            report(&dialogs, l, handle.close_server_in(i32_of(i), delay, None).await).await;
        }),
        Act::Restart(i) => s.spawn(move |dialogs, _| async move {
            let Some(delay) = dialogs.delay(DelayRequest::restart(l, i)).await else { return };
            report(&dialogs, l, handle.restart_server_in(i32_of(i), delay, None).await).await;
        }),
        Act::Pause(i, countdown) => s.spawn(move |dialogs, _| async move {
            let Some(pause) = dialogs.delay(DelayRequest::pause(l, i, countdown)).await else { return };
            let result = if pause.is_zero() {
                handle.cancel_countdown(i32_of(i), false).await.map(drop)
            } else {
                handle.pause_automatic_restarts(i32_of(i), pause, false).await
            };
            report(&dialogs, l, result).await;
        }),
        Act::Resume(i) => {
            spawn_reported(s, handle, move |h| async move { h.resume_automatic_restarts(i32_of(i)).await })
        }
        Act::Cancel(i) => {
            spawn_reported(s, handle, move |h| async move { h.cancel_countdown(i32_of(i), false).await.map(drop) })
        }
        Act::Postpone(i, restart) => s.spawn(move |dialogs, _| async move {
            let presets = [5u32, 10, 15, 30, 60];
            let items: Vec<String> = presets.iter().map(|m| crate::dialogs::format_minutes(l, *m)).collect();
            let Some(choice) = dialogs.list(l.t("Verschieben", "Postpone"), "", items).await else { return };
            let delay = Duration::from_secs(u64::from(presets.get(choice).copied().unwrap_or(15)) * 60);
            let result = if restart {
                handle.postpone_restart(i32_of(i), delay, false).await.map(drop)
            } else {
                handle.postpone_stop(i32_of(i), delay).await.map(drop)
            };
            report(&dialogs, l, result).await;
        }),
        Act::Kill(i) => s.spawn(move |dialogs, _| async move {
            if kill_warning && !dialogs.confirm_danger(l.tr("Kill"), l.tr("KillText"), l.tr("Kill")).await {
                return;
            }
            tracing::warn!("Killing server {i}");
            report(&dialogs, l, handle.kill_server(i32_of(i)).await).await;
        }),
        Act::KillAll => {
            let running: Vec<i32> =
                model.servers.iter().filter(|r| r.state.running()).map(|r| i32_of(r.instance)).collect();
            s.spawn(move |dialogs, _| async move {
                if kill_warning && !dialogs.confirm_danger(l.tr("Kill"), l.tr("KillText"), l.tr("Kill")).await {
                    return;
                }
                for instance in running {
                    tracing::warn!("Killing server {instance}");
                    report(&dialogs, l, handle.kill_server(instance).await).await;
                }
            });
        }
        Act::Verify => {
            let steam = s.steam.clone();
            s.spawn(move |dialogs, events| async move {
                let title = l.tr("VerifyFiles");
                let Some(steam) = steam else {
                    dialogs.error(title, l.t("Steam ist nicht verfügbar.", "Steam is unavailable.")).await;
                    return;
                };
                if !dialogs.confirm(title, l.tr("VerifyFilesText"), title).await {
                    return;
                }
                loop {
                    let result = match handle.verify_files_report(steam.clone()).await {
                        Ok(result) => result,
                        Err(error) => {
                            report(&dialogs, l, Err(error)).await;
                            return;
                        }
                    };
                    if matches!(result, trebuchet_launcher::system::FileVerification::Finished(_)) {
                        let _ = events.send(AppEvent::ModsChanged);
                    }
                    let text = verification_summary(l, &result);
                    if result.succeeded() {
                        dialogs.message(title, text).await;
                        return;
                    }
                    if !dialogs.confirm(title, text, l.t("Erneut prüfen", "Retry verification")).await {
                        return;
                    }
                }
            });
        }
        Act::UpdateMods => {
            // Every mod of every mod list and sync list (the original only took the lists of the instances and the
            // game).
            let ids = trebuchet_data::files::AppFiles::new(&s.store.paths()).mods_of_every_list();
            update_mods_reported(s, handle, ids);
        }
        Act::UpdateServers => spawn_reported(s, handle, |h| async move { h.update_servers().await.map(drop) }),
        Act::UpdateClientMods => {
            let files = trebuchet_data::files::AppFiles::new(&s.store.paths());
            let ids = files
                .resolve_mod_list(&s.store.config.selected_client_modlist)
                .map(|reference| files.mods_from_list(&reference))
                .unwrap_or_default();
            update_mods_reported(s, handle, ids);
        }
        Act::UpdateInstance(i) => {
            let ids = instance_mods(s, i);
            update_mods_reported(s, handle, ids);
        }
        Act::CopyInfo(i) => s.spawn(move |dialogs, _| async move {
            match handle.connection_info(i32_of(i), None).await {
                Ok(text) => {
                    copy_text(&text);
                    tracing::info!("Connection information of instance {i} copied");
                }
                Err(e) => dialogs.error(l.tr("CopyConnectionInfo"), e.to_string()).await,
            }
        }),
        Act::ClientKill => s.spawn(move |dialogs, _| async move {
            if kill_warning && !dialogs.confirm_danger(l.tr("Kill"), l.tr("KillText"), l.tr("Kill")).await {
                return;
            }
            tracing::warn!("Killing client");
            report(&dialogs, l, handle.kill_client().await).await;
        }),
        Act::ClientLaunch(connect) => {
            let battle_eye = s.client.battleye;
            let connections = if connect { client_connections(s) } else { Vec::new() };
            s.spawn(move |dialogs, _| async move {
                if !steam_client_running().await {
                    dialogs.error(l.tr("OnBoardingSteamClientOffline"), l.tr("OnBoardingSteamClientOfflineSub")).await;
                    return;
                }
                let auto_connect = if connect {
                    match connections.len() {
                        0 => {
                            dialogs
                                .message(
                                    l.t("Starten & verbinden", "Launch & connect"),
                                    l.t(
                                        "Dieser Speicherstand und diese Mod-Liste haben keine Server-Verbindungen.",
                                        "This save and this mod list have no server connections.",
                                    ),
                                )
                                .await;
                            return;
                        }
                        1 => connections.first().map(|c| c.uri.clone()),
                        _ => {
                            let labels = connections.iter().map(|c| c.label.clone()).collect();
                            let Some(choice) = dialogs.list(l.t("Verbinden mit", "Connect to"), "", labels).await
                            else {
                                return;
                            };
                            connections.get(choice).map(|c| c.uri.clone())
                        }
                    }
                } else {
                    None
                };
                report(&dialogs, l, handle.catapult_client(battle_eye, auto_connect).await).await;
            });
        }
    }
}

/// What the Mods panel can start its mod list with.
pub struct StartTargets {
    /// The game is set up and does not run.
    pub client: bool,
    /// The server instances: number, name, whether it can start (it does not run).
    pub servers: Vec<(usize, String, bool)>,
}

/// What can be started now; `None` while Steam works or without the launcher.
pub fn start_targets(s: &AppState) -> Option<StartTargets> {
    let named = |i: usize, name: &str| match name.trim() {
        "" => format!("{} {i}", s.lang.t("Instanz", "Instance")),
        name => format!("{i}: {name}"),
    };
    if s.sample {
        let servers = s.demo.servers.iter().map(|x| (x.instance, named(x.instance, x.name), !x.state.is_active()));
        return Some(StartTargets { client: s.client_ready() && !s.client.running, servers: servers.collect() });
    }
    let snapshot = s.launcher.as_ref()?.handle.snapshot();
    if !snapshot.can_launch() {
        return None;
    }
    let client_runs = snapshot.client.is_some() || snapshot.client_crash_window;
    let servers = (0..s.instance_count()).map(|i| {
        let snap = snapshot.server(i as i32);
        (i, named(i, snap.map_or("", |x| &x.status.server_name)), !run_state(snap).running())
    });
    Some(StartTargets { client: s.client_ready() && !client_runs, servers: servers.collect() })
}

/// Starts the mod list `name` with the game, a server instance or both. The list is selected for them as on the
/// dashboard, so a later restart of the server uses it too. The server goes first: its start may still update the
/// mods, which the running game would keep open.
pub fn start_with_list(s: &mut AppState, name: &str, client: bool, server: Option<usize>) {
    if s.sample {
        let list = s.demo.modlists.iter().position(|x| *x == name);
        if let Some(i) = server {
            if let Some(index) = list {
                run_sample(s, Act::ServerList(i, index));
            }
            run_sample(s, Act::Launch(i));
        }
        if client {
            if let Some(index) = list {
                run_sample(s, Act::ClientList(index));
            }
            run_sample(s, Act::ClientLaunch(false));
        }
        return;
    }
    let Some(handle) = s.handle() else { return };
    let uri = ProfileRef::new(ProfileKind::ModList, name).uri();
    if let Some(i) = server {
        s.store.config.set_instance_modlist(i, &uri);
    }
    if client {
        s.store.config.selected_client_modlist = uri.clone();
    }
    s.store.changed(File::Config);
    // The launcher reads the lists from its settings: it needs them before the start, not at the next frame.
    s.sync_launcher();
    let (l, battle_eye) = (s.lang, s.client.battleye);
    s.spawn(move |dialogs, _| async move {
        if client && !steam_client_running().await {
            dialogs.error(l.tr("OnBoardingSteamClientOffline"), l.tr("OnBoardingSteamClientOfflineSub")).await;
            return;
        }
        if let Some(i) = server {
            let started = handle.catapult_server(i as i32).await;
            if started.is_err() {
                report(&dialogs, l, started).await;
                return;
            }
            if client {
                match handle.is_server_running(i as i32).await {
                    Ok(true) => {}
                    // An aborted starting sequence is no error of the start.
                    Ok(false) => {
                        let text = l.t(
                            "Der Server wurde nicht gestartet, deshalb startet das Spiel auch nicht. Der Grund steht im Log.",
                            "The server was not started, so the game does not start either. The log says why.",
                        );
                        return dialogs.error(l.tr("Error"), text).await;
                    }
                    Err(e) => return report(&dialogs, l, Err(e)).await,
                }
            }
        }
        if client {
            report(&dialogs, l, handle.catapult_client_with_list(battle_eye, uri).await).await;
        }
    });
}

/// The server connections of the selected game save and, for a sync list, of the list (`RefreshConnectionList`).
fn client_connections(s: &AppState) -> Vec<Choice> {
    let paths = s.store.paths();
    let mut out = Vec::new();
    let clients: ProfileStore<ClientProfile> = ProfileStore::for_paths(&paths);
    if let Some(name) = clients.try_resolve(&s.store.config.selected_client_profile)
        && let Some(profile) = clients.try_load(&name)
    {
        let source = clients.reference(&name);
        for c in &profile.client_connections {
            out.push(Choice {
                label: format!("{} ({})", c.name, s.lang.tr("Save")),
                uri: trebuchet_data::files::connection_uri(&source, &c.name),
            });
        }
    }
    let syncs: ProfileStore<trebuchet_data::SyncProfile> = ProfileStore::for_paths(&paths);
    if let Some(name) = syncs.try_resolve(&s.store.config.selected_client_modlist)
        && let Some(profile) = syncs.try_load(&name)
    {
        let source = syncs.reference(&name);
        for c in &profile.client_connections {
            out.push(Choice {
                label: format!("{} ({})", c.name, s.lang.tr("Sync")),
                uri: trebuchet_data::files::connection_uri(&source, &c.name),
            });
        }
    }
    out
}

/// The workshop mods of the mod list of an instance.
fn instance_mods(s: &AppState, instance: usize) -> Vec<u64> {
    let files = trebuchet_data::files::AppFiles::new(&s.store.paths());
    files
        .resolve_mod_list(s.store.config.instance_modlist(instance))
        .map(|reference| files.mods_from_list(&reference))
        .unwrap_or_default()
}

/// `CheckForSteamClientRunning`: the game needs a logged-in Steam to play online. When the processes cannot be listed
/// the start is not refused (the C# version refused it).
async fn steam_client_running() -> bool {
    const STEAM: &str = trebuchet_core::constants::STEAM_CLIENT_EXE;
    let names: &[&str] = if cfg!(windows) { &[STEAM] } else { &[STEAM, "steam"] };
    tokio::task::spawn_blocking(move || {
        let mut failed = false;
        for name in names {
            match trebuchet_os::process::processes_by_name(name) {
                Ok(found) if !found.is_empty() => return true,
                Ok(_) => {}
                Err(e) => {
                    tracing::warn!("Could not look for the Steam client: {e}");
                    failed = true;
                }
            }
        }
        failed
    })
    .await
    .unwrap_or(true)
}

/// The clipboard of the window is reached through egui on the UI thread; flows leave the text here.
pub(crate) fn copy_text(text: &str) {
    if let Ok(mut pending) = PENDING_COPY.lock() {
        *pending = Some(text.to_string());
    }
}

/// Text a flow wants on the clipboard; the window puts it there in the next frame ([`take_pending_copy`]).
static PENDING_COPY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// The text a flow wants copied, if any.
pub fn take_pending_copy() -> Option<String> {
    PENDING_COPY.lock().ok().and_then(|mut x| x.take())
}

/// A launcher call whose error is shown.
fn spawn_reported<F, Fut>(s: &AppState, handle: trebuchet_launcher::LauncherHandle, call: F)
where
    F: FnOnce(trebuchet_launcher::LauncherHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), trebuchet_launcher::LauncherError>> + Send + 'static,
{
    let l = s.lang;
    s.spawn(move |dialogs, _| async move {
        report(&dialogs, l, call(handle).await).await;
    });
}

/// A launcher call whose error only goes to the log.
fn spawn_quiet<F, Fut>(s: &AppState, handle: trebuchet_launcher::LauncherHandle, call: F)
where
    F: FnOnce(trebuchet_launcher::LauncherHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Result<(), trebuchet_launcher::LauncherError>> + Send + 'static,
{
    s.spawn(move |_, _| async move {
        if let Err(e) = call(handle).await {
            tracing::warn!("{e}");
        }
    });
}

/// Updates the mods `ids` through the launcher, then says what waits or failed (the original only logged it, a click
/// could look as if nothing happened) and reads the details again, so the mod lists show the new state.
fn update_mods_reported(s: &AppState, handle: trebuchet_launcher::LauncherHandle, ids: Vec<u64>) {
    let l = s.lang;
    let steam = s.steam.clone();
    let titles: HashMap<u64, String> =
        ids.iter().filter_map(|id| s.mod_details.get(id).map(|d| (*id, d.title.clone()))).collect();
    s.spawn(move |dialogs, events| async move {
        let result = handle.update_mods_report(Some(ids.clone())).await;
        if let Some(steam) = steam {
            let details = steam.request_mod_details(&ids, true).await;
            let _ = events.send(crate::app::AppEvent::ModDetails(details));
            let _ = events.send(crate::app::AppEvent::ModsChanged);
        }
        match result {
            Err(e) => report(&dialogs, l, Err(e)).await,
            Ok(done) => {
                let (problem, text) = super::mods::update_summary(l, &done, &titles);
                // Nothing to say when every mod was installed or already current: the list shows it.
                let waiting = !done.skipped_running.is_empty() || !done.skipped_client.is_empty();
                if problem {
                    dialogs.error(l.tr("UpdateMods"), text).await;
                } else if waiting {
                    dialogs.message(l.tr("UpdateMods"), text).await;
                }
            }
        }
    });
}

async fn report(dialogs: &crate::dialogs::Dialogs, l: Lang, result: Result<(), trebuchet_launcher::LauncherError>) {
    if let Err(e) = result {
        tracing::error!("{e}");
        dialogs.error(l.tr("Error"), e.to_string()).await;
    }
}

/// The buttons with sample data: they change the sample servers, nothing runs.
fn run_sample(s: &mut AppState, act: Act) {
    let l = s.lang;
    match act {
        Act::Launch(i) => {
            if let Some(server) = s.demo.servers.get_mut(i) {
                server.state = ServerState::Starting;
                server.sequence = Some((1, 4, 0.1));
            }
        }
        Act::LaunchAll => {
            for server in &mut s.demo.servers {
                if matches!(server.state, ServerState::Stopped | ServerState::Crashed) {
                    server.state = ServerState::Starting;
                    server.sequence = Some((1, 4, 0.1));
                }
            }
        }
        Act::Kill(i) => {
            if let Some(server) = s.demo.servers.get_mut(i) {
                server.state = ServerState::Stopped;
                server.countdown = None;
                server.sequence = None;
            }
        }
        Act::Close(instance) | Act::Restart(instance) => {
            let restart = matches!(act, Act::Restart(_));
            s.spawn(move |dialogs, events| async move {
                let request =
                    if restart { DelayRequest::restart(l, instance) } else { DelayRequest::stop(l, instance) };
                if let Some(delay) = dialogs.delay(request).await {
                    let _ = events.send(AppEvent::ServerCountdown { instance, restart, delay });
                }
            });
        }
        Act::Pause(instance, countdown) => s.spawn(move |dialogs, events| async move {
            if let Some(pause) = dialogs.delay(DelayRequest::pause(l, instance, countdown)).await {
                let _ = events.send(AppEvent::ServerPause { instance, pause: (!pause.is_zero()).then_some(pause) });
            }
        }),
        Act::ClientLaunch(_) => s.client.running = true,
        Act::ClientKill => s.client.running = false,
        Act::ServerSave(i, index) => {
            if let Some(server) = s.demo.servers.get_mut(i) {
                server.save = index;
            }
        }
        Act::ServerList(i, index) => {
            if let Some(server) = s.demo.servers.get_mut(i) {
                server.modlist = index;
            }
        }
        Act::ClientSave(index) => s.client.save = index,
        Act::ClientList(index) => s.client.modlist = index,
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trebuchet_steam::{PublishedMod, UgcFileStatus, UgcStatus};

    #[test]
    fn verification_shows_incomplete_stages_and_mod_ids_in_both_languages() {
        use trebuchet_launcher::system::FileVerification;
        use trebuchet_launcher::{ModUpdateFailure, ModUpdateReport};
        let mods = FileVerification::Finished(ModUpdateReport {
            failed: vec![
                ModUpdateFailure { id: 123, reason: "CDN offline".into() },
                ModUpdateFailure { id: 456, reason: "cancelled".into() },
            ],
            ..Default::default()
        });
        assert!(!mods.succeeded());
        for (l, cancelled, skipped) in
            [(Lang::De, "abgebrochen", "nicht geprüft"), (Lang::En, "cancelled", "not checked")]
        {
            let text = verification_summary(l, &mods);
            assert!(text.contains(cancelled) && text.contains("123: CDN offline") && text.contains("456"));
            let server = verification_summary(l, &FileVerification::ServerFailed(None));
            assert!(server.contains(cancelled) && server.contains(skipped));
            let cache = verification_summary(l, &FileVerification::CacheFailed(std::io::Error::other("locked")));
            assert!(cache.contains("locked") && cache.contains(skipped));
        }
    }

    fn published(id: u64, status: UgcStatus, has_workshop_file: bool) -> PublishedMod {
        PublishedMod {
            status: UgcFileStatus::new(id, status),
            title: format!("Mod {id}"),
            preview_url: String::new(),
            time_updated: 0,
            has_workshop_file,
            content_id: 1,
            published_file_id: id,
            file_size: 1,
            creator_app_id: 440_900,
            consumer_app_id: 440_900,
            tags: Vec::new(),
        }
    }

    #[test]
    fn dashboard_refreshes_on_edits_return_and_expiry() {
        let mut view = DashView::default();
        view.begin_frame(1, 0, &[]);
        let read = |view: &mut DashView| cached(view, "save".into(), || Some("A".into()));
        read(&mut view);
        view.begin_frame(2, 0, &[]);
        assert_eq!(cached(&mut view, "save".into(), || panic!("cache miss")).as_deref(), Some("A"));
        view.resolved.get_mut("save").unwrap().0 = Instant::now() - PROFILE_REFRESH;
        assert_eq!(cached(&mut view, "save".into(), || Some("B".into())).as_deref(), Some("B"));
        view.saves.insert("A".into(), (Instant::now(), None));
        view.begin_frame(3, 1, &[]);
        assert!(view.saves.is_empty() && view.resolved.is_empty());
        view.list_mods.insert("Mods".into(), (Instant::now(), vec![1]));
        view.begin_frame(4, 1, &["2".into()]);
        assert!(view.list_mods.is_empty());
        read(&mut view);
        view.begin_frame(6, 1, &["2".into()]);
        assert!(view.resolved.is_empty());
    }

    // A mod just added in the Mods panel is missing: the card shows "Update mods" at once.
    #[test]
    fn missing_damaged_and_outdated_mods_need_an_update() {
        let details: HashMap<u64, PublishedMod> = [
            published(1, UgcStatus::UpToDate, true),
            published(2, UgcStatus::Missing, true),
            published(3, UgcStatus::Updatable, true),
            published(4, UgcStatus::Corrupted, true),
            published(5, UgcStatus::Missing, false),
        ]
        .into_iter()
        .map(|m| (m.published_file_id, m))
        .collect();
        assert_eq!(outdated_of(&details, &[1, 2, 3, 4, 5, 6]), [2, 3, 4], "not without a file to get, nor unknown");
        assert!(outdated_of(&details, &[1]).is_empty());
    }
}
