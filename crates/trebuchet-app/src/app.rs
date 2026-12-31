//! The window: navigation on the left, the active panel on the right.
//!
//! The navigation starts with the Dashboard, then two labelled groups (game and mods, servers), Toolbox and
//! Settings at the bottom above the Steam widget. The original had the Dashboard among the lower panels; the
//! panels and their availability are the same. Ctrl+1 … Ctrl+9 open the panels in this order, Ctrl+B folds the menu.

use crate::demo::Demo;
use crate::frame;
use crate::i18n::{Lang, LangExt};
use crate::panels;
use crate::store::{File, Store};
use crate::theme::{self, Palette, ThemeMode, tint};
use crate::widgets::{self, Kind, Tone, radial_glow, sid, vertical_gradient};
use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use egui_phosphor::regular as icon;
use std::path::PathBuf;
use trebuchet_core::GameEdition;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelId {
    Mods,
    GameSaves,
    Sync,
    ServerSaves,
    Consoles,
    Dashboard,
    DiscordBot,
    Toolbox,
    Settings,
}

/// A group of the navigation; the label is German/English.
pub struct NavGroup {
    pub label: (&'static str, &'static str),
    /// Shown above the panels in the navigation (the overview needs no heading).
    pub heading: bool,
    pub panels: &'static [PanelId],
}

impl PanelId {
    /// Order of the navigation: the overview first, then the game side, then the server side.
    pub const GROUPS: [NavGroup; 3] = [
        NavGroup { label: ("Übersicht", "Overview"), heading: false, panels: &[Self::Dashboard] },
        NavGroup {
            label: ("Spiel & Mods", "Game & mods"),
            heading: true,
            panels: &[Self::Mods, Self::Sync, Self::GameSaves],
        },
        NavGroup {
            label: ("Server", "Servers"),
            heading: true,
            panels: &[Self::ServerSaves, Self::Consoles, Self::DiscordBot],
        },
    ];
    /// At the bottom, above the Steam widget.
    pub const FOOTER: NavGroup =
        NavGroup { label: ("System", "System"), heading: false, panels: &[Self::Toolbox, Self::Settings] };

    /// All panels in the order of the navigation (Ctrl+1 … Ctrl+9).
    pub fn ordered() -> impl Iterator<Item = PanelId> {
        Self::GROUPS.iter().chain(std::iter::once(&Self::FOOTER)).flat_map(|g| g.panels.iter().copied())
    }

    /// Number of the keyboard shortcut (Ctrl+n).
    pub fn shortcut(self) -> usize {
        Self::ordered().position(|p| p == self).unwrap_or(0) + 1
    }

    pub fn group(self) -> &'static NavGroup {
        Self::GROUPS
            .iter()
            .chain(std::iter::once(&Self::FOOTER))
            .find(|g| g.panels.contains(&self))
            .unwrap_or(&Self::FOOTER)
    }

    /// Whether the panel can be opened, and if not, why (`CanBeOpened` of the original panels).
    pub fn availability(self, s: &AppState) -> Result<(), &'static str> {
        let l = s.lang;
        let instances = s.instance_count();
        match self {
            Self::GameSaves if !s.client_ready() => Err(l.t(
                "Zuerst in den Einstellungen den Spielordner wählen und die Spieldateien verwalten lassen.",
                "Choose the game folder and let Trebuchet manage the game files in the settings first.",
            )),
            Self::ServerSaves | Self::Consoles if instances == 0 => Err(l.t(
                "Zuerst in den Einstellungen Server-Instanzen einrichten.",
                "Set up server instances in the settings first.",
            )),
            Self::Dashboard if !s.client_ready() && instances == 0 => Err(l.t(
                "Zuerst in den Einstellungen das Spiel oder Server einrichten.",
                "Set up the game or servers in the settings first.",
            )),
            _ => Ok(()),
        }
    }

    pub fn icon(self) -> &'static str {
        match self {
            Self::Mods => icon::PUZZLE_PIECE,
            Self::GameSaves => icon::GAME_CONTROLLER,
            Self::Sync => icon::ARROWS_CLOCKWISE,
            Self::ServerSaves => icon::HARD_DRIVES,
            Self::Consoles => icon::TERMINAL_WINDOW,
            Self::Dashboard => icon::SQUARES_FOUR,
            Self::DiscordBot => icon::DISCORD_LOGO,
            Self::Toolbox => icon::TOOLBOX,
            Self::Settings => icon::GEAR_SIX,
        }
    }

    /// Labels of the original (`Resources.PanelMods` …).
    pub fn label(self, l: Lang) -> &'static str {
        match self {
            Self::Mods => "Mods",
            Self::GameSaves => l.t("Spiel-Speicherstände", "Game Saves"),
            Self::Sync => l.t("Synchronisieren", "Synchronize"),
            Self::ServerSaves => l.t("Server-Speicherstände", "Server Saves"),
            Self::Consoles => l.t("Serverkonsole", "Server Consoles"),
            Self::Dashboard => "Dashboard",
            Self::DiscordBot => "Discord-Bot",
            Self::Toolbox => l.t("Werkzeugkiste", "Toolbox"),
            Self::Settings => l.t("Einstellungen", "Settings"),
        }
    }

    pub fn subtitle(self, l: Lang) -> &'static str {
        match self {
            Self::Mods => l.t("Mod-Listen, Workshop und Ladereihenfolge", "Mod lists, workshop and load order"),
            Self::GameSaves => {
                l.t("Profile des Spiels, Grafik und Verbindungen", "Game profiles, graphics and connections")
            }
            Self::Sync => l.t("Listen von einer Steam-Sammlung oder Adresse", "Lists from a Steam collection or URL"),
            Self::ServerSaves => {
                l.t("Welten, Neustarts, Warnungen und Backups", "Worlds, restarts, warnings and backups")
            }
            Self::Consoles => l.t("Logs, RCon und Spieler deiner Server", "Logs, RCon and players of your servers"),
            Self::Dashboard => l.t("Alles auf einen Blick", "Everything at a glance"),
            Self::DiscordBot => l.t("Server aus Discord steuern, sicher", "Control servers from Discord, safely"),
            Self::Toolbox => l.t("Aufräumen und Wartung", "Cleaning up and maintenance"),
            Self::Settings => {
                l.t("Darstellung, Downloads, Updates und Verzeichnisse", "Appearance, downloads, updates and folders")
            }
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "mods" => Self::Mods,
            "gamesaves" | "saves" => Self::GameSaves,
            "sync" => Self::Sync,
            "serversaves" => Self::ServerSaves,
            "consoles" | "console" => Self::Consoles,
            "dashboard" => Self::Dashboard,
            "discord" | "bot" => Self::DiscordBot,
            "toolbox" => Self::Toolbox,
            "settings" => Self::Settings,
            _ => return None,
        })
    }
}

/// Text being edited in the settings (written to the store when it is valid).
#[derive(Default)]
pub struct SettingsView {
    pub depot_path: String,
    /// The Windows logon entry of this edition exists (read once, `None`: not read yet).
    pub run_on_logon: Option<bool>,
}

pub struct ClientView {
    pub save: usize,
    pub modlist: usize,
    pub battleye: bool,
    pub running: bool,
}

