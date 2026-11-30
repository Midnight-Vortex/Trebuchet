//! The pure part of the launcher adapter (port of the static parts of `LauncherBotActions.cs`): the server status the
//! launcher reports as plain input ([`LauncherServerStatus`], port of `LauncherServerStatus.cs` and `ProcessState`), how
//! the bot sees it ([`to_bot_status`]), which actions a state refuses ([`unavailable`], [`start_refusal`]), the limits of
//! calls into the launcher, and the shared read of the states ([`SharedStatusRead`]). `trebuchet-launcher` builds its
//! `BotActions` adapter on these, so the rules stay the ones the bot was tested with.

use crate::actions::{BotActionOutcome, BotActionResult};
use crate::input_rules::{sanitize_for_log, sanitize_name};
use crate::status_message::{BotPendingAction, BotServerState, BotServerStatus};
use crate::util::UtcTime;
use chrono::TimeDelta;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A scheduled restart further ahead is not shown as pending (`ScheduledRestartLookAhead`).
pub const SCHEDULED_RESTART_LOOK_AHEAD: TimeDelta = TimeDelta::hours(1);
/// Hard limit of a delay or postponement, whatever the settings say (`MaxDelay`).
pub const MAX_ACTION_DELAY: Duration = Duration::from_secs(24 * 3600);
/// How long an answer waits for a launcher action that is still busy (`ResultWait`).
pub const RESULT_WAIT: Duration = Duration::from_secs(2);
/// Work the launcher thread did not take within this time is given up and never runs (`DispatchTimeout`).
pub const DISPATCH_TIMEOUT: Duration = Duration::from_secs(30);
/// How long a read of the states is reused (`StatusReuse`).
pub const STATUS_REUSE: Duration = Duration::from_millis(400);

/// The state of a server process (port of `ProcessState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LauncherProcessState {
    /// Just created.
    New,
    /// Failed to start.
    Failed,
    /// Running, not yet online.
    Running,
    /// Online (its game log says so).
    Online,
    /// Crashed.
    Crashed,
    /// Stopping.
    Stopping,
    /// Stopped.
    Stopped,
}

impl LauncherProcessState {
    /// `ProcessState.IsRunning()`: running, online or stopping.
    pub fn is_running(self) -> bool {
        matches!(self, Self::Running | Self::Stopping | Self::Online)
    }

    /// `ProcessState.IsStopping()`.
    pub fn is_stopping(self) -> bool {
        self == Self::Stopping
    }
}

/// The state of a server instance as the launcher sees it at one moment (port of `LauncherServerStatus`). Plain values
/// only: no paths, addresses or passwords.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LauncherServerStatus {
    /// The instance.
    pub instance: i32,
    /// Name of the save selected for the instance, empty when none is selected.
    pub save_name: String,
    /// The "Server name" of the save, empty while it keeps the default name.
    pub server_name: String,
    /// The server files of the instance are installed.
    pub installed: bool,
    /// State of the server process, `None` when none runs.
    pub state: Option<LauncherProcessState>,
    /// Players online.
    pub players: i32,
    /// Slots.
    pub max_players: i32,
    /// When the process started.
    pub started: Option<UtcTime>,
    /// No process yet, but one is on its way.
    pub starting: bool,
    /// The server stopped, backup and scripts after the stop still run.
    pub shutting_down: bool,
    /// The last process crashed and no new one runs.
    pub crashed: bool,
    /// A sequence runs: a countdown, or a starting or stopping sequence of the save.
    pub sequence_running: bool,
    /// A stop or restart countdown with warnings to the players runs.
    pub countdown_running: bool,
    /// The running countdown ends with a restart (otherwise with a stop).
    pub countdown_restarts: bool,
    /// The running restart countdown was started by the schedule or an update.
    pub countdown_automatic: bool,
    /// When somebody cancelled the countdown (as long as no new one began).
    pub countdown_cancelled: Option<UtcTime>,
    /// A stop or restart without countdown is under way.
    pub going_down_now: bool,
    /// When the running countdown stops or restarts the server.
    pub countdown_ends: Option<UtcTime>,
    /// An automatic restart is on its way (countdown or the restart itself).
    pub restart_requested: bool,
    /// The process is stopping to be started again.
    pub process_restarts: bool,
    /// A restart was postponed by a pause.
    pub restart_postponed: bool,
    /// The server takes part in a common restart for an update.
    pub in_update_round: bool,
    /// A server or mod update restarts the server with one of the next update checks.
    pub update_pending: bool,
    /// When the restart schedule restarts the server next (warnings included), within a day.
    pub next_scheduled_restart: Option<UtcTime>,
    /// How long before a restart the players are warned.
    pub restart_warning_lead: TimeDelta,
    /// The automatic restarts are paused until then.
    pub paused_until: Option<UtcTime>,
}

