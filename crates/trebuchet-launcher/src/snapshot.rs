//! What the launcher publishes: the immutable [`LauncherSnapshot`] (over a `watch` channel, after every change and
//! every tick) and the [`LauncherEvent`]s (over a `broadcast` channel).
//!
//! [`ServerStatus`] is the port of `LauncherServerStatus`: plain values only, no paths, addresses or passwords,
//! nothing that reaches back into the launcher.

use crate::process::ProcessStats;
use crate::state::{ProcessState, SequenceProgress};
use chrono::{DateTime, TimeDelta, Utc};
use std::sync::Arc;
use trebuchet_net::{GameLogLine, RconLogEntry};
use trebuchet_steam::{PublishedMod, SteamProgress, SteamStatus};

/// The state of a server instance at one moment (`LauncherServerStatus`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerStatus {
    pub instance: i32,
    /// Name of the save selected for the instance, empty when none is selected.
    pub save_name: String,
    /// The "Server name" of the save, empty while the save keeps the default name.
    pub server_name: String,
    /// The server files of the instance are installed.
    pub installed: bool,
    /// State of the server process, `None` when none runs.
    pub state: Option<ProcessState>,
    pub players: i32,
    pub max_players: i32,
    pub started_utc: Option<DateTime<Utc>>,
    /// No server process yet, but one is on its way (starting sequence, launch, start held for an update).
    pub starting: bool,
    /// The server stopped, backup and scripts after the stop still run.
    pub shutting_down: bool,
    /// The last server process crashed and no new one runs.
    pub crashed: bool,
    /// A sequence runs: a countdown, or a starting or stopping sequence of the save.
    pub sequence_running: bool,
    /// A stop or restart countdown with warnings to the players runs.
    pub countdown_running: bool,
    /// The running countdown ends with a restart (otherwise with a stop).
    pub countdown_restarts: bool,
    /// The running restart countdown was started by the schedule or an update, not by somebody by hand.
    pub countdown_automatic: bool,
    /// When somebody cancelled the countdown of the instance (as long as no new countdown began).
    pub countdown_cancelled_utc: Option<DateTime<Utc>>,
    /// A stop or restart without countdown is under way.
    pub going_down_now: bool,
    /// When the running countdown stops or restarts the server, unless it empties before.
    pub countdown_ends_utc: Option<DateTime<Utc>>,
    /// An automatic restart is on its way (countdown or the restart itself).
    pub restart_requested: bool,
    /// The server process is stopping to be started again.
    pub process_restarts: bool,
    /// A restart was postponed by a pause: it runs when the pause is over.
    pub restart_postponed: bool,
    /// The server takes part in a common restart for an update.
    pub in_update_round: bool,
    /// A server or mod update restarts the server with one of the next update checks.
    pub update_pending: bool,
    /// When the restart schedule of the save restarts the server next (warnings included), within a day.
    pub next_scheduled_restart_utc: Option<DateTime<Utc>>,
    /// How long before a restart the players are warned.
    pub restart_warning_lead: TimeDelta,
    /// The automatic restarts are paused until then.
    pub paused_until_utc: Option<DateTime<Utc>>,
    /// Where the last start of the server went (measured when it answered for the first time).
    pub last_start: Option<Arc<crate::start_analysis::StartReport>>,
}

/// A server instance in the snapshot: its status and what the dashboard shows besides.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ServerSnapshot {
    pub status: ServerStatus,
    /// The query answers.
    pub online: bool,
    /// Process id and figures of the running server.
    pub stats: Option<ProcessStats>,
    /// Progress of the running sequence.
    pub sequence: Option<SequenceProgress>,
    /// The mod list of the instance has outdated mods (`HasModListUpdates`).
    pub mod_list_update: bool,
}

/// The game client in the snapshot.
#[derive(Debug, Clone, PartialEq)]
pub struct ClientSnapshot {
    pub state: ProcessState,
    pub started_utc: DateTime<Utc>,
    pub stats: ProcessStats,
}

/// The immutable state of the launcher, read by the GUI every frame and by the bot for its messages.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LauncherSnapshot {
    /// One entry per server instance (0 to `ServerInstanceCount - 1`).
    pub servers: Vec<ServerSnapshot>,
    /// The game client, when it runs.
    pub client: Option<ClientSnapshot>,
    /// The crash window of the game is still open after the game ended (it is closed with the client).
    pub client_crash_window: bool,
    pub steam_status: SteamStatus,
    pub steam_progress: SteamProgress,
    /// A server update is available (`HasServerUpdate`).
    pub server_update: bool,
    /// URIs of the mod lists with outdated mods (`HasModListUpdates`).
    pub mod_lists_with_updates: Vec<String>,
    /// Workshop ids of the outdated mods.
    pub outdated_mods: Vec<u64>,
    /// A server process runs (`IsAnyServerRunning`).
    pub any_server_running: bool,
    /// Something runs, starts, stops or waits for a restart (`IsAnythingRunningOrStarting`).
    pub anything_running_or_starting: bool,
    /// Ticks done.
    pub ticks: u64,
    /// When the snapshot was made.
    pub updated_utc: Option<DateTime<Utc>>,
}

impl LauncherSnapshot {
    /// The status of an instance.
    pub fn server(&self, instance: i32) -> Option<&ServerSnapshot> {
        usize::try_from(instance).ok().and_then(|i| self.servers.get(i))
    }

    /// Mods may be downloaded: Steam is idle and neither a server nor the game runs (`TaskBlocker.CanDownloadMods`).
    pub fn can_download_mods(&self) -> bool {
        self.steam_status == SteamStatus::StandBy && !self.any_server_running && self.client.is_none()
    }

    /// The server may be downloaded: Steam is idle and no server runs (`TaskBlocker.CanDownloadServer`).
    pub fn can_download_server(&self) -> bool {
        self.steam_status == SteamStatus::StandBy && !self.any_server_running
    }

    /// Something may be launched: Steam is idle (`TaskBlocker.CanLaunch`).
    pub fn can_launch(&self) -> bool {
        self.steam_status == SteamStatus::StandBy
    }
}

/// What happened in the launcher.
#[derive(Debug, Clone)]
pub enum LauncherEvent {
    /// The set of running processes changed (`StateChanged`).
    StateChanged,
    /// Something the status shows changed (`ServerStatusChanged`).
    ServerStatusChanged,
    /// The versions Steam knows of the mods of the server mod lists, after every check (`ModVersionsChecked`).
    ModVersionsChecked(Arc<Vec<PublishedMod>>),
    /// Progress of a sequence (`SequenceProgressChanged`).
    SequenceProgress(SequenceProgress),
    /// A line of the game log of a server.
    ServerLog(Arc<GameLogLine>),
    /// An answer of the RCon of a server (for the console).
    Rcon(Arc<RconLogEntry>),
    /// The tick did not end within 2 minutes; sent with every round while it hangs (the GUI restarts Trebuchet
    /// after 10 minutes).
    TickHung { since_utc: DateTime<Utc> },
    /// The game ended with a crash; its log says why (read when the process is gone).
    GameCrashed(Arc<crate::game_crash::GameCrash>),
    /// A server refused the game for its mods; how its list differs (read from the log when the game is gone).
    ModMismatch(Arc<crate::game_crash::ClientModMismatch>),
    /// A tick failed; `in_a_row` failures so far (the GUI shows its crash window after 30).
    TickFailed { in_a_row: u32, message: String },
}