/// Everything the panels show and change.
pub struct AppState {
    pub lang: Lang,
    pub theme: ThemeMode,
    pub edition: GameEdition,
    pub folded: bool,
    pub panel: PanelId,
    /// The settings files (`settings.*.json`, `settings.ui*.json`, `downloads.json`).
    pub store: Store,
    /// Sample data instead of this PC's (`--demo`, screenshots): nothing is written.
    pub sample: bool,
    /// `--experiment` was given.
    pub experiment_arg: bool,
    /// `--catapult` was given and is not done yet (the launcher starts the instances at its first tick).
    pub catapult: bool,
    pub demo: Demo,
    /// The one Steam service (`None` with sample data or without HTTP).
    pub steam: Option<std::sync::Arc<trebuchet_steam::Steam>>,
    /// The settings the Steam service runs with (applied again when they change).
    applied_steam: Option<trebuchet_steam::SteamSettings>,
    /// The mod lists and the view of the Mods panel.
    pub mod_lists: crate::profile_menu::ProfileMenu<trebuchet_data::ModListProfile>,
    pub mods_view: crate::mod_list::ModListView,
    /// The sync lists and the view of the Synchronize panel.
    pub sync_lists: crate::profile_menu::ProfileMenu<trebuchet_data::SyncProfile>,
    pub sync_view: crate::mod_list::ModListView,
    /// What Steam said about the workshop mods (`Steam.RequestModDetails`, cached by the service as well).
    pub mod_details: std::collections::HashMap<u64, trebuchet_steam::PublishedMod>,
    /// When the details of a mod were last asked for: one Steam did not answer is asked again after a minute.
    pub details_requested: std::collections::HashMap<u64, std::time::Instant>,
    pub details_received: std::collections::HashMap<u64, std::time::Instant>,
    pub next_detail_cleanup: Option<std::time::Instant>,
    pub details_loading: bool,
    /// Where the visible page ends, in the coordinates the panel draws in (they move with the scrolled page, so a
    /// panel that fills the window to here never grows by scrolling).
    pub page_bottom: f32,
    /// The Toolbox panel.
    pub toolbox: crate::panels::toolbox::ToolboxView,
    /// The workshop search window.
    pub workshop: crate::workshop::WorkshopView,
    /// Preview pictures of the workshop mods (cached on disk).
    pub thumbs: crate::thumbs::Thumbs,
    /// The launcher (its thread and handle) and the settings it reads; `None` with sample data.
    pub launcher: Option<trebuchet_launcher::LauncherThread>,
    launcher_settings: Option<trebuchet_launcher::SettingsStore>,
    /// The version of the settings the launcher has.
    pushed_config: u64,
    /// `KeepSystemAwake` as the launcher has it.
    pushed_keep_awake: Option<bool>,
    /// What the dashboard keeps between frames (load history, selections, profile details).
    pub dash: crate::panels::dashboard::DashView,
    pub console: crate::panels::console::ConsoleView,
    pub settings: SettingsView,
    pub client: ClientView,
    /// Sample data: the game counts as set up (see [`AppState::client_ready`]).
    pub client_ready: bool,
    /// The game saves (`ClientProfiles`) and the one the Game Saves panel edits.
    pub client_saves: crate::profile_menu::ProfileMenu<trebuchet_data::ClientProfile>,
    pub game_saves: crate::panels::game_saves::GameSavesView,
    /// The server saves (`ServerProfiles`) and what the Server Saves panel edits.
    pub server_saves: crate::profile_menu::ProfileMenu<trebuchet_data::ServerProfile>,
    pub server_view: crate::panels::server_saves::ServerSavesView,
    /// The Discord bot panel.
    pub discord: crate::panels::discord_bot::DiscordBotView,
    /// The Mod API push and its settings (`modapi.<edition>.json`).
    pub modapi: crate::modapi::ModApiView,
    /// The last look at the game folder: path, when, valid ([`AppState::client_install_valid`]).
    client_check: std::cell::RefCell<Option<(String, std::time::Instant, bool)>>,
    /// The maps of the map field (`maps.json` next to Trebuchet, or the built-in list).
    pub maps: Vec<trebuchet_data::maps::MapPreset>,
    /// Settings › Move & back up: found once in the background.
    pub migration: Option<crate::panels::migration::MigrationStatus>,
    pub migration_loading: bool,
    /// Modal dialogs; flows ask and await the answer.
    pub dialogs: crate::dialogs::Dialogs,
    /// Runs the flows (dialogs, launcher calls) off the UI thread.
    pub rt: tokio::runtime::Handle,
    /// Results of the flows, applied at the start of the next frame.
    pub events: (std::sync::mpsc::Sender<AppEvent>, std::sync::mpsc::Receiver<AppEvent>),
    /// The game, a server or a download runs: saves and folders must not change (`TaskBlocker`).
    pub busy: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// While true the launcher starts no server on its own: the start still asks whether to install an update.
    pub catapult_hold: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// What a flow reports back to the window.
pub enum AppEvent {
    /// A change of the settings (saved shortly after).
    Config(crate::operations::ConfigEdit),
    /// Trebuchet starts again (after a change of a folder; `elevated`: as administrator).
    Restart { elevated: bool },
    /// Trebuchet closes (it cannot run, the user was told why).
    Quit,
    /// The language chosen at the first start.
    Language(Lang),
    /// What Steam said about workshop mods.
    ModDetails(Vec<trebuchet_steam::PublishedMod>),
    /// Mods were downloaded or removed: look at the files again.
    ModsChanged,
    /// A page of the workshop search (`None`: Steam did not answer).
    WorkshopPage { request: u64, page: Option<trebuchet_steam::WorkshopSearchPage> },
    /// A workshop mod joins the mod list that was selected when it was asked for.
    ModAdd { list: String, id: u64 },
    /// New entries of the selected mod list (edited as text).
    ModListEntries(Vec<String>),
    /// A profile to select (after create, import, duplicate, rename or delete; `None`: nothing selected).
    ProfileSelect { kind: trebuchet_data::files::ProfileKind, name: Option<String> },
    /// The folder of the saves and profiles changes: saved at once; the reply tells whether that worked.
    SwitchProfileDirectory {
        directory: String,
        cleanup: String,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    /// A stop or restart was chosen in the delay dialog (sample data until the launcher is connected).
    ServerCountdown { instance: usize, restart: bool, delay: std::time::Duration },
    /// The automatic restarts of an instance pause; `None`: only the countdown was cancelled.
    ServerPause { instance: usize, pause: Option<std::time::Duration> },
    /// What Settings › Move & back up shows.
    MigrationStatus(Box<crate::panels::migration::MigrationStatus>),
    /// An export or import ended: look again.
    MigrationRefresh,
    /// The game crashed; its log says why.
    GameCrashed(std::sync::Arc<trebuchet_launcher::game_crash::GameCrash>),
    /// A server refused the game for its mods: how the list differs.
    ModMismatch(std::sync::Arc<trebuchet_launcher::game_crash::ClientModMismatch>),
    /// The entries of a mod list are replaced (the list of the server after a refusal).
    ModListReplace { list: String, expected: Vec<String>, entries: Vec<String> },
    /// A newer Trebuchet is offered (`version`; `running`: the version of now): told in the audit channel of the bot.
    UpdateOffered { version: String, running: String },
    /// The network field of a server save (or its RCon test) found something.
    Network(crate::panels::server_network::NetworkEvent),
}

impl AppState {
    /// Runs a flow on the runtime; it may ask dialogs and report through `events`.
    pub fn spawn<F>(&self, flow: impl FnOnce(crate::dialogs::Dialogs, std::sync::mpsc::Sender<AppEvent>) -> F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let future = flow(self.dialogs.clone(), self.events.0.clone());
        self.rt.spawn(future);
    }

    /// Applies what the flows reported.
    fn apply_events(&mut self, ctx: &egui::Context) {
        while let Ok(event) = self.events.1.try_recv() {
            match event {
                AppEvent::Config(edit) => {
                    edit(&mut self.store.config);
                    self.store.changed(File::Config);
                }
                AppEvent::Restart { elevated } => {
                    self.sync_settings();
                    self.store.flush();
                    if self.sample {
                        tracing::info!("sample data: no restart");
                        continue;
                    }
                    match trebuchet_os::elevation::restart_current(self.edition, elevated) {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => {
                            tracing::error!("cannot restart Trebuchet: {e}");
                            // The panels still hold the old folders: Trebuchet must not keep running.
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                    }
                }
                AppEvent::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                AppEvent::Language(lang) => self.lang = lang,
                AppEvent::ProfileSelect { kind, name } => self.select_profile(kind, name),
                AppEvent::ModDetails(details) => {
                    self.details_loading = false;
                    self.next_detail_cleanup = None;
                    let now = std::time::Instant::now();
                    for d in details {
                        self.details_received.insert(d.published_file_id, now);
                        self.mod_details.insert(d.published_file_id, d);
                    }
                }
                AppEvent::ModsChanged => {
                    self.mods_view.rescan();
                    self.sync_view.rescan();
                }
                AppEvent::WorkshopPage { request, page } => self.workshop.page_loaded(request, page),
                AppEvent::Network(event) => self.server_view.network.apply(event),
                AppEvent::GameCrashed(crash) => crate::operations::show_game_crash(self, crash),
                AppEvent::ModMismatch(mismatch) => crate::operations::show_mod_mismatch(self, mismatch),
                AppEvent::ModListReplace { list, expected, entries } => {
                    let mut changed_meanwhile = false;
                    self.mod_lists.update_named(&list, |profile| {
                        if profile.modlist != expected {
                            changed_meanwhile = true;
                            return false;
                        }
                        tracing::info!("Mod list {list} takes the list of the server ({} mods)", entries.len());
                        profile.modlist = entries;
                        true
                    });
                    if changed_meanwhile {
                        tracing::warn!("Mod list {list} changed since the game started: the server list is not taken");
                        let l = self.lang;
                        self.spawn(move |dialogs, _| async move {
                            let text = l.t(
                                "Die Modliste wurde seit dem Spielstart geändert und bleibt, wie sie ist. Nach dem nächsten Versuch zeigt Trebuchet den Vergleich neu.",
                                "The mod list changed since the game started and stays as it is. After the next try Trebuchet shows the comparison again.",
                            );
                            dialogs.error(l.t("Liste nicht übernommen", "List not taken"), text).await;
                        });
                    }
                    self.mods_view.rescan();
                }
                AppEvent::UpdateOffered { version, running } => self.discord.post_trebuchet_update(&version, &running),
                AppEvent::ModAdd { list, id } => {
                    self.mod_lists.update_named(&list, |profile| {
                        // Duplicates are ignored (`ModListViewModel.Add`).
                        let known =
                            profile.modlist.iter().any(|x| trebuchet_data::modlist::try_parse_mod_id(x) == Some(id));
                        if !known {
                            profile.modlist.push(id.to_string());
                        }
                        !known
                    });
                    self.mods_view.rescan();
                }
                AppEvent::ModListEntries(entries) => {
                    if let Some(profile) = self.mod_lists.profile.as_mut() {
                        profile.modlist = entries;
                        self.mod_lists.save();
                        self.mods_view.rescan();
                    }
                }
                AppEvent::SwitchProfileDirectory { directory, cleanup, reply } => {
                    let config = &mut self.store.config;
                    let old = (config.profile_directory.clone(), config.profile_directory_cleanup.clone());
                    config.profile_directory = directory;
                    config.profile_directory_cleanup = cleanup;
                    let result = self.store.save_now(File::Config);
                    if result.is_err() {
                        let config = &mut self.store.config;
                        (config.profile_directory, config.profile_directory_cleanup) = old;
                    }
                    let _ = reply.send(result);
                }
                AppEvent::ServerCountdown { instance, restart, delay } => {
                    if let Some(server) = self.demo.servers.get_mut(instance) {
                        if delay.is_zero() {
                            server.state = if restart {
                                crate::demo::ServerState::Starting
                            } else {
                                crate::demo::ServerState::Stopped
                            };
                            server.countdown = None;
                        } else {
                            let secs = delay.as_secs() as u32;
                            server.countdown = Some(crate::demo::Countdown { remaining_s: secs, restart });
                        }
                    }
                }
                AppEvent::MigrationStatus(status) => {
                    self.migration = Some(*status);
                    self.migration_loading = false;
                }
                AppEvent::MigrationRefresh => {
                    self.migration = None;
                    self.migration_loading = false;
                }
                AppEvent::ServerPause { instance, pause } => {
                    if let Some(server) = self.demo.servers.get_mut(instance) {
                        server.countdown = None;
                        let _ = pause;
                    }
                }
            }
        }
        panels::mods::prune_details(self, std::time::Instant::now());
    }
}

impl AppState {
    /// The game is found and its files are managed (`Tools.IsClientInstallValid && ManageClient`); sample data:
    /// as `client_ready` says.
    pub fn client_ready(&self) -> bool {
        if self.sample {
            return self.client_ready;
        }
        self.store.config.manage_client && self.client_install_valid()
    }