/// The status the bot shows for a launcher status (`ToBotStatus`): state, players while online, what is about to happen
/// and when.
pub fn to_bot_status(status: &LauncherServerStatus, now: UtcTime) -> BotServerStatus {
    let state = state_of(status);
    let online = state == BotServerState::Online;
    let (pending, pending_at) =
        if matches!(state, BotServerState::Online | BotServerState::Starting) && status.state.is_some() {
            pending_of(status, now)
        } else {
            (BotPendingAction::None, None)
        };
    BotServerStatus {
        instance: status.instance,
        name: display_name(status),
        state,
        players: if online { status.players.max(0) } else { 0 },
        max_players: if online { status.max_players.max(0) } else { 0 },
        started: status.state.and(status.started),
        pending,
        pending_at,
        paused_until: status.paused_until.filter(|p| *p > now),
        restarting: status.process_restarts
            || status.restart_requested
            || (status.countdown_running && status.countdown_restarts),
        countdown: status.countdown_running,
        automatic: status.countdown_running && status.countdown_restarts && status.countdown_automatic,
        sequence: (status.sequence_running && !status.countdown_running) || status.going_down_now,
        cancelled_at: status.countdown_cancelled,
    }
}

fn state_of(status: &LauncherServerStatus) -> BotServerState {
    match status.state {
        Some(LauncherProcessState::Online) => BotServerState::Online,
        Some(LauncherProcessState::New | LauncherProcessState::Running) => BotServerState::Starting,
        Some(LauncherProcessState::Stopping) => BotServerState::Stopping,
        Some(LauncherProcessState::Crashed | LauncherProcessState::Failed) => BotServerState::Crashed,
        Some(LauncherProcessState::Stopped) => BotServerState::Stopped,
        // No server process.
        None if status.starting => BotServerState::Starting,
        None if status.shutting_down => BotServerState::Stopping,
        None if status.crashed => BotServerState::Crashed,
        None => BotServerState::Stopped,
    }
}

fn pending_of(status: &LauncherServerStatus, now: UtcTime) -> (BotPendingAction, Option<UtcTime>) {
    let update = if status.in_update_round { BotPendingAction::Update } else { BotPendingAction::Restart };
    if status.countdown_running {
        return (if status.countdown_restarts { update } else { BotPendingAction::Stop }, status.countdown_ends);
    }
    if status.restart_requested {
        return (update, None);
    }
    // A starting or stopping sequence of the save: nothing automatic happens meanwhile.
    if status.sequence_running {
        return (BotPendingAction::None, None);
    }
    // Postponed restarts and updates begin once the pause is over, and the server goes down after the warnings.
    let pause_end = status.paused_until.filter(|p| *p > now).map(|p| p + status.restart_warning_lead);
    if status.update_pending {
        return (BotPendingAction::Update, pause_end);
    }
    if status.restart_postponed {
        return (BotPendingAction::Restart, pause_end);
    }
    if let Some(next) = status.next_scheduled_restart.filter(|next| *next - now <= SCHEDULED_RESTART_LOOK_AHEAD) {
        return (BotPendingAction::Restart, Some(next));
    }
    (BotPendingAction::None, None)
}

