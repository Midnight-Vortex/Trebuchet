//! Sample data for the design phase. Replaced by the launcher, profiles and Steam state in phases 1 and 2;
//! nothing here is read from or written to disk.

use crate::i18n::Lang;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServerState {
    Online,
    Starting,
    Stopped,
    Crashed,
}

impl ServerState {
    /// The server runs or starts.
    pub fn is_active(self) -> bool {
        matches!(self, Self::Online | Self::Starting)
    }
}

#[derive(Debug, Clone)]
pub struct Countdown {
    pub remaining_s: u32,
    /// A restart (not a stop).
    pub restart: bool,
}

#[derive(Debug, Clone)]
pub struct Server {
    pub instance: usize,
    pub name: &'static str,
    pub map: &'static str,
    pub state: ServerState,
    pub players: u32,
    pub max_players: u32,
    pub uptime_min: u32,
    pub cpu: Vec<f32>,
    pub ram_gb: f32,
    pub ports: (u16, u16, u16),
    pub countdown: Option<Countdown>,
    /// Starting sequence: step, steps, progress.
    pub sequence: Option<(u32, u32, f32)>,
    pub update_needed: bool,
    pub save: usize,
    pub modlist: usize,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ModStatus {
    UpToDate,
    Update,
    Missing,
    Corrupted,
    Downloading(f32),
}

#[derive(Debug, Clone)]
pub struct Mod {
    pub id: u64,
    pub title: &'static str,
    pub size: u64,
    pub updated_days: u32,
    pub status: ModStatus,
    pub enhanced: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Server,
    Rcon,
    Trebuchet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warning,
    Error,
    Chat,
}

#[derive(Debug, Clone)]
pub struct Line {
    pub time: &'static str,
    pub source: Source,
    pub level: Level,
    pub category: &'static str,
    pub text: &'static str,
}

/// Real profiles never need the sample lists or server histories.
pub struct Demo(LazyLock<Samples>);

impl Demo {
    pub fn new() -> Self {
        Self(LazyLock::new(Samples::new))
    }
}

impl std::ops::Deref for Demo {
    type Target = Samples;

    fn deref(&self) -> &Samples {
        &self.0
    }
}

impl std::ops::DerefMut for Demo {
    fn deref_mut(&mut self) -> &mut Samples {
        LazyLock::force_mut(&mut self.0)
    }
}

pub struct Samples {
    pub servers: Vec<Server>,
    pub mods: Vec<Mod>,
    pub console: Vec<Line>,
    pub saves: Vec<&'static str>,
    pub server_saves: Vec<&'static str>,
    pub modlists: Vec<&'static str>,
    /// Download running in the Steam widget: title, progress, done, total, MB/s.
    pub download: Option<(&'static str, f32, u32, u32, f32)>,
    /// Load of the game client while it runs (`ProcessStatsLight`).
    pub client_stats: ClientStats,
}

/// What the process of the game client uses (`ProcessStatsLight`: CPU, memory, peak, uptime, PID).
#[derive(Debug, Clone)]
pub struct ClientStats {
    pub pid: u32,
    pub uptime_min: u32,
    pub peak_gb: f32,
}

impl ClientStats {
    /// The last 32 samples of CPU % at time `t` (seconds): sample data that moves, as the live values will.
    pub fn cpu(&self, t: f64) -> Vec<f32> {
        let shift = (t / 1.0).floor() as f32;
        (0..32)
            .map(|i| {
                let x = i as f32 + shift;
                (44.0 + 14.0 * (x * 0.45).sin() + 7.0 * (x * 1.3).cos()).clamp(2.0, 100.0)
            })
            .collect()
    }