    /// `Tools.IsClientInstallValid` for the folder of the settings; the disk is asked at most every 2 s (the sidebar
    /// and the dashboard ask every frame).
    pub fn client_install_valid(&self) -> bool {
        let path = &self.store.config.client_path;
        let mut check = self.client_check.borrow_mut();
        if let Some((checked, at, valid)) = check.as_ref()
            && checked == path
            && at.elapsed() < std::time::Duration::from_secs(2)
        {
            return *valid;
        }
        let valid = crate::operations::is_client_install_valid(path, self.edition);
        *check = Some((path.clone(), std::time::Instant::now(), valid));
        valid
    }

    /// Experimental options are shown (`--experiment` or `UIConfig.Experiments`, `AppSetup.Experiment`).
    pub fn experiments(&self) -> bool {
        self.experiment_arg || self.store.ui.experiments
    }

    /// Server instances of this Trebuchet (`ServerInstanceCount`; sample data: the sample servers).
    pub fn instance_count(&self) -> usize {
        if self.sample { self.demo.servers.len() } else { self.store.config.server_instance_count.max(0) as usize }
    }

    /// The launcher, when it runs.
    pub fn handle(&self) -> Option<trebuchet_launcher::LauncherHandle> {
        self.launcher.as_ref().map(|thread| thread.handle.clone())
    }

    /// Gives the launcher the settings when they changed, and `KeepSystemAwake`; takes over what runs as the busy
    /// flag (`TaskBlocker`).
    pub(crate) fn sync_launcher(&mut self) {
        let (Some(thread), Some(settings)) = (&self.launcher, &self.launcher_settings) else { return };
        if self.pushed_config != self.store.config_version {
            let config = self.store.config.clone();
            settings.update(|c| *c = config);
            self.pushed_config = self.store.config_version;
        }
        let keep_awake = self.store.ui.keep_system_awake;
        if self.pushed_keep_awake != Some(keep_awake) {
            self.pushed_keep_awake = Some(keep_awake);
            let handle = thread.handle.clone();
            self.rt.spawn(async move {
                let _ = handle.set_keep_system_awake(keep_awake).await;
            });
        }
        let snapshot = thread.handle.snapshot();
        let busy = !snapshot.can_download_mods() || snapshot.anything_running_or_starting;
        self.busy.store(busy, std::sync::atomic::Ordering::Relaxed);
    }

    /// Gives the Steam service the download settings when they changed (backend, fallback, path, parallel
    /// downloads, verify all).
    fn apply_steam_settings(&mut self) {
        let Some(steam) = &self.steam else { return };
        let settings = crate::steam_service::settings(&self.store);
        if self.applied_steam.as_ref() != Some(&settings) {
            steam.set_settings(settings.clone());
            self.applied_steam = Some(settings);
        }
    }

    /// Selects a profile in its menu and remembers it in the UI settings (`CurrentClientProfile` …).
    fn select_profile(&mut self, kind: trebuchet_data::files::ProfileKind, name: Option<String>) {
        use trebuchet_data::files::ProfileKind;
        match kind {
            ProfileKind::Client => {
                self.client_saves.select(name);
                if let Some(uri) = self.client_saves.selected_uri() {
                    self.store.ui.current_client_profile = uri;
                    self.store.changed(File::Ui);
                }
            }
            ProfileKind::Server => {
                self.server_saves.select(name);
                if let Some(uri) = self.server_saves.selected_uri() {
                    self.store.ui.current_server_profile = uri;
                    self.store.changed(File::Ui);
                }
            }
            ProfileKind::ModList => {
                self.mod_lists.select(name);
                self.mods_view.rescan();
                if let Some(uri) = self.mod_lists.selected_uri() {
                    self.store.ui.current_modlist_profile = uri;
                    self.store.changed(File::Ui);
                }
            }
            ProfileKind::Sync => {
                self.sync_lists.select(name);
                self.sync_view.rescan();
                self.store.ui.current_sync_profile = self.sync_lists.selected_uri().unwrap_or_default();
                self.store.changed(File::Ui);
            }
        }
    }