/// The name of the server (first field of its save), the name of the save while that keeps its default (`DisplayName`).
pub fn display_name(status: &LauncherServerStatus) -> String {
    let name = sanitize_name(Some(&status.server_name));
    if name.is_empty() { safe_name(&status.save_name) } else { name }
}

// A save name is a folder name. Defensive anyway: never a path, one clean line.
fn safe_name(name: &str) -> String {
    let unified = name.replace('\\', "/");
    let last = unified.rsplit('/').next().unwrap_or_default();
    let clean = sanitize_for_log(Some(last));
    if clean.is_empty() { "-".into() } else { clean }
}

/// Postpone, restart, stop and cancel need a running server that is not busy with something they would break
/// (`Unavailable`). `None`: go on.
pub fn unavailable(status: &LauncherServerStatus) -> Option<BotActionResult> {
    let Some(state) = status.state else {
        return Some(BotActionResult::with_detail(
            BotActionOutcome::NotRunning,
            if status.starting { "starting" } else { "" },
        ));
    };
    if state.is_stopping() {
        return Some(BotActionResult::with_detail(BotActionOutcome::Busy, "stopping"));
    }
    if !state.is_running() {
        return Some(BotActionResult::new(BotActionOutcome::NotRunning));
    }
    // A stopping or starting sequence of the save is not interrupted (countdowns are replaced or postponed).
    if status.sequence_running && !status.countdown_running {
        return Some(BotActionResult::with_detail(BotActionOutcome::Busy, "sequence running"));
    }
    if status.restart_requested && !status.countdown_running {
        return Some(BotActionResult::with_detail(BotActionOutcome::Busy, "restart under way"));
    }
    None
}

/// Why a start is refused before the launcher is asked (the checks of `StartAsync` that need no files): running,
/// starting, stopping, not installed, or the save is in use by another instance. The adapter checks the save and the mod
/// list itself (`no save selected`, `no mod list selected`).
pub fn start_refusal(status: &LauncherServerStatus, all: &[LauncherServerStatus]) -> Option<BotActionResult> {
    if let Some(state) = status.state {
        return Some(if state.is_running() && !state.is_stopping() {
            BotActionResult::new(BotActionOutcome::AlreadyRunning)
        } else {
            BotActionResult::with_detail(BotActionOutcome::Busy, "stopping")
        });
    }
    if status.starting {
        return Some(BotActionResult::with_detail(BotActionOutcome::Busy, "starting"));
    }
    if status.shutting_down {
        return Some(BotActionResult::with_detail(BotActionOutcome::Busy, "stopping"));
    }
    if !status.installed {
        return Some(BotActionResult::failed("instance not installed"));
    }
    // One save can not run twice (the launcher refuses it as locked).
    let in_use = all.iter().any(|x| {
        x.instance != status.instance
            && (x.state.is_some() || x.starting)
            && x.save_name.eq_ignore_ascii_case(&status.save_name)
    });
    in_use.then(|| BotActionResult::with_detail(BotActionOutcome::Busy, "save in use by another instance"))
}

/// The state of the servers read once and shared (the status cache of `LauncherBotActions.GetStatusesAsync`): a button,
/// the status message and the community log all ask within a moment, and every read is a trip to the launcher thread. A
/// read under way is joined, a finished one is reused for [`STATUS_REUSE`] unless [`invalidate`](Self::invalidate) was
/// called since (a change reported by the launcher, an action). An empty read is never reused when there are servers.
pub struct SharedStatusRead {
    version: AtomicU64,
    cached: tokio::sync::Mutex<Option<(u64, Instant, Vec<BotServerStatus>)>>,
    reuse: Duration,
}

impl Default for SharedStatusRead {
    fn default() -> Self {
        Self::new(STATUS_REUSE)
    }
}

