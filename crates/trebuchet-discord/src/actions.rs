//! The only way from the bot into the launcher (port of `IBotActions.cs` and `IBotModUpdates`): a fixed list of
//! actions, nothing free-form. `trebuchet-launcher` implements these traits (the adapter `LauncherBotActions`), running
//! every call on the launcher thread. Implementations never fail: a failure is a result.

use crate::status_message::BotServerStatus;
use crate::util::UtcTime;
use async_trait::async_trait;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// How an action ended (port of `BotActionOutcome`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotActionOutcome {
    /// Done (or under way).
    Done,
    /// The server is not running (stop, restart, postpone).
    NotRunning,
    /// The server already runs (start).
    AlreadyRunning,
    /// Nothing is pending that could be postponed, released or cancelled.
    NothingPending,
    /// Something else is going on (update, sequence, the save is locked).
    Busy,
    /// It failed.
    Failed,
}

impl fmt::Display for BotActionOutcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

/// What the check for updates found (port of `BotUpdateInfo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BotUpdateInfo {
    /// Mods with an update.
    pub outdated_mods: i32,
    /// A new server build.
    pub server_update: bool,
}

/// The result of an action (port of `BotActionResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotActionResult {
    /// How it ended.
    pub outcome: BotActionOutcome,
    /// Short text for the log (`under way`, `hold=30`, `mods=2 server=True`). Never a path, password or token.
    pub detail: String,
    /// What the check for updates found, `None` for every other action.
    pub updates: Option<BotUpdateInfo>,
    /// How the server was named when the launcher acted on it. `None`: the answer reads the states for the name.
    pub server_name: Option<String>,
}

impl BotActionResult {
    /// A result without detail.
    pub fn new(outcome: BotActionOutcome) -> Self {
        Self { outcome, detail: String::new(), updates: None, server_name: None }
    }

    /// A result with a detail.
    pub fn with_detail(outcome: BotActionOutcome, detail: impl Into<String>) -> Self {
        Self { outcome, detail: detail.into(), updates: None, server_name: None }
    }

    /// `Failed` with a detail.
    pub fn failed(detail: impl Into<String>) -> Self {
        Self::with_detail(BotActionOutcome::Failed, detail)
    }

    /// It worked (`Success`).
    pub fn success(&self) -> bool {
        self.outcome == BotActionOutcome::Done
    }
}

/// The launcher as the bot uses it (port of `IBotActions`). Every number has been checked before it gets here. All calls
/// run on the launcher thread and never fail: a failure is a result.
#[async_trait]
pub trait BotActions: Send + Sync {
    /// Number of server instances of the installation (`InstanceCount`).
    fn instance_count(&self) -> i32;

    /// One entry per instance, an immutable copy (`GetStatusesAsync`). Empty when the launcher did not answer.
    async fn statuses(&self, token: &CancellationToken) -> Vec<BotServerStatus>;

    /// Something a status message shows has changed (`StatusChanged`): a server started, went online, is stopping,
    /// stopped or crashed, a countdown began or ended, a postponement was set. A listener only takes note and asks for
    /// the statuses afterwards.
    fn subscribe_status_changes(&self) -> broadcast::Receiver<()>;

    /// Postpones what is pending (restart, stop or update) by the minutes (`PostponeAsync`).
    async fn postpone(&self, instance: i32, minutes: i32, reason: &str, token: &CancellationToken) -> BotActionResult;

    /// Ends a postponement (`ResumeAsync`).
    async fn resume(&self, instance: i32, token: &CancellationToken) -> BotActionResult;

    /// Cancels the restart or stop that is counting down; the players are told (`CancelAsync`). Detail `hold=<minutes>`
    /// when the automatic restarts now wait.
    async fn cancel(&self, instance: i32, token: &CancellationToken) -> BotActionResult;

    /// Restart with the warnings of the save during `delay` (zero: now) (`RestartAsync`).
    async fn restart(&self, instance: i32, delay: Duration, reason: &str, token: &CancellationToken)
    -> BotActionResult;

    /// Stop with the warnings of the save during `delay` (zero: now) (`StopAsync`).
    async fn stop(&self, instance: i32, delay: Duration, reason: &str, token: &CancellationToken) -> BotActionResult;

    /// Start a stopped server (`StartAsync`).
    async fn start(&self, instance: i32, token: &CancellationToken) -> BotActionResult;

    /// Check for server and mod updates and install them (`UpdateAsync`).
    async fn update(&self, token: &CancellationToken) -> BotActionResult;

    /// Ask Steam whether mods or the server need an update; installs nothing (`CheckUpdatesAsync`).
    async fn check_updates(&self, token: &CancellationToken) -> BotActionResult;
}

/// A mod of the server mod lists as Steam knows it now (port of `BotModVersion`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotModVersion {
    /// The workshop ID.
    pub id: u64,
    /// The title the author gave it.
    pub title: String,
    /// When the author last updated it (unix seconds).
    pub time_updated: u64,
    /// The version of its file (`hcontent_file`): it changes with an upload, not with a new picture or text (0: none).
    pub content_id: u64,
    /// The preview picture.
    pub preview_url: String,
    /// The installed file is older than this version: the servers restart to install it.
    pub needs_update: bool,
}

/// The latest change note of a mod (port of `WorkshopChange`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkshopChange {
    /// When it was written.
    pub at: UtcTime,
    /// The notes (BBCode), empty when the author wrote none.
    pub notes: String,
}

/// What the mod update log needs of the launcher (port of `IBotModUpdates`).
#[async_trait]
pub trait BotModUpdates: Send + Sync {
    /// The versions of the mods of the server mod lists, after every check for updates (`ModVersionsChecked`).
    fn subscribe_mod_versions(&self) -> broadcast::Receiver<Arc<Vec<BotModVersion>>>;

    /// The latest change note of a mod (`GetChangeAsync`): `None` when Steam could not be asked, a note without text when
    /// the author wrote none.
    async fn change_of(&self, mod_id: u64, token: &CancellationToken) -> Option<WorkshopChange>;
}