    /// Carries what the window changes directly (theme, language, folded menu) into the UI settings.
    fn sync_settings(&mut self) {
        let theme = self.theme.plateform_theme();
        if self.store.ui.plateform_theme != theme {
            self.store.ui.plateform_theme = theme;
            self.store.theme_changed();
        }
        if Lang::from_code(&self.store.ui.ui_culture) != self.lang || self.store.ui.ui_culture.is_empty() {
            self.store.ui.ui_culture = self.lang.code().to_string();
            self.store.culture_changed();
        }
        if self.store.ui.folded_menu != self.folded {
            self.store.ui.folded_menu = self.folded;
            self.store.changed(File::Ui);
        }
    }
}

/// Starts the launcher thread on the settings of the edition (`SettingsStore` with the settings file) and the shared
/// Steam service; the first tick attaches to servers and the game that already run.
fn start_launcher(
    store: &Store,
    options: &Options,
    lang: Lang,
    steam: std::sync::Arc<trebuchet_steam::Steam>,
    catapult_hold: std::sync::Arc<std::sync::atomic::AtomicBool>,
) -> (Option<trebuchet_launcher::LauncherThread>, Option<trebuchet_launcher::SettingsStore>) {
    let settings = match store.path(File::Config) {
        Some(path) => trebuchet_launcher::SettingsStore::with_path(store.config.clone(), path),
        None => trebuchet_launcher::SettingsStore::new(store.config.clone()),
    };
    let mut launcher_options = trebuchet_launcher::LauncherOptions::new(options.edition);
    launcher_options.catapult = options.catapult;
    launcher_options.experiment = options.experiment || store.ui.experiments;
    launcher_options.hold_catapult = catapult_hold;
    launcher_options.culture = match lang {
        Lang::De => "de-DE",
        Lang::Fr => "fr-FR",
        Lang::En => "en-US",
    }
    .to_string();
    let deps = trebuchet_launcher::LauncherDeps::system(settings.clone(), launcher_options, steam);
    match trebuchet_launcher::spawn_launcher(deps, true) {
        Ok(thread) => (Some(thread), Some(settings)),
        Err(e) => {
            tracing::error!("the launcher could not start: {e}");
            (None, None)
        }
    }
}

/// What `ServerProfilePanel` does when it is made: the example save once (`CreateExampleProfileOnce`), then the
/// untouched default texts of the settings and of every save in the UI language and the required log filters
/// (`UpdateStoredDefaults`).
fn prepare_server_saves(
    store: &mut Store,
    servers: &trebuchet_data::files::ProfileStore<trebuchet_data::ServerProfile>,
    lang: Lang,
) -> Vec<String> {
    let language = trebuchet_data::UiLanguage::from_culture(lang.code());
    if !store.ui.example_server_profile_created {
        match trebuchet_data::example_profile::create_example_if_missing(servers, language) {
            Ok(created) => {
                if let Some(name) = created {
                    tracing::info!("Created the example server save {name}");
                }
                store.ui.example_server_profile_created = true;
                store.changed(File::Ui);
            }
            Err(e) => tracing::warn!("Could not create the example server save: {e}"),
        }
    }
    if trebuchet_data::localized::localize_config(&mut store.config, language) {
        store.changed(File::Config);
    }
    let names = servers.list();
    for name in &names {
        let Ok(mut profile) = servers.load(name) else { continue };
        if trebuchet_data::localized::localize_profile(&mut profile, language)
            | trebuchet_data::log_filters::ensure_required_server_filters(&mut profile.log_filters)
            && let Err(e) = servers.save(name, &profile)
        {
            tracing::warn!("Could not update the stored default texts and log filters of {name}: {e}");
        }
    }
    names
}

/// Start options (`--theme`, `--panel`, `--screenshot` …), see `main.rs`.
#[derive(Debug, Default)]
pub struct Options {
    /// Also used by session logging and the crash handler. Absent for sample data.
    pub startup_ui: Option<trebuchet_data::ui_config::LoadedUiConfig>,
    /// Overrides the theme of the settings (not saved).
    pub theme: Option<ThemeMode>,
    /// Overrides the language of the settings (not saved).
    pub lang: Option<Lang>,
    /// Sample data, nothing is read or written (`--demo`; always for `--screenshot`).
    pub demo: bool,
    /// `--experiment`: experimental options on, whatever the settings say.
    pub experiment: bool,
    /// `--catapult`: every server instance that is not running starts at the first tick.
    pub catapult: bool,
    pub panel: Option<PanelId>,
    pub edition: GameEdition,
    pub folded: bool,
    pub screenshot: Option<PathBuf>,
    pub scale: f32,
    /// Use the window frame of the system instead of the own title bar.
    pub native_frame: bool,
    /// `--demo-dialog <kind>`: opens a sample dialog (for screenshots of the design).
    pub demo_dialog: Option<String>,
    /// `--demo-client-running`: the sample game client runs (for screenshots of its load).
    pub demo_client_running: bool,
    /// The kept events of the app log (`AppLogging.memory`) for the Trebuchet and Steam tabs of the consoles.
    pub memory_log: Option<trebuchet_support::logging::InMemoryLog>,
}

pub struct TrebuchetApp {
    /// Owns the runtime of the flows (dropped last).
    _rt: tokio::runtime::Runtime,
    state: AppState,
    native_frame: bool,
    applied_theme: Option<ThemeMode>,
    screenshot: Option<PathBuf>,
    frame: u32,
}

impl AppState {
    pub fn new(options: &Options, ctx: egui::Context, rt: tokio::runtime::Handle) -> Self {
        let mut store = match &options.startup_ui {
            Some(ui) => Store::load(options.edition, ui),
            None => Store::in_memory(options.edition),
        };
        let theme = options.theme.unwrap_or(ThemeMode::from_plateform_theme(store.ui.plateform_theme));
        let lang = options.lang.unwrap_or_else(|| Lang::from_code(&store.ui.ui_culture));
        let startup = store.startup(lang);
        let demo = Demo::new();
        let (client_saves, server_saves, mod_lists, sync_lists, steam) = if options.demo || startup.is_err() {
            let servers: Vec<&str> = demo.servers.iter().map(|x| x.name).collect();
            let lists: Vec<&str> = demo.modlists.to_vec();
            (
                crate::profile_menu::ProfileMenu::sample(&demo.saves),
                crate::profile_menu::ProfileMenu::sample(&servers),
                crate::profile_menu::ProfileMenu::sample(&lists),
                crate::profile_menu::ProfileMenu::sample(&["Clan-Server (Sammlung)"]),
                None,
            )
        } else {
            let files = trebuchet_data::files::AppFiles::new(&store.paths());
            let servers = prepare_server_saves(&mut store, &files.server, lang);
            let steam = crate::steam_service::create(&store, options.edition);
            (
                crate::profile_menu::ProfileMenu::new(files.client, &store.ui.current_client_profile, false),
                crate::profile_menu::ProfileMenu::with_list(
                    files.server,
                    servers,
                    &store.ui.current_server_profile,
                    false,
                ),
                crate::profile_menu::ProfileMenu::new(files.mods, &store.ui.current_modlist_profile, false),
                crate::profile_menu::ProfileMenu::new(files.sync, &store.ui.current_sync_profile, true),
                steam,
            )
        };
        // The start actions ask for an update first (Windows only): no server starts on its own until then.
        let catapult_hold = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            cfg!(windows) && startup.is_ok() && store.is_persistent(),
        ));
        // The launcher, on the settings of the edition and the shared Steam service.
        let (launcher, launcher_settings) = match (&steam, &startup, options.demo) {
            (Some(steam), Ok(()), false) => start_launcher(&store, options, lang, steam.clone(), catapult_hold.clone()),
            _ => (None, None),
        };
        // The window shows a new state of the launcher at once, and draws nothing in between. A tick that only moved
        // the clock of the launcher on (every 2 s, also with nothing running) draws nothing.
        if let Some(thread) = &launcher {
            let mut snapshots = thread.handle.subscribe_snapshot();
            let ctx = ctx.clone();
            rt.spawn(async move {
                let mut shown: Option<std::sync::Arc<trebuchet_launcher::LauncherSnapshot>> = None;
                while snapshots.changed().await.is_ok() {
                    let snapshot = snapshots.borrow_and_update().clone();
                    if shown.as_deref().is_none_or(|before| snapshot_shows_change(before, &snapshot)) {
                        ctx.request_repaint();
                    }
                    shown = Some(snapshot);
                }
            });
        }
        // Sample data: the sample mods in the first mod list, described as Steam would.
        let mut mod_lists = mod_lists;
        let mut sync_lists = sync_lists;
        let mut client_saves = client_saves;
        let mut mod_details = std::collections::HashMap::new();
        if options.demo {
            if let Some(profile) = mod_lists.profile.as_mut() {
                profile.modlist = demo.mods.iter().map(|m| m.id.to_string()).collect();
            }
            if let Some(profile) = sync_lists.profile.as_mut() {
                profile.sync_url = "https://steamcommunity.com/sharedfiles/filedetails/?id=3051234567".into();
                profile.modlist = demo.mods.iter().take(6).map(|m| m.id.to_string()).collect();
                profile.client_connections = vec![trebuchet_data::ClientConnection {
                    name: "Clan PvE".into(),
                    ip_address: "203.0.113.24".into(),
                    port: 7777,
                    password: "geheim".into(),
                }];
            }
            if let Some(profile) = client_saves.profile.as_mut() {
                profile.client_connections = vec![trebuchet_data::ClientConnection {
                    name: "Clan PvE".into(),
                    ip_address: "203.0.113.24".into(),
                    port: 7777,
                    password: "geheim".into(),
                }];
            }
            mod_details = demo.published_mods().into_iter().map(|d| (d.published_file_id, d)).collect();
        }
        let maps = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(trebuchet_data::maps::load_map_list))
            .unwrap_or_else(trebuchet_data::maps::default_map_list);
        let folded = options.folded || store.ui.folded_menu;
        let settings = SettingsView {
            depot_path: store
                .backend
                .depot_downloader_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            run_on_logon: None,
        };
        let mut state = Self {
            lang,
            theme,
            edition: options.edition,
            folded,
            panel: options.panel.unwrap_or(PanelId::Dashboard),
            sample: options.demo,
            experiment_arg: options.experiment,
            catapult: options.catapult,
            store,
            demo,
            steam,
            applied_steam: None,
            mod_lists,
            mods_view: Default::default(),
            sync_lists,
            sync_view: Default::default(),
            mod_details,
            details_requested: Default::default(),
            details_received: Default::default(),
            next_detail_cleanup: None,
            details_loading: false,
            page_bottom: 0.0,
            toolbox: Default::default(),
            launcher,
            launcher_settings,
            pushed_config: 0,
            pushed_keep_awake: None,
            dash: Default::default(),
            workshop: Default::default(),
            thumbs: crate::thumbs::Thumbs::new(
                rt.clone(),
                if options.demo { None } else { crate::thumbs::Thumbs::default_dir() },
            ),
            console: Default::default(),
            settings,
            client: ClientView { save: 0, modlist: 0, battleye: false, running: options.demo_client_running },
            client_ready: true,
            client_saves,
            game_saves: Default::default(),
            server_saves,
            server_view: Default::default(),
            discord: Default::default(),
            modapi: Default::default(),
            client_check: Default::default(),
            maps,
            migration: None,
            migration_loading: false,
            dialogs: crate::dialogs::Dialogs::new(ctx.clone()),
            rt,
            events: std::sync::mpsc::channel(),
            busy: Default::default(),
            catapult_hold,
        };
        // The Mod API settings; sample data saves nothing.
        let modapi_dir = (!state.sample && state.store.is_persistent()).then(|| state.store.config_dir.clone());
        state.modapi = crate::modapi::ModApiView::load(modapi_dir, state.edition);
        // The Discord bot and the Mod API run on the launcher through its bridge (`LauncherBotActions`).
        if !state.sample
            && let (Some(thread), Some(settings)) = (&state.launcher, &state.launcher_settings)
        {
            let bridge = trebuchet_launcher::LauncherBotActions::new(
                thread.handle.clone(),
                settings.clone(),
                state.edition,
                &state.rt,
            );
            let settings = settings.clone();
            state.modapi.start(bridge.clone(), settings, state.edition, &state.rt);
            crate::panels::discord_bot::connect_launcher(
                &mut state,
                crate::panels::discord_bot::BotLauncher::of(bridge),
            );
        }
        if let Some(log) = &options.memory_log {
            state.console.attach_log(log);
        }
        if state.catapult {
            tracing::info!("--catapult: every server instance that is not running starts at the first tick");
        }
        // What the launcher checks (every update check and after each update of mods) is what the mod lists show;
        // a crash of the game is told in a message.
        if let Some(thread) = &state.launcher {
            let mut launcher_events = thread.handle.subscribe_events();
            let (events, ctx) = (state.events.0.clone(), ctx.clone());
            state.rt.spawn(async move {
                use tokio::sync::broadcast::error::RecvError;
                loop {
                    match launcher_events.recv().await {
                        Ok(trebuchet_launcher::LauncherEvent::ModVersionsChecked(mods)) => {
                            if events.send(AppEvent::ModDetails(mods.to_vec())).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                        Ok(trebuchet_launcher::LauncherEvent::GameCrashed(crash)) => {
                            if events.send(AppEvent::GameCrashed(crash)).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                        Ok(trebuchet_launcher::LauncherEvent::ModMismatch(mismatch)) => {
                            if events.send(AppEvent::ModMismatch(mismatch)).is_err() {
                                break;
                            }
                            ctx.request_repaint();
                        }
                        Ok(_) | Err(RecvError::Lagged(_)) => {}
                        Err(RecvError::Closed) => break,
                    }
                }
            });
        }
        if let Err(message) = startup {
            tracing::error!("{message}");
            state.spawn(move |dialogs, events| async move {
                dialogs.error("Trebuchet", message).await;
                let _ = events.send(AppEvent::Quit);
            });
        } else if state.store.is_persistent() {
            crate::operations::start_actions(&state);
        }
        state
    }
}

impl TrebuchetApp {
    pub fn new(ctx: &egui::Context, options: &Options) -> Self {
        theme::install_fonts(ctx);
        theme::install_styles(ctx);
        if options.scale > 0.0 && (options.scale - 1.0).abs() > f32::EPSILON {
            ctx.set_zoom_factor(options.scale);
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(worker_threads())
            .thread_name("trebuchet-flow")
            .enable_all()
            .build()
            .expect("tokio runtime");
        let state = AppState::new(options, ctx.clone(), rt.handle().clone());
        if let Some(kind) = &options.demo_dialog {
            crate::dialogs::demo(&state, kind);
        }
        Self {
            _rt: rt,
            state,
            native_frame: options.native_frame,
            applied_theme: None,
            screenshot: options.screenshot.clone(),
            frame: 0,
        }
    }

    /// `--screenshot`: render a few frames, save the window as PNG and close.
    fn handle_screenshot(&mut self, ui: &Ui) {
        let Some(path) = self.screenshot.clone() else { return };
        self.frame += 1;
        capture_screenshot(ui, &path, self.frame);
    }
}

/// The first ticks always repaint: the consoles wait for them before they read the logs of the stopped servers.
const STARTUP_TICKS: u64 = 4;

/// False when `now` differs from `before` only in the clock of the launcher (its tick count and time): nothing on
/// screen changes then.
fn snapshot_shows_change(
    before: &trebuchet_launcher::LauncherSnapshot,
    now: &trebuchet_launcher::LauncherSnapshot,
) -> bool {
    if now.ticks <= STARTUP_TICKS {
        return true;
    }
    let clockless = |s: &trebuchet_launcher::LauncherSnapshot| trebuchet_launcher::LauncherSnapshot {
        ticks: 0,
        updated_utc: None,
        ..s.clone()
    };
    clockless(before) != clockless(now)
}

/// Uptimes and countdowns move on: a server or the game runs, starts, stops or waits for a restart.
fn clocks_run(snapshot: &trebuchet_launcher::LauncherSnapshot) -> bool {
    snapshot.anything_running_or_starting || snapshot.client.is_some() || snapshot.client_crash_window
}

/// The screenshot asked for by [`capture_screenshot`] is saved: the window closes.
static SCREENSHOT_SAVED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Asks for a screenshot after a few frames (`frame` counts them), saves it to `path` as PNG and closes the window.
pub fn capture_screenshot(ui: &Ui, path: &std::path::Path, frame: u32) {
    use std::sync::atomic::Ordering;
    ui.ctx().request_repaint();
    if frame == 12 {
        let path = path.to_path_buf();
        let callback = egui::ScreenshotCallback::new(move |image| {
            let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            match image::RgbaImage::from_raw(image.width() as u32, image.height() as u32, bytes)
                .map(|img| img.save(&path))
            {
                Some(Ok(())) => tracing::info!("screenshot saved to {}", path.display()),
                Some(Err(e)) => tracing::error!("cannot save screenshot: {e}"),
                None => tracing::error!("screenshot has an unexpected size"),
            }
            SCREENSHOT_SAVED.store(true, Ordering::Relaxed);
        });
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Screenshot(callback));
    }
    if SCREENSHOT_SAVED.load(Ordering::Relaxed) {
        ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl crate::window::WindowApp for TrebuchetApp {
    fn ui(&mut self, ui: &mut Ui) {
        if self.applied_theme != Some(self.state.theme) {
            ui.ctx().set_theme(self.state.theme.preference());
            self.applied_theme = Some(self.state.theme);
        }
        let p = Palette::current(ui.ctx());
        let state = &mut self.state;
        state.apply_events(ui.ctx());
        crate::panels::console::background(ui.ctx(), state);
        if state.sample {
            let busy = state.client.running || state.demo.servers.iter().any(|x| x.state.is_active());
            state.busy.store(busy, std::sync::atomic::Ordering::Relaxed);
        }
        if !state.dialogs.active() {
            shortcuts(ui, state);
        }
        let custom_frame = !self.native_frame;
        let window = ui.max_rect();

        let fold = ui.ctx().animate_bool_with_time(sid("fold"), state.folded, widgets::motion_time(0.18));
        let width = egui::lerp(240.0..=76.0, fold);
        egui::Panel::left("navigation")
            .resizable(false)
            .exact_size(width)
            .show_separator_line(false)
            .frame(Frame::new().fill(p.sidebar).inner_margin(Margin::symmetric(12, 16)))
            .show(ui, |ui| {
                if custom_frame {
                    // The logo area moves the window too.
                    let header = Rect::from_min_size(
                        ui.max_rect().min - vec2(12.0, 16.0),
                        vec2(ui.max_rect().width() + 24.0, 76.0),
                    );
                    frame::drag_area(ui, header, "sidebar");
                }
                sidebar(ui, state, fold > 0.5)
            });

        egui::CentralPanel::default().frame(Frame::new().fill(p.bg)).show(ui, |ui| {
            let rect = ui.max_rect();
            // The edge of the navigation, and the ambient light: ember in Schatten, morning light in Licht.
            ui.painter().line_segment([rect.left_top(), rect.left_bottom()], Stroke::new(1.0, p.border));
            // Left out when the CPU draws the window: two big blended areas in every frame.
            if !crate::window::low_effects() {
                let glow = Rect::from_min_max(rect.left_top(), pos2(rect.right(), rect.top() + 260.0));
                let top = tint(p.glow, if p.dark { 0.07 } else { 0.16 });
                vertical_gradient(ui.painter(), glow, top, Color32::TRANSPARENT);
                radial_glow(
                    ui.painter(),
                    pos2(rect.left() + 120.0, rect.top() + 20.0),
                    260.0,
                    tint(p.glow, if p.dark { 0.08 } else { 0.14 }),
                );
            }

            // Own title bar: the header of the panel moves the window; the window buttons sit above it.
            let top = if custom_frame {
                frame::drag_area(ui, Rect::from_min_size(rect.min, vec2(rect.width(), 108.0)), "header");
                frame::CONTROLS_HEIGHT as i8 + 6
            } else {
                24
            };
            Frame::new().inner_margin(Margin { left: 32, right: 32, top, bottom: 8 }).show(ui, |ui| topbar(ui, state));
            // Above the scrolling page, so it stays where it is.
            if panels::has_pinned(state.panel) {
                Frame::new()
                    .inner_margin(Margin { left: 32, right: 32, top: 8, bottom: 6 })
                    .show(ui, |ui| panels::pinned(ui, state));
            }
            page(ui, state);
        });

        if custom_frame {
            let l = self.state.lang;
            let labels = [
                l.t("Minimieren", "Minimize"),
                l.t("Maximieren", "Maximize"),
                l.t("Wiederherstellen", "Restore"),
                l.t("Schließen", "Close"),
            ];
            frame::controls(ui, window, labels);
            frame::edges(ui, window);
        }
        let lang = self.state.lang;
        self.state.dialogs.show(ui, lang);
        crate::panels::discord_bot::show_windows(ui.ctx(), &mut self.state);
        crate::workshop::show(ui.ctx(), &mut self.state);
        self.state.sync_settings();
        self.state.apply_steam_settings();
        self.state.sync_launcher();
        if let Some(text) = crate::panels::dashboard::take_pending_copy() {
            ui.ctx().copy_text(text);
        }
        if let Some(thread) = &self.state.launcher
            && clocks_run(&thread.handle.snapshot())
        {
            // A new state of the launcher repaints at once (see `AppState::new`); this only moves the clocks on
            // (uptime, countdowns), so only while something runs.
            ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        }
        if let Some(wait) = self.state.store.flush_due() {
            ui.ctx().request_repaint_after(wait);
        }
        // While Steam downloads, the progress moves on live (Steam card, mod list rows), not only with the clock.
        if self.state.steam.as_ref().is_some_and(|s| s.status() != trebuchet_steam::SteamStatus::StandBy) {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(250));
        }
        self.handle_screenshot(ui);
    }

    fn on_exit(&mut self) {
        // The bot logs out first (at most 5 s), the Mod API stops, then the launcher ends.
        self.state.discord.shutdown();
        self.state.modapi.shutdown();
        self.state.sync_settings();
        self.state.store.flush();
        if let Some(launcher) = self.state.launcher.take() {
            launcher.shutdown();
        }
    }
}

/// What the Steam card shows: the connection and the download that runs.
struct SteamInfo {
    connected: bool,
    download: Option<Download>,
}

/// Title, progress 0..1, done and total items (when known), speed in MB/s (when known).
type Download = (String, f32, Option<(u32, u32)>, Option<f32>);

impl AppState {
    fn steam_info(&self) -> SteamInfo {
        let l = self.lang;
        if self.sample {
            return SteamInfo {
                connected: true,
                download: self.demo.download.map(|(title, prog, done, total, speed)| {
                    (title.to_string(), prog, Some((done, total)), Some(speed))
                }),
            };
        }
        let Some(steam) = &self.steam else { return SteamInfo { connected: false, download: None } };
        let status = steam.status();
        // The view copies the progress of every mod of the last download: only taken while one runs.
        let download = (status != trebuchet_steam::SteamStatus::StandBy).then(|| {
            let view = steam.progress().view();
            let active: Vec<u64> = view.active_items().map(|(id, _)| id).collect();
            let title = match status {
                trebuchet_steam::SteamStatus::UpdatingServers => l.t("Server-Update", "Server update").to_string(),
                // One mod under way: its name; several: how many (they download side by side).
                _ if active.len() == 1 => self
                    .mod_details
                    .get(&active[0])
                    .map(|d| d.title.clone())
                    .unwrap_or_else(|| format!("Mod {}", active[0])),
                _ if active.len() > 1 => match l {
                    Lang::De => format!("{} Mods werden geladen", active.len()),
                    Lang::En | Lang::Fr => format!("Downloading {} mods", active.len()),
                },
                _ => l.t("Mods werden geladen", "Downloading mods").to_string(),
            };
            let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
            let items = (view.mods_total > 0).then(|| (count(view.mods_done()), count(view.mods_total)));
            let speed = view.bytes_per_second.map(|b| (b / 1_000_000.0) as f32);
            (title, view.fraction(), items, speed)
        });
        SteamInfo { connected: steam.is_connected(), download }
    }