impl SharedStatusRead {
    /// A cache that reuses a read for `reuse`.
    pub fn new(reuse: Duration) -> Self {
        Self { version: AtomicU64::new(0), cached: tokio::sync::Mutex::new(None), reuse }
    }

    /// Whatever was read before is old now.
    pub fn invalidate(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
    }

    /// The states, read with `read` unless a fresh read can be used. Callers at the same time wait for one read.
    pub async fn get<F, Fut>(&self, instance_count: i32, read: F) -> Vec<BotServerStatus>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Vec<BotServerStatus>>,
    {
        let mut cached = self.cached.lock().await;
        let version = self.version.load(Ordering::SeqCst);
        if let Some((v, at, statuses)) = cached.as_ref()
            && *v == version
            && at.elapsed() < self.reuse
        {
            return statuses.clone();
        }
        let statuses = read().await;
        // Nothing came back although there are servers: the launcher did not answer, the next caller asks again.
        *cached = if statuses.is_empty() && instance_count > 0 {
            None
        } else {
            Some((version, Instant::now(), statuses.clone()))
        };
        statuses
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Utc};

    fn now() -> UtcTime {
        Utc.with_ymd_and_hms(2026, 10, 24, 5, 0, 0).unwrap()
    }

    fn online() -> LauncherServerStatus {
        LauncherServerStatus {
            instance: 0,
            save_name: "Exiles".into(),
            server_name: "Schatten und Licht".into(),
            installed: true,
            state: Some(LauncherProcessState::Online),
            players: 5,
            max_players: 40,
            started: Some(now() - TimeDelta::hours(5)),
            ..Default::default()
        }
    }

    #[test]
    fn states_names_and_pending_actions() {
        let now = now();
        let bot = to_bot_status(&online(), now);
        assert!(
            bot.state == BotServerState::Online
                && bot.name == "Schatten und Licht"
                && bot.players == 5
                && bot.pending == BotPendingAction::None
        );
        let unnamed =
            LauncherServerStatus { server_name: "<@1>".into(), save_name: "C:\\Saves\\Exiles".into(), ..online() };
        assert_eq!(to_bot_status(&unnamed, now).name, "1");
        let default_name =
            LauncherServerStatus { server_name: String::new(), save_name: "C:\\Saves\\Exiles".into(), ..online() };
        assert_eq!(to_bot_status(&default_name, now).name, "Exiles", "never a path");
        for (state, starting, shutting, crashed, expected) in [
            (Some(LauncherProcessState::New), false, false, false, BotServerState::Starting),
            (Some(LauncherProcessState::Running), false, false, false, BotServerState::Starting),
            (Some(LauncherProcessState::Stopping), false, false, false, BotServerState::Stopping),
            (Some(LauncherProcessState::Failed), false, false, false, BotServerState::Crashed),
            (Some(LauncherProcessState::Stopped), false, false, false, BotServerState::Stopped),
            (None, true, false, false, BotServerState::Starting),
            (None, false, true, false, BotServerState::Stopping),
            (None, false, false, true, BotServerState::Crashed),
            (None, false, false, false, BotServerState::Stopped),
        ] {
            let status = LauncherServerStatus { state, starting, shutting_down: shutting, crashed, ..online() };
            let bot = to_bot_status(&status, now);
            assert_eq!(bot.state, expected);
            assert!(bot.players == 0 || expected == BotServerState::Online);
        }
        let scheduled = LauncherServerStatus { next_scheduled_restart: Some(now + TimeDelta::minutes(45)), ..online() };
        assert_eq!(to_bot_status(&scheduled, now).pending, BotPendingAction::Restart, "known an hour ahead");
        let far = LauncherServerStatus { next_scheduled_restart: Some(now + TimeDelta::minutes(61)), ..online() };
        assert_eq!(to_bot_status(&far, now).pending, BotPendingAction::None);
        let countdown = LauncherServerStatus {
            countdown_running: true,
            countdown_restarts: true,
            countdown_automatic: true,
            countdown_ends: Some(now + TimeDelta::minutes(10)),
            in_update_round: true,
            ..online()
        };
        let bot = to_bot_status(&countdown, now);
        assert!(
            bot.pending == BotPendingAction::Update
                && bot.countdown
                && bot.automatic
                && bot.restarting
                && !bot.sequence
        );
        let stop = LauncherServerStatus { countdown_restarts: false, ..countdown.clone() };
        assert!(to_bot_status(&stop, now).pending == BotPendingAction::Stop && !to_bot_status(&stop, now).restarting);
        let stopping_in_round =
            LauncherServerStatus { state: Some(LauncherProcessState::Stopping), in_update_round: true, ..online() };
        assert!(
            !to_bot_status(&stopping_in_round, now).restarting,
            "Being in an update round does not make a stop a restart"
        );
        let postponed = LauncherServerStatus {
            restart_postponed: true,
            paused_until: Some(now + TimeDelta::minutes(55)),
            restart_warning_lead: TimeDelta::minutes(5),
            ..online()
        };
        let bot = to_bot_status(&postponed, now);
        assert!(
            bot.pending == BotPendingAction::Restart
                && bot.pending_at == Some(now + TimeDelta::hours(1))
                && bot.paused_until.is_some()
        );
        let going_down = LauncherServerStatus { going_down_now: true, sequence_running: true, ..online() };
        let bot = to_bot_status(&going_down, now);
        assert!(bot.sequence && bot.pending == BotPendingAction::None);
    }