    /// The last 32 samples of memory in GB at time `t`.
    pub fn ram_gb(&self, t: f64) -> Vec<f32> {
        let shift = (t / 1.0).floor() as f32;
        (0..32).map(|i| 10.6 + 0.5 * ((i as f32 + shift) * 0.2).sin()).collect()
    }
}

impl Samples {
    fn new() -> Self {
        let wave = |seed: f32, base: f32, amp: f32| -> Vec<f32> {
            (0..32)
                .map(|i| base + amp * ((i as f32 * 0.55 + seed).sin() * 0.6 + (i as f32 * 1.7 + seed).cos() * 0.4))
                .collect()
        };
        Self {
            servers: vec![
                Server {
                    instance: 0,
                    name: "Exiled Lands · PvE",
                    map: "Exiled Lands",
                    state: ServerState::Online,
                    players: 23,
                    max_players: 40,
                    uptime_min: 312,
                    cpu: wave(0.3, 38.0, 12.0),
                    ram_gb: 9.4,
                    ports: (7777, 27015, 25575),
                    countdown: Some(Countdown { remaining_s: 760, restart: true }),
                    sequence: None,
                    update_needed: true,
                    save: 0,
                    modlist: 0,
                },
                Server {
                    instance: 1,
                    name: "Isle of Siptah · PvP",
                    map: "Isle of Siptah",
                    state: ServerState::Starting,
                    players: 0,
                    max_players: 30,
                    uptime_min: 1,
                    cpu: wave(2.0, 61.0, 20.0),
                    ram_gb: 4.1,
                    ports: (7779, 27017, 25577),
                    countdown: None,
                    sequence: Some((2, 4, 0.45)),
                    update_needed: false,
                    save: 1,
                    modlist: 1,
                },
                Server {
                    instance: 2,
                    name: "Savage Wilds · Test",
                    map: "Savage Wilds",
                    state: ServerState::Stopped,
                    players: 0,
                    max_players: 20,
                    uptime_min: 0,
                    cpu: Vec::new(),
                    ram_gb: 0.0,
                    ports: (7781, 27019, 25579),
                    countdown: None,
                    sequence: None,
                    update_needed: true,
                    save: 2,
                    modlist: 2,
                },
                Server {
                    instance: 3,
                    name: "Arena-Event",
                    map: "Exiled Lands",
                    state: ServerState::Crashed,
                    players: 0,
                    max_players: 60,
                    uptime_min: 0,
                    cpu: Vec::new(),
                    ram_gb: 0.0,
                    ports: (7783, 27021, 25581),
                    countdown: None,
                    sequence: None,
                    update_needed: false,
                    save: 3,
                    modlist: 0,
                },
            ],
            mods: vec![
                Mod {
                    id: 2_971_650_328,
                    title: "Exiled Builders Pack",
                    size: 1_160_000_000,
                    updated_days: 12,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 3_016_442_871,
                    title: "Glutschmiede – Crafting Overhaul",
                    size: 642_000_000,
                    updated_days: 0,
                    status: ModStatus::Update,
                    enhanced: true,
                },
                Mod {
                    id: 2_884_105_532,
                    title: "Thrall Wars Expanded",
                    size: 2_380_000_000,
                    updated_days: 30,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 3_120_998_014,
                    title: "Siptah Isles Overhaul",
                    size: 3_910_000_000,
                    updated_days: 1,
                    status: ModStatus::Downloading(0.64),
                    enhanced: true,
                },
                Mod {
                    id: 2_510_877_116,
                    title: "Tot! Admin",
                    size: 88_000_000,
                    updated_days: 44,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 2_755_310_420,
                    title: "Better Thrall Commands",
                    size: 214_000_000,
                    updated_days: 2,
                    status: ModStatus::Update,
                    enhanced: true,
                },
                Mod {
                    id: 2_690_021_377,
                    title: "Savage Wilds Weather",
                    size: 512_000_000,
                    updated_days: 61,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 3_201_554_602,
                    title: "Sandstorm Visuals UE5",
                    size: 1_740_000_000,
                    updated_days: 6,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 2_430_786_915,
                    title: "Ancient Storage Plus",
                    size: 96_000_000,
                    updated_days: 120,
                    status: ModStatus::Missing,
                    enhanced: false,
                },
                Mod {
                    id: 2_998_640_233,
                    title: "Emberfall Lighting",
                    size: 735_000_000,
                    updated_days: 9,
                    status: ModStatus::Corrupted,
                    enhanced: true,
                },
                Mod {
                    id: 2_611_442_098,
                    title: "Nomad Camps",
                    size: 330_000_000,
                    updated_days: 18,
                    status: ModStatus::UpToDate,
                    enhanced: true,
                },
                Mod {
                    id: 3_087_119_465,
                    title: "Arena of Crom",
                    size: 905_000_000,
                    updated_days: 3,
                    status: ModStatus::Update,
                    enhanced: true,
                },
            ],
            console: vec![
                Line {
                    time: "14:02:11",
                    source: Source::Server,
                    level: Level::Info,
                    category: "LogServerStats",
                    text: "Players online: 23 / 40",
                },
                Line {
                    time: "14:02:14",
                    source: Source::Server,
                    level: Level::Info,
                    category: "LogNet",
                    text: "Join succeeded: Valeria",
                },
                Line {
                    time: "14:02:31",
                    source: Source::Server,
                    level: Level::Chat,
                    category: "ChatWindow",
                    text: "Valeria: Wer hat den Thrall am Fluss gesehen?",
                },
                Line {
                    time: "14:02:40",
                    source: Source::Trebuchet,
                    level: Level::Info,
                    category: "Trebuchet",
                    text: "Mod update found: Glutschmiede – Crafting Overhaul. Update round started (15 min).",
                },
                Line {
                    time: "14:02:41",
                    source: Source::Rcon,
                    level: Level::Info,
                    category: "RCon",
                    text: "> broadcast Neustart in 15 Minuten – Mod-Update",
                },
                Line {
                    time: "14:02:41",
                    source: Source::Rcon,
                    level: Level::Info,
                    category: "RCon",
                    text: "< Message sent to 23 players",
                },
                Line {
                    time: "14:03:05",
                    source: Source::Server,
                    level: Level::Warning,
                    category: "LogTemp",
                    text: "Slow frame: 412 ms (Building damage tick)",
                },
                Line {
                    time: "14:03:12",
                    source: Source::Server,
                    level: Level::Info,
                    category: "LogMods",
                    text: "Mounted mod 'Siptah Isles Overhaul' (IoStore, in place)",
                },
                Line {
                    time: "14:03:19",
                    source: Source::Server,
                    level: Level::Chat,
                    category: "ChatWindow",
                    text: "Kalanthes: Danke für die Warnung!",
                },
                Line {
                    time: "14:03:44",
                    source: Source::Server,
                    level: Level::Error,
                    category: "LogStreaming",
                    text: "Couldn't find file for package /Game/Mods/Emberfall/Lights/BP_Torch",
                },
                Line {
                    time: "14:04:02",
                    source: Source::Server,
                    level: Level::Info,
                    category: "LogNet",
                    text: "Player disconnected: Kalanthes",
                },
                Line {
                    time: "14:04:30",
                    source: Source::Trebuchet,
                    level: Level::Info,
                    category: "Trebuchet",
                    text: "Instance 0: warning sent (10 min before the restart)",
                },
                Line {
                    time: "14:04:31",
                    source: Source::Rcon,
                    level: Level::Info,
                    category: "RCon",
                    text: "> broadcast Neustart in 10 Minuten – Mod-Update",
                },
                Line {
                    time: "14:05:08",
                    source: Source::Server,
                    level: Level::Info,
                    category: "LogServerStats",
                    text: "Players online: 22 / 40",
                },
            ],
            saves: vec!["Hauptcharakter", "Siptah-Abenteuer", "Builder"],
            server_saves: vec!["PvE-Hauptwelt", "Siptah-PvP", "Testwelt", "Arena"],
            modlists: vec!["PvE-Hauptliste", "Siptah-PvP", "Testliste"],
            download: Some(("Siptah Isles Overhaul", 0.64, 3, 5, 18.4)),
            client_stats: ClientStats { pid: 18_244, uptime_min: 47, peak_gb: 11.9 },
        }
    }