    /// Cancels the download that runs (`Steam.CancelOperation`).
    fn cancel_download(&mut self) {
        if self.sample {
            self.demo.download = None;
        } else if let Some(steam) = &self.steam {
            steam.cancel_operation();
        }
    }
}

fn sidebar(ui: &mut Ui, s: &mut AppState, folded: bool) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let time = ui.input(|i| i.time) as f32;
    let steam = s.steam_info();
    let download = steam.download.as_ref().map(|(_, prog, ..)| *prog);

    // Logo: the elixir fills while Steam downloads.
    ui.horizontal(|ui| {
        if folded {
            ui.add_space((ui.available_width() - 40.0) / 2.0);
        } else {
            ui.add_space(4.0);
        }
        let level = download.map(|prog| 0.3 + 0.55 * prog).unwrap_or(0.62);
        crate::logo::flask(ui, 42.0, level, time, download.is_some());
        if download.is_some() {
            widgets::animate(ui.ctx());
        }
        if !folded {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.add_space(2.0);
                ui.label(RichText::new("Trebuchet").font(theme::bold(19.0)).color(p.text));
                ui.label(
                    RichText::new(format!("Tot! · {}", s.edition.display_name()))
                        .font(theme::regular(11.5))
                        .color(p.text_muted),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| fold_button(ui, s, false));
        }
    });
    if folded {
        ui.vertical_centered(|ui| fold_button(ui, s, true));
    }
    ui.add_space(if compact_nav(ui) { 8.0 } else { 18.0 });