    #[test]
    fn refusals_of_the_launcher() {
        assert_eq!(unavailable(&online()), None);
        let none = LauncherServerStatus { state: None, starting: true, ..online() };
        assert_eq!(unavailable(&none), Some(BotActionResult::with_detail(BotActionOutcome::NotRunning, "starting")));
        let stopping = LauncherServerStatus { state: Some(LauncherProcessState::Stopping), ..online() };
        assert_eq!(unavailable(&stopping).unwrap().detail, "stopping");
        let sequence = LauncherServerStatus { sequence_running: true, ..online() };
        assert_eq!(unavailable(&sequence).unwrap().detail, "sequence running");
        let requested = LauncherServerStatus { restart_requested: true, ..online() };
        assert_eq!(unavailable(&requested).unwrap().detail, "restart under way");
        assert_eq!(start_refusal(&online(), &[]).unwrap().outcome, BotActionOutcome::AlreadyRunning);
        let stopped = LauncherServerStatus { state: None, ..online() };
        assert_eq!(start_refusal(&stopped, &[]), None);
        let other = LauncherServerStatus { instance: 1, save_name: "EXILES".into(), ..online() };
        assert_eq!(start_refusal(&stopped, &[other]).unwrap().detail, "save in use by another instance");
        let not_installed = LauncherServerStatus { installed: false, ..stopped };
        assert_eq!(start_refusal(&not_installed, &[]).unwrap().detail, "instance not installed");
    }

    #[tokio::test]
    async fn a_read_is_shared_for_a_moment() {
        let cache = SharedStatusRead::new(Duration::from_secs(60));
        let reads = std::sync::Arc::new(AtomicU64::new(0));
        let read = || {
            let reads = reads.clone();
            async move {
                reads.fetch_add(1, Ordering::SeqCst);
                vec![to_bot_status(&online(), now())]
            }
        };
        cache.get(1, read).await;
        cache.get(1, read).await;
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        cache.invalidate();
        cache.get(1, read).await;
        assert_eq!(reads.load(Ordering::SeqCst), 2);
        let empty = SharedStatusRead::new(Duration::from_secs(60));
        empty.get(1, || async { Vec::new() }).await;
        assert_eq!(empty.get(1, read).await.len(), 1, "An empty read is not reused");
    }
}