    pub fn count(&self, f: impl Fn(&Mod) -> bool) -> usize {
        self.mods.iter().filter(|m| f(m)).count()
    }
}

impl Default for Demo {
    fn default() -> Self {
        Self::new()
    }
}

/// "5 h 12 min" / "1 min".
pub fn duration(lang: Lang, minutes: u32) -> String {
    let _ = lang;
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// "12:40".
pub fn clock(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

impl Samples {
    /// The sample mods as Steam would describe them (for the mod list of the sample data).
    pub fn published_mods(&self) -> Vec<trebuchet_steam::PublishedMod> {
        use trebuchet_steam::{UgcFileStatus, UgcStatus};
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.mods
            .iter()
            .map(|m| {
                let status = match m.status {
                    ModStatus::UpToDate | ModStatus::Downloading(_) => UgcStatus::UpToDate,
                    ModStatus::Update => UgcStatus::Updatable,
                    ModStatus::Missing => UgcStatus::Missing,
                    ModStatus::Corrupted => UgcStatus::Corrupted,
                };
                trebuchet_steam::PublishedMod {
                    status: UgcFileStatus::new(m.id, status),
                    title: m.title.to_string(),
                    preview_url: String::new(),
                    time_updated: now.saturating_sub(u64::from(m.updated_days) * 86_400),
                    has_workshop_file: true,
                    content_id: 1,
                    published_file_id: m.id,
                    file_size: m.size as i64,
                    creator_app_id: 440_900,
                    consumer_app_id: 440_900,
                    tags: if m.enhanced { vec!["Enhanced".into()] } else { Vec::new() },
                }
            })
            .collect()
    }
}

#[test]
fn samples_are_built_on_first_use_and_keep_edits() {
    let mut demo = Demo::new();
    assert!(LazyLock::get(&demo.0).is_none());
    demo.servers.clear();
    assert!(demo.servers.is_empty());
    assert!(!demo.published_mods().is_empty());
}