    // The groups scroll when the window is too low (with a visible bar); the footer stays at the bottom.
    ui.spacing_mut().scroll = egui::style::ScrollStyle::thin();
    let footer_id = sid(("nav-footer", folded));
    let footer_height = ui.ctx().data(|d| d.get_temp::<f32>(footer_id)).unwrap_or(300.0);
    let middle = (ui.available_height() - footer_height).max(60.0);
    let used = egui::ScrollArea::vertical()
        .id_salt("nav-groups")
        .max_height(middle)
        .auto_shrink([false, true])
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for group in &PanelId::GROUPS {
                if group.heading {
                    group_heading(ui, l.t(group.label.0, group.label.1), folded);
                }
                for panel in group.panels {
                    nav_panel(ui, s, *panel, folded);
                }
            }
        })
        .content_size
        .y
        .min(middle);
    ui.add_space((middle - used).max(0.0));

    let start = ui.cursor().top();
    ui.spacing_mut().item_spacing.y = 2.0;
    for panel in PanelId::FOOTER.panels {
        nav_panel(ui, s, *panel, folded);
    }
    ui.add_space(10.0);
    steam_widget(ui, s, folded);
    let height = ui.min_rect().bottom().max(ui.cursor().top()) - start;
    if (height - footer_height).abs() > 0.5 {
        ui.ctx().data_mut(|d| d.insert_temp(footer_id, height));
        ui.ctx().request_repaint();
    }
}

/// Ctrl+1 … Ctrl+9 open the panels in the order of the navigation, Ctrl+B folds the menu.
fn shortcuts(ui: &Ui, s: &mut AppState) {
    use egui::{Key, Modifiers};
    const KEYS: [Key; 9] =
        [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
    for (panel, key) in PanelId::ordered().zip(KEYS) {
        if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, key)) && panel.availability(s).is_ok() {
            s.panel = panel;
        }
    }
    if ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::B)) {
        s.folded = !s.folded;
    }
    // A panel that cannot be opened (any more) gives way to the first one that can, as in the original.
    if s.panel.availability(s).is_err()
        && let Some(first) = PanelId::ordered().find(|p| p.availability(s).is_ok())
    {
        s.panel = first;
    }
}

/// Whether the window is so low that the navigation tightens up.
fn compact_nav(ui: &Ui) -> bool {
    ui.ctx().content_rect().height() < 820.0
}

/// Folds or unfolds the navigation (Ctrl+B): next to the logo, or below it when folded.
fn fold_button(ui: &mut Ui, s: &mut AppState, folded: bool) {
    let l = s.lang;
    let (glyph, label) = if folded {
        (icon::CARET_DOUBLE_RIGHT, l.t("Menü ausklappen", "Expand menu"))
    } else {
        (icon::SIDEBAR_SIMPLE, l.t("Menü einklappen", "Collapse menu"))
    };
    let tooltip = format!("{label}  ·  {}", shortcut_text(l, "B"));
    if widgets::button(ui, widgets::Kind::Ghost, Some(glyph), "").on_hover_text(tooltip).clicked() {
        s.folded = !s.folded;
    }
}

fn shortcut_text(l: Lang, key: &str) -> String {
    format!("{}+{key}", l.t("Strg", "Ctrl"))
}

/// The heading of a group; a short line when the menu is folded.
fn group_heading(ui: &mut Ui, text: &str, folded: bool) {
    let p = Palette::current(ui.ctx());
    ui.add_space(if compact_nav(ui) { 6.0 } else { 12.0 });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
    if folded {
        let y = rect.center().y;
        ui.painter().line_segment(
            [pos2(rect.center().x - 12.0, y), pos2(rect.center().x + 12.0, y)],
            Stroke::new(1.0, p.border_strong),
        );
    } else {
        ui.painter().text(
            pos2(rect.left() + 12.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            text.to_uppercase(),
            theme::semibold(10.5),
            p.text_faint,
        );
    }
    ui.add_space(2.0);
}

/// One panel in the navigation, with its badge, shortcut and availability.
fn nav_panel(ui: &mut Ui, s: &mut AppState, panel: PanelId, folded: bool) {
    let l = s.lang;
    let snapshot = s.launcher.as_ref().map(|t| t.handle.snapshot());
    let badge = match panel {
        PanelId::Mods if !s.sample => {
            let n = snapshot.as_ref().map_or(0, |x| x.outdated_mods.len());
            (n > 0).then(|| (n.to_string(), Tone::Warning))
        }
        PanelId::Dashboard if !s.sample => {
            let crashed = snapshot.as_ref().map_or(0, |x| x.servers.iter().filter(|x| x.status.crashed).count());
            (crashed > 0).then(|| (crashed.to_string(), Tone::Danger))
        }
        PanelId::Mods => {
            let n = s.demo.count(|m| {
                matches!(
                    m.status,
                    crate::demo::ModStatus::Update
                        | crate::demo::ModStatus::Missing
                        | crate::demo::ModStatus::Corrupted
                )
            });
            (n > 0).then(|| (n.to_string(), Tone::Warning))
        }
        PanelId::Dashboard => {
            let crashed = s.demo.servers.iter().filter(|x| x.state == crate::demo::ServerState::Crashed).count();
            (crashed > 0).then(|| (crashed.to_string(), Tone::Danger))
        }
        _ => None,
    };
    let item = NavItem {
        glyph: panel.icon(),
        label: panel.label(l),
        active: s.panel == panel,
        badge,
        shortcut: Some(shortcut_text(l, &panel.shortcut().to_string())),
        disabled: panel.availability(s).err(),
    };
    if nav_item(ui, item, folded).clicked() {
        s.panel = panel;
    }
}

struct NavItem<'a> {
    glyph: &'a str,
    label: &'a str,
    active: bool,
    badge: Option<(String, Tone)>,
    shortcut: Option<String>,
    /// Why the panel cannot be opened.
    disabled: Option<&'a str>,
}

fn nav_item(ui: &mut Ui, item: NavItem<'_>, folded: bool) -> egui::Response {
    let p = Palette::current(ui.ctx());
    let enabled = item.disabled.is_none();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let height = if compact_nav(ui) { 34.0 } else { 40.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), sense);
    let t = ui.ctx().animate_bool_with_time(response.id, item.active, widgets::motion_time(0.15));
    let hovered = enabled && response.hovered();
    let painter = ui.painter();
    if t > 0.0 {
        painter.rect_filled(rect, CornerRadius::same(10), tint(p.accent, (if p.dark { 0.16 } else { 0.11 }) * t));
        let bar =
            Rect::from_min_max(pos2(rect.left(), rect.top() + 10.0), pos2(rect.left() + 3.0, rect.bottom() - 10.0));
        painter.rect_filled(bar, CornerRadius::same(2), tint(p.accent, t));
    } else if hovered {
        painter.rect_filled(rect, CornerRadius::same(10), tint(p.raised, if p.dark { 0.8 } else { 0.9 }));
    }
    let alpha = if enabled { 1.0 } else { 0.45 };
    let fg = if item.active {
        p.accent
    } else if hovered {
        p.text
    } else {
        tint(p.text_muted, alpha)
    };
    let icon_x = if folded { rect.center().x } else { rect.left() + 22.0 };
    // The active panel shows its icon filled.
    let icon_font = if item.active { theme::icon_fill(19.0) } else { egui::FontId::proportional(19.0) };
    painter.text(pos2(icon_x, rect.center().y), egui::Align2::CENTER_CENTER, item.glyph, icon_font, fg);
    let mut label_right = rect.left();
    if !folded {
        let font = if item.active { theme::semibold(13.5) } else { theme::regular(13.5) };
        let color = if item.active || hovered { p.text } else { tint(p.text_muted, alpha) };
        let galley = painter.layout_no_wrap(item.label.to_owned(), font, color);
        let pos = pos2(rect.left() + 44.0, rect.center().y - galley.size().y / 2.0);
        label_right = pos.x + galley.size().x;
        painter.galley(pos, galley, Color32::PLACEHOLDER);
    }
    // A long name leaves no room for the shortcut beside it: it moves into the tooltip then.
    let mut shortcut_in_tooltip = folded;
    if let Some((text, tone)) = &item.badge {
        let color = tone.color(p);
        if folded {
            painter.circle_filled(pos2(rect.center().x + 11.0, rect.top() + 11.0), 4.0, color);
        } else {
            let galley = painter.layout_no_wrap(text.clone(), theme::semibold(11.0), widgets::tone_text(p, color));
            let size = vec2((galley.size().x + 12.0).max(22.0), 20.0);
            let r = Rect::from_center_size(pos2(rect.right() - 10.0 - size.x / 2.0, rect.center().y), size);
            painter.rect_filled(r, CornerRadius::same(10), p.soft(color));
            painter.galley(r.center() - galley.size() / 2.0, galley, Color32::PLACEHOLDER);
        }
    } else if let (Some(keys), true, false) = (&item.shortcut, hovered, folded) {
        // The shortcut appears where the badge would be, while the pointer is on the entry.
        let galley = painter.layout_no_wrap(keys.clone(), theme::regular(11.0), p.text_muted);
        let pos = pos2(rect.right() - 12.0 - galley.size().x, rect.center().y - galley.size().y / 2.0);
        if pos.x - label_right >= 10.0 {
            painter.galley(pos, galley, Color32::PLACEHOLDER);
        } else {
            shortcut_in_tooltip = true;
        }
    }
    let tooltip = match (item.disabled, shortcut_in_tooltip, &item.shortcut) {
        (Some(reason), true, _) if folded => Some(format!("{}\n{reason}", item.label)),
        (Some(reason), _, _) => Some(reason.to_owned()),
        (None, true, Some(keys)) => Some(format!("{}  ·  {keys}", item.label)),
        (None, true, None) => Some(item.label.to_owned()),
        (None, false, _) => None,
    };
    let response = match tooltip {
        Some(text) => response.on_hover_text(text),
        None => response,
    };
    if enabled { response.on_hover_cursor(egui::CursorIcon::PointingHand) } else { response }
}

/// Steam state, the active download backend and the running download.
fn steam_widget(ui: &mut Ui, s: &mut AppState, folded: bool) {
    let p = Palette::current(ui.ctx());
    if folded {
        let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon::STEAM_LOGO,
            egui::FontId::proportional(22.0),
            p.text_muted,
        );
        let info = s.steam_info();
        let dot = if info.connected { p.success } else { p.neutral };
        ui.painter().circle_filled(pos2(rect.center().x + 10.0, rect.center().y - 10.0), 4.0, dot);
        if let Some((title, prog, ..)) = info.download {
            let r = 17.0;
            let c = rect.center();
            let arc: Vec<_> = (0..=40)
                .map(|i| {
                    let a = -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * prog * i as f32 / 40.0;
                    c + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            ui.painter().add(egui::Shape::line(arc, Stroke::new(2.5, p.accent)));
            response.on_hover_text(format!("{title} · {:.0} %", prog * 100.0));
        }
        return;
    }
    Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            steam_card(ui, s);
        });
}

fn steam_card(ui: &mut Ui, s: &mut AppState) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    let info = s.steam_info();
    // In a low window the card keeps only the essentials, so the navigation keeps its room.
    let compact = ui.ctx().content_rect().height() < 820.0;
    ui.set_width(ui.available_width());
    ui.spacing_mut().item_spacing.y = 6.0;
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::STEAM_LOGO).size(18.0).color(p.text));
        ui.label(RichText::new("Steam").font(theme::semibold(13.5)).color(p.text));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (text, color) = if info.connected {
                (l.t("verbunden", "connected"), p.success)
            } else {
                (l.t("bereit", "ready"), p.text_muted)
            };
            // `ConnectCommand`: log on now instead of with the next download (only while not connected).
            let can_connect = !info.connected && !s.sample && s.steam.is_some() && info.download.is_none();
            let label = ui.label(RichText::new(text).font(theme::regular(11.5)).color(color));
            let (r, _) = ui.allocate_exact_size(vec2(8.0, 8.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 3.5, color);
            if can_connect
                && label
                    .on_hover_text(l.tr("Connect"))
                    .interact(Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                && let Some(steam) = s.steam.clone()
            {
                s.spawn(move |_, _| async move {
                    if !steam.wait_steam_connection().await {
                        tracing::warn!("Steam could not be connected");
                    }
                });
            }
        });
    });
    if compact {
        if let Some((title, prog, ..)) = &info.download {
            let prog = *prog;
            ui.horizontal(|ui| {
                widgets::progress(ui, prog, p.accent, ui.available_width() - 44.0);
                ui.label(RichText::new(format!("{:.0} %", prog * 100.0)).font(theme::semibold(12.0)).color(p.accent));
            })
            .response
            .on_hover_text(format!("{title} · {}", widgets::backend_name(s.store.backend.primary)));
        }
        return;
    }
    ui.horizontal(|ui| {
        widgets::chip(ui, Tone::Accent, widgets::backend_name(s.store.backend.primary));
        if s.store.backend.fallback {
            ui.label(
                RichText::new(format!(
                    "{}  {}",
                    icon::ARROW_BEND_DOWN_LEFT,
                    widgets::backend_name(s.store.backend.primary.other())
                ))
                .font(theme::regular(11.0))
                .color(p.text_muted),
            )
            .on_hover_text(
                l.t("Ersatz, wenn der erste Downloader scheitert", "Fallback when the first downloader fails"),
            );
        }
    });
    if let Some((title, prog, items, speed)) = info.download {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).font(theme::semibold(12.0)).color(p.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(RichText::new(format!("{:.0} %", prog * 100.0)).font(theme::semibold(12.0)).color(p.accent));
            });
        });
        widgets::progress(ui, prog, p.accent, ui.available_width());
        ui.horizontal(|ui| {
            let mut parts = Vec::new();
            if let Some((done, total)) = items {
                parts.push(match l {
                    Lang::De => format!("{done} von {total} Mods"),
                    Lang::En | Lang::Fr => format!("{done} of {total} mods"),
                });
            }
            if let Some(speed) = speed {
                let text = format!("{speed:.1} MB/s");
                parts.push(if l == Lang::De { text.replace('.', ",") } else { text });
            }
            ui.label(RichText::new(parts.join(" · ")).font(theme::regular(11.0)).color(p.text_muted));
        });
        // On a line of its own: beside the counts the button covered the speed in the narrow card.
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if widgets::button(ui, Kind::Ghost, Some(icon::X), l.tr("Cancel")).clicked() {
                s.cancel_download();
            }
        });
    }
}

fn topbar(ui: &mut Ui, s: &mut AppState) {
    let p = Palette::current(ui.ctx());
    let l = s.lang;
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 3.0;
            // Where the panel sits in the navigation.
            let group = s.panel.group();
            ui.label(
                RichText::new(l.t(group.label.0, group.label.1).to_uppercase())
                    .font(theme::semibold(10.5))
                    .color(p.accent)
                    .extra_letter_spacing(0.8),
            );
            ui.label(RichText::new(s.panel.label(l)).font(theme::bold(27.0)).color(p.text));
            ui.label(RichText::new(s.panel.subtitle(l)).font(theme::regular(13.5)).color(p.text_muted));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut selected = if ui.ctx().theme() == egui::Theme::Dark { 0 } else { 1 };
            let options = [(icon::MOON_STARS, l.t("Schatten", "Shadow")), (icon::SUN, l.t("Licht", "Light"))];
            if widgets::segmented(ui, "theme", &options, &mut selected).changed() {
                s.theme = if selected == 0 { ThemeMode::Schatten } else { ThemeMode::Licht };
            }
            // Cycles through the languages of the original (de → en → fr).
            let lang = l.code().to_uppercase();
            if widgets::button(ui, widgets::Kind::Ghost, Some(icon::TRANSLATE), &lang)
                .on_hover_text(l.t("Sprache wechseln", "Switch language"))
                .clicked()
            {
                s.lang = match l {
                    Lang::De => Lang::En,
                    Lang::En => Lang::Fr,
                    Lang::Fr => Lang::De,
                };
            }
        });
    });
    ui.add_space(14.0);
}

/// Threads of the runtime behind the window (Steam downloads, the launcher, the bot, the Mod API, pictures): one
/// per core of this computer (asked at the start), at least 2, so background work spreads over all of them.
fn worker_threads() -> usize {
    std::thread::available_parallelism().map_or(2, usize::from).clamp(2, 64)
}

/// Space below the panel on the page.
pub const PAGE_MARGIN_BOTTOM: i8 = 32;

/// The panel below the top bar; the page scrolls when the panel does not fit. Tells the panel where the visible page
/// ends (`AppState::page_bottom`).
fn page(ui: &mut Ui, state: &mut AppState) -> egui::scroll_area::ScrollAreaOutput<()> {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
        // The top of the content (moved up by what is scrolled) and the height of what shows of it.
        state.page_bottom = ui.max_rect().top() + viewport.height();
        Frame::new().inner_margin(Margin { left: 32, right: 32, top: 8, bottom: PAGE_MARGIN_BOTTOM }).show(ui, |ui| {
            ui.set_width(ui.available_width());
            panels::show(ui, state);
        });
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state() -> AppState {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let state =
            AppState::new(&Options { demo: true, ..Default::default() }, egui::Context::default(), rt.handle().clone());
        std::mem::forget(rt);
        state
    }

    #[test]
    fn detail_limit_protects_both_selected_lists() {
        let mut s = state();
        s.mod_lists.profile.as_mut().unwrap().modlist = vec!["1".into()];
        s.sync_lists.profile.as_mut().unwrap().modlist = vec!["2".into()];
        let mut item = s.mod_details.values().next().unwrap().clone();
        s.mod_details.clear();
        let details = (1..=1100)
            .map(|id| {
                item.published_file_id = id;
                item.clone()
            })
            .collect();
        s.events.0.send(AppEvent::ModDetails(details)).unwrap();
        s.apply_events(&egui::Context::default());
        assert_eq!(s.mod_details.len(), 1024);
        assert!(s.mod_details.contains_key(&1) && s.mod_details.contains_key(&2));
    }

    #[test]
    fn stale_details_leave_when_the_list_is_no_longer_selected() {
        let mut s = state();
        s.mod_lists.profile.as_mut().unwrap().modlist = vec!["1".into()];
        s.sync_lists.profile.as_mut().unwrap().modlist.clear();
        let mut item = s.mod_details.values().next().unwrap().clone();
        item.published_file_id = 1;
        s.events.0.send(AppEvent::ModDetails(vec![item])).unwrap();
        s.apply_events(&egui::Context::default());
        let later = s.details_received[&1] + trebuchet_steam::mod_details::CACHE_LIFETIME;
        panels::mods::prune_details(&mut s, later);
        assert!(s.mod_details.contains_key(&1));
        s.mod_lists.profile.as_mut().unwrap().modlist.clear();
        panels::mods::prune_details(&mut s, later + std::time::Duration::from_secs(60));
        assert!(s.mod_details.is_empty() && s.details_received.is_empty());
    }

    #[test]
    fn expired_detail_requests_leave_even_after_a_failed_request() {
        let mut s = state();
        let now = std::time::Instant::now();
        s.details_requested.insert(1, now - std::time::Duration::from_secs(60));
        s.details_requested.insert(2, now);
        s.events.0.send(AppEvent::ModDetails(vec![])).unwrap();
        s.apply_events(&egui::Context::default());
        assert!(!s.details_requested.contains_key(&1));
        assert!(s.details_requested.contains_key(&2));
    }

    #[test]
    fn a_tick_that_only_moves_the_clock_draws_nothing_and_idle_clocks_rest() {
        use trebuchet_launcher::{LauncherSnapshot, ServerSnapshot};
        let before = LauncherSnapshot { servers: vec![ServerSnapshot::default()], ticks: 10, ..Default::default() };
        let tick = LauncherSnapshot { ticks: 11, updated_utc: Some(chrono::Utc::now()), ..before.clone() };
        assert!(!snapshot_shows_change(&before, &tick), "only the clock moved");
        let online =
            LauncherSnapshot { servers: vec![ServerSnapshot { online: true, ..Default::default() }], ..tick.clone() };
        assert!(snapshot_shows_change(&tick, &online), "a server came online");
        let early = LauncherSnapshot { ticks: 2, ..before.clone() };
        assert!(snapshot_shows_change(&before, &early), "the first ticks always draw");

        assert!(!clocks_run(&before), "nothing runs: no clock to move");
        let running = LauncherSnapshot { anything_running_or_starting: true, ..before };
        assert!(clocks_run(&running));
    }

    #[test]
    fn dashboard_comes_first_and_every_panel_once() {
        let order: Vec<PanelId> = PanelId::ordered().collect();
        assert_eq!(order.first(), Some(&PanelId::Dashboard));
        assert_eq!(order.last(), Some(&PanelId::Settings));
        assert_eq!(order.len(), 9);
        for panel in &order {
            assert_eq!(order.iter().filter(|p| *p == panel).count(), 1, "{panel:?}");
        }
        assert_eq!(PanelId::Dashboard.shortcut(), 1);
        assert_eq!(PanelId::Mods.shortcut(), 2);
        assert_eq!(PanelId::Settings.shortcut(), 9);
        assert_eq!(PanelId::Consoles.group().label.0, "Server");
    }

    /// Draws the page of `panel` in a window of 1000 × `height` points, with `scroll` points of mouse wheel over the
    /// margin left of the panel (only the page scrolls there); the height of the page and of the window then.
    fn scrolled_page(s: &mut AppState, ctx: &egui::Context, height: f32, wheel: &[f32]) -> (f32, f32) {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(1000.0, height));
        let mut out = None;
        for frame in 0..(wheel.len() + 20) {
            let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            input.events.push(egui::Event::PointerMoved(pos2(10.0, height / 2.0)));
            if let Some(&delta) = wheel.get(frame) {
                input.events.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: vec2(0.0, -delta),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let mut output = ctx.run_ui(input, |ui| out = Some(page(ui, s)));
            // Headless: no renderer takes the font textures.
            output.textures_delta.clear();
        }
        let out = out.expect("drawn");
        (out.content_size.y, out.inner_rect.height())
    }

    // The console took the height from where it was down to the bottom of the window, measured on the scrolled page:
    // every step scrolled made it as much taller, so the page scrolled on without end.
    #[test]
    fn the_console_page_does_not_grow_when_scrolled() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut s = AppState::new(&Options { demo: true, ..Default::default() }, ctx.clone(), rt.handle().clone());
        s.panel = PanelId::Consoles;
        // Every tab (log, players, INI files), then the place of a console in its own window.
        let mut tab = 0;
        loop {
            let popped = !panels::console::select_tab_at(&mut s, 0, tab);
            s.store.ui.set_instance_popup(0, popped);
            for height in [900.0, 500.0] {
                let (still, window) = scrolled_page(&mut s, &ctx, height, &[]);
                let (scrolled, _) = scrolled_page(&mut s, &ctx, height, &[400.0; 10]);
                assert!(scrolled <= still, "tab {tab}: {scrolled} after scrolling, {still} before (window {window})");
                if height == 900.0 {
                    assert!(still <= window, "tab {tab}: the console fits a large window: {still} in {window}");
                }
            }
            if popped {
                break;
            }
            tab += 1;
        }
        assert!(tab > 3, "log tabs and INI files");
        drop(rt);
    }

    // The mod list scrolls by itself: the page keeps the list, the buttons and the search in place.
    #[test]
    fn the_mods_page_keeps_its_header_in_place() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let ctx = egui::Context::default();
        crate::theme::install_fonts(&ctx);
        let mut s = AppState::new(&Options { demo: true, ..Default::default() }, ctx.clone(), rt.handle().clone());
        s.panel = PanelId::Mods;
        let (page, window) = scrolled_page(&mut s, &ctx, 700.0, &[]);
        assert!(page <= window, "the page fits the window: {page} in {window}");
        let (scrolled, _) = scrolled_page(&mut s, &ctx, 700.0, &[400.0; 5]);
        assert!(scrolled <= page, "{scrolled} after scrolling, {page} before");
        drop(rt);
    }

    /// Draws the mods page once, with a click at `click`; every text on it with its place.
    fn mods_texts(s: &mut AppState, ctx: &egui::Context, width: f32, click: Option<egui::Pos2>) -> Vec<(String, Rect)> {
        let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 800.0));
        let mut texts = Vec::new();
        for frame in 0..4 {
            let mut input = egui::RawInput { screen_rect: Some(screen), ..Default::default() };
            if let Some(pos) = click.filter(|_| frame < 3) {
                input.events.push(egui::Event::PointerMoved(pos));
                if frame > 0 {
                    input.events.push(egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: frame == 1,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
            }
            let mut output = ctx.run_ui(input, |ui| _ = page(ui, s));
            output.textures_delta.clear();
            texts = output
                .shapes
                .iter()
                .filter_map(|x| match &x.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect())),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    // The configuration pages show one section at a time; the bar beside it leads to every other one.
    #[test]
    fn the_configuration_pages_show_the_section_chosen_in_their_bar() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        // (page, what the first section shows, icon of another one, what that one shows)
        let pages = [
            (PanelId::GameSaves, "Konsolen-Hotkey", icon::PLUGS_CONNECTED, "Verbindung hinzufügen"),
            (PanelId::ServerSaves, "Servername", icon::ARCHIVE, "Backup und Automatisierung"),
            (PanelId::DiscordBot, "Mit Trebuchet starten", icon::SCROLL, "Protokoll"),
            (PanelId::Settings, "Anzahl der Serverinstanzen", icon::PALETTE, "Darstellung"),
        ];
        for width in [600.0, 740.0, 903.0, 904.0, 1200.0] {
            for (panel, first, glyph, other) in pages {
                let ctx = egui::Context::default();
                crate::theme::install_fonts(&ctx);
                let options = Options { demo: true, ..Default::default() };
                let mut s = AppState::new(&options, ctx.clone(), rt.handle().clone());
                s.panel = panel;
                s.lang = crate::i18n::Lang::De;
                let shows = |texts: &[(String, Rect)], part: &str| texts.iter().any(|(t, _)| t.contains(part));
                let texts = mods_texts(&mut s, &ctx, width, None);
                assert!(shows(&texts, first), "{panel:?} at {width} starts with its first section");
                let glyphs = |texts: &[(String, Rect)]| texts.iter().filter(|(t, _)| t == glyph).count();
                assert_eq!(glyphs(&texts), 1, "{panel:?} at {width}: only the bar has the other section");
                let entry = texts.iter().find(|(t, _)| t == glyph).unwrap().1;
                let texts = mods_texts(&mut s, &ctx, width, Some(entry.center()));
                assert!(!shows(&texts, first), "{panel:?} at {width} leaves the first section");
                assert!(shows(&texts, other), "{panel:?} at {width} shows {other}");
                assert_eq!(glyphs(&texts), 2, "{panel:?} at {width}: the bar and the card");
                // A page without the bar shows its sections as before.
                s.panel = PanelId::Sync;
                assert!(shows(&mods_texts(&mut s, &ctx, width, None), "Verbindungen"), "sync after {panel:?}");
                let right = texts.iter().map(|(_, r)| r.right()).fold(0.0, f32::max);
                assert!(right <= width, "{panel:?} at {width} ends at {right}");
            }
        }
        drop(rt);
    }

    // Start of the list from the Mods panel: the menu offers the game, every server and both together.
    #[test]
    fn the_mods_page_starts_its_list_with_game_and_server() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for width in [740.0, 1000.0, 1400.0] {
            let ctx = egui::Context::default();
            crate::theme::install_fonts(&ctx);
            let mut s = AppState::new(&Options { demo: true, ..Default::default() }, ctx.clone(), rt.handle().clone());
            s.panel = PanelId::Mods;
            s.lang = crate::i18n::Lang::De;
            s.client.running = false;
            for server in &mut s.demo.servers {
                server.state = crate::demo::ServerState::Stopped;
            }
            let texts = mods_texts(&mut s, &ctx, width, None);
            let find = |texts: &[(String, Rect)], part: &str| {
                texts.iter().find(|(t, _)| t.contains(part)).unwrap_or_else(|| panic!("{part} at {width}")).1
            };
            let row = ["Bearbeiten", "Mod-Mismatch", "Workshop", "Mod-Infos", "Aktualisiere Mods", "Start"]
                .map(|part| find(&texts, part));
            for (i, a) in row.iter().enumerate() {
                for b in &row[i + 1..] {
                    assert!(!a.intersects(*b), "buttons overlap at {width}: {a:?} {b:?}");
                }
            }
            let menu = mods_texts(&mut s, &ctx, width, Some(row[5].center()));
            // The last entry of the menu: the game with the last server.
            let last = s.demo.servers.len() - 1;
            let name = s.demo.servers[last].name;
            let entry = menu.iter().rev().find(|(t, _)| t.contains(name)).expect("the menu lists the servers").1;
            mods_texts(&mut s, &ctx, width, Some(entry.center()));
            assert!(s.client.running, "the game started at {width}");
            assert_eq!(s.demo.servers[last].state, crate::demo::ServerState::Starting);
            assert_eq!(s.demo.modlists[s.client.modlist], s.mod_lists.selected.clone().unwrap());
            assert_eq!(s.demo.servers[last].modlist, s.client.modlist);
            assert_eq!(s.demo.servers[0].state, crate::demo::ServerState::Stopped, "only the chosen server starts");
        }
        drop(rt);
    }

    #[test]
    fn availability_follows_the_original() {
        let mut s = state();
        assert!(PanelId::ordered().all(|p| p.availability(&s).is_ok()));

        s.client_ready = false;
        assert!(PanelId::GameSaves.availability(&s).is_err());
        assert!(PanelId::Dashboard.availability(&s).is_ok(), "servers are there");

        s.demo.servers.clear();
        assert!(PanelId::ServerSaves.availability(&s).is_err());
        assert!(PanelId::Consoles.availability(&s).is_err());
        assert!(PanelId::Dashboard.availability(&s).is_err());
        for always in [PanelId::Mods, PanelId::Sync, PanelId::DiscordBot, PanelId::Toolbox, PanelId::Settings] {
            assert!(always.availability(&s).is_ok(), "{always:?}");
        }
    }
}
